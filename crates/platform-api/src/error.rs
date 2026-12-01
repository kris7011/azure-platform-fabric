use axum::{
    Json,
    extract::rejection::JsonRejection,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use platform_application::CatalogError;
use serde::Serialize;
use uuid::Uuid;

#[derive(Debug, PartialEq, Eq)]
pub enum ErrorKind {
    InvalidName,
    InvalidOwner,
    InvalidJson,
    InvalidYaml(&'static str),
    UnsupportedManifestVersion,
    UnsupportedManifestKind,
    InvalidEnvironment,
    YamlMediaType,
    InvalidCommandId,
    InvalidExpectedVersion,
    NameMismatch,
    StaleVersion,
    CommandIdConflict,
    InvalidPage,
    InvalidJobId,
    InvalidExecutionPage,
    JobNotFound,
    ManifestNotFound,
    UnsupportedMediaType,
    PayloadTooLarge,
    Conflict,
    WorkloadNotFound,
    RouteNotFound,
    MethodNotAllowed,
    NotReady,
    Unauthorized,
    Forbidden,
    InvalidAzureRequest,
    AzureEvidenceNotFound,
    AzureSourceNotReady,
    AzureBindingMismatch,
    AzureWrongOperation,
    AzureApprovalExpired,
    AzureApprovalReplayed,
    AzurePlanningDisabled,
    InvalidGovernanceRequest,
    InvalidGovernancePage,
    GovernanceDisabled,
    GovernanceRequired,
    GovernanceBlocked,
    PolicyChanged,
    PolicyEvaluationExpired,
    PolicyRuleNotExemptable,
    PolicyExceptionExists,
    PolicyExceptionDecided,
    PolicyExceptionInactive,
    EvidenceIntegrity,
    InvalidCatalogPage,
    UntrustedOrigin,
    InvalidAssistanceRequest,
    AssistanceTooLarge,
    AssistanceDisabled,
    Internal,
}

impl From<CatalogError> for ErrorKind {
    fn from(error: CatalogError) -> Self {
        match error {
            CatalogError::InvalidName => Self::InvalidName,
            CatalogError::InvalidOwner => Self::InvalidOwner,
            CatalogError::Forbidden => Self::Forbidden,
            CatalogError::Conflict => Self::Conflict,
            CatalogError::NotFound => Self::WorkloadNotFound,
            CatalogError::ManifestNotFound => Self::ManifestNotFound,
            CatalogError::NameMismatch => Self::NameMismatch,
            CatalogError::InvalidExpectedVersion => Self::InvalidExpectedVersion,
            CatalogError::StaleVersion => Self::StaleVersion,
            CatalogError::CommandIdConflict => Self::CommandIdConflict,
            CatalogError::InvalidPage => Self::InvalidPage,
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

/// Marks a response for a subsystem that the operator left unconfigured, which is not an outage.
#[derive(Clone, Copy)]
pub struct Disabled;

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

fn describe(kind: &ErrorKind) -> (StatusCode, &'static str, &'static str) {
    use ErrorKind::*;
    match kind {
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
        InvalidYaml(message) => (StatusCode::BAD_REQUEST, "invalid_manifest", message),
        UnsupportedManifestVersion => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "unsupported_manifest_version",
            "Use apiVersion platform.fabric/v1.",
        ),
        UnsupportedManifestKind => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "unsupported_manifest_kind",
            "Use kind Workload.",
        ),
        InvalidEnvironment => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_environment",
            "Environment must be development, staging or production.",
        ),
        YamlMediaType => (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_media_type",
            "Use Content-Type: application/yaml.",
        ),
        InvalidCommandId => (
            StatusCode::BAD_REQUEST,
            "invalid_command_id",
            "Send one hyphenated, non-nil UUID in X-Command-Id.",
        ),
        InvalidExpectedVersion => (
            StatusCode::BAD_REQUEST,
            "invalid_expected_version",
            "For PUT, send one positive integer in X-Expected-Stream-Version. POST always expects version zero.",
        ),
        NameMismatch => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "manifest_name_mismatch",
            "metadata.name must match the workload name in the URL.",
        ),
        StaleVersion => (
            StatusCode::CONFLICT,
            "stale_stream_version",
            "The workload has changed. Read its current version before submitting a new command.",
        ),
        CommandIdConflict => (
            StatusCode::CONFLICT,
            "command_id_conflict",
            "This command ID is already associated with different intent or an expected version.",
        ),
        InvalidPage => (
            StatusCode::BAD_REQUEST,
            "invalid_event_page",
            "Use after_version of zero or greater and limit from 1 to 50.",
        ),
        InvalidJobId => (
            StatusCode::BAD_REQUEST,
            "invalid_job_id",
            "Provide a hyphenated, non-nil job UUID.",
        ),
        InvalidExecutionPage => (
            StatusCode::BAD_REQUEST,
            "invalid_execution_page",
            "Use a valid exclusive cursor and limit from 1 to 50.",
        ),
        JobNotFound => (
            StatusCode::NOT_FOUND,
            "job_not_found",
            "Execution job was not found.",
        ),
        ManifestNotFound => (
            StatusCode::NOT_FOUND,
            "manifest_not_found",
            "This workload has no manifest. Attach one with PUT.",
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
        Unauthorized => (
            StatusCode::UNAUTHORIZED,
            "authentication_required",
            "Provide a valid API bearer token.",
        ),
        Forbidden => (
            StatusCode::FORBIDDEN,
            "forbidden",
            "This identity is not permitted to perform this operation.",
        ),
        InvalidAzureRequest => (
            StatusCode::BAD_REQUEST,
            "invalid_azure_request",
            "Check the Azure planning request schema and identifiers.",
        ),
        AzureEvidenceNotFound => (
            StatusCode::NOT_FOUND,
            "azure_evidence_not_found",
            "The workload, plan or approval was not found.",
        ),
        AzureSourceNotReady => (
            StatusCode::CONFLICT,
            "azure_source_not_ready",
            "This revision has no completed local execution receipt.",
        ),
        AzureBindingMismatch => (
            StatusCode::CONFLICT,
            "azure_binding_mismatch",
            "The plan, target or artifact binding has changed.",
        ),
        AzureWrongOperation => (
            StatusCode::CONFLICT,
            "azure_wrong_operation",
            "The approval authorizes a different operation.",
        ),
        AzureApprovalExpired => (
            StatusCode::CONFLICT,
            "azure_approval_expired",
            "The approval has expired.",
        ),
        AzureApprovalReplayed => (
            StatusCode::CONFLICT,
            "azure_approval_consumed",
            "The approval has already been consumed.",
        ),
        AzurePlanningDisabled => (
            StatusCode::SERVICE_UNAVAILABLE,
            "azure_planning_disabled",
            "Offline Azure planning is not configured.",
        ),
        InvalidGovernanceRequest => (
            StatusCode::BAD_REQUEST,
            "invalid_governance_request",
            "Check the governance request schema and identifiers.",
        ),
        InvalidGovernancePage => (
            StatusCode::BAD_REQUEST,
            "invalid_governance_page",
            "Use after of zero or greater, limit from 1 to 50 and, for costs, billing_period as YYYY-MM.",
        ),
        GovernanceDisabled => (
            StatusCode::SERVICE_UNAVAILABLE,
            "governance_disabled",
            "Policy governance is not configured and activated.",
        ),
        GovernanceRequired => (
            StatusCode::CONFLICT,
            "governance_required",
            "Current governance evidence is required for this operation.",
        ),
        GovernanceBlocked => (
            StatusCode::CONFLICT,
            "governance_blocked",
            "A mandatory policy rule is violated or cannot be determined.",
        ),
        PolicyChanged => (
            StatusCode::CONFLICT,
            "policy_changed",
            "The active policy or its findings differ from the supplied evidence.",
        ),
        PolicyEvaluationExpired => (
            StatusCode::CONFLICT,
            "policy_evaluation_expired",
            "The policy evaluation is too old. Evaluate the plan again.",
        ),
        PolicyRuleNotExemptable => (
            StatusCode::CONFLICT,
            "policy_rule_not_exemptable",
            "This rule cannot be exempted.",
        ),
        PolicyExceptionExists => (
            StatusCode::CONFLICT,
            "policy_exception_exists",
            "An open exception already covers this finding.",
        ),
        PolicyExceptionDecided => (
            StatusCode::CONFLICT,
            "policy_exception_decided",
            "The exception has already been decided.",
        ),
        PolicyExceptionInactive => (
            StatusCode::CONFLICT,
            "policy_exception_inactive",
            "A required exception is expired, revoked or not approved.",
        ),
        EvidenceIntegrity => (
            StatusCode::CONFLICT,
            "evidence_integrity_failure",
            "Stored evidence does not match its recorded digest.",
        ),
        InvalidCatalogPage => (
            StatusCode::BAD_REQUEST,
            "invalid_catalog_page",
            "Use slugs for after and owner, a known environment and limit from 1 to 50.",
        ),
        UntrustedOrigin => (
            StatusCode::FORBIDDEN,
            "origin_not_allowed",
            "The API accepts browser requests from its own origin only.",
        ),
        InvalidAssistanceRequest => (
            StatusCode::BAD_REQUEST,
            "invalid_assistance_request",
            "Check the assistance task and its identifiers.",
        ),
        AssistanceTooLarge => (
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            "The manifest exceeds 4096 bytes or the request exceeds 32768 bytes.",
        ),
        AssistanceDisabled => (
            StatusCode::SERVICE_UNAVAILABLE,
            "assistance_disabled",
            "Assistance is not enabled on this instance.",
        ),
        Internal => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            "An internal operation failed.",
        ),
    }
}

/// The code and message that clients receive for a rejected manifest.
pub fn manifest_issue(kind: &ErrorKind) -> (&'static str, &'static str) {
    let (_, code, message) = describe(kind);
    (code, message)
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        use ErrorKind::*;
        let (status, code, message) = describe(&self.kind);

        if matches!(self.kind, Internal) {
            tracing::error!(error_code = code, "request failed");
        }

        let mut response = (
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
            .into_response();
        if matches!(
            self.kind,
            AzurePlanningDisabled | GovernanceDisabled | AssistanceDisabled
        ) {
            response.extensions_mut().insert(Disabled);
        }
        if status == StatusCode::UNAUTHORIZED {
            response.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                header::HeaderValue::from_static("Bearer"),
            );
        }
        response
    }
}
