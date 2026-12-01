//! Keeps other web pages away from the API. Trusted-local mode has no credential that a browser could
//! withhold, so the request itself must show where it comes from.

use axum::{
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, header},
    middleware::Next,
    response::{IntoResponse, Response},
};

use crate::{
    auth::AuthMode,
    correlation::{CorrelationId, single_header},
    error::ErrorKind,
};

const FETCH_SITE: &str = "sec-fetch-site";

pub(super) async fn same_origin_only(
    State(mode): State<AuthMode>,
    request: Request,
    next: Next,
) -> Response {
    let id = request.extensions().get::<CorrelationId>().copied();
    let mut response = if allowed(&mode, request.headers()) {
        next.run(request).await
    } else {
        id.expect("correlation middleware")
            .error(ErrorKind::UntrustedOrigin)
            .into_response()
    };
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

fn allowed(mode: &AuthMode, headers: &HeaderMap) -> bool {
    let host = single_header(headers, header::HOST.as_str());
    if headers.contains_key(header::HOST) {
        // A public name that resolves to this host would make a foreign page same-origin.
        let trusted_local = matches!(mode, AuthMode::TrustedLocal);
        if trusted_local && !host.is_some_and(is_local_host) {
            return false;
        }
    }
    if headers.contains_key(header::ORIGIN) {
        let origin = single_header(headers, header::ORIGIN.as_str()).and_then(|origin| {
            origin
                .strip_prefix("http://")
                .or_else(|| origin.strip_prefix("https://"))
        });
        if origin.is_none() || origin != host {
            return false;
        }
    }
    // Same-site includes every other port of this host, so only same-origin and direct use pass.
    !headers.contains_key(FETCH_SITE)
        || matches!(
            single_header(headers, FETCH_SITE),
            Some("same-origin" | "none")
        )
}

/// An address or a name that public DNS cannot resolve to this host.
fn is_local_host(host: &str) -> bool {
    if let Some(rest) = host.strip_prefix('[') {
        return rest
            .split_once(']')
            .is_some_and(|(address, _)| address.parse::<std::net::Ipv6Addr>().is_ok());
    }
    let name = host.rsplit_once(':').map_or(host, |(name, _)| name);
    name.parse::<std::net::Ipv4Addr>().is_ok()
        || name.ends_with(".localhost")
        || (!name.is_empty() && !name.contains('.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(pairs: &[(&'static str, &str)]) -> bool {
        let mut headers = HeaderMap::new();
        for (name, value) in pairs {
            headers.append(*name, value.parse().unwrap());
        }
        allowed(&AuthMode::TrustedLocal, &headers)
    }

    #[test]
    fn direct_clients_and_the_own_origin_pass() {
        for headers in [
            &[][..],
            &[("host", "127.0.0.1:8080")],
            &[("host", "[::1]:8080")],
            &[("host", "api:8080")],
            &[
                ("host", "localhost:8080"),
                ("origin", "http://localhost:8080"),
            ],
            &[("host", "fabric.localhost"), ("sec-fetch-site", "none")],
            &[("host", "localhost:1"), ("sec-fetch-site", "same-origin")],
        ] {
            assert!(check(headers), "{headers:?}");
        }
    }

    #[test]
    fn foreign_pages_and_rebound_names_are_refused() {
        for headers in [
            &[("host", "evil.example:8080")][..],
            &[("host", "127.0.0.1.nip.io")],
            &[("host", "localhost:8080"), ("host", "localhost:8080")],
            &[
                ("host", "localhost:8080"),
                ("origin", "http://localhost:3000"),
            ],
            &[("host", "localhost:8080"), ("origin", "null")],
            &[
                ("host", "localhost:8080"),
                ("origin", "http://evil.example"),
            ],
            &[("origin", "http://evil.example")],
            &[("host", "localhost:8080"), ("sec-fetch-site", "cross-site")],
            &[("host", "localhost:8080"), ("sec-fetch-site", "same-site")],
        ] {
            assert!(!check(headers), "{headers:?}");
        }
    }
}
