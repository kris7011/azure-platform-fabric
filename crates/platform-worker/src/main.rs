use std::process::ExitCode;

use platform_infrastructure::{
    config::log_filter,
    runtime::{ShutdownSignal, init_logging},
};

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

    let mut shutdown = match ShutdownSignal::register() {
        Ok(shutdown) => shutdown,
        Err(error) => {
            tracing::error!(%error, "worker could not register shutdown signals");
            return ExitCode::FAILURE;
        }
    };

    tracing::info!("worker lifecycle started; no jobs configured in Phase 1");
    shutdown.received().await;
    tracing::info!("worker stopped");
    ExitCode::SUCCESS
}
