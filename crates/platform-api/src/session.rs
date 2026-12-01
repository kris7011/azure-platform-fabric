use std::sync::Arc;

use axum::{Extension, Json, extract::State, response::IntoResponse};
use platform_application::access::{Actor, Permission};
use platform_domain::Slug;
use serde_json::json;

use crate::{AppState, planning::NO_STORE};

/// Describes the caller to itself. A client uses it to choose what to show. Every route still makes
/// its own decision, so a client that ignores this answer gains nothing.
pub(super) async fn describe(
    State(state): State<Arc<AppState>>,
    Extension(actor): Extension<Actor>,
) -> impl IntoResponse {
    let (mode, principal, permissions, teams) = match &actor {
        Actor::Local => ("trusted_local", None, Permission::LOCAL.to_vec(), None),
        Actor::Authenticated(principal) => (
            "entra",
            Some(json!({"object_id": principal.id.object_id, "delegated": principal.delegated})),
            principal.permissions.clone(),
            Some(
                principal
                    .teams
                    .iter()
                    .map(Slug::to_string)
                    .collect::<Vec<_>>(),
            ),
        ),
    };
    let assistance = match &state.assistance {
        None => "disabled",
        Some(assistant) if assistant.has_model() => "model",
        Some(_) => "deterministic_rules",
    };
    let governed = state
        .planning
        .as_ref()
        .is_some_and(|plans| plans.governed());
    (
        NO_STORE,
        Json(json!({
            "auth_mode": mode, "principal": principal, "permissions": permissions, "teams": teams,
            "capabilities": {
                "azure_planning": state.planning.is_some(), "governance": governed,
                "assistance": assistance, "cloud_execution": false,
            },
            "links": {"grafana": state.grafana_url},
        })),
    )
}
