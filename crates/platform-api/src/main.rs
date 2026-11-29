use std::{error::Error, future::IntoFuture, process::ExitCode};

use platform_infrastructure::{
    config::{ApiConfig, log_filter},
    postgres::Postgres,
    runtime::{ShutdownSignal, init_logging},
};
use tokio::{net::TcpListener, sync::oneshot, time::timeout};

#[tokio::main]
async fn main() -> ExitCode {
    let filter = match log_filter() {
        Ok(filter) => filter,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    init_logging(filter);

    let args: Vec<_> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let result = match args.as_slice() {
        [] => run().await,
        [command] if command == "rebuild-projection" => rebuild_projection().await,
        _ => admin(&args).await,
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(%error, "API exited");
            ExitCode::FAILURE
        }
    }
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
    let result = database.rebuild_projection().await;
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

async fn run() -> Result<(), Box<dyn Error>> {
    let config = ApiConfig::from_env()?;
    let auth = platform_api::AuthMode::from_env()?;
    let planner = platform_api::planner_from_env()?;
    let governor = platform_api::governor_from_env(planner.is_some())?;
    let mut shutdown = ShutdownSignal::register()?;
    let startup = async {
        let database = Postgres::connect(&config.database)
            .await
            .map_err(|_| "PostgreSQL connection failed")?;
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

    tracing::info!(address = %listener.local_addr()?, "API listening");
    let (drain, drained) = oneshot::channel();
    let server = axum::serve(
        listener,
        platform_api::governed_app(
            database.clone(),
            config.readiness_timeout,
            auth,
            planner,
            governor,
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
