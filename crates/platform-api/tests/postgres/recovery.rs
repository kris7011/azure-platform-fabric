//! Integrity verification detects damage that a successful restore command would not report.

use platform_application::{
    compliance::ControlReport,
    evidence::EvidenceKind,
    finops::{Budgets, evaluate_budgets, import},
    planning::PlanError,
    recovery::{IntegrityReport, RecoveryReport},
};
use sqlx::AssertSqlSafe;

use super::{
    execution::{scalar, sql},
    finops,
    governance::{self, governed},
    identity::*,
    *,
};

/// One database that holds at least one row of every kind that a restore must preserve.
async fn populate(pool: &PgPool) {
    let database = Postgres::new(pool.clone());
    finops::workloads(pool).await;
    let (period, rebase) = finops::current(pool).await;
    let costs = finops::dataset(&rebase(finops::COSTS), |_| {});
    import(&database, &costs, Uuid::new_v4()).await.unwrap();
    finops::run_allocation(&database, period).await;
    let budgets = Budgets::parse(rebase(finops::BUDGETS).as_bytes()).unwrap();
    let evaluated = evaluate_budgets(&database, &budgets, Uuid::new_v4()).await;
    assert!(!evaluated.unwrap().is_empty());

    let template = governance::shared_keys_allowed();
    let app = governed(pool, &template, governance::bundle(|_| {})).await;
    let plan = governance::plan(pool, &app).await;
    let (_, evaluation) = governance::exempted(&app, &plan, 600).await;
    let approval = governance::approve(&app, &plan, &evaluation).await;
    let consume = governance::consume(&plan, &approval);
    super::planning::request(&app, OPERATOR, consume, StatusCode::OK).await;
    let update = super::planning::update("ledger-team", "production");
    super::planning::request(&app, AUTHOR, update, StatusCode::OK).await;
    super::planning::complete(pool).await;
}

async fn verify(pool: &PgPool) -> IntegrityReport {
    Postgres::new(pool.clone())
        .verify_integrity()
        .await
        .unwrap()
}

/// Runs one statement as a privileged operator would, with triggers and foreign keys disabled.
async fn unchecked(pool: &PgPool, statement: String) {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SET LOCAL session_replication_role = replica")
        .execute(&mut *tx)
        .await
        .unwrap();
    let result = sqlx::query(AssertSqlSafe(statement.clone()))
        .execute(&mut *tx)
        .await
        .unwrap();
    assert!(result.rows_affected() > 0, "{statement} changed nothing");
    tx.commit().await.unwrap();
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn integrity_verification_accepts_history_and_detects_each_kind_of_damage(pool: PgPool) {
    populate(&pool).await;
    let intact = verify(&pool).await;
    assert!(intact.verified, "{intact:?}");
    assert_eq!(
        intact.replayed_projection_digest,
        intact.stored_projection_digest
    );
    let empty: Vec<_> = intact
        .checks
        .iter()
        .filter(|(_, check)| check.records == 0)
        .collect();
    assert!(empty.is_empty(), "unexercised checks: {empty:?}");
    assert_eq!(
        intact.last_event.as_ref().unwrap().event_id,
        scalar::<Uuid>(
            &pool,
            "SELECT event_id FROM workload_events ORDER BY timestamp_unix_ms DESC LIMIT 1"
        )
        .await
    );
    // The report carries counts and digests, so it is safe to print.
    let printed = serde_json::to_string(&intact).unwrap();
    for private in ["ledger", "demo-ledger-team", "storage"] {
        assert!(!printed.contains(private), "{private}");
    }

    for (check, table, damage) in [
        (
            Some("workload_events"),
            "workload_events",
            "DELETE FROM workload_events WHERE stream_id = 'ledger' AND stream_version = 1",
        ),
        (
            Some("workload_events"),
            "workload_events",
            "UPDATE workload_events SET event_type = 'FutureEvent' WHERE stream_version = 2",
        ),
        (
            None,
            "workload_events",
            "UPDATE workload_events SET payload = payload || '{\"owner\":\"other-team\"}' WHERE stream_version = 2",
        ),
        (
            None,
            "workload_projection",
            "UPDATE workload_projection SET owner = 'other-team' WHERE name = 'ledger'",
        ),
        (
            None,
            "workload_projection",
            "DELETE FROM workload_projection WHERE name = 'ledger'",
        ),
        (
            Some("command_receipts"),
            "workload_command_receipts",
            "UPDATE workload_command_receipts SET event_id = gen_random_uuid()",
        ),
        (
            Some("outbox"),
            "execution_jobs",
            "DELETE FROM execution_jobs",
        ),
        (
            Some("execution_jobs"),
            "execution_attempts",
            "DELETE FROM execution_attempts",
        ),
        (
            Some("execution_jobs"),
            "execution_receipts",
            "DELETE FROM execution_receipts",
        ),
        (
            Some("execution_receipts"),
            "execution_receipts",
            "UPDATE execution_receipts SET owner = 'other-team'",
        ),
        (
            Some("desired_state"),
            "workload_desired_state",
            "DELETE FROM workload_desired_state",
        ),
        (
            Some("desired_state"),
            "workload_desired_state",
            "UPDATE workload_desired_state SET stream_version = 1 WHERE stream_id = 'ledger'",
        ),
        (
            Some("infrastructure_plans"),
            "azure_infrastructure_plans",
            "UPDATE azure_infrastructure_plans SET record = jsonb_set(record, '{content,owner}', '\"other-team\"')",
        ),
        (
            Some("policy_evaluations"),
            "policy_evaluations",
            "UPDATE policy_evaluations SET record = jsonb_set(record, '{decision}', '\"allowed\"') WHERE record->>'decision' = 'blocked'",
        ),
        (
            Some("policy_exceptions"),
            "policy_exceptions",
            "UPDATE policy_exceptions SET record = record - 'justification'",
        ),
        (
            Some("approvals"),
            "azure_infrastructure_approvals",
            "UPDATE azure_infrastructure_approvals SET binding = binding - 'plan_digest'",
        ),
        (
            Some("approval_governance"),
            "approval_governance",
            "UPDATE approval_governance SET evaluation_digest = repeat('a', 64)",
        ),
        (
            Some("policy_enforcement"),
            "policy_bundles",
            "DELETE FROM policy_bundles",
        ),
        (
            Some("audit_evidence"),
            "audit_evidence",
            "UPDATE audit_evidence SET content = content || ' ' WHERE sequence = 1",
        ),
        (
            Some("audit_evidence"),
            "audit_evidence",
            "UPDATE audit_evidence SET team = 'other-team' WHERE team IS NOT NULL",
        ),
        (
            Some("cost_records"),
            "cost_records",
            "UPDATE cost_records SET amount_micros = amount_micros + 1 WHERE charge_category = 'usage'",
        ),
        (
            Some("cost_datasets"),
            "cost_datasets",
            "UPDATE cost_datasets SET record_count = 1",
        ),
        (
            Some("cost_allocation_runs"),
            "cost_allocation_lines",
            "UPDATE cost_allocation_lines SET amount_micros = amount_micros + 1 WHERE line_number = 1",
        ),
        (
            Some("budget_evaluations"),
            "budget_evaluations",
            "UPDATE budget_evaluations SET record = record - 'state'",
        ),
    ] {
        let copy = format!("CREATE TABLE fixture_copy AS TABLE {table}");
        sqlx::query(AssertSqlSafe(copy))
            .execute(&pool)
            .await
            .unwrap();
        unchecked(&pool, damage.to_owned()).await;
        let report = verify(&pool).await;
        assert!(!report.verified, "{damage}");
        match check {
            Some(name) => assert!(report.checks[name].violations > 0, "{damage}: {report:?}"),
            None => assert_ne!(
                report.replayed_projection_digest, report.stored_projection_digest,
                "{damage}"
            ),
        }
        let remaining: i64 =
            sqlx::query_scalar(AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
                .fetch_one(&pool)
                .await
                .unwrap();
        if remaining > 0 {
            unchecked(&pool, format!("DELETE FROM {table}")).await;
        }
        let columns: String = sqlx::query_scalar(
            "SELECT string_agg(quote_ident(column_name), ', ') FROM information_schema.columns
             WHERE table_name = $1 AND is_generated = 'NEVER'",
        )
        .bind(table)
        .fetch_one(&pool)
        .await
        .unwrap();
        unchecked(
            &pool,
            format!("INSERT INTO {table} ({columns}) OVERRIDING SYSTEM VALUE SELECT {columns} FROM fixture_copy"),
        )
        .await;
        sql(&pool, "DROP TABLE fixture_copy").await;
        assert!(verify(&pool).await.verified, "{damage} was not undone");
    }
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn an_empty_database_verifies_without_claiming_any_history(pool: PgPool) {
    let report = verify(&pool).await;
    assert!(report.verified);
    assert_eq!((report.events, report.last_event), (0, None));
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn an_import_during_verification_cannot_hide_a_damaged_cost_record(pool: PgPool) {
    populate(&pool).await;
    let before = verify(&pool).await.checks["cost_records"].records;

    // Holds the import lock like an import whose record is not committed yet.
    let mut import = pool.begin().await.unwrap();
    for statement in [
        "SELECT pg_advisory_xact_lock(742081303, 0)",
        "SET LOCAL session_replication_role = replica",
        "INSERT INTO cost_records SELECT (jsonb_populate_record(r, '{\"record_id\":\"late-record\"}')).*
         FROM cost_records r ORDER BY record_id LIMIT 1",
    ] {
        sqlx::query(statement).execute(&mut *import).await.unwrap();
    }
    let database = Postgres::new(pool.clone());
    let verification = tokio::spawn(async move { database.verify_integrity().await });
    let waiting =
        "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE locktype = 'advisory' AND NOT granted
        AND database = (SELECT oid FROM pg_database WHERE datname = current_database()))";
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !scalar::<bool>(&pool, waiting).await {
        assert!(
            tokio::time::Instant::now() < deadline,
            "verification did not wait"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    import.commit().await.unwrap();

    // The copied record keeps the digest of another one, so it is damaged and must be counted.
    let report = verification.await.unwrap().unwrap();
    assert!(!report.verified);
    let costs = &report.checks["cost_records"];
    assert_eq!(costs.records, before + 1);
    assert!(costs.violations > 0);
}

fn drill(report_id: Uuid) -> Value {
    json!({
        "schema": "platform.fabric/recovery-report/v1", "report_id": report_id, "kind": "recovery_drill",
        "source": {"system_identifier": "7300000000000000001", "database": "fabric"},
        "backup": {"sha256": "ab".repeat(32), "bytes": 4096, "consistency_point_ms": 1_000, "events": 1,
            "last_event": {"event_id": report_id, "occurred_at_ms": 900}},
        "restore": {"target": {"system_identifier": "7300000000000000002", "database": "fabric_restore_0a1b"},
            "started_at_ms": 2_000, "restored_at_ms": 3_000, "verified_at_ms": 4_000, "ready_at_ms": 4_500,
            "tables_compared": 27, "projection_rebuild_matched": true},
        "data_loss": {"incident_at_ms": 1_900, "source_events": 2, "lost_events": 1, "lost_interval_ms": 700},
        "completed_at_ms": 5_000,
    })
}

fn parsed(report: &Value) -> RecoveryReport {
    RecoveryReport::parse(report.to_string().as_bytes()).unwrap()
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn recovery_evidence_is_local_append_only_and_bound_to_one_report(pool: PgPool) {
    let database = Postgres::new(pool.clone());
    let availability = async |reference: &str| {
        let cut = database.evidence_cut().await.unwrap();
        let inventory = database.evidence_inventory(cut).await.unwrap();
        let report = serde_json::to_value(ControlReport::build(&inventory, cut).unwrap()).unwrap();
        let controls = report["controls"].as_array().unwrap();
        let control = controls
            .iter()
            .find(|control| control["reference"] == reference);
        control.unwrap()["evidence_availability"].clone()
    };
    assert_eq!(availability("A.8.13").await, "missing");

    let id = Uuid::new_v4();
    let report = drill(id);
    let recorded = database
        .record_recovery(&parsed(&report), Uuid::new_v4())
        .await
        .unwrap();
    assert_eq!(recorded.kind, EvidenceKind::RecoveryDrill);
    // Recording the same report again adds nothing. A different one under the same ID is refused.
    database
        .record_recovery(&parsed(&report), Uuid::new_v4())
        .await
        .unwrap();
    let mut changed = report.clone();
    changed["completed_at_ms"] = json!(6_000);
    let conflict = database
        .record_recovery(&parsed(&changed), Uuid::new_v4())
        .await;
    assert!(matches!(conflict, Err(PlanError::EvidenceIntegrity)));
    let stored: Vec<(String, String, String)> =
        sqlx::query_as("SELECT kind, source_id, source_class FROM audit_evidence")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        stored,
        [(
            "recovery_drill".into(),
            id.to_string(),
            "local_observed".into()
        )]
    );
    for statement in [
        "UPDATE audit_evidence SET content = '{}'",
        "DELETE FROM audit_evidence",
        "UPDATE audit_evidence SET source_class = 'provider_observed'",
    ] {
        assert!(sqlx::query(statement).execute(&pool).await.is_err());
    }
    // A drill alone is not evidence that backups and restores were verified.
    assert_eq!(availability("A.8.13").await, "missing");
    for (kind, restore) in [
        ("backup_verification", false),
        ("restore_verification", true),
    ] {
        let mut report = drill(Uuid::new_v4());
        report["kind"] = json!(kind);
        report["data_loss"] = Value::Null;
        if !restore {
            report["restore"] = Value::Null;
        }
        database
            .record_recovery(&parsed(&report), Uuid::new_v4())
            .await
            .unwrap();
        let expected = if restore { "available" } else { "partial" };
        assert_eq!(availability("A.8.13").await, expected);
    }
    assert!(verify(&pool).await.verified);
}
