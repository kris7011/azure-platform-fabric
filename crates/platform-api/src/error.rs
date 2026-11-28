use axum::{
    Json,
    extract::rejection::JsonRejection,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use platform_application::CatalogError;
use serde::Serialize;
use uuid::Uuid;

pub enum ErrorKind {
    InvalidName,
    InvalidOwner,
    InvalidJson,
    UnsupportedMediaType,
    PayloadTooLarge,
    Conflict,
    WorkloadNotFound,
    RouteNotFound,
    MethodNotAllowed,
    NotReady,
    Internal,
}

impl From<CatalogError> for ErrorKind {
    fn from(error: CatalogError) -> Self {
        match error {
            CatalogError::InvalidName => Self::InvalidName,
            CatalogError::InvalidOwner => Self::InvalidOwner,
            CatalogError::Conflict => Self::Conflict,
            CatalogError::NotFound => Self::WorkloadNotFound,
            CatalogError::Storage(_) => Self::Internal,
        }
    }
}

impl From<JsonRejection> for ErrorKind {
    fn from(error: JsonRejection) -> Self {
        match error.status() {
            StatusCode::UNSUPPORTED_MEDIA_TYPE => Self::UnsupportedMediaType,
            StatusCode::PAYLOAD_TOO_LARGE => Self::PayloadTooLarge,
            _ => Self::InvalidJson,
        }
    }
}

pub struct ApiError {
    kind: ErrorKind,
    correlation_id: Uuid,
}

#[derive(Serialize)]
struct ErrorEnvelope {
    error: ErrorBody,
}

#[derive(Serialize)]
struct ErrorBody {
    code: &'static str,
    message: &'static str,
    correlation_id: String,
}

impl ApiError {
    pub fn new(kind: ErrorKind, correlation_id: Uuid) -> Self {
        Self {
            kind,
            correlation_id,
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        use ErrorKind::*;
        let (status, code, message) = match self.kind {
            InvalidName => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_name",
                "Name must be a lowercase slug of 1–63 characters.",
            ),
            InvalidOwner => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_owner",
                "Owner must be a lowercase slug of 1–63 characters.",
            ),
            InvalidJson => (
                StatusCode::BAD_REQUEST,
                "invalid_json",
                "Provide a JSON object with string fields name and owner.",
            ),
            UnsupportedMediaType => (
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "unsupported_media_type",
                "Use Content-Type: application/json.",
            ),
            PayloadTooLarge => (
                StatusCode::PAYLOAD_TOO_LARGE,
                "payload_too_large",
                "Request body exceeds 4096 bytes.",
            ),
            Conflict => (
                StatusCode::CONFLICT,
                "workload_exists",
                "A workload with this name already exists.",
            ),
            WorkloadNotFound => (
                StatusCode::NOT_FOUND,
                "workload_not_found",
                "Workload was not found.",
            ),
            RouteNotFound => (
                StatusCode::NOT_FOUND,
                "route_not_found",
                "Route was not found.",
            ),
            MethodNotAllowed => (
                StatusCode::METHOD_NOT_ALLOWED,
                "method_not_allowed",
                "Method is not allowed on this route.",
            ),
            NotReady => (
                StatusCode::SERVICE_UNAVAILABLE,
                "not_ready",
                "The database is unavailable.",
            ),
            Internal => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                "An internal operation failed.",
            ),
        };

        if matches!(self.kind, Internal) {
            tracing::error!(error_code = code, "request failed");
        }

        (
            status,
            [(header::CACHE_CONTROL, "no-store")],
            Json(ErrorEnvelope {
                error: ErrorBody {
                    code,
                    message,
                    correlation_id: self.correlation_id.to_string(),
                },
            }),
        )
            .into_response()
    }
}
