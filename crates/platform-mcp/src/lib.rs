//! A Model Context Protocol server over standard streams. It opens no port, holds no database
//! credential and reads the platform only through the HTTP API, which authorizes every call.

mod server;
mod tools;

pub use server::{FabricServer, Settings};
pub use tools::{TOOLS, Tool};

use rmcp::{service::serve_server, transport::async_rw::AsyncRwTransport};
use tokio::io::{AsyncRead, AsyncWrite};

/// Room for one manifest with JSON escapes. The SDK would otherwise accept 16 MiB for each line.
const MAX_LINE_BYTES: usize = 64 * 1024;

/// Serves until the client closes the input.
pub async fn serve<R, W>(server: FabricServer, input: R, output: W) -> Result<(), &'static str>
where
    R: AsyncRead + Send + Unpin + 'static,
    W: AsyncWrite + Send + Unpin + 'static,
{
    let transport = AsyncRwTransport::new(input, output).with_max_line_length(MAX_LINE_BYTES);
    let running = match serve_server(server, transport).await {
        Ok(running) => running,
        Err(rmcp::service::ServerInitializeError::ConnectionClosed(_)) => return Ok(()),
        Err(_) => return Err("the client did not open a valid MCP session"),
    };
    running
        .waiting()
        .await
        .map(|_| ())
        .map_err(|_| "the MCP service stopped unexpectedly")
}
