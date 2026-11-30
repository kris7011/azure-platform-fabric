use platform_application::{
    execution::{ExecutionHandler, ExecutionStore, LocalReconcile, RetryPolicy},
    planning::{Binding, Plan, Planner, Targets, sha256},
};

use super::{identity::*, *};

pub const PLANS: &str = "/v1/workloads/ledger/azure-plans";
const MANIFESTS: &str = "/v1/workload-manifests";
const MANIFEST: &str = "/v1/workloads/ledger/manifest";
const INTENT: &str = "apiVersion: platform.fabric/v1\nkind: Workload\nmetadata: {name: ledger, owner: ledger-team}\nspec: {environment: development}\n";
const FIXTURE_TEMPLATE: &[u8] = br#"{
    "$schema":"https://schema.management.azure.com/schemas/2019-04-01/deploymentTemplate.json#",
    "metadata":{"_generator":{"name":"bicep"}},
    "parameters":{"environment":{"type":"string"},"location":{"type":"string"},"workload":{"type":"string"},
        "owner":{"type":"string"},"storageAccountName":{"type":"string"}}
}"#;
pub const AZURE_TARGETS: &[u8] = include_bytes!("../../../../infra/azure/targets.example.json");
const TARGETS: &[u8] = AZURE_TARGETS;

fn secured(pool: &PgPool, template: &[u8]) -> Router {
    let planner = Planner::new(serde_json::from_slice(TARGETS).unwrap(), template).unwrap();
    platform_api::configured_app(
        Postgres::new(pool.clone()),
        Duration::from_secs(1),
        mode(),
        Some(planner),
    )
}

pub async fn request(
    router: &Router,
    subject: Uuid,
    mut req: Request<Body>,
    status: StatusCode,
) -> Value {
    req.headers_mut()
        .insert("authorization", bearer(subject).parse().unwrap());
    let (actual, headers, body) = send(router, req).await;
    assert_eq!(actual, status, "{body}");
    if status.is_client_error() || status.is_server_error() {
        assert_eq!(
            body["error"]["correlation_id"],
            headers["x-correlation-id"].to_str().unwrap()
        );
    }
    body
}

pub fn json_post(path: &str, body: Value) -> Request<Body> {
    Request::post(path)
        .header("content-type", "application/json")
        .body(body.to_string().into())
        .unwrap()
}

pub fn update(owner: &str, environment: &str) -> Request<Body> {
    let mut req = yaml(
        Method::PUT,
        MANIFEST,
        Uuid::new_v4(),
        INTENT
            .replace("ledger-team", owner)
            .replace("development", environment),
    );
    req.headers_mut()
        .insert("x-expected-stream-version", "1".parse().unwrap());
    req
}

pub async fn submit(router: &Router, environment: &str) {
    request(
        router,
        AUTHOR,
        yaml(
            Method::POST,
            MANIFESTS,
            Uuid::new_v4(),
            INTENT.replace("development", environment),
        ),
        StatusCode::CREATED,
    )
    .await;
}

/// Upgrade tests seed older schemas through current code, which writes a Phase 6 column. The column
/// exists only while the fixture is seeded, so the upgrade still starts from the original schema.
pub async fn add_trace_column(pool: &PgPool) {
    let statement = "ALTER TABLE execution_outbox ADD COLUMN traceparent text";
    sqlx::query(statement).execute(pool).await.unwrap();
}

pub async fn drop_trace_column(pool: &PgPool) {
    let statement = "ALTER TABLE execution_outbox DROP COLUMN traceparent";
    sqlx::query(statement).execute(pool).await.unwrap();
}

pub async fn complete(pool: &PgPool) -> Uuid {
    let database = Postgres::new(pool.clone());
    assert_eq!(database.dispatch(4).await.unwrap(), 1);
    let job = database
        .claim(Uuid::new_v4(), Duration::from_secs(30))
        .await
        .unwrap()
        .unwrap();
    let policy = RetryPolicy::new(Duration::from_secs(1), Duration::from_secs(1)).unwrap();
    assert!(
        database
            .settle(job.lease, LocalReconcile.execute(&job).await, policy)
            .await
            .unwrap()
    );
    job.lease.job_id
}

pub async fn create(router: &Router, version: i64) -> Plan {
    let plan = request(
        router,
        AUTHOR,
        json_post(PLANS, json!({"stream_version":version})),
        StatusCode::OK,
    )
    .await;
    serde_json::from_value(plan).unwrap()
}

pub fn plan_path(plan: &Plan) -> String {
    format!("{PLANS}/{}", plan.id)
}

pub fn check(plan: &Plan, operation: &str) -> Value {
    json!({"operation":operation,"binding":Binding::from(plan)})
}

async fn approve(router: &Router, plan: &Plan, operation: &str) -> String {
    let path = format!("{}/approvals", plan_path(plan));
    let body = request(
        router,
        APPROVER,
        json_post(
            &path,
            json!({"check":check(plan, operation),"ttl_seconds":600}),
        ),
        StatusCode::CREATED,
    )
    .await;
    assert_eq!(body["approved_by"]["object_id"], json!(APPROVER));
    format!("{path}/{}", body["id"].as_str().unwrap())
}

#[test]
fn target_config_rejects_invalid_ids_regions_and_networks() {
    for (path, invalid) in [
        ("/tenant_id", json!(Uuid::nil())),
        ("/production/subscription_id", json!("not-a-uuid")),
        (
            "/production/subscription_id",
            json!("10000000-0000-4000-8000-000000000004"),
        ),
        ("/sandbox/region", json!("eastus")),
        ("/production/network/address", json!("10.10.0.0/16")),
        (
            "/production/network/private_endpoints",
            json!("10.20.1.128/25"),
        ),
        ("/production/network/workloads", json!("10.30.1.0/24")),
    ] {
        let mut targets: Value = serde_json::from_slice(TARGETS).unwrap();
        *targets.pointer_mut(path).unwrap() = invalid;
        match serde_json::from_value::<Targets>(targets) {
            Ok(targets) => assert!(Planner::new(targets, FIXTURE_TEMPLATE).is_err(), "{path}"),
            Err(_) => assert_ne!(path, "/tenant_id"),
        }
    }
    let targets = serde_json::from_slice(TARGETS).unwrap();
    assert!(Planner::new(targets, b"{}").is_err());
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn api_enforces_catalog_team_roles_and_immutable_authenticated_owner(pool: PgPool) {
    let router = secured(&pool, FIXTURE_TEMPLATE);
    let (_, _, body) = send(&router, get(MANIFEST)).await;
    assert_eq!(body["error"]["code"], "authentication_required");
    submit(&router, "development").await;
    request(&router, READER, get(MANIFEST), StatusCode::OK).await;
    request(
        &router,
        READER,
        update("ledger-team", "production"),
        StatusCode::FORBIDDEN,
    )
    .await;
    request(&router, OTHER_TEAM, get(MANIFEST), StatusCode::FORBIDDEN).await;
    request(
        &router,
        OTHER_TEAM,
        update("other-team", "production"),
        StatusCode::FORBIDDEN,
    )
    .await;
    request(
        &router,
        AUTHOR,
        update("other-team", "production"),
        StatusCode::FORBIDDEN,
    )
    .await;
    request(
        &router,
        AUTHOR,
        update("ledger-team", "production"),
        StatusCode::OK,
    )
    .await;
    request(
        &router,
        READER,
        get("/v1/jobs/dead-letter"),
        StatusCode::FORBIDDEN,
    )
    .await;
    request(
        &router,
        OPERATOR,
        get("/v1/jobs/dead-letter"),
        StatusCode::OK,
    )
    .await;
    request(
        &router,
        READER,
        json_post(PLANS, json!({"stream_version":2})),
        StatusCode::FORBIDDEN,
    )
    .await;
    let (status, _, _) = send(
        &test_router(&pool),
        json_post(PLANS, json!({"stream_version":2})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires disposable PostgreSQL"]
async fn upgrades_phase_three_and_builds_deterministic_plans_from_preserved_evidence(pool: PgPool) {
    MIGRATOR.run_to(3, &pool).await.unwrap();
    add_trace_column(&pool).await;
    let router = secured(&pool, FIXTURE_TEMPLATE);
    submit(&router, "development").await;
    let not_ready_path = json_post(PLANS, json!({"stream_version":1}));
    let body = request(&router, AUTHOR, not_ready_path, StatusCode::CONFLICT).await;
    assert_eq!(body["error"]["code"], "azure_source_not_ready");
    let receipt = complete(&pool).await;
    drop_trace_column(&pool).await;
    let before = request(
        &router,
        READER,
        get("/v1/workloads/ledger/events"),
        StatusCode::OK,
    )
    .await;
    Postgres::new(pool.clone()).migrate().await.unwrap();

    let (first, second) = tokio::join!(create(&router, 1), create(&router, 1));
    assert_eq!(first, second);
    assert_eq!(first.content.receipt_job_id, receipt);
    assert_eq!(
        json!(first.content.event_id),
        before["events"][0]["event_id"]
    );
    assert_eq!(first.content.environment, "development");
    assert_eq!(sha256(FIXTURE_TEMPLATE), first.content.template_digest);
    assert_eq!(
        sha256(first.parameters_json.as_bytes()),
        first.content.parameter_digest
    );

    let fresh = secured(&pool, FIXTURE_TEMPLATE);
    assert_eq!(
        request(&fresh, READER, get(&plan_path(&first)), StatusCode::OK).await,
        json!(first)
    );
    assert_eq!(
        request(
            &fresh,
            READER,
            get("/v1/workloads/ledger/events"),
            StatusCode::OK
        )
        .await,
        before
    );
    let parameters: Value = serde_json::from_str(&first.parameters_json).unwrap();
    assert_eq!(parameters["parameters"]["owner"]["value"], "ledger-team");
    assert_eq!(parameters["parameters"]["location"]["value"], "westeurope");
    assert!(platform_domain::azure::storage_name_valid(
        parameters["parameters"]["storageAccountName"]["value"]
            .as_str()
            .unwrap()
    ));

    request(
        &fresh,
        AUTHOR,
        update("ledger-team", "production"),
        StatusCode::OK,
    )
    .await;
    complete(&pool).await;
    let production = create(&fresh, 2).await;
    assert_eq!(production.content.environment, "production");
    assert_ne!(
        first.content.subscription_id,
        production.content.subscription_id
    );
    assert_ne!(first.id, production.id);
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn approvals_reject_unauthorized_mismatched_modified_expired_and_stale_inputs(pool: PgPool) {
    let router = secured(&pool, FIXTURE_TEMPLATE);
    submit(&router, "staging").await;
    complete(&pool).await;
    let plan = create(&router, 1).await;
    assert_eq!(plan.content.workload_environment, "staging");
    assert_eq!(plan.content.environment, "sandbox");
    let approvals = format!("{}/approvals", plan_path(&plan));
    for actor in [AUTHOR, READER] {
        request(
            &router,
            actor,
            json_post(
                &approvals,
                json!({"check":check(&plan, "apply"),"ttl_seconds":600}),
            ),
            StatusCode::FORBIDDEN,
        )
        .await;
    }
    let path = approve(&router, &plan, "what_if").await;
    let validate = format!("{path}/validate");
    let check_request = |operation| json_post(&validate, check(&plan, operation));
    request(
        &router,
        READER,
        check_request("what_if"),
        StatusCode::FORBIDDEN,
    )
    .await;
    request(
        &router,
        APPROVER,
        check_request("what_if"),
        StatusCode::FORBIDDEN,
    )
    .await;
    let wrong = request(
        &router,
        OPERATOR,
        check_request("apply"),
        StatusCode::CONFLICT,
    )
    .await;
    assert_eq!(wrong["error"]["code"], "azure_wrong_operation");
    let missing = format!("{approvals}/{}/validate", Uuid::new_v4());
    request(
        &router,
        OPERATOR,
        json_post(&missing, check(&plan, "what_if")),
        StatusCode::NOT_FOUND,
    )
    .await;

    for (field, changed) in [
        ("subscription_id", json!(Uuid::new_v4())),
        ("tenant_id", json!(Uuid::new_v4())),
        ("deployment_scope", json!("/resourceGroups/wrong")),
        ("stream_version", json!(7)),
        ("parameter_digest", json!(sha256(b"changed params"))),
        ("template_digest", json!(sha256(b"changed template"))),
        ("plan_digest", json!(sha256(b"changed plan"))),
    ] {
        let mut modified = check(&plan, "what_if");
        modified["binding"][field] = changed;
        let result = request(
            &router,
            OPERATOR,
            json_post(&validate, modified),
            StatusCode::CONFLICT,
        )
        .await;
        assert_eq!(result["error"]["code"], "azure_binding_mismatch");
    }
    let changed = [FIXTURE_TEMPLATE, b"\n"].concat();
    let other_instance = secured(&pool, &changed);
    let result = request(
        &other_instance,
        OPERATOR,
        check_request("what_if"),
        StatusCode::CONFLICT,
    )
    .await;
    assert_eq!(result["error"]["code"], "azure_binding_mismatch");

    sqlx::query("UPDATE azure_infrastructure_approvals SET expires_at_ms = 1")
        .execute(&pool)
        .await
        .unwrap();
    let expired = request(
        &router,
        OPERATOR,
        check_request("what_if"),
        StatusCode::CONFLICT,
    )
    .await;
    assert_eq!(expired["error"]["code"], "azure_approval_expired");
    assert_eq!(
        request(&router, READER, get(&path), StatusCode::OK).await["expired"],
        true
    );

    let active = format!("{}/validate", approve(&router, &plan, "apply").await);
    request(
        &router,
        AUTHOR,
        update("ledger-team", "production"),
        StatusCode::OK,
    )
    .await;
    let stale = request(
        &router,
        OPERATOR,
        json_post(&active, check(&plan, "apply")),
        StatusCode::CONFLICT,
    )
    .await;
    assert_eq!(stale["error"]["code"], "stale_stream_version");
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn approval_consumption_is_atomic_and_a_local_validation_only(pool: PgPool) {
    let router = secured(&pool, FIXTURE_TEMPLATE);
    submit(&router, "development").await;
    complete(&pool).await;
    let plan = create(&router, 1).await;
    let path = approve(&router, &plan, "apply").await;
    let validate_path = format!("{path}/validate");
    let consume = || json_post(&validate_path, check(&plan, "apply"));
    sqlx::query("ALTER TABLE azure_infrastructure_approvals ADD CONSTRAINT fixture_reject_consumption CHECK (consumed_at_ms IS NULL)").execute(&pool).await.unwrap();
    request(
        &router,
        OPERATOR,
        consume(),
        StatusCode::INTERNAL_SERVER_ERROR,
    )
    .await;
    let after_error = request(&router, READER, get(&path), StatusCode::OK).await;
    assert!(after_error["consumed_at_ms"].is_null());
    sqlx::query(
        "ALTER TABLE azure_infrastructure_approvals DROP CONSTRAINT fixture_reject_consumption",
    )
    .execute(&pool)
    .await
    .unwrap();

    let mut first = consume();
    let mut second = consume();
    for request in [&mut first, &mut second] {
        request
            .headers_mut()
            .insert("authorization", bearer(OPERATOR).parse().unwrap());
    }
    let (a, b) = tokio::join!(send(&router, first), send(&router, second));
    let (success, failed) = if a.0 == StatusCode::OK {
        (a, b)
    } else {
        (b, a)
    };
    assert_eq!(success.0, StatusCode::OK);
    assert_eq!(success.2["status"], "validated_offline");
    assert_eq!(success.2["cloud_execution_enabled"], false);
    assert_eq!(failed.0, StatusCode::CONFLICT);
    assert_error(&failed.1, &failed.2, "azure_approval_consumed");
    request(&router, OPERATOR, consume(), StatusCode::CONFLICT).await;
    let stored = request(&router, READER, get(&path), StatusCode::OK).await;
    assert_eq!(stored["consumed_by"]["object_id"], json!(OPERATOR));
    assert!(stored["consumed_at_ms"].as_i64().unwrap() > 0);
    let (status, _, _) = send(
        &router,
        json_post(&format!("{}/apply", plan_path(&plan)), json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
