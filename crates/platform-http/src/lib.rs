//! A bounded HTTP/1.1 client for services on this host or a private network. It follows no redirect,
//! reads no proxy setting and opens one connection for each call, so dropping a call ends it.

use std::time::Duration;

use http_body_util::{BodyExt, Full, LengthLimitError, Limited};
pub use hyper::Method;
use hyper::{Request, body::Bytes, client::conn::http1, header};
use hyper_util::rt::TokioIo;
use thiserror::Error;
use tokio::{net::TcpStream, time::timeout};
use url::{Host, Url};

#[derive(Clone, Copy, Debug, Error, Eq, PartialEq)]
pub enum CallError {
    #[error("provide http://host:port with a loopback or private address or a single-label name")]
    Endpoint,
    #[error("the request could not be built")]
    Request,
    #[error("the service did not answer in time")]
    Timeout,
    #[error("the service could not be reached")]
    Unavailable,
    #[error("the response exceeds the size limit")]
    TooLarge,
}

/// Plain HTTP is accepted only where traffic stays on this host or a private network.
pub fn is_local(url: &Url) -> bool {
    let local = match url.host() {
        Some(Host::Ipv4(address)) => address.is_loopback() || address.is_private(),
        Some(Host::Ipv6(address)) => address.is_loopback() || address.is_unique_local(),
        Some(Host::Domain(name)) => !name.contains('.'),
        None => false,
    };
    local
        && url.scheme() == "http"
        && url.port_or_known_default().is_some_and(|port| port != 0)
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(url.path(), "" | "/")
        && url.query().is_none()
        && url.fragment().is_none()
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub timeout: Duration,
    pub response_bytes: usize,
}

pub struct Call<'a> {
    pub method: Method,
    /// An absolute path with an optional query. Callers encode every variable part.
    pub path: &'a str,
    pub headers: &'a [(&'static str, &'a str)],
    pub body: String,
}

#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct LocalClient {
    host: String,
    port: u16,
    limits: Limits,
}

impl LocalClient {
    pub fn new(endpoint: &str, limits: Limits) -> Result<Self, CallError> {
        let url = Url::parse(endpoint).map_err(|_| CallError::Endpoint)?;
        if !is_local(&url) {
            return Err(CallError::Endpoint);
        }
        Ok(Self {
            host: url.host_str().ok_or(CallError::Endpoint)?.to_owned(),
            port: url.port_or_known_default().ok_or(CallError::Endpoint)?,
            limits,
        })
    }

    /// The deadline covers connecting, sending and reading the whole body.
    pub async fn call(&self, call: Call<'_>) -> Result<Reply, CallError> {
        timeout(self.limits.timeout, self.exchange(call))
            .await
            .map_err(|_| CallError::Timeout)?
    }

    async fn exchange(&self, call: Call<'_>) -> Result<Reply, CallError> {
        let authority = format!("{}:{}", self.host, self.port);
        let mut request = Request::builder()
            .method(call.method)
            .uri(call.path)
            .header(header::HOST, &authority)
            .header(header::CONNECTION, "close");
        for (name, value) in call.headers {
            request = request.header(*name, *value);
        }
        let request = request
            .body(Full::new(Bytes::from(call.body)))
            .map_err(|_| CallError::Request)?;
        let connect_host = self.host.trim_start_matches('[').trim_end_matches(']');
        let stream = TcpStream::connect((connect_host, self.port))
            .await
            .map_err(|_| CallError::Unavailable)?;
        let (mut sender, connection) = http1::handshake(TokioIo::new(stream))
            .await
            .map_err(|_| CallError::Unavailable)?;
        let exchange = async {
            let response = sender
                .send_request(request)
                .await
                .map_err(|_| CallError::Unavailable)?;
            let status = response.status().as_u16();
            let body = Limited::new(response.into_body(), self.limits.response_bytes)
                .collect()
                .await
                .map_err(|error| {
                    if error.is::<LengthLimitError>() {
                        CallError::TooLarge
                    } else {
                        CallError::Unavailable
                    }
                })?;
            Ok(Reply {
                status,
                body: body.to_bytes().into(),
            })
        };
        // The connection is driven here and not in a task, so a dropped call leaves nothing behind.
        tokio::pin!(exchange);
        tokio::pin!(connection);
        tokio::select! {
            reply = &mut exchange => reply,
            _ = &mut connection => exchange.await,
        }
    }
}

#[cfg(test)]
mod tests {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        time::{Instant, sleep},
    };

    use super::*;

    const LIMITS: Limits = Limits {
        timeout: Duration::from_millis(400),
        response_bytes: 64,
    };

    async fn serve(response: &'static str, delay: Duration) -> (LocalClient, TcpListener) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let client = LocalClient::new(&endpoint, LIMITS).unwrap();
        let copy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buffer = [0; 4096];
            let _ = stream.read(&mut buffer).await;
            sleep(delay).await;
            let _ = stream.write_all(response.as_bytes()).await;
            let _ = stream.shutdown().await;
        });
        (client, copy)
    }

    fn get(path: &str) -> Call<'_> {
        Call {
            method: Method::GET,
            path,
            headers: &[("accept", "application/json")],
            body: String::new(),
        }
    }

    #[tokio::test]
    async fn returns_status_and_body_without_following_redirects() {
        let (client, _guard) = serve(
            "HTTP/1.1 302 Found\r\nlocation: http://127.0.0.1:1/\r\ncontent-length: 2\r\n\r\nok",
            Duration::ZERO,
        )
        .await;
        let reply = client.call(get("/x")).await.unwrap();
        assert_eq!((reply.status, reply.body), (302, b"ok".to_vec()));
    }

    #[tokio::test]
    async fn bounds_time_and_response_size() {
        let (client, _guard) = serve(
            "HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n",
            Duration::from_secs(5),
        )
        .await;
        let start = Instant::now();
        assert_eq!(
            client.call(get("/x")).await.unwrap_err(),
            CallError::Timeout
        );
        assert!(start.elapsed() < Duration::from_secs(3));

        let (client, _guard) = serve(
            "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n80\r\nxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\r\n0\r\n\r\n",
            Duration::ZERO,
        )
        .await;
        assert_eq!(
            client.call(get("/x")).await.unwrap_err(),
            CallError::TooLarge
        );
    }

    #[tokio::test]
    async fn reports_unreachable_and_broken_services() {
        let client = LocalClient::new("http://127.0.0.1:1", LIMITS).unwrap();
        let error = client.call(get("/x")).await.unwrap_err();
        assert!(matches!(error, CallError::Unavailable | CallError::Timeout));
        let (client, _guard) = serve("not http\r\n\r\n", Duration::ZERO).await;
        assert_eq!(
            client.call(get("/x")).await.unwrap_err(),
            CallError::Unavailable
        );
        assert_eq!(
            client.call(get("/a b")).await.unwrap_err(),
            CallError::Request
        );
    }

    #[test]
    fn accepts_only_local_endpoints() {
        for endpoint in [
            "http://127.0.0.1:8080",
            "http://[::1]:8080/",
            "http://localhost:11434",
            "http://api:8080",
            "http://192.168.1.4:80",
        ] {
            assert!(LocalClient::new(endpoint, LIMITS).is_ok(), "{endpoint}");
        }
        for endpoint in [
            "https://127.0.0.1:8080",
            "http://example.com:8080",
            "http://8.8.8.8:80",
            "http://user:secret@127.0.0.1:8080",
            "http://127.0.0.1:8080/path",
            "http://127.0.0.1:8080?x=1",
            "http://127.0.0.1:0",
            "file:///etc/passwd",
            "127.0.0.1:8080",
        ] {
            assert!(LocalClient::new(endpoint, LIMITS).is_err(), "{endpoint}");
        }
    }
}
