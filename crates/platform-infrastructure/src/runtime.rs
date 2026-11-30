use std::{error::Error, io};

use tracing_subscriber::{
    EnvFilter, Registry,
    filter::{FilterExt, filter_fn},
    layer::{Layer, SubscriberExt},
    util::SubscriberInitExt,
};

use crate::{
    config::{TelemetryConfig, log_filter},
    telemetry::{Telemetry, trace_layer},
};

/// Reads the log and telemetry settings and installs both. Call it once, inside the Tokio runtime.
pub fn init_observability(
    service: &'static str,
) -> Result<(Telemetry, TelemetryConfig), Box<dyn Error>> {
    let filter = log_filter()?;
    let config = TelemetryConfig::from_env()?;
    let telemetry = Telemetry::start(service, &config)
        .map_err(|_| "telemetry exporter could not be configured")?;
    telemetry.install();
    init_logging(filter, &telemetry);
    Ok((telemetry, config))
}

fn init_logging(filter: EnvFilter, telemetry: &Telemetry) {
    let output = tracing_subscriber::fmt::layer()
        .json()
        .with_current_span(true)
        .with_span_list(false)
        .with_filter(filter_fn(|metadata| metadata.target().starts_with("platform_")).and(filter));
    let traces = telemetry.tracer().map(trace_layer);
    Registry::default().with(output).with(traces).init();
}

pub struct ShutdownSignal {
    #[cfg(unix)]
    interrupt: tokio::signal::unix::Signal,
    #[cfg(unix)]
    terminate: tokio::signal::unix::Signal,
    #[cfg(windows)]
    interrupt: tokio::signal::windows::CtrlC,
    #[cfg(windows)]
    terminate: tokio::signal::windows::CtrlBreak,
}

impl ShutdownSignal {
    pub fn register() -> io::Result<Self> {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{SignalKind, signal};

            Ok(Self {
                interrupt: signal(SignalKind::interrupt())?,
                terminate: signal(SignalKind::terminate())?,
            })
        }

        #[cfg(windows)]
        {
            use tokio::signal::windows::{ctrl_break, ctrl_c};

            Ok(Self {
                interrupt: ctrl_c()?,
                terminate: ctrl_break()?,
            })
        }
    }

    pub async fn received(&mut self) {
        tokio::select! {
            _ = self.interrupt.recv() => {}
            _ = self.terminate.recv() => {}
        }
    }
}
