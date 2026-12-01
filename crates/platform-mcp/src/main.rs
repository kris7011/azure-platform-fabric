use std::{env, path::PathBuf, process::ExitCode, time::Duration};

use platform_mcp::{FabricServer, Settings, serve};
use tracing_subscriber::{EnvFilter, fmt, layer::SubscriberExt, util::SubscriberInitExt};

const DEFAULT_API: &str = "http://127.0.0.1:8080";

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    // Standard output carries protocol messages only, so the audit log goes to standard error.
    let output = fmt::layer().json().with_writer(std::io::stderr);
    tracing_subscriber::registry()
        .with(EnvFilter::new("off,platform_mcp=info"))
        .with(output)
        .init();
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(error, "MCP server exited");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), &'static str> {
    let settings = Settings {
        endpoint: variable("FABRIC_API_URL")?.unwrap_or_else(|| DEFAULT_API.to_owned()),
        token_file: variable("FABRIC_API_TOKEN_FILE")?.map(PathBuf::from),
        timeout: timeout()?,
    };
    let server = FabricServer::new(settings)
        .map_err(|_| "FABRIC_API_URL must be http://host:port on this host or a private network")?;
    let (input, output) = rmcp::transport::stdio();
    serve(server, input, output).await
}

fn variable(name: &'static str) -> Result<Option<String>, &'static str> {
    match env::var(name) {
        Ok(value) if value.is_empty() => Ok(None),
        Ok(value) => Ok(Some(value)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(env::VarError::NotUnicode(_)) => Err("a FABRIC_API variable is not valid Unicode"),
    }
}

fn timeout() -> Result<Duration, &'static str> {
    let milliseconds = match variable("FABRIC_API_TIMEOUT_MS")? {
        None => 10_000,
        Some(value) => value
            .parse()
            .ok()
            .filter(|value| (100..=60_000).contains(value))
            .ok_or("FABRIC_API_TIMEOUT_MS must be an integer from 100 to 60000")?,
    };
    Ok(Duration::from_millis(milliseconds))
}
