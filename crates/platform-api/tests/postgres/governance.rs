use platform_application::{
    evidence::export,
    governance::{Bundle, Evaluation, GovernanceTransaction, Governor},
    planning::{Approval, Binding, Plan, Planner, PlanningStore, PlanningTransaction, sha256},
};

use super::{
    identity::*,
    planning::{
        AZURE_TARGETS as TARGETS, PLANS, add_trace_column, check, complete, create,
        drop_trace_column, json_post, plan_path, request, submit, update,
    },
    *,
};

pub(super) const TEMPLATE: &[u8] = include_bytes!("../fixtures/workload.json");
const BUNDLE: &[u8] = include_bytes!("../../../../infra/azure/governance/policy-bundle.json");
const ACCOUNT: &str = "/resources/storage/properties/template/resources/0/properties";
pub(super) const EXCEPTIONS: &str = "/v1/workloads/ledger/policy-exceptions";
pub(super) const SHARED_KEY: &str = "storage-shared-key-access";

pub(super) fn bundle(change: impl Fn(&mut Value)) -> Bundle {
    let mut value: Value = serde_json::from_slice(BUNDLE).unwrap();
    change(&mut value);
    Bundle::parse(&serde_json::to_vec(&value).unwrap()).unwrap()
}

fn template(change: impl Fn(&mut Value)) -> Vec<u8> {
    let mut value: Value = serde_json::from_slice(TEMPLATE).unwrap();
    change(value.pointer_mut(ACCOUNT).unwrap());
    serde_json::to_vec(&value).unwrap()
}

/// The operator-owned template file is the only seam. No endpoint can inject findings.
pub(super) fn shared_keys_allowed() -> Vec<u8> {
    template(|properties| properties["allowSharedKeyAccess"] = json!(true))
}

fn router(pool: &PgPool, template: &[u8], bundle: Option<Bundle>) -> Router {
    let targets = serde_json::from_slice(TARGETS).unwrap();
    platform_api::governed_app(
        Postgres::new(pool.clone()),
        Duration::from_secs(1),
        mode(),
        Some(Planner::new(targets, template).unwrap()),
        bundle.map(Governor::new),
    )
}

pub(super) async fn governed(pool: &PgPool, template: &[u8], bundle: Bundle) -> Router {
    Postgres::new(pool.clone())
        .activate_policy(&bundle, Uuid::new_v4())
        .await
        .unwrap();
    router(pool, template, Some(bundle))
}

pub(super) async fn plan(pool: &PgPool, router: &Router) -> Plan {
    submit(router, "development").await;
    complete(pool).await;
    create(router, 1).await
}

pub(super) async fn evaluate(router: &Router, plan: &Plan) -> Value {
    let path = format!("{}/policy-evaluations", plan_path(plan));
    request(
        router,
        EVALUATOR,
        json_post(&path, json!({})),
        StatusCode::CREATED,
    )
    .await
}

pub(super) fn approve_request(plan: &Plan, evaluation: &Value) -> Request<Body> {
    let path = format!("{}/approvals", plan_path(plan));
    let body = json!({"check": check(plan, "what_if"), "ttl_seconds": 600,
        "evaluation_id": evaluation["id"]});
    json_post(&path, body)
}

pub(super) async fn approve(router: &Router, plan: &Plan, evaluation: &Value) -> String {
    let request_body = approve_request(plan, evaluation);
    let body = request(router, APPROVER, request_body, StatusCode::CREATED).await;
    assert_eq!(body["governance"]["evaluation_id"], evaluation["id"]);
    let id = body["id"].as_str().unwrap();
    format!("{}/approvals/{id}", plan_path(plan))
}

pub(super) fn consume(plan: &Plan, approval: &str) -> Request<Body> {
    json_post(&format!("{approval}/validate"), check(plan, "what_if"))
}

pub(super) async fn refused(router: &Router, subject: Uuid, req: Request<Body>, code: &str) {
    let body = request(router, subject, req, StatusCode::CONFLICT).await;
    assert_eq!(body["error"]["code"], code);
}

fn finding<'a>(evaluation: &'a Value, rule: &str) -> &'a Value {
    let matches = |finding: &&Value| {
        finding["rule"] == rule && finding["resource_type"] == "Microsoft.Storage/storageAccounts"
    };
    let findings = evaluation["findings"].as_array().unwrap();
    findings.iter().find(matches).unwrap()
}

pub(super) fn exception_body(evaluation: &Value, rule: &str, ttl_seconds: i64) -> Value {
    json!({"plan_id": evaluation["plan_id"], "evaluation_id": evaluation["id"], "rule": rule,
        "resource": finding(evaluation, rule)["resource"], "ttl_seconds": ttl_seconds,
        "justification": "Synthetic migration client needs shared keys."})
}

pub(super) async fn request_exception(
    router: &Router,
    evaluation: &Value,
    rule: &str,
    ttl: i64,
) -> String {
    let body = exception_body(evaluation, rule, ttl);
    let post = json_post(EXCEPTIONS, body);
    let created = request(router, REQUESTER, post, StatusCode::CREATED).await;
    created["id"].as_str().unwrap().to_owned()
}

pub(super) fn decision(id: &str, decision: &str) -> Request<Body> {
    json_post(
        &format!("{EXCEPTIONS}/{id}/decision"),
        json!({"decision": decision, "reason": "Reviewed against the synthetic change record."}),
    )
}

pub(super) async fn exempted(router: &Router, plan: &Plan, ttl: i64) -> (String, Value) {
    let blocked = evaluate(router, plan).await;
    let id = request_exception(router, &blocked, SHARED_KEY, ttl).await;
    let review = decision(&id, "approve");
    let reviewed = request(router, EXCEPTION_APPROVER, review, StatusCode::OK).await;
    assert_eq!(reviewed["status"], "active");
    (id, evaluate(router, plan).await)
}

async fn count(pool: &PgPool, query: &'static str) -> i64 {
    sqlx::query_scalar(query).fetch_one(pool).await.unwrap()
}

async fn wait_for_advisory_waiters(pool: &PgPool, class: i64, mode: &str, expected: i64) {
    let waiting = async {
        loop {
            let count: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM pg_locks WHERE locktype = 'advisory' AND NOT granted
                 AND database = (SELECT oid FROM pg_database WHERE datname = current_database())
                 AND classid::bigint = $1 AND objsubid = 2 AND mode = $2",
            )
            .bind(class)
            .bind(mode)
            .fetch_one(pool)
            .await
            .unwrap();
            if count == expected {
                break;
            }
            tokio::task::yield_now().await;
        }
    };
    timeout(Duration::from_secs(10), waiting)
        .await
        .unwrap_or_else(|_| panic!("expected {expected} {mode} waiters for advisory lock {class}"));
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn compliant_evaluation_is_required_and_bound_to_a_single_use_approval(pool: PgPool) {
    let app = governed(&pool, TEMPLATE, bundle(|_| {})).await;
    let plan = plan(&pool, &app).await;
    assert_eq!(plan.content.contract, "platform.fabric/azure-plan/v2");
    assert_eq!(
        plan.content.cost_allocation.as_deref(),
        Some("ledger-team--ledger")
    );
    let missing = json_post(
        &format!("{}/approvals", plan_path(&plan)),
        json!({"check": check(&plan, "what_if"), "ttl_seconds": 600}),
    );
    refused(&app, APPROVER, missing, "governance_required").await;
    let unknown = json!({"id": Uuid::new_v4()});
    refused(
        &app,
        APPROVER,
        approve_request(&plan, &unknown),
        "governance_required",
    )
    .await;

    let first = evaluate(&app, &plan).await;
    let second = evaluate(&app, &plan).await;
    assert_eq!(first["decision"], "allowed");
    assert_eq!(first["provenance"], "offline_evaluation");
    assert_eq!(first["plan_digest"], plan.plan_digest);
    assert_eq!(first["evaluated_by"]["object_id"], json!(EVALUATOR));
    assert_ne!(first["id"], second["id"]);
    assert_eq!(
        first["artifact_findings_digest"],
        second["artifact_findings_digest"]
    );
    let list = get("/v1/workloads/ledger/policy-evaluations?limit=1");
    let page = request(&app, EVALUATOR, list, StatusCode::OK).await;
    assert_eq!(page["items"][0]["evaluation"], first);
    let after = page["next_after"].as_i64().unwrap();
    let list = get(&format!(
        "/v1/workloads/ledger/policy-evaluations?after={after}"
    ));
    let page = request(&app, EVALUATOR, list, StatusCode::OK).await;
    assert_eq!(page["items"][0]["evaluation"], second);
    assert!(page["next_after"].is_null());

    let approval = approve(&app, &plan, &first).await;
    let result = request(&app, OPERATOR, consume(&plan, &approval), StatusCode::OK).await;
    assert_eq!(result["cloud_execution_enabled"], false);
    refused(
        &app,
        OPERATOR,
        consume(&plan, &approval),
        "azure_approval_consumed",
    )
    .await;
    let apply = json_post(&format!("{}/apply", plan_path(&plan)), json!({}));
    request(&app, OPERATOR, apply, StatusCode::NOT_FOUND).await;

    // A later workload revision makes both the evaluation and a new approval unusable.
    let other = approve(&app, &plan, &first).await;
    let change = update("ledger-team", "production");
    request(&app, AUTHOR, change, StatusCode::OK).await;
    let stale = "stale_stream_version";
    refused(&app, OPERATOR, consume(&plan, &other), stale).await;
    refused(&app, APPROVER, approve_request(&plan, &first), stale).await;
    let path = format!("{}/policy-evaluations", plan_path(&plan));
    refused(&app, EVALUATOR, json_post(&path, json!({})), stale).await;
    let unchanged = get(&format!(
        "/v1/workloads/ledger/policy-evaluations/{}",
        first["id"].as_str().unwrap()
    ));
    assert_eq!(
        request(&app, EVALUATOR, unchanged, StatusCode::OK).await,
        first
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn consumption_requires_the_exact_reviewed_governance_binding(pool: PgPool) {
    let app = governed(&pool, TEMPLATE, bundle(|_| {})).await;
    let plan = plan(&pool, &app).await;
    let reviewed = evaluate(&app, &plan).await;
    let replacement = evaluate(&app, &plan).await;
    assert_eq!(
        reviewed["artifact_findings_digest"],
        replacement["artifact_findings_digest"]
    );
    let issued = request(
        &app,
        APPROVER,
        approve_request(&plan, &reviewed),
        StatusCode::CREATED,
    )
    .await;
    let mut mismatched: Approval = serde_json::from_value(issued).unwrap();
    // Model a stored reference that points to an equally compliant but different evaluation.
    // The reviewed snapshot digest must still match before the approval can be consumed.
    mismatched.id = Uuid::new_v4();
    mismatched.governance.as_mut().unwrap().evaluation_id =
        serde_json::from_value(replacement["id"].clone()).unwrap();
    let db = Postgres::new(pool.clone());
    let name = Slug::parse("ledger".into()).unwrap();
    let mut tx = db.begin_plan(&name).await.unwrap();
    tx.insert_approval(&mismatched).await.unwrap();
    tx.commit().await.unwrap();

    let path = format!("{}/approvals/{}", plan_path(&plan), mismatched.id);
    refused(&app, OPERATOR, consume(&plan, &path), "policy_changed").await;
    let stored = request(&app, READER, get(&path), StatusCode::OK).await;
    assert!(stored["consumed_at_ms"].is_null());
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM audit_evidence WHERE kind = 'approval_consumed'"
        )
        .await,
        0
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn violations_and_indeterminate_mandatory_rules_block_approval(pool: PgPool) {
    let app = governed(&pool, &shared_keys_allowed(), bundle(|_| {})).await;
    let first = plan(&pool, &app).await;
    let evaluation = evaluate(&app, &first).await;
    assert_eq!(evaluation["decision"], "blocked");
    assert_eq!(finding(&evaluation, SHARED_KEY)["outcome"], "non_compliant");
    let blocked = "governance_blocked";
    refused(
        &app,
        APPROVER,
        approve_request(&first, &evaluation),
        blocked,
    )
    .await;

    let unresolved = template(|p| p["allowSharedKeyAccess"] = json!("[reference('x').value]"));
    let app = router(&pool, &unresolved, Some(bundle(|_| {})));
    let second = create(&app, 1).await;
    assert_ne!(first.id, second.id);
    let evaluation = evaluate(&app, &second).await;
    assert_eq!(finding(&evaluation, SHARED_KEY)["outcome"], "indeterminate");
    refused(
        &app,
        APPROVER,
        approve_request(&second, &evaluation),
        blocked,
    )
    .await;
    // An unresolved value is not a violation that an exception could describe.
    let body = exception_body(&evaluation, SHARED_KEY, 600);
    let mismatch = "azure_binding_mismatch";
    refused(&app, REQUESTER, json_post(EXCEPTIONS, body), mismatch).await;
    forge_exception(&pool, &second, &evaluation, SHARED_KEY).await;
    let again = evaluate(&app, &second).await;
    assert_eq!(finding(&again, SHARED_KEY)["outcome"], "indeterminate");
    assert_eq!(again["decision"], "blocked");

    // The Phase 4 template has no cost allocation tag and cannot satisfy the governed contract.
    let mut legacy: Value = serde_json::from_slice(TEMPLATE).unwrap();
    let parameters = legacy["parameters"].as_object_mut().unwrap();
    parameters.remove("costAllocation");
    let tags = legacy["variables"]["tags"].as_object_mut().unwrap();
    tags.remove("costAllocation");
    let legacy = serde_json::to_vec(&legacy).unwrap();
    let app = router(&pool, &legacy, Some(bundle(|_| {})));
    let third = create(&app, 1).await;
    assert_eq!(third.content.contract, "platform.fabric/azure-plan/v1");
    let evaluation = evaluate(&app, &third).await;
    let rule = "require-cost-allocation-tag";
    assert_eq!(finding(&evaluation, rule)["outcome"], "non_compliant");
    refused(
        &app,
        APPROVER,
        approve_request(&third, &evaluation),
        blocked,
    )
    .await;
    let body = exception_body(&evaluation, rule, 600);
    let protected = "policy_rule_not_exemptable";
    refused(&app, REQUESTER, json_post(EXCEPTIONS, body), protected).await;
    forge_exception(&pool, &third, &evaluation, rule).await;
    let again = evaluate(&app, &third).await;
    assert_eq!(finding(&again, rule)["outcome"], "non_compliant");
    assert_eq!(again["decision"], "blocked");
}

/// Writes an approved exception directly, bypassing every service check.
async fn forge_exception(pool: &PgPool, plan: &Plan, evaluation: &Value, rule: &str) {
    let id = Uuid::new_v4();
    let field = |name: &str| evaluation[name].clone();
    let actor = json!({"tenant_id": TENANT, "object_id": REQUESTER});
    let record = json!({
        "id": id, "requested_by": actor, "workload": field("workload"), "owner": field("owner"),
        "stream_version": field("stream_version"), "plan_id": plan.id,
        "plan_digest": plan.plan_digest, "evaluation_id": field("id"), "rule": rule,
        "rule_version": finding(evaluation, rule)["rule_version"],
        "policy_name": field("policy_name"), "policy_version": field("policy_version"),
        "policy_digest": field("policy_digest"), "tenant_id": field("tenant_id"),
        "subscription_id": field("subscription_id"),
        "deployment_scope": field("deployment_scope"),
        "resource": finding(evaluation, rule)["resource"],
        "template_digest": field("template_digest"),
        "parameter_digest": field("parameter_digest"),
        "justification": "forged directly in the database", "requested_at_ms": 1,
        "expires_at_ms": i64::MAX, "correlation_id": id,
    });
    sqlx::query(
        "INSERT INTO policy_exceptions (exception_id, evaluation_id, plan_id, workload, owner, requester_tenant,
             requester_object, expires_at_ms, record) VALUES ($1, $2::uuid, $3, 'ledger', 'ledger-team', $4, $5, $6, $7)",
    )
    .bind(id)
    .bind(evaluation["id"].as_str().unwrap())
    .bind(&plan.id)
    .bind(TENANT)
    .bind(REQUESTER)
    .bind(i64::MAX)
    .bind(record)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO policy_exception_reviews VALUES ($1, $2, $3, true, $2, $4, 'forged approval', 1, $1)")
        .bind(id)
        .bind(TENANT)
        .bind(REQUESTER)
        .bind(SECOND_APPROVER)
        .execute(pool)
        .await
        .unwrap();
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn exceptions_need_exact_scope_and_independent_authorized_review(pool: PgPool) {
    let both = template(|properties| {
        properties["allowSharedKeyAccess"] = json!(true);
        properties["allowBlobPublicAccess"] = json!(true);
    });
    let app = governed(&pool, &both, bundle(|_| {})).await;
    let plan = plan(&pool, &app).await;
    let evaluation = evaluate(&app, &plan).await;
    let valid = exception_body(&evaluation, SHARED_KEY, 600);
    let post = |body: &Value| json_post(EXCEPTIONS, body.clone());
    for subject in [
        READER,
        AUTHOR,
        APPROVER,
        OPERATOR,
        EVALUATOR,
        OTHER_GOVERNOR,
    ] {
        request(&app, subject, post(&valid), StatusCode::FORBIDDEN).await;
    }
    for (field, value, status) in [
        ("rule", json!("*"), StatusCode::BAD_REQUEST),
        (
            "rule",
            json!("storage-public-network-access"),
            StatusCode::CONFLICT,
        ),
        ("rule", json!("require-owner-tag"), StatusCode::CONFLICT),
        ("resource", json!("*"), StatusCode::CONFLICT),
        (
            "resource",
            json!(plan.content.deployment_scope),
            StatusCode::CONFLICT,
        ),
        (
            "plan_id",
            json!(sha256(b"other plan")),
            StatusCode::NOT_FOUND,
        ),
        ("plan_id", json!("*"), StatusCode::BAD_REQUEST),
        (
            "evaluation_id",
            json!(Uuid::new_v4()),
            StatusCode::NOT_FOUND,
        ),
        ("ttl_seconds", json!(0), StatusCode::BAD_REQUEST),
        ("ttl_seconds", json!(2_592_001), StatusCode::BAD_REQUEST),
        ("justification", json!("short"), StatusCode::BAD_REQUEST),
        (
            "justification",
            json!("line one\nline two"),
            StatusCode::BAD_REQUEST,
        ),
        ("unknown", json!(1), StatusCode::BAD_REQUEST),
    ] {
        let mut body = valid.clone();
        body[field] = value;
        request(&app, REQUESTER, post(&body), status).await;
    }

    let id = request_exception(&app, &evaluation, SHARED_KEY, 600).await;
    refused(&app, REQUESTER, post(&valid), "policy_exception_exists").await;
    let forbidden = StatusCode::FORBIDDEN;
    for subject in [REQUESTER, READER, APPROVER, OTHER_GOVERNOR] {
        request(&app, subject, decision(&id, "approve"), forbidden).await;
    }
    // A pending request changes nothing, and a rejected one never becomes active.
    assert_eq!(evaluate(&app, &plan).await["decision"], "blocked");
    request(
        &app,
        EXCEPTION_APPROVER,
        decision(&id, "reject"),
        StatusCode::OK,
    )
    .await;
    let decided = "policy_exception_decided";
    refused(&app, EXCEPTION_APPROVER, decision(&id, "approve"), decided).await;

    // The same person can request but not review their own exception.
    let own = request(&app, EXCEPTION_APPROVER, post(&valid), StatusCode::CREATED).await;
    let own = own["id"].as_str().unwrap();
    for outcome in ["approve", "reject"] {
        request(&app, EXCEPTION_APPROVER, decision(own, outcome), forbidden).await;
    }
    let direct = sqlx::query(
        "INSERT INTO policy_exception_reviews SELECT exception_id, requester_tenant, requester_object, true,
             requester_tenant, requester_object, 'direct self approval', 1, gen_random_uuid()
         FROM policy_exceptions WHERE exception_id = $1::uuid",
    );
    assert!(direct.bind(own).execute(&pool).await.is_err());
    request(
        &app,
        SECOND_APPROVER,
        decision(own, "approve"),
        StatusCode::OK,
    )
    .await;

    // Approval covers one rule. The other violation still blocks the plan.
    let partial = evaluate(&app, &plan).await;
    let shared_key = finding(&partial, SHARED_KEY);
    assert_eq!(shared_key["outcome"], "exempt");
    assert_eq!(shared_key["exception_id"], own);
    assert_eq!(partial["decision"], "blocked");
    let blocked = "governance_blocked";
    refused(&app, APPROVER, approve_request(&plan, &partial), blocked).await;
    let second = request_exception(&app, &partial, "storage-anonymous-blob-access", 600).await;
    request(
        &app,
        EXCEPTION_APPROVER,
        decision(&second, "approve"),
        StatusCode::OK,
    )
    .await;
    let allowed = evaluate(&app, &plan).await;
    assert_eq!(allowed["decision"], "allowed");
    assert_eq!(
        allowed["artifact_findings_digest"],
        evaluation["artifact_findings_digest"]
    );
    approve(&app, &plan, &allowed).await;

    // The exception belongs to the reviewed artifact. Another artifact is a different plan.
    let other = template(|properties| {
        properties["allowSharedKeyAccess"] = json!(true);
        properties["allowBlobPublicAccess"] = json!(true);
        properties["minimumTlsVersion"] = json!("TLS1_3");
    });
    let other = router(&pool, &other, Some(bundle(|_| {})));
    let changed = create(&other, 1).await;
    let evaluation = evaluate(&other, &changed).await;
    assert_eq!(finding(&evaluation, SHARED_KEY)["outcome"], "non_compliant");
    let path = format!("{EXCEPTIONS}/{own}");
    let view = request(&app, EVALUATOR, get(&path), StatusCode::OK).await;
    assert_eq!(view["review"]["actor"]["object_id"], json!(SECOND_APPROVER));
    assert_eq!(view["local_exception_only"], true);
    request(&app, OTHER_GOVERNOR, get(&path), forbidden).await;
    let list = request(&app, EVALUATOR, get(EXCEPTIONS), StatusCode::OK).await;
    assert_eq!(list["items"].as_array().unwrap().len(), 3);
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn revoked_expired_or_stale_exceptions_cannot_authorize_consumption(pool: PgPool) {
    let app = governed(&pool, &shared_keys_allowed(), bundle(|_| {})).await;
    let plan = plan(&pool, &app).await;
    let (id, evaluation) = exempted(&app, &plan, 600).await;
    let approval = approve(&app, &plan, &evaluation).await;
    let revoke = decision(&id, "revoke");
    let revoked = request(&app, EXCEPTION_APPROVER, revoke, StatusCode::OK).await;
    assert_eq!(revoked["status"], "revoked");
    let inactive = "policy_exception_inactive";
    refused(&app, OPERATOR, consume(&plan, &approval), inactive).await;
    refused(
        &app,
        APPROVER,
        approve_request(&plan, &evaluation),
        inactive,
    )
    .await;
    let again = decision(&id, "revoke");
    refused(&app, EXCEPTION_APPROVER, again, inactive).await;
    assert_eq!(evaluate(&app, &plan).await["decision"], "blocked");

    // Expiry uses the database clock and is checked again at consumption.
    let (id, evaluation) = exempted(&app, &plan, 2).await;
    let approval = approve(&app, &plan, &evaluation).await;
    sleep(Duration::from_millis(2_200)).await;
    refused(&app, OPERATOR, consume(&plan, &approval), inactive).await;
    let path = format!("{EXCEPTIONS}/{id}");
    let view = request(&app, EVALUATOR, get(&path), StatusCode::OK).await;
    assert_eq!(view["status"], "expired");
    let blocked = evaluate(&app, &plan).await;
    assert_eq!(blocked["decision"], "blocked");
    let late = request_exception(&app, &blocked, SHARED_KEY, 1).await;
    sleep(Duration::from_millis(1_200)).await;
    let review = decision(&late, "approve");
    refused(&app, EXCEPTION_APPROVER, review, inactive).await;

    let pending = request_exception(&app, &blocked, SHARED_KEY, 600).await;
    let change = update("ledger-team", "production");
    request(&app, AUTHOR, change, StatusCode::OK).await;
    for outcome in ["approve", "reject"] {
        refused(
            &app,
            EXCEPTION_APPROVER,
            decision(&pending, outcome),
            "stale_stream_version",
        )
        .await;
    }
    let pending = request(
        &app,
        EVALUATOR,
        get(&format!("{EXCEPTIONS}/{pending}")),
        StatusCode::OK,
    )
    .await;
    assert_eq!(pending["status"], "requested");
}

async fn pair(
    router: &Router,
    (first, mut a): (Uuid, Request<Body>),
    (second, mut b): (Uuid, Request<Body>),
) -> [(StatusCode, Value); 2] {
    for (subject, req) in [(first, &mut a), (second, &mut b)] {
        let token = bearer(subject).parse().unwrap();
        req.headers_mut().insert("authorization", token);
    }
    let (a, b) = tokio::join!(send(router, a), send(router, b));
    [(a.0, a.2), (b.0, b.2)]
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn exception_decisions_serialize_with_each_other_and_with_consumption(pool: PgPool) {
    let app = governed(&pool, &shared_keys_allowed(), bundle(|_| {})).await;
    let plan = plan(&pool, &app).await;
    for _ in 0..4 {
        let blocked = evaluate(&app, &plan).await;
        let id = request_exception(&app, &blocked, SHARED_KEY, 600).await;
        let results = pair(
            &app,
            (EXCEPTION_APPROVER, decision(&id, "approve")),
            (SECOND_APPROVER, decision(&id, "reject")),
        )
        .await;
        let accepted = results
            .iter()
            .filter(|(status, _)| *status == StatusCode::OK);
        assert_eq!(accepted.count(), 1, "{results:?}");
        if results[0].0 == StatusCode::OK {
            request(
                &app,
                EXCEPTION_APPROVER,
                decision(&id, "revoke"),
                StatusCode::OK,
            )
            .await;
        }
    }

    for _ in 0..4 {
        let (id, evaluation) = exempted(&app, &plan, 600).await;
        let approval = approve(&app, &plan, &evaluation).await;
        let results = pair(
            &app,
            (OPERATOR, consume(&plan, &approval)),
            (EXCEPTION_APPROVER, decision(&id, "revoke")),
        )
        .await;
        assert_eq!(results[1].0, StatusCode::OK);
        let stored = request(&app, READER, get(&approval), StatusCode::OK).await;
        match results[0].0 {
            StatusCode::OK => assert!(stored["consumed_at_ms"].is_i64()),
            status => {
                assert_eq!(status, StatusCode::CONFLICT);
                let code = &results[0].1["error"]["code"];
                assert_eq!(code, "policy_exception_inactive");
                assert!(stored["consumed_at_ms"].is_null());
            }
        }
    }

    // Consumption waits for an uncommitted revocation that holds the stream lock.
    let (id, evaluation) = exempted(&app, &plan, 600).await;
    let approval = approve(&app, &plan, &evaluation).await;
    let mut blocker = pool.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(742081301, hashtext('ledger'))")
        .execute(&mut *blocker)
        .await
        .unwrap();
    let mut waiting = consume(&plan, &approval);
    let token = bearer(OPERATOR).parse().unwrap();
    waiting.headers_mut().insert("authorization", token);
    let task = tokio::spawn({
        let app = app.clone();
        async move { send(&app, waiting).await }
    });
    wait_for_advisory_waiters(&pool, 742081301, "ExclusiveLock", 1).await;
    sqlx::query("INSERT INTO policy_exception_revocations VALUES ($1::uuid, $2, $2, 'concurrent revocation', 1, $2)")
        .bind(id)
        .bind(Uuid::new_v4())
        .execute(&mut *blocker)
        .await
        .unwrap();
    blocker.commit().await.unwrap();
    let (status, _, body) = timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"]["code"], "policy_exception_inactive");
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn concurrent_consumers_commit_one_consumption_and_one_evidence_record(pool: PgPool) {
    let app = governed(&pool, TEMPLATE, bundle(|_| {})).await;
    let plan = plan(&pool, &app).await;
    let evaluation = evaluate(&app, &plan).await;
    let approval = approve(&app, &plan, &evaluation).await;
    let mut stream = pool.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(742081301, hashtext('ledger'))")
        .execute(&mut *stream)
        .await
        .unwrap();
    let consumers = tokio::spawn({
        let app = app.clone();
        let first = consume(&plan, &approval);
        let second = consume(&plan, &approval);
        async move { pair(&app, (OPERATOR, first), (OPERATOR, second)).await }
    });
    wait_for_advisory_waiters(&pool, 742081301, "ExclusiveLock", 2).await;
    stream.commit().await.unwrap();
    let [first, second] = timeout(Duration::from_secs(10), consumers)
        .await
        .unwrap()
        .unwrap();
    let (winner, loser) = if first.0 == StatusCode::OK {
        (first, second)
    } else {
        (second, first)
    };
    assert_eq!(winner.0, StatusCode::OK);
    assert_eq!(winner.1["cloud_execution_enabled"], false);
    assert_eq!(loser.0, StatusCode::CONFLICT);
    assert_eq!(loser.1["error"]["code"], "azure_approval_consumed");
    let stored = request(&app, READER, get(&approval), StatusCode::OK).await;
    assert_eq!(stored["consumed_by"]["object_id"], json!(OPERATOR));
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM audit_evidence WHERE kind = 'approval_consumed'"
        )
        .await,
        1
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn governed_writes_and_their_evidence_roll_back_together(pool: PgPool) {
    let app = governed(&pool, &shared_keys_allowed(), bundle(|_| {})).await;
    let plan = plan(&pool, &app).await;
    let evaluation = evaluate(&app, &plan).await;
    let id = request_exception(&app, &evaluation, SHARED_KEY, 600).await;
    sqlx::query(
        "ALTER TABLE audit_evidence ADD CONSTRAINT fixture_reject CHECK (sequence < 0) NOT VALID",
    )
    .execute(&pool)
    .await
    .unwrap();
    let failed = StatusCode::INTERNAL_SERVER_ERROR;
    let path = format!("{}/policy-evaluations", plan_path(&plan));
    request(&app, EVALUATOR, json_post(&path, json!({})), failed).await;
    request(&app, EXCEPTION_APPROVER, decision(&id, "approve"), failed).await;
    assert_eq!(
        count(&pool, "SELECT count(*) FROM policy_evaluations").await,
        1
    );
    let reviews = "SELECT count(*) FROM policy_exception_reviews";
    assert_eq!(count(&pool, reviews).await, 0);
    sqlx::query("ALTER TABLE audit_evidence DROP CONSTRAINT fixture_reject")
        .execute(&pool)
        .await
        .unwrap();
    request(
        &app,
        EXCEPTION_APPROVER,
        decision(&id, "approve"),
        StatusCode::OK,
    )
    .await;
    let allowed = evaluate(&app, &plan).await;
    let approval = approve(&app, &plan, &allowed).await;
    sqlx::query("ALTER TABLE audit_evidence ADD CONSTRAINT fixture_reject CHECK (kind <> 'approval_consumed') NOT VALID")
        .execute(&pool)
        .await
        .unwrap();
    request(&app, OPERATOR, consume(&plan, &approval), failed).await;
    let stored = request(&app, READER, get(&approval), StatusCode::OK).await;
    assert!(stored["consumed_at_ms"].is_null());

    for table in [
        "audit_evidence",
        "policy_evaluations",
        "policy_exceptions",
        "policy_exception_reviews",
        "approval_governance",
        "policy_bundles",
    ] {
        for statement in [
            format!("DELETE FROM {table}"),
            format!("TRUNCATE {table} CASCADE"),
        ] {
            let result = sqlx::query(sqlx::AssertSqlSafe(statement))
                .execute(&pool)
                .await;
            assert!(
                result.unwrap_err().to_string().contains("append-only"),
                "{table}"
            );
        }
    }
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn policy_changes_and_age_invalidate_evaluations_and_approvals(pool: PgPool) {
    let first = governed(&pool, TEMPLATE, bundle(|_| {})).await;
    let plan = plan(&pool, &first).await;
    let evaluation = evaluate(&first, &plan).await;
    let approval = approve(&first, &plan, &evaluation).await;
    let version = |version: i32| bundle(move |value| value["version"] = json!(version));
    let second = governed(&pool, TEMPLATE, version(2)).await;
    let changed = "policy_changed";
    // An instance still running the old bundle and the new instance both refuse old evidence.
    refused(&first, OPERATOR, consume(&plan, &approval), changed).await;
    refused(&second, OPERATOR, consume(&plan, &approval), changed).await;
    refused(
        &second,
        APPROVER,
        approve_request(&plan, &evaluation),
        changed,
    )
    .await;
    let path = format!("{}/policy-evaluations", plan_path(&plan));
    refused(&first, EVALUATOR, json_post(&path, json!({})), changed).await;
    // Omitting the governor or presenting an older or conflicting version cannot disable it.
    let ungoverned = router(&pool, TEMPLATE, None);
    let required = "governance_required";
    refused(&ungoverned, OPERATOR, consume(&plan, &approval), required).await;
    refused(
        &ungoverned,
        APPROVER,
        approve_request(&plan, &evaluation),
        required,
    )
    .await;
    let database = Postgres::new(pool.clone());
    let conflicting = bundle(|value| {
        value["version"] = json!(2);
        value["max_exception_seconds"] = json!(60);
    });
    let renamed = bundle(|value| {
        value["version"] = json!(3);
        value["name"] = json!("other");
    });
    for rejected in [version(1), conflicting, renamed] {
        let result = database.activate_policy(&rejected, Uuid::new_v4()).await;
        assert!(result.is_err());
    }
    database
        .activate_policy(&version(2), Uuid::new_v4())
        .await
        .unwrap();
    let fresh = evaluate(&second, &plan).await;
    assert_ne!(fresh["policy_digest"], evaluation["policy_digest"]);
    assert_eq!(fresh["findings"], evaluation["findings"]);
    assert_ne!(
        fresh["artifact_findings_digest"],
        evaluation["artifact_findings_digest"]
    );
    let old: Evaluation = serde_json::from_value(evaluation).unwrap();
    let current: Evaluation = serde_json::from_value(fresh.clone()).unwrap();
    for snapshot in [&old, &current] {
        let bytes = serde_json::to_vec(&(&snapshot.policy_digest, &snapshot.findings)).unwrap();
        assert_eq!(snapshot.artifact_findings_digest, sha256(&bytes));
    }

    // A sealed but inconsistent snapshot can pass one policy binding. Both must agree.
    let name = Slug::parse("ledger".into()).unwrap();
    for mut snapshot in [
        Evaluation {
            artifact_findings_digest: current.artifact_findings_digest.clone(),
            ..old.clone()
        },
        Evaluation {
            artifact_findings_digest: old.artifact_findings_digest,
            ..current
        },
    ] {
        snapshot.id = Uuid::new_v4();
        snapshot.evaluation_digest.clear();
        snapshot.evaluation_digest = sha256(&serde_json::to_vec(&snapshot).unwrap());
        snapshot.verify().unwrap();
        let mut tx = database.begin_plan(&name).await.unwrap();
        tx.insert_evaluation(&snapshot).await.unwrap();
        tx.commit().await.unwrap();
        let reference = json!({"id": snapshot.id});
        refused(
            &second,
            APPROVER,
            approve_request(&plan, &reference),
            changed,
        )
        .await;
    }
    let approval = approve(&second, &plan, &fresh).await;
    request(&second, OPERATOR, consume(&plan, &approval), StatusCode::OK).await;

    let short = bundle(|value| {
        value["version"] = json!(3);
        value["max_evaluation_age_seconds"] = json!(1);
    });
    let third = governed(&pool, TEMPLATE, short).await;
    let aged = evaluate(&third, &plan).await;
    let approval = approve(&third, &plan, &aged).await;
    sleep(Duration::from_millis(1_200)).await;
    let expired = "policy_evaluation_expired";
    refused(&third, OPERATOR, consume(&plan, &approval), expired).await;
    refused(&third, APPROVER, approve_request(&plan, &aged), expired).await;
    let activations = "SELECT count(*) FROM audit_evidence WHERE kind = 'policy_bundle_activated'";
    assert_eq!(count(&pool, activations).await, 3);
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn policy_activation_waits_for_decisions_in_flight(pool: PgPool) {
    let app = governed(&pool, TEMPLATE, bundle(|_| {})).await;
    let plan = plan(&pool, &app).await;
    let evaluation = evaluate(&app, &plan).await;
    let approval = approve(&app, &plan, &evaluation).await;
    let unused = approve(&app, &plan, &evaluation).await;
    // Pause a real consumer after governance revalidation but before its evidence commits.
    let mut evidence = pool.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(742081304, 0)")
        .execute(&mut *evidence)
        .await
        .unwrap();
    let consumer = tokio::spawn({
        let app = app.clone();
        let req = consume(&plan, &approval);
        async move { request(&app, OPERATOR, req, StatusCode::OK).await }
    });
    wait_for_advisory_waiters(&pool, 742081304, "ShareLock", 1).await;
    let database = Postgres::new(pool.clone());
    let activation = tokio::spawn(async move {
        let next = bundle(|value| value["version"] = json!(2));
        database.activate_policy(&next, Uuid::new_v4()).await
    });
    wait_for_advisory_waiters(&pool, 742081302, "ExclusiveLock", 1).await;
    evidence.commit().await.unwrap();
    timeout(Duration::from_secs(10), consumer)
        .await
        .unwrap()
        .unwrap();
    timeout(Duration::from_secs(10), activation)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    refused(&app, OPERATOR, consume(&plan, &unused), "policy_changed").await;
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn governance_reads_and_writes_enforce_permissions_teams_and_authentication(pool: PgPool) {
    let app = governed(&pool, TEMPLATE, bundle(|_| {})).await;
    let plan = plan(&pool, &app).await;
    let evaluation = evaluate(&app, &plan).await;
    let evaluation_id = evaluation["id"].as_str().unwrap();
    let paths = [
        "/v1/workloads/ledger/policy-evaluations".to_owned(),
        format!("/v1/workloads/ledger/policy-evaluations/{evaluation_id}"),
        EXCEPTIONS.to_owned(),
        "/v1/workloads/ledger/evidence".to_owned(),
    ];
    let forbidden = StatusCode::FORBIDDEN;
    for path in &paths {
        request(&app, EVALUATOR, get(path), StatusCode::OK).await;
        for subject in [AUTHOR, APPROVER, OPERATOR, READER, AUDITOR, OTHER_GOVERNOR] {
            request(&app, subject, get(path), forbidden).await;
        }
    }
    let evaluate_path = format!("{}/policy-evaluations", plan_path(&plan));
    for subject in [AUTHOR, APPROVER, OPERATOR, READER, AUDITOR, OTHER_GOVERNOR] {
        request(
            &app,
            subject,
            json_post(&evaluate_path, json!({})),
            forbidden,
        )
        .await;
    }
    let global = [
        "/v1/audit/evidence",
        "/v1/audit/controls",
        "/v1/audit/budgets",
        "/v1/audit/costs?billing_period=2026-11",
    ];
    for path in global {
        request(&app, AUDITOR, get(path), StatusCode::OK).await;
        for subject in [EVALUATOR, OPERATOR, COST_READER, OTHER_GOVERNOR] {
            request(&app, subject, get(path), forbidden).await;
        }
    }
    for query in ["after=-1", "limit=0", "limit=51", "unknown=1", "after=x"] {
        let path = format!("/v1/audit/evidence?{query}");
        let body = request(&app, AUDITOR, get(&path), StatusCode::BAD_REQUEST).await;
        assert_eq!(body["error"]["code"], "invalid_governance_page");
    }
    for path in paths.iter().map(String::as_str).chain(global) {
        let (status, _, _) = send(&app, get(path)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    // Trusted-local mode keeps its earlier routes and receives no governance or cost access.
    let local = test_router(&pool);
    let costs = [
        "/v1/workloads/ledger/costs?billing_period=2026-11",
        "/v1/teams/ledger-team/costs?billing_period=2026-11",
        "/v1/workloads/ledger/budgets",
        "/v1/teams/ledger-team/budgets",
    ];
    for path in paths.iter().map(String::as_str).chain(global).chain(costs) {
        let (status, headers, body) = send(&local, get(path)).await;
        assert_eq!(status, forbidden, "{path}");
        assert_error(&headers, &body, "forbidden");
    }
    for path in [evaluate_path.as_str(), EXCEPTIONS] {
        let (status, _, _) = send(&local, json_post(path, json!({}))).await;
        assert_eq!(status, forbidden);
    }
    let disabled = router(&pool, TEMPLATE, Some(bundle(|_| {})));
    sqlx::query("DELETE FROM policy_enforcement")
        .execute(&pool)
        .await
        .unwrap();
    let approval = approve_request(&plan, &evaluation);
    let unavailable = StatusCode::SERVICE_UNAVAILABLE;
    let body = request(&disabled, APPROVER, approval, unavailable).await;
    assert_eq!(body["error"]["code"], "governance_disabled");
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn governance_reads_require_current_and_recorded_team_membership(pool: PgPool) {
    let app = governed(&pool, &shared_keys_allowed(), bundle(|_| {})).await;
    let original = plan(&pool, &app).await;
    let historical = evaluate(&app, &original).await;
    let exception = request_exception(&app, &historical, SHARED_KEY, 600).await;
    let evaluations = "/v1/workloads/ledger/policy-evaluations";
    let historical_id = historical["id"].as_str().unwrap();
    let evaluation = format!("{evaluations}/{historical_id}");
    let exception = format!("{EXCEPTIONS}/{exception}");
    let evidence = "/v1/workloads/ledger/evidence";
    for path in [&evaluation, &exception] {
        request(&app, EVALUATOR, get(path), StatusCode::OK).await;
        request(&app, OTHER_GOVERNOR, get(path), StatusCode::FORBIDDEN).await;
    }

    WorkloadCommands::new(Postgres::new(pool.clone()))
        .update(
            "ledger".into(),
            manifest("other-team", Environment::Development),
            1,
            identity(),
        )
        .await
        .unwrap();
    complete(&pool).await;
    let replacement: Plan = serde_json::from_value(
        request(
            &app,
            OTHER_TEAM,
            json_post(PLANS, json!({"stream_version": 2})),
            StatusCode::OK,
        )
        .await,
    )
    .unwrap();
    let path = format!("{}/policy-evaluations", plan_path(&replacement));
    let current = request(
        &app,
        OTHER_GOVERNOR,
        json_post(&path, json!({})),
        StatusCode::CREATED,
    )
    .await;
    assert_eq!(current["owner"], "other-team");

    for path in [
        evaluation.as_str(),
        exception.as_str(),
        evaluations,
        EXCEPTIONS,
        evidence,
    ] {
        request(&app, EVALUATOR, get(path), StatusCode::FORBIDDEN).await;
    }
    for path in [&evaluation, &exception] {
        request(&app, OTHER_GOVERNOR, get(path), StatusCode::FORBIDDEN).await;
    }
    let entries = request(&app, OTHER_GOVERNOR, get(evaluations), StatusCode::OK).await;
    let entries = entries["items"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["evaluation"], current);
    let exceptions = request(&app, OTHER_GOVERNOR, get(EXCEPTIONS), StatusCode::OK).await;
    assert_eq!(exceptions["items"], json!([]));

    let scoped = request(&app, OTHER_GOVERNOR, get(evidence), StatusCode::OK).await;
    let scoped = scoped["items"].as_array().unwrap();
    assert!(
        scoped
            .iter()
            .all(|row| row["evidence"]["team"] == "other-team")
    );
    assert!(
        scoped
            .iter()
            .any(|row| row["evidence"]["source_id"] == current["id"])
    );
    let audit = request(&app, AUDITOR, get("/v1/audit/evidence"), StatusCode::OK).await;
    assert!(
        audit["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["evidence"]["source_id"] == historical_id
                && row["evidence"]["team"] == "ledger-team")
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn evidence_is_traceable_classified_exportable_and_tamper_evident(pool: PgPool) {
    let app = governed(&pool, TEMPLATE, bundle(|_| {})).await;
    let plan = plan(&pool, &app).await;
    let correlation = "40000000-0000-4000-8000-000000000001";
    let mut post = json_post(
        &format!("{}/policy-evaluations", plan_path(&plan)),
        json!({}),
    );
    let header = correlation.parse().unwrap();
    post.headers_mut().insert("x-correlation-id", header);
    let evaluation = request(&app, EVALUATOR, post, StatusCode::CREATED).await;
    assert_eq!(evaluation["correlation_id"], correlation);
    let approval = approve(&app, &plan, &evaluation).await;
    request(&app, OPERATOR, consume(&plan, &approval), StatusCode::OK).await;

    let path = "/v1/workloads/ledger/evidence?limit=50";
    let page = request(&app, EVALUATOR, get(path), StatusCode::OK).await;
    let items = page["items"].as_array().unwrap();
    let kinds = items
        .iter()
        .map(|item| item["evidence"]["kind"].as_str().unwrap());
    assert_eq!(
        kinds.collect::<Vec<_>>(),
        [
            "infrastructure_plan",
            "workload_event",
            "execution_receipt",
            "policy_evaluation",
            "approval_issued",
            "approval_consumed"
        ]
    );
    for item in items {
        let evidence = &item["evidence"];
        let class = match evidence["kind"].as_str().unwrap() {
            "policy_evaluation" => "offline_evaluation",
            _ => "local_observed",
        };
        assert_eq!(evidence["source_class"], class);
        assert_eq!(evidence["team"], "ledger-team");
        let content = evidence["content"].as_str().unwrap();
        assert_eq!(evidence["content_digest"], sha256(content.as_bytes()));
    }
    assert_eq!(items[3]["evidence"]["correlation_id"], correlation);
    assert_eq!(items[3]["evidence"]["actor"]["object_id"], json!(EVALUATOR));
    assert_eq!(items[5]["evidence"]["actor"]["object_id"], json!(OPERATOR));
    let cursor = request(
        &app,
        EVALUATOR,
        get(&format!("{path}&after={}", items[4]["sequence"])),
        StatusCode::OK,
    )
    .await;
    assert_eq!(cursor["items"].as_array().unwrap().len(), 1);

    let database = Postgres::new(pool.clone());
    let ledger = Slug::parse("ledger".into()).unwrap();
    let (through, entries) = database.export_evidence(Some(&ledger), None).await.unwrap();
    let first = export(Some("ledger"), through, &entries).unwrap();
    // New evidence does not change an export of the earlier cut.
    evaluate(&app, &plan).await;
    let (_, entries) = database
        .export_evidence(Some(&ledger), Some(through))
        .await
        .unwrap();
    assert_eq!(export(Some("ledger"), through, &entries).unwrap(), first);
    let (later, entries) = database.export_evidence(None, None).await.unwrap();
    assert!(later > through);
    assert!(entries.len() > items.len());
    let future = database.export_evidence(None, Some(later + 1)).await;
    assert!(future.is_err());

    let provider = sqlx::query(
        "INSERT INTO audit_evidence (evidence_id, schema_version, kind, source_id, source_class, occurred_at_ms,
             content, content_digest, record_digest)
         VALUES (repeat('a', 64), 'platform.fabric/evidence/v1', 'policy_evaluation', 'fabricated',
             'provider_observed', 1, '{}', repeat('a', 64), repeat('a', 64))",
    );
    let rejected = provider.execute(&pool).await.unwrap_err();
    assert!(rejected.to_string().contains("source_class"));
    let controls = request(&app, AUDITOR, get("/v1/audit/controls"), StatusCode::OK).await;
    let change = controls["controls"].as_array().unwrap().iter();
    let change = change.filter(|control| control["reference"] == "A.8.32");
    let change = change.collect::<Vec<_>>()[0];
    assert_eq!(change["evidence_availability"], "available");
    assert_eq!(change["implementation_status"], "partial");

    // A privileged user can bypass the trigger, but the digests expose the modification.
    sqlx::query("ALTER TABLE audit_evidence DISABLE TRIGGER audit_evidence_append_only")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE audit_evidence SET team = 'other-team' WHERE kind = 'approval_issued'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(database.export_evidence(None, None).await.is_err());
    let body = request(
        &app,
        AUDITOR,
        get("/v1/audit/evidence?limit=50"),
        StatusCode::CONFLICT,
    )
    .await;
    assert_eq!(body["error"]["code"], "evidence_integrity_failure");
}

#[sqlx::test(migrations = false)]
#[ignore = "requires disposable PostgreSQL"]
async fn phase_four_plans_and_approvals_survive_upgrade_without_new_authority(pool: PgPool) {
    MIGRATOR.run_to(4, &pool).await.unwrap();
    add_trace_column(&pool).await;
    let legacy = router(&pool, TEMPLATE, None);
    submit(&legacy, "development").await;
    let receipt = complete(&pool).await;
    drop_trace_column(&pool).await;
    let event: Uuid = sqlx::query_scalar("SELECT event_id FROM workload_events")
        .fetch_one(&pool)
        .await
        .unwrap();
    // A record in the exact Phase 4 field order, sealed with the documented v1 digest rules.
    let parameters = "{\"parameters\":{}}";
    let content = format!(
        r#"{{"contract":"platform.fabric/azure-plan/v1","workload":"ledger","owner":"ledger-team","workload_environment":"development","environment":"development","stream_version":1,"event_id":"{event}","receipt_job_id":"{receipt}","tenant_id":"{TENANT}","subscription_id":"10000000-0000-4000-8000-000000000004","deployment_scope":"/subscriptions/s/resourceGroups/rg","region":"westeurope","network":{{"address":"10.10.0.0/16","workloads":"10.10.1.0/24","private_endpoints":"10.10.2.0/24"}},"template_digest":"{}","parameter_digest":"{}"}}"#,
        sha256(b"phase 4 template"),
        sha256(parameters.as_bytes()),
    );
    let author = format!(r#"{{"tenant_id":"{TENANT}","object_id":"{AUTHOR}"}}"#);
    let id = sha256(format!(r#"["platform.fabric/azure-artifact/v1",{content}]"#).as_bytes());
    let digest = sha256(
        format!(r#"["platform.fabric/offline-plan/v1","{id}",{content},1700000000000,{author}]"#)
            .as_bytes(),
    );
    let record = format!(
        r#"{{"id":"{id}","content":{content},"created_at_ms":1700000000000,"requested_by":{author},"plan_digest":"{digest}","parameters_json":{}}}"#,
        json!(parameters)
    );
    sqlx::query("INSERT INTO azure_infrastructure_plans VALUES ($1, $2, $3, $4::jsonb)")
        .bind(&id)
        .bind(event)
        .bind(receipt)
        .bind(&record)
        .execute(&pool)
        .await
        .unwrap();
    let plan: Plan = serde_json::from_str(&record).unwrap();
    let approval = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO azure_infrastructure_approvals VALUES ($1, $2, 'what_if', $3, $4, $5, $6)",
    )
    .bind(approval)
    .bind(&id)
    .bind(json!(Binding::from(&plan)))
    .bind(TENANT)
    .bind(APPROVER)
    .bind(i64::MAX)
    .execute(&pool)
    .await
    .unwrap();
    let stored = "SELECT (p.record::text || row_to_json(a)::text) FROM azure_infrastructure_plans p
        JOIN azure_infrastructure_approvals a USING (plan_id)";
    let before: String = sqlx::query_scalar(stored).fetch_one(&pool).await.unwrap();

    let database = Postgres::new(pool.clone());
    database.migrate().await.unwrap();
    let upgraded = request(&legacy, READER, get(&plan_path(&plan)), StatusCode::OK).await;
    assert_eq!(upgraded, serde_json::from_str::<Value>(&record).unwrap());
    let path = format!("{}/approvals/{approval}", plan_path(&plan));
    let view = request(&legacy, READER, get(&path), StatusCode::OK).await;
    assert!(view.get("governance").is_none());

    let (_, entries) = database.export_evidence(None, None).await.unwrap();
    let historical = entries
        .iter()
        .filter(|entry| entry.evidence.kind.as_str().starts_with("approval_"))
        .collect::<Vec<_>>();
    assert_eq!(historical.len(), 1);
    assert_eq!(historical[0].evidence.correlation_id, None);
    let issued = &historical[0].evidence.content;
    assert!(issued.contains("\"governance\":null"));

    let app = governed(&pool, TEMPLATE, bundle(|_| {})).await;
    // Enforcement rejects the old approval at consumption, whatever its expiry says.
    let body = request(&app, OPERATOR, consume(&plan, &path), StatusCode::CONFLICT).await;
    let code = body["error"]["code"].as_str().unwrap();
    assert!(["azure_binding_mismatch", "governance_required"].contains(&code));
    let after: String = sqlx::query_scalar(stored).fetch_one(&pool).await.unwrap();
    assert_eq!(after, before);

    // An approval issued on this schema in explicit legacy mode gains no authority either.
    let current = create(&legacy, 1).await;
    let post = json_post(
        &format!("{PLANS}/{}/approvals", current.id),
        json!({"check": check(&current, "what_if"), "ttl_seconds": 600}),
    );
    refused(&legacy, APPROVER, post, "governance_required").await;
    sqlx::query("DELETE FROM policy_enforcement")
        .execute(&pool)
        .await
        .unwrap();
    let ungoverned = json!({"check": check(&current, "what_if"), "ttl_seconds": 600});
    let post = json_post(&format!("{PLANS}/{}/approvals", current.id), ungoverned);
    let issued = request(&legacy, APPROVER, post, StatusCode::CREATED).await;
    let app = governed(&pool, TEMPLATE, bundle(|value| value["version"] = json!(2))).await;
    let path = format!(
        "{PLANS}/{}/approvals/{}",
        current.id,
        issued["id"].as_str().unwrap()
    );
    refused(
        &app,
        OPERATOR,
        consume(&current, &path),
        "governance_required",
    )
    .await;
}
