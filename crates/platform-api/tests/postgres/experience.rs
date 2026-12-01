//! Reads that the portal, the assistance feature and the MCP server depend on.

use platform_application::execution::ExecutionStore;

use platform_domain::execution::Failure;

use super::{
    execution::{lease, retry},
    governance::{TEMPLATE, bundle, evaluate, governed, plan, shared_keys_allowed},
    identity::*,
    planning::{AZURE_TARGETS, PLANS, complete, create, json_post, request, submit, update},
    *,
};

const CATALOG: &str = "/v1/workload-catalog";

fn local(pool: &PgPool) -> Router {
    platform_api::app(Postgres::new(pool.clone()), Duration::from_secs(1))
}

async fn ok(router: &Router, path: &str) -> Value {
    let (status, _, body) = send(router, get(path)).await;
    assert_eq!(status, StatusCode::OK, "{path} {body}");
    body
}

async fn declare(router: &Router, name: &str, owner: &str, environment: &str) {
    let body = format!(
        "apiVersion: platform.fabric/v1\nkind: Workload\nmetadata: {{name: {name}, owner: {owner}}}\nspec: {{environment: {environment}}}\n"
    );
    let request = yaml(Method::POST, "/v1/workload-manifests", Uuid::new_v4(), body);
    assert_eq!(send(router, request).await.0, StatusCode::CREATED);
}

fn names(page: &Value) -> Vec<&str> {
    let items = page["items"].as_array().unwrap();
    items
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect()
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires DATABASE_URL for disposable PostgreSQL with CREATE DATABASE privileges"]
async fn the_catalog_is_paged_filtered_and_reports_execution_state(pool: PgPool) {
    let router = local(&pool);
    assert_eq!(
        ok(&router, CATALOG).await,
        json!({"items": [], "next_after": null})
    );
    declare(&router, "alpha", "team-a", "development").await;
    declare(&router, "beta", "team-b", "staging").await;
    declare(&router, "gamma", "team-a", "staging").await;
    let body = r#"{"name":"delta","owner":"team-a"}"#;
    assert_eq!(send(&router, post(body)).await.0, StatusCode::CREATED);

    let first = ok(&router, &format!("{CATALOG}?limit=2")).await;
    assert_eq!(names(&first), ["alpha", "beta"]);
    assert_eq!(first["next_after"], "beta");
    let rest = ok(&router, &format!("{CATALOG}?limit=2&after=beta")).await;
    assert_eq!(names(&rest), ["delta", "gamma"]);
    // An exactly full last page announces no further page.
    assert_eq!(rest["next_after"], Value::Null);
    assert_eq!(
        rest["items"][0],
        json!({"name": "delta", "owner": "team-a", "environment": null, "stream_version": 1,
            "execution_state": "no_execution", "desired_version": null})
    );
    let filtered = ok(
        &router,
        &format!("{CATALOG}?owner=team-a&environment=staging"),
    )
    .await;
    assert_eq!(names(&filtered), ["gamma"]);
    assert_eq!(filtered["items"][0]["execution_state"], "accepted");

    let database = Postgres::new(pool.clone());
    // The registration alone enqueues nothing.
    assert_eq!(database.dispatch(4).await.unwrap(), 3);
    let pending = ok(
        &router,
        &format!("{CATALOG}?owner=team-a&environment=development"),
    )
    .await;
    assert_eq!(pending["items"][0]["execution_state"], "pending");
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires DATABASE_URL for disposable PostgreSQL with CREATE DATABASE privileges"]
async fn the_catalog_shows_authenticated_callers_only_their_teams(pool: PgPool) {
    let router = local(&pool);
    declare(&router, "ours", "ledger-team", "development").await;
    declare(&router, "theirs", "other-team", "development").await;
    let secured = platform_api::configured_app(
        Postgres::new(pool.clone()),
        Duration::from_secs(1),
        mode(),
        None,
    );
    for (subject, expected) in [(READER, "ours"), (OTHER_TEAM, "theirs")] {
        let page = request(&secured, subject, get(CATALOG), StatusCode::OK).await;
        assert_eq!(names(&page), [expected]);
    }
    // A filter narrows the caller's own teams and cannot widen them.
    let path = format!("{CATALOG}?owner=other-team");
    let page = request(&secured, READER, get(&path), StatusCode::OK).await;
    assert_eq!(page["items"], json!([]));
    request(&secured, AUDITOR, get(CATALOG), StatusCode::FORBIDDEN).await;
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires DATABASE_URL for disposable PostgreSQL with CREATE DATABASE privileges"]
async fn validation_and_assistance_record_nothing(pool: PgPool) {
    let router = local(&pool);
    declare(&router, "ledger", "team-a", "development").await;
    let tables = "SELECT (SELECT count(*) FROM workload_events), (SELECT count(*) FROM workload_command_receipts),
        (SELECT count(*) FROM execution_outbox), (SELECT count(*) FROM audit_evidence)";
    let counts = || sqlx::query_as::<_, (i64, i64, i64, i64)>(tables).fetch_one(&pool);
    let before = counts().await.unwrap();
    let draft = "apiVersion: platform.fabric/v1\nkind: Workload\nmetadata: {name: ledger, owner: team-b}\nspec: {environment: production}\n";
    let validation = Request::post("/v1/workload-manifests/validation")
        .header("content-type", "application/yaml")
        .body(Body::from(draft))
        .unwrap();
    assert_eq!(send(&router, validation).await.0, StatusCode::OK);
    let review = json_post(
        "/v1/assistance",
        json!({"task": "review_manifest", "manifest": draft}),
    );
    let (status, _, body) = send(&router, review).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.to_string().contains("from team-a to team-b"), "{body}");
    let execution = json_post(
        "/v1/assistance",
        json!({"task": "explain_execution", "workload": "ledger"}),
    );
    let (status, _, body) = send(&router, execution).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.to_string().contains("waits for dispatch"), "{body}");
    assert_eq!(counts().await.unwrap(), before);
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires DATABASE_URL for disposable PostgreSQL with CREATE DATABASE privileges"]
async fn an_execution_is_explained_by_its_latest_failure(pool: PgPool) {
    let router = local(&pool);
    declare(&router, "ledger", "team-a", "development").await;
    let database = Postgres::new(pool.clone());
    assert_eq!(database.dispatch(1).await.unwrap(), 1);
    // More attempts than one page holds, with a different failure at the end.
    for generation in 1..=21 {
        let failure = if generation == 21 {
            Failure::LeaseExpired
        } else {
            Failure::TransientStorage
        };
        let claimed = database.claim(Uuid::new_v4(), lease()).await.unwrap();
        let job = claimed.expect("the requeued job is due");
        assert_eq!(job.lease.generation, generation);
        assert!(
            database
                .settle(job.lease, Err(failure), retry())
                .await
                .unwrap()
        );
        assert!(database.requeue(job.lease.job_id).await.unwrap());
    }
    let explain = json_post(
        "/v1/assistance",
        json!({"task": "explain_execution", "workload": "ledger"}),
    );
    let (status, _, body) = send(&router, explain).await;
    assert_eq!(status, StatusCode::OK);
    let text = body.to_string();
    assert!(text.contains("A worker lost its lease"), "{text}");
    assert!(text.contains("Attempts used: 21 of 22"), "{text}");
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires DATABASE_URL for disposable PostgreSQL with CREATE DATABASE privileges"]
async fn assistance_reveals_no_record_of_another_team(pool: PgPool) {
    declare(&local(&pool), "theirs", "other-team", "development").await;
    let secured = platform_api::configured_app(
        Postgres::new(pool.clone()),
        Duration::from_secs(1),
        mode(),
        None,
    );
    let ask = |body: Value| json_post("/v1/assistance", body);
    let execution = json!({"task": "explain_execution", "workload": "theirs"});
    request(
        &secured,
        READER,
        ask(execution.clone()),
        StatusCode::FORBIDDEN,
    )
    .await;
    request(&secured, OTHER_TEAM, ask(execution), StatusCode::OK).await;

    // The name exists for another team. The review must not depend on what that team recorded.
    let manifest = "apiVersion: platform.fabric/v1\nkind: Workload\nmetadata: {name: theirs, owner: ledger-team}\nspec: {environment: staging}\n";
    let review = json!({"task": "review_manifest", "manifest": manifest});
    let body = request(&secured, READER, ask(review.clone()), StatusCode::OK).await;
    let text = body.to_string();
    assert!(
        !text.contains("other-team") && !text.contains("development to"),
        "{text}"
    );
    let unused = manifest.replace("name: theirs", "name: unused");
    let absent = json!({"task": "review_manifest", "manifest": unused});
    let other = request(&secured, READER, ask(absent), StatusCode::OK).await;
    assert_eq!(text.replace("theirs", "unused"), other.to_string());
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires DATABASE_URL for disposable PostgreSQL with CREATE DATABASE privileges"]
async fn plans_are_listed_in_order_for_current_and_recorded_owners(pool: PgPool) {
    let router = governed(&pool, TEMPLATE, bundle(|_| {})).await;
    submit(&router, "development").await;
    let empty = request(&router, READER, get(PLANS), StatusCode::OK).await;
    assert_eq!(empty, json!({"items": [], "next_after": null}));
    complete(&pool).await;
    let first = create(&router, 1).await;
    request(
        &router,
        AUTHOR,
        update("ledger-team", "production"),
        StatusCode::OK,
    )
    .await;
    complete(&pool).await;
    let second = create(&router, 2).await;

    let page = request(
        &router,
        READER,
        get(&format!("{PLANS}?limit=1")),
        StatusCode::OK,
    )
    .await;
    assert_eq!(page["items"][0], json!(first));
    assert_eq!(page["next_after"], 1);
    let path = format!("{PLANS}?limit=1&after=1");
    let page = request(&router, READER, get(&path), StatusCode::OK).await;
    assert_eq!(page["items"][0], json!(second));
    assert_eq!(page["next_after"], Value::Null);
    request(&router, OTHER_TEAM, get(PLANS), StatusCode::FORBIDDEN).await;
    request(&router, AUDITOR, get(PLANS), StatusCode::FORBIDDEN).await;
    for query in ["limit=0", "limit=51", "after=-1", "owner=x"] {
        let path = format!("{PLANS}?{query}");
        let body = request(&router, READER, get(&path), StatusCode::BAD_REQUEST).await;
        assert_eq!(body["error"]["code"], "invalid_azure_request");
    }

    // After a transfer the new team reads the workload and not the plans of the earlier owner.
    sqlx::query("UPDATE workload_projection SET owner = 'other-team' WHERE name = 'ledger'")
        .execute(&pool)
        .await
        .unwrap();
    let page = request(&router, OTHER_TEAM, get(PLANS), StatusCode::OK).await;
    assert_eq!(page["items"], json!([]));
    request(&router, READER, get(PLANS), StatusCode::FORBIDDEN).await;

    // A stored plan that does not match its digest is refused instead of shown.
    sqlx::query("UPDATE workload_projection SET owner = 'ledger-team' WHERE name = 'ledger'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE azure_infrastructure_plans SET record = jsonb_set(record, '{content,region}', '\"northeurope\"') WHERE plan_id = $1")
        .bind(&first.id)
        .execute(&pool)
        .await
        .unwrap();
    let body = request(&router, READER, get(PLANS), StatusCode::CONFLICT).await;
    assert_eq!(body["error"]["code"], "azure_binding_mismatch");
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires DATABASE_URL for disposable PostgreSQL with CREATE DATABASE privileges"]
async fn landing_zones_and_the_session_describe_configuration_only(pool: PgPool) {
    let router = governed(&pool, TEMPLATE, bundle(|_| {})).await;
    let zones = "/v1/landing-zones";
    let body = request(&router, AUTHOR, get(zones), StatusCode::OK).await;
    assert_eq!(
        (&body["status"], &body["deployed"]),
        (&json!("configured"), &json!(false))
    );
    let targets: Value = serde_json::from_slice(AZURE_TARGETS).unwrap();
    let names: Vec<_> = body["zones"]
        .as_array()
        .unwrap()
        .iter()
        .map(|zone| (zone["name"].clone(), zone["workload_environment"].clone()))
        .collect();
    assert_eq!(
        json!(names),
        json!([
            ["shared", null],
            ["development", "development"],
            ["sandbox", "staging"],
            ["production", "production"]
        ])
    );
    assert_eq!(body["zones"][0]["network"], targets["hub"]["network"]);
    assert_eq!(
        body["zones"][2]["subscription_id"],
        targets["sandbox"]["subscription_id"]
    );
    request(&router, READER, get(zones), StatusCode::FORBIDDEN).await;
    let session = request(&router, EVALUATOR, get("/v1/session"), StatusCode::OK).await;
    assert_eq!(session["teams"], json!(["ledger-team"]));
    assert_eq!(
        session["capabilities"],
        json!({"azure_planning": true, "governance": true, "assistance": "deterministic_rules",
            "cloud_execution": false})
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires DATABASE_URL for disposable PostgreSQL with CREATE DATABASE privileges"]
async fn plans_and_findings_are_explained_from_recorded_evidence(pool: PgPool) {
    let router = governed(&pool, &shared_keys_allowed(), bundle(|_| {})).await;
    let plan = plan(&pool, &router).await;
    let evaluation = evaluate(&router, &plan).await;
    assert_eq!(evaluation["decision"], "blocked");
    let ask = |body: Value| json_post("/v1/assistance", body);
    let findings = json!({"task": "explain_findings", "workload": "ledger", "evaluation_id": evaluation["id"]});
    let body = request(&router, EVALUATOR, ask(findings.clone()), StatusCode::OK).await;
    let text = body.to_string();
    assert!(text.contains("storage-shared-key-access"), "{text}");
    assert!(text.contains("Findings that block: 1"), "{text}");
    assert_eq!(body["authoritative"], false);
    request(
        &router,
        OTHER_GOVERNOR,
        ask(findings.clone()),
        StatusCode::FORBIDDEN,
    )
    .await;
    request(&router, READER, ask(findings), StatusCode::FORBIDDEN).await;

    let explain = json!({"task": "explain_plan", "workload": "ledger", "plan_id": plan.id});
    let body = request(&router, READER, ask(explain.clone()), StatusCode::OK).await;
    assert!(body.to_string().contains("Nothing has been deployed"));
    request(&router, OTHER_TEAM, ask(explain), StatusCode::FORBIDDEN).await;
    let unknown = json!({"task": "explain_plan", "workload": "ledger", "plan_id": "a".repeat(64)});
    request(&router, READER, ask(unknown), StatusCode::NOT_FOUND).await;
}
