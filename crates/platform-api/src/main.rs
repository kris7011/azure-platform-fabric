use std::{error::Error, future::IntoFuture, process::ExitCode};

use platform_infrastructure::{
    config::{ApiConfig, ExperienceConfig, TelemetryConfig, TelemetryMode},
    postgres::{Operation, OperationOutcome, Postgres},
    runtime::{ShutdownSignal, init_observability},
    telemetry::{
        SHUTDOWN_LIMIT,
        metrics::{Metrics, StateFeed},
    },
};
use tokio::{
    net::TcpListener,
    sync::oneshot,
    task::JoinHandle,
    time::{Instant, timeout},
};
use tracing::Instrument;

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    // Administrative commands have their own identity, so they never look like a serving instance.
    let service = if args.is_empty() {
        "platform-api"
    } else {
        "platform-api-admin"
    };
    let (telemetry, config) = match init_observability(service) {
        Ok(started) => started,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    let command = args.first().map(String::as_str);
    let result = match args.as_slice() {
        [] => run(telemetry.metrics(), &config).await,
        [command] if command == "rebuild-projection" => {
            rebuild_projection().instrument(admin_span(command)).await
        }
        _ => {
            admin(&args)
                .instrument(admin_span(command.unwrap_or_default()))
                .await
        }
    };
    telemetry.shutdown(SHUTDOWN_LIMIT).await;
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(%error, "API exited");
            ExitCode::FAILURE
        }
    }
}

fn admin_span(command: &str) -> tracing::Span {
    let command = platform_api::admin::command_label(command);
    tracing::info_span!("admin.command", command)
}

async fn admin(args: &[String]) -> Result<(), Box<dyn Error>> {
    match platform_api::admin::run(args).await? {
        Some(()) => Ok(()),
        None => Err(platform_api::admin::USAGE.into()),
    }
}

async fn rebuild_projection() -> Result<(), Box<dyn Error>> {
    let config = ApiConfig::from_env()?;
    let database = Postgres::connect(&config.database)
        .await
        .map_err(|_| "PostgreSQL connection failed")?;
    let start = Instant::now();
    let result = database.rebuild_projection().await;
    let outcome = if result.is_ok() {
        OperationOutcome::Succeeded
    } else {
        OperationOutcome::Failed
    };
    database
        .record_operation(Operation::ProjectionRebuild, &[outcome], start)
        .await;
    database.close().await;
    match result {
        Ok(workloads) => tracing::info!(workloads, "workload projection rebuilt"),
        Err(error) => {
            // Storage errors may include stored values. Report only known safe replay diagnostics.
            if let platform_application::CatalogError::Storage(source) = error
                && let Some(event_error) = source.downcast_ref::<platform_domain::EventError>()
            {
                tracing::error!(%event_error, "event history could not be decoded or applied");
            }
            return Err("workload projection rebuild failed".into());
        }
    }
    Ok(())
}

/// Samples durable state for metrics. Only a serving API with an exporter does this.
fn sample_state(database: &Postgres, config: &TelemetryConfig) -> Option<JoinHandle<()>> {
    if config.mode == TelemetryMode::Disabled {
        return None;
    }
    let feed = StateFeed::default();
    let every = config.state_interval;
    database.metrics().observe_state(&feed, every * 3);
    let database = database.clone();
    Some(tokio::spawn(async move {
        database.sample_periodically(every, feed).await;
    }))
}

async fn run(metrics: &Metrics, telemetry: &TelemetryConfig) -> Result<(), Box<dyn Error>> {
    let config = ApiConfig::from_env()?;
    let auth = platform_api::AuthMode::from_env()?;
    let planner = platform_api::planner_from_env()?;
    let governor = platform_api::governor_from_env(planner.is_some())?;
    let experience = platform_api::Experience::load(&ExperienceConfig::from_env()?)?;
    let mut shutdown = ShutdownSignal::register()?;
    let startup = async {
        let database = Postgres::connect(&config.database)
            .await
            .map_err(|_| "PostgreSQL connection failed")?
            .with_metrics(metrics);
        database
            .migrate()
            .await
            .map_err(|_| "PostgreSQL migrations failed")?;
        if let Some(governor) = &governor {
            database
                .activate_policy(governor.bundle(), uuid::Uuid::new_v4())
                .await
                .map_err(|_| "Policy activation failed or would replace a newer policy version")?;
        }
        let listener = TcpListener::bind(config.listen_addr).await?;
        Ok::<_, Box<dyn Error>>((database, listener))
    };

    let (database, listener) = tokio::select! {
        result = startup => result?,
        () = shutdown.received() => {
            tracing::info!("API stopped during startup");
            return Ok(());
        }
    };

    metrics.observe_process("api");
    metrics.initialize_api();
    let sampling = sample_state(&database, telemetry);
    tracing::info!(address = %listener.local_addr()?, "API listening");
    let (drain, drained) = oneshot::channel();
    let server = axum::serve(
        listener,
        platform_api::portal_app(
            database.clone(),
            config.readiness_timeout,
            auth,
            planner,
            governor,
            experience,
        ),
    )
    .with_graceful_shutdown(async {
        let _ = drained.await;
    })
    .into_future();
    tokio::pin!(server);

    tokio::select! {
        result = &mut server => result?,
        () = shutdown.received() => {
            tracing::info!("shutdown requested");
            if let Some(sampling) = &sampling {
                sampling.abort();
            }
            let _ = drain.send(());
            timeout(config.shutdown_timeout, async {
                (&mut server).await?;
                database.close().await;
                Ok::<(), std::io::Error>(())
            })
            .await
            .map_err(|_| "API shutdown deadline exceeded")??;
        }
    }

    tracing::info!("API stopped");
    Ok(())
}
