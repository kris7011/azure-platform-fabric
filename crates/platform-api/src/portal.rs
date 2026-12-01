//! Serves the built portal from memory. Requests select an entry of a fixed map, so no request can
//! name a file outside the directory that the operator configured.

use std::{collections::BTreeMap, fs, path::Path, sync::Arc};

use axum::{
    Router,
    body::{Body, Bytes},
    extract::{Path as UrlPath, State},
    http::{HeaderName, HeaderValue, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
    routing::get,
};

const MAX_FILES: usize = 200;
const MAX_TOTAL_BYTES: u64 = 8 * 1024 * 1024;
const INDEX: &str = "index.html";
const INVALID: &str = "PORTAL_DIR must contain a built portal with index.html within the limits";

/// Scripts and connections only from this origin, no inline code, no framing and no plugins.
const SECURITY: [(HeaderName, &str); 5] = [
    (
        header::CONTENT_SECURITY_POLICY,
        "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; font-src 'self'; \
         connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'; \
         require-trusted-types-for 'script'; trusted-types 'none'",
    ),
    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    (header::REFERRER_POLICY, "no-referrer"),
    (header::X_FRAME_OPTIONS, "DENY"),
    (
        HeaderName::from_static("cross-origin-opener-policy"),
        "same-origin",
    ),
];

#[derive(Clone)]
struct Asset {
    content_type: &'static str,
    bytes: Bytes,
}

#[derive(Clone)]
pub struct Portal {
    assets: Arc<BTreeMap<String, Asset>>,
}

impl Portal {
    pub fn load(directory: &Path) -> Result<Self, &'static str> {
        let mut assets = BTreeMap::new();
        let mut remaining = MAX_TOTAL_BYTES;
        collect(directory, "", &mut remaining, &mut assets).map_err(|_| INVALID)?;
        if !assets.contains_key(INDEX) {
            return Err(INVALID);
        }
        Ok(Self {
            assets: Arc::new(assets),
        })
    }

    pub(super) fn routes(self) -> Router {
        Router::new()
            .route("/portal", get(|| async { Redirect::permanent("/portal/") }))
            .route(
                "/portal/",
                get(|State(portal): State<Portal>| async move { portal.serve(INDEX) }),
            )
            .route(
                "/portal/{*path}",
                get(
                    |State(portal): State<Portal>, UrlPath(path): UrlPath<String>| async move {
                        portal.serve(&path)
                    },
                ),
            )
            .with_state(self)
    }

    fn serve(&self, path: &str) -> Response {
        // Client-side routes have no extension and receive the application itself.
        let is_route = path
            .rsplit('/')
            .next()
            .is_some_and(|last| !last.contains('.'));
        let (name, asset) = match self.assets.get(path) {
            Some(asset) => (path, Some(asset)),
            None if is_route => (INDEX, self.assets.get(INDEX)),
            None => (path, None),
        };
        let mut response = match asset {
            None => (StatusCode::NOT_FOUND, "Not found").into_response(),
            Some(asset) => {
                // Built file names contain a content hash.
                let cache = if name.starts_with("assets/") {
                    "public, max-age=31536000, immutable"
                } else {
                    "no-cache"
                };
                (
                    [
                        (header::CONTENT_TYPE, asset.content_type),
                        (header::CACHE_CONTROL, cache),
                    ],
                    Body::from(asset.bytes.clone()),
                )
                    .into_response()
            }
        };
        for (name, value) in SECURITY {
            response
                .headers_mut()
                .insert(name, HeaderValue::from_static(value));
        }
        response
    }
}

fn collect(
    directory: &Path,
    prefix: &str,
    remaining: &mut u64,
    assets: &mut BTreeMap<String, Asset>,
) -> Result<(), ()> {
    for entry in fs::read_dir(directory).map_err(drop)? {
        let entry = entry.map_err(drop)?;
        let name = entry.file_name().into_string().map_err(drop)?;
        let path = format!("{prefix}{name}");
        // The entry's own type is used, so a symbolic link is neither a file nor a directory here.
        let kind = entry.file_type().map_err(drop)?;
        if kind.is_dir() {
            collect(&entry.path(), &format!("{path}/"), remaining, assets)?;
            continue;
        }
        let Some(content_type) = content_type(&name).filter(|_| kind.is_file()) else {
            return Err(());
        };
        let length = entry.metadata().map_err(drop)?.len();
        *remaining = remaining.checked_sub(length).ok_or(())?;
        if assets.len() == MAX_FILES {
            return Err(());
        }
        let bytes = fs::read(entry.path()).map_err(drop)?.into();
        assets.insert(
            path,
            Asset {
                content_type,
                bytes,
            },
        );
    }
    Ok(())
}

fn content_type(name: &str) -> Option<&'static str> {
    Some(match name.rsplit_once('.')?.1 {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "json" => "application/json",
        "woff2" => "font/woff2",
        "png" => "image/png",
        "ico" => "image/x-icon",
        _ => return None,
    })
}
