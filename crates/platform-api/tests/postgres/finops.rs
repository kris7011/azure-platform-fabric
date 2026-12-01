use platform_application::{
    access::{Permission, Principal, PrincipalId},
    finops::{
        AllocationPolicy, Budgets, Dataset, FinOpsFailure, LineKind, Run, allocate,
        evaluate_budgets, import,
    },
    planning::{Caller, Planner, Planning, Targets},
};
use platform_domain::finops::{Amount, BillingPeriod};

use super::{
    identity::*,
    planning::{AZURE_TARGETS as TARGETS, complete, request},
    *,
};

const TEMPLATE: &[u8] = include_bytes!("../fixtures/workload.json");
pub(super) const COSTS: &str = include_str!("../../../../examples/finops/synthetic-costs.v1.json");
const POLICY: &str = include_str!("../../../../examples/finops/allocation-policy.v1.json");
pub(super) const BUDGETS: &str = include_str!("../../../../examples/finops/budgets.v1.json");

fn targets() -> Targets {
    serde_json::from_slice(TARGETS).unwrap()
}

fn slug(value: &str) -> Slug {
    Slug::parse(value.into()).unwrap()
}

/// Moves the versioned fixture to the database's current month, where the test events exist.
pub(super) async fn current(pool: &PgPool) -> (BillingPeriod, impl Fn(&str) -> String) {
    let month: String =
        sqlx::query_scalar("SELECT to_char(clock_timestamp() AT TIME ZONE 'UTC', 'YYYY-MM')")
            .fetch_one(pool)
            .await
            .unwrap();
    let period: BillingPeriod = month.parse().unwrap();
    let rebase = move |text: &str| {
        text.replace("2026-12-01", &period.next().start().to_string())
            .replace("2026-11", &period.to_string())
    };
    (period, rebase)
}

pub(super) fn dataset(text: &str, change: impl Fn(&mut Value)) -> Dataset {
    let mut value: Value = serde_json::from_str(text).unwrap();
    change(&mut value);
    Dataset::parse(&serde_json::to_vec(&value).unwrap(), &targets()).unwrap()
}

pub(super) fn policy() -> AllocationPolicy {
    AllocationPolicy::parse(POLICY.as_bytes()).unwrap()
}

/// Submits the three fixture workloads, completes them and seals one plan for each.
pub(super) async fn workloads(pool: &PgPool) {
    let database = Postgres::new(pool.clone());
    let commands = WorkloadCommands::new(database.clone());
    let planner = Planner::new(targets(), TEMPLATE).unwrap();
    let planning = Planning::new(database, planner, None);
    for (name, owner, environment) in [
        (
            "phase5-ledger",
            "demo-ledger-team",
            Environment::Development,
        ),
        (
            "phase5-payments",
            "demo-payments-team",
            Environment::Production,
        ),
        ("phase5-reports", "demo-ledger-team", Environment::Staging),
    ] {
        let workload = Workload {
            name: slug(name),
            owner: slug(owner),
        };
        let manifest = Manifest {
            workload,
            environment,
        };
        commands.submit(manifest, identity()).await.unwrap();
        complete(pool).await;
        let principal = Principal {
            id: PrincipalId {
                tenant_id: TENANT,
                object_id: AUTHOR,
            },
            permissions: vec![Permission::Planner],
            teams: vec![slug(owner)],
            delegated: true,
        };
        let caller = Caller {
            principal: &principal,
            correlation_id: Uuid::new_v4(),
        };
        planning.create(&slug(name), caller, 1).await.unwrap();
    }
}

async fn count(pool: &PgPool, query: &'static str) -> i64 {
    sqlx::query_scalar(query).fetch_one(pool).await.unwrap()
}

const RECORDS: &str = "SELECT count(*) FROM cost_records";

pub(super) async fn run_allocation(database: &Postgres, period: BillingPeriod) -> Vec<(Run, bool)> {
    allocate(database, period, &policy(), Uuid::new_v4())
        .await
        .unwrap()
}

fn group<'a>(runs: &'a [(Run, bool)], currency: &str, basis: &str) -> &'a Run {
    let matches = |(run, _): &&(Run, bool)| {
        run.group.currency.as_str() == currency && run.group.basis.as_str() == basis
    };
    &runs.iter().find(matches).unwrap().0
}

fn total(run: &Run, kind: LineKind, workload: Option<&str>) -> String {
    let lines = run.lines.iter();
    let lines = lines.filter(|line| line.kind == kind && line.workload.as_deref() == workload);
    Amount::sum(lines.map(|line| Amount::from_micros(line.amount_micros)))
        .unwrap()
        .to_string()
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn imports_are_atomic_idempotent_and_reject_conflicting_identities(pool: PgPool) {
    let database = Postgres::new(pool.clone());
    let first = dataset(COSTS, |_| {});
    let correlation = Uuid::new_v4;
    let (a, b) = tokio::join!(
        import(&database, &first, correlation()),
        import(&database, &first, correlation())
    );
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_ne!(a.replayed, b.replayed);
    assert_eq!(a.inserted + b.inserted, first.records.len());
    assert!(
        import(&database, &first, correlation())
            .await
            .unwrap()
            .replayed
    );
    let stored = count(&pool, RECORDS).await;
    assert_eq!(stored, 11);

    let conflicting = dataset(COSTS, |value| value["records"][0]["amount"] = json!("1"));
    let result = import(&database, &conflicting, correlation()).await;
    assert!(matches!(result, Err(FinOpsFailure::DatasetConflict)));
    // One conflicting record rejects the whole dataset, including its new records.
    let mixed = dataset(COSTS, |value| {
        value["dataset_id"] = json!("synthetic-correction");
        value["records"][0]["amount"] = json!("1");
        value["records"][1]["record_id"] = json!("aaa-new-record");
    });
    let result = import(&database, &mixed, correlation()).await;
    assert!(matches!(result, Err(FinOpsFailure::RecordConflict)));
    assert_eq!(count(&pool, RECORDS).await, stored);
    assert_eq!(count(&pool, "SELECT count(*) FROM cost_datasets").await, 1);

    // An overlapping dataset skips identical records. A correction is a new adjustment record.
    let overlapping = dataset(COSTS, |value| {
        value["dataset_id"] = json!("synthetic-overlap");
        let mut adjustment = value["records"][0].clone();
        adjustment["record_id"] = json!("syn-2026-11-ledger-adjustment");
        adjustment["charge_category"] = json!("adjustment");
        adjustment["amount"] = json!("-2.5");
        value["records"].as_array_mut().unwrap().push(adjustment);
    });
    let report = import(&database, &overlapping, correlation())
        .await
        .unwrap();
    assert_eq!((report.inserted, report.records), (1, 12));
    assert_eq!(count(&pool, RECORDS).await, stored + 1);
    let evidence = "SELECT count(*) FROM audit_evidence WHERE kind = 'cost_dataset_imported'
        AND source_class = 'synthetic_fixture'";
    assert_eq!(count(&pool, evidence).await, 2);

    sqlx::query(
        "ALTER TABLE audit_evidence ADD CONSTRAINT fixture_reject CHECK (sequence < 0) NOT VALID",
    )
    .execute(&pool)
    .await
    .unwrap();
    let rolled_back = dataset(COSTS, |value| {
        value["dataset_id"] = json!("synthetic-rollback");
        for record in value["records"].as_array_mut().unwrap() {
            let id = format!("{}-again", record["record_id"].as_str().unwrap());
            record["record_id"] = json!(id);
        }
    });
    assert!(
        import(&database, &rolled_back, correlation())
            .await
            .is_err()
    );
    assert_eq!(count(&pool, RECORDS).await, stored + 1);
    for statement in [
        "UPDATE cost_records SET amount_micros = 1",
        "DELETE FROM cost_records",
        "DELETE FROM cost_datasets",
    ] {
        assert!(sqlx::query(statement).execute(&pool).await.is_err());
    }
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn allocation_is_exact_deterministic_and_isolates_currency_and_basis(pool: PgPool) {
    let database = Postgres::new(pool.clone());
    workloads(&pool).await;
    let (period, rebase) = current(&pool).await;
    let costs = rebase(COSTS);
    import(&database, &dataset(&costs, |_| {}), Uuid::new_v4())
        .await
        .unwrap();
    let amortized = dataset(&costs, |value| {
        value["dataset_id"] = json!("synthetic-amortized");
        value["basis"] = json!("amortized");
        for record in value["records"].as_array_mut().unwrap() {
            let id = format!("{}-am", record["record_id"].as_str().unwrap());
            record["record_id"] = json!(id);
        }
    });
    import(&database, &amortized, Uuid::new_v4()).await.unwrap();

    let runs = run_allocation(&database, period).await;
    assert_eq!(runs.len(), 4);
    let euro = group(&runs, "EUR", "estimated");
    assert_eq!(euro.source_total.to_string(), "287.843456");
    assert_eq!(euro.unallocated_total.to_string(), "11.120000");
    for (run, _) in &runs {
        let sum = run.allocated_total.checked_add(run.unallocated_total);
        assert_eq!(sum.unwrap(), run.source_total);
    }
    for (workload, direct, shared) in [
        ("phase5-ledger", "49.800000", "33.500001"),
        ("phase5-payments", "122.423456", "50.166667"),
        ("phase5-reports", "3.999999", "16.833333"),
    ] {
        let workload = Some(workload);
        assert_eq!(total(euro, LineKind::Direct, workload), direct);
        assert_eq!(total(euro, LineKind::Shared, workload), shared);
    }
    let reasons = euro.lines.iter();
    let reasons = reasons.filter(|line| line.kind == LineKind::Unallocated);
    let reasons = reasons.map(|line| line.reason.as_str()).collect::<Vec<_>>();
    assert_eq!(reasons, ["untagged", "no_ownership_evidence"]);
    let krone = group(&runs, "DKK", "estimated");
    assert_eq!(krone.source_total.to_string(), "75.000000");
    let shared = |line: &&platform_application::finops::Line| line.kind == LineKind::Shared;
    let reports = euro.lines.iter().rfind(shared).unwrap();
    assert_eq!(reports.environment.as_deref(), Some("sandbox"));
    assert!(reports.ownership_event_id.is_some());

    let again = run_allocation(&database, period).await;
    assert!(again.iter().all(|(_, replayed)| *replayed));
    assert_eq!(group(&again, "EUR", "estimated").id, euro.id);
    let runs_stored = "SELECT count(*) FROM cost_allocation_runs";
    assert_eq!(count(&pool, runs_stored).await, 4);
    let reconciled = "SELECT count(*) FROM cost_allocation_runs r WHERE r.source_micros <>
        (SELECT sum(l.amount_micros) FROM cost_allocation_lines l WHERE l.run_id = r.run_id)";
    assert_eq!(count(&pool, reconciled).await, 0);

    // A different allocation policy creates a new run and leaves the earlier one intact.
    let mut changed: Value = serde_json::from_str(POLICY).unwrap();
    changed["version"] = json!(2);
    changed["pools"][0]["targets"][0]["weight"] = json!(5);
    let changed = AllocationPolicy::parse(&serde_json::to_vec(&changed).unwrap()).unwrap();
    let next = allocate(&database, period, &changed, Uuid::new_v4())
        .await
        .unwrap();
    assert!(
        next.iter()
            .all(|(run, replayed)| !replayed && run.policy_version == 2)
    );
    assert_eq!(count(&pool, runs_stored).await, 8);
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn attribution_uses_historical_owners_and_plan_evidence(pool: PgPool) {
    let database = Postgres::new(pool.clone());
    workloads(&pool).await;
    let (period, rebase) = current(&pool).await;
    let costs = rebase(COSTS);
    let commands = WorkloadCommands::new(database.clone());
    let transfer = |owner: &str| Manifest {
        workload: Workload {
            name: slug("phase5-ledger"),
            owner: slug(owner),
        },
        environment: Environment::Development,
    };
    let name = || "phase5-ledger".to_owned();
    commands
        .update(name(), transfer("new-owner-team"), 1, identity())
        .await
        .unwrap();
    // The transfer happens after the usage month. The earlier registration covers all of it.
    for (version, at) in [
        (1, period.start().unix_ms() - 1),
        (2, period.next().start().unix_ms() + 1),
    ] {
        sqlx::query("UPDATE workload_events SET timestamp_unix_ms = $1 WHERE stream_id = 'phase5-ledger' AND stream_version = $2")
            .bind(at)
            .bind(version)
            .execute(&pool)
            .await
            .unwrap();
    }
    import(&database, &dataset(&costs, |_| {}), Uuid::new_v4())
        .await
        .unwrap();
    let runs = run_allocation(&database, period).await;
    let euro = group(&runs, "EUR", "estimated");
    let ledger = euro.lines.iter();
    let ledger = ledger.filter(|line| line.workload.as_deref() == Some("phase5-ledger"));
    let teams = ledger.map(|line| line.team.as_deref().unwrap());
    let teams = teams.collect::<Vec<_>>();
    assert_eq!(teams, ["demo-ledger-team"; 4]);

    // A transfer inside the usage month is ambiguous. Its costs stay visible as unallocated.
    sqlx::query("UPDATE workload_events SET timestamp_unix_ms = $1 WHERE stream_id = 'phase5-ledger' AND stream_version = 2")
        .bind(period.start().unix_ms() + 1)
        .execute(&pool)
        .await
        .unwrap();
    let runs = run_allocation(&database, period).await;
    let euro = group(&runs, "EUR", "estimated");
    assert!(
        euro.lines
            .iter()
            .all(|line| line.workload.as_deref() != Some("phase5-ledger"))
    );
    let reason = |text: &str| euro.lines.iter().filter(|line| line.reason == text).count();
    assert_eq!(reason("ownership_changed_in_period"), 2);
    assert_eq!(reason("shared_target_ownership_changed_in_period"), 2);
    assert_eq!(euro.unallocated_total.to_string(), "94.420001");
    assert_eq!(
        total(euro, LineKind::Shared, Some("phase5-payments")),
        "50.166667"
    );

    // Matching names are not enough: the resource must belong to a sealed plan for that workload,
    // and the tag's team must match recorded history.
    let forged = dataset(&costs, |value| {
        value["dataset_id"] = json!("synthetic-forged");
        let mut records = Vec::new();
        for (suffix, tag, group) in [
            (
                "wrong-group",
                "demo-payments-team--phase5-payments",
                Some("rg-unplanned"),
            ),
            ("wrong-team", "demo-ledger-team--phase5-payments", None),
        ] {
            let mut record = value["records"][2].clone();
            record["record_id"] = json!(format!("forged-{suffix}"));
            record["allocation_tag"] = json!(tag);
            if let Some(group) = group {
                let original = record["resource_group"].as_str().unwrap().to_owned();
                let id = record["resource_id"]
                    .as_str()
                    .unwrap()
                    .replace(&original, group);
                record["resource_id"] = json!(id);
                record["resource_group"] = json!(group);
            }
            records.push(record);
        }
        value["records"] = json!(records);
    });
    import(&database, &forged, Uuid::new_v4()).await.unwrap();
    let runs = run_allocation(&database, period).await;
    let euro = group(&runs, "EUR", "estimated");
    for (record, reason) in [
        ("forged-wrong-group", "no_plan_evidence_for_resource"),
        ("forged-wrong-team", "tag_team_does_not_match_history"),
    ] {
        let line = euro.lines.iter().find(|line| line.record_id == record);
        assert_eq!(line.unwrap().reason, reason);
        assert_eq!(line.unwrap().kind, LineKind::Unallocated);
    }

    // A modified stored record no longer reproduces its digest and stops allocation.
    for statement in [
        "ALTER TABLE cost_records DISABLE TRIGGER cost_records_append_only",
        "UPDATE cost_records SET amount_micros = amount_micros + 1 WHERE record_id = 'forged-wrong-team'",
    ] {
        sqlx::query(statement).execute(&pool).await.unwrap();
    }
    let result = allocate(&database, period, &policy(), Uuid::new_v4()).await;
    assert!(matches!(result, Err(FinOpsFailure::Evidence)));
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn budgets_evaluate_exactly_and_persist_reviewable_results(pool: PgPool) {
    let database = Postgres::new(pool.clone());
    workloads(&pool).await;
    let (period, rebase) = current(&pool).await;
    let text = rebase(BUDGETS);
    let budgets = Budgets::parse(text.as_bytes()).unwrap();
    let before = evaluate_budgets(&database, &budgets, Uuid::new_v4())
        .await
        .unwrap();
    assert_eq!(before[0].missing_periods, [period.to_string()]);
    assert!(before[0].allocation_runs.is_empty());

    import(&database, &dataset(&rebase(COSTS), |_| {}), Uuid::new_v4())
        .await
        .unwrap();
    run_allocation(&database, period).await;
    let results = evaluate_budgets(&database, &budgets, Uuid::new_v4())
        .await
        .unwrap();
    let summary = results.iter().map(|result| {
        (
            result.budget_id.as_str(),
            result.allocated_cost.as_str(),
            result.reached_threshold,
            result.state.as_str(),
            result.team.as_deref(),
        )
    });
    assert_eq!(
        summary.collect::<Vec<_>>(),
        [
            (
                "ledger-monthly",
                "83.300001",
                Some(80),
                "threshold_reached",
                Some("demo-ledger-team")
            ),
            (
                "payments-team-monthly",
                "172.590123",
                Some(100),
                "budget_reached",
                Some("demo-payments-team")
            ),
            (
                "sandbox-monthly",
                "20.833332",
                None,
                "below_thresholds",
                None
            ),
            (
                "production-subscription-monthly",
                "122.423456",
                Some(80),
                "threshold_reached",
                None
            ),
        ]
    );
    assert_eq!(results[1].remaining, "-22.590123");
    assert_eq!(results[1].utilization_basis_points, Some(11_506));
    assert!(
        results
            .iter()
            .all(|result| result.missing_periods.is_empty())
    );
    let stored = "SELECT count(*) FROM budget_evaluations";
    assert_eq!(count(&pool, stored).await, 8);
    let again = evaluate_budgets(&database, &budgets, Uuid::new_v4())
        .await
        .unwrap();
    assert_eq!(again, results);
    assert_eq!(count(&pool, stored).await, 8);

    let mut conflicting: Value = serde_json::from_str(&text).unwrap();
    conflicting["budgets"][0]["amount"] = json!("500");
    let parse = |value: &Value| Budgets::parse(&serde_json::to_vec(value).unwrap()).unwrap();
    let result = evaluate_budgets(&database, &parse(&conflicting), Uuid::new_v4()).await;
    assert!(matches!(result, Err(FinOpsFailure::BudgetConflict)));
    assert_eq!(count(&pool, stored).await, 8);
    conflicting["budgets"][0]["version"] = json!(2);
    conflicting["budgets"][0]["amount"] = json!("0");
    let zero = evaluate_budgets(&database, &parse(&conflicting), Uuid::new_v4())
        .await
        .unwrap();
    assert_eq!(zero[0].utilization_basis_points, None);
    assert_eq!(zero[0].state, "budget_reached");

    let app = platform_api::configured_app(database, Duration::from_secs(1), mode(), None);
    let path = "/v1/teams/demo-payments-team/budgets";
    let page = request(&app, PAYMENTS_COSTS, get(path), StatusCode::OK).await;
    let items = page["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[1]["evaluation"]["state"], "budget_reached");
    assert_eq!(items[1]["evaluation"]["source_class"], "synthetic_fixture");
    let path = "/v1/workloads/phase5-ledger/budgets";
    let forbidden = StatusCode::FORBIDDEN;
    request(&app, PAYMENTS_COSTS, get(path), forbidden).await;
    request(&app, LEDGER_COSTS, get(path), StatusCode::OK).await;
    let path = "/v1/audit/budgets";
    request(&app, PAYMENTS_COSTS, get(path), forbidden).await;
    let page = request(&app, AUDITOR, get(path), StatusCode::OK).await;
    assert_eq!(page["items"].as_array().unwrap().len(), 9);
}

#[sqlx::test(migrator = "MIGRATOR")]
#[ignore = "requires disposable PostgreSQL"]
async fn cost_reports_are_paged_and_never_cross_team_boundaries(pool: PgPool) {
    let database = Postgres::new(pool.clone());
    workloads(&pool).await;
    let (period, rebase) = current(&pool).await;
    import(&database, &dataset(&rebase(COSTS), |_| {}), Uuid::new_v4())
        .await
        .unwrap();
    run_allocation(&database, period).await;
    let app = platform_api::configured_app(database, Duration::from_secs(1), mode(), None);
    let (ok, forbidden) = (StatusCode::OK, StatusCode::FORBIDDEN);
    let costs = |scope: &str| format!("/v1/{scope}/costs?billing_period={period}");

    let ledger = costs("workloads/phase5-ledger");
    // The largest cursor is valid input and has no page behind it.
    let last = format!("{ledger}&after={}", i64::MAX);
    let beyond = request(&app, LEDGER_COSTS, get(&last), ok).await;
    assert_eq!(beyond, json!({"items": [], "next_after": null}));
    let page = request(&app, LEDGER_COSTS, get(&ledger), ok).await;
    let items = page["items"].as_array().unwrap();
    let amounts = items
        .iter()
        .map(|item| (item["kind"].as_str(), item["amount"].as_str()));
    assert_eq!(
        amounts.collect::<Vec<_>>(),
        [
            (Some("direct"), Some("49.800000")),
            (Some("shared"), Some("33.500001"))
        ]
    );
    assert!(
        items
            .iter()
            .all(|item| item["source_class"] == "synthetic_fixture")
    );
    for subject in [PAYMENTS_COSTS, READER, AUTHOR, OPERATOR, AUDITOR] {
        request(&app, subject, get(&ledger), forbidden).await;
    }
    let team = costs("teams/demo-ledger-team");
    let page = request(&app, LEDGER_COSTS, get(&team), ok).await;
    let items = page["items"].as_array().unwrap();
    assert!(items.iter().all(|item| item["team"] == "demo-ledger-team"));
    assert!(items.iter().any(|item| item["currency"] == "DKK"));
    request(&app, PAYMENTS_COSTS, get(&team), forbidden).await;

    let mut seen = Vec::new();
    let mut after = json!(0);
    while !after.is_null() {
        let path = format!("{team}&limit=2&after={after}");
        let page = request(&app, LEDGER_COSTS, get(&path), ok).await;
        seen.extend(page["items"].as_array().unwrap().clone());
        after = page["next_after"].clone();
    }
    assert_eq!(&seen, items);

    let all = costs("audit");
    request(&app, LEDGER_COSTS, get(&all), forbidden).await;
    let page = request(&app, AUDITOR, get(&format!("{all}&limit=50")), ok).await;
    let items = page["items"].as_array().unwrap();
    assert!(items.iter().any(|item| item["kind"] == "unallocated"));
    let invalid = StatusCode::BAD_REQUEST;
    for query in [
        "",
        "?billing_period=2026-13",
        "?billing_period=2026-11&limit=0",
    ] {
        let path = format!("/v1/teams/demo-ledger-team/costs{query}");
        request(&app, LEDGER_COSTS, get(&path), invalid).await;
    }

    // After a transfer the new owner sees only costs recorded under its own teams.
    sqlx::query(
        "UPDATE workload_projection SET owner = 'demo-payments-team' WHERE name = 'phase5-ledger'",
    )
    .execute(&pool)
    .await
    .unwrap();
    request(&app, LEDGER_COSTS, get(&ledger), forbidden).await;
    let page = request(&app, PAYMENTS_COSTS, get(&ledger), ok).await;
    assert!(page["items"].as_array().unwrap().is_empty());
}
