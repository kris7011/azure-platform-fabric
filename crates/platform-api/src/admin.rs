//! Local administrative commands. They need a shell in the API environment and database access, and
//! none of them is reachable over HTTP.

use std::{error::Error, fs::File, io::Read, path::Path};

use platform_application::{
    compliance::ControlReport,
    evidence::export,
    finops::{
        AllocationPolicy, Budgets, Dataset, FinOpsFailure, MAX_DATASET_BYTES, allocate,
        evaluate_budgets, import,
    },
    planning::PlanError,
    recovery::{MAX_REPORT_BYTES, RecoveryReport},
};
use platform_domain::{Slug, finops::BillingPeriod};
use platform_infrastructure::{
    config::ApiConfig,
    postgres::{Operation, OperationOutcome, Postgres},
};
use serde_json::{Value, json};
use tokio::time::Instant;
use uuid::Uuid;

pub const USAGE: &str = "Usage: platform-api [rebuild-projection
  | import-costs DATASET | allocate-costs YYYY-MM POLICY | evaluate-budgets BUDGETS
  | export-evidence (--all | WORKLOAD) [THROUGH] | control-report
  | verify-integrity | record-recovery REPORT]";

const MAX_CONFIG_BYTES: u64 = 256 * 1024;

/// The span label of a command. Anything else is reported as unknown.
pub fn command_label(command: &str) -> &'static str {
    const COMMANDS: [&str; 8] = [
        "rebuild-projection",
        "import-costs",
        "allocate-costs",
        "evaluate-budgets",
        "export-evidence",
        "control-report",
        "verify-integrity",
        "record-recovery",
    ];
    COMMANDS
        .into_iter()
        .find(|known| *known == command)
        .unwrap_or("unknown")
}

fn finops_outcome(error: &FinOpsFailure) -> OperationOutcome {
    match error {
        FinOpsFailure::Document(_)
        | FinOpsFailure::Record { .. }
        | FinOpsFailure::Target { .. }
        | FinOpsFailure::Money(_) => OperationOutcome::Rejected,
        FinOpsFailure::DatasetConflict
        | FinOpsFailure::RecordConflict
        | FinOpsFailure::BudgetConflict => OperationOutcome::Conflict,
        FinOpsFailure::Conservation => OperationOutcome::ReconciliationFailed,
        FinOpsFailure::Evidence | FinOpsFailure::Storage(_) => OperationOutcome::Failed,
    }
}

/// Counts a finished command and returns its result unchanged.
async fn counted<T>(
    database: &Postgres,
    operation: Operation,
    start: Instant,
    result: Result<T, FinOpsFailure>,
    success: impl Fn(&T) -> Vec<OperationOutcome>,
) -> Result<T, FinOpsFailure> {
    let outcomes = match &result {
        Ok(value) => success(value),
        Err(error) => vec![finops_outcome(error)],
    };
    database.record_operation(operation, &outcomes, start).await;
    result
}

fn read(path: &str, limit: u64) -> Result<Vec<u8>, Box<dyn Error>> {
    let file = File::open(Path::new(path)).map_err(|_| "unable to open the input file")?;
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "unable to read the input file")?;
    if bytes.len() as u64 > limit {
        return Err("the input file exceeds its size limit".into());
    }
    Ok(bytes)
}

async fn connect() -> Result<Postgres, Box<dyn Error>> {
    let config = ApiConfig::from_env()?;
    let database = Postgres::connect(&config.database)
        .await
        .map_err(|_| "PostgreSQL connection failed")?;
    if !database.has_execution_schema().await.unwrap_or(false) {
        return Err("the database schema is missing or differs from this version".into());
    }
    Ok(database)
}

/// Returns `None` when the arguments name no administrative command.
pub async fn run(args: &[String]) -> Result<Option<()>, Box<dyn Error>> {
    let args = args.iter().map(String::as_str).collect::<Vec<_>>();
    let output = match args.as_slice() {
        ["import-costs", dataset] => import_costs(dataset).await?,
        ["allocate-costs", period, policy] => allocate_costs(period, policy).await?,
        ["evaluate-budgets", budgets] => budgets_report(budgets).await?,
        ["control-report"] => {
            let database = connect().await?;
            let through = database.evidence_cut().await?;
            let inventory = database.evidence_inventory(through).await?;
            serde_json::to_string(&ControlReport::build(&inventory, through)?)?
        }
        ["verify-integrity"] => verify_integrity().await?,
        ["record-recovery", report] => record_recovery(report).await?,
        ["export-evidence", scope] => export_evidence(scope, None).await?,
        ["export-evidence", scope, through] => {
            export_evidence(scope, Some(through.parse()?)).await?
        }
        _ => return Ok(None),
    };
    println!("{}", output.trim_end_matches('\n'));
    Ok(Some(()))
}

async fn import_costs(path: &str) -> Result<String, Box<dyn Error>> {
    let targets = crate::planning::targets_from_env()?;
    targets.validate()?;
    let bytes = read(path, MAX_DATASET_BYTES)?;
    let database = connect().await?;
    let start = Instant::now();
    let result = match Dataset::parse(&bytes, &targets) {
        Ok(dataset) => import(&database, &dataset, Uuid::new_v4()).await,
        Err(error) => Err(error),
    };
    let report = counted(&database, Operation::CostImport, start, result, |report| {
        vec![if report.replayed {
            OperationOutcome::Replayed
        } else {
            OperationOutcome::Succeeded
        }]
    })
    .await?;
    Ok(serde_json::to_string(&report)?)
}

async fn allocate_costs(period: &str, policy: &str) -> Result<String, Box<dyn Error>> {
    let period: BillingPeriod = period.parse()?;
    let policy = AllocationPolicy::parse(&read(policy, MAX_CONFIG_BYTES)?)?;
    let database = connect().await?;
    let start = Instant::now();
    let result = allocate(&database, period, &policy, Uuid::new_v4()).await;
    let runs = counted(
        &database,
        Operation::CostAllocation,
        start,
        result,
        |runs| {
            runs.iter()
                .map(|(_, replayed)| {
                    if *replayed {
                        OperationOutcome::Replayed
                    } else {
                        OperationOutcome::Succeeded
                    }
                })
                .collect()
        },
    )
    .await?;
    let runs: Vec<Value> = runs
        .into_iter()
        .map(|(run, replayed)| {
            json!({
                "run_id": run.id, "replayed": replayed, "input_digest": run.input_digest,
                "policy_version": run.policy_version,
                "billing_period": run.group.period.to_string(),
                "currency": run.group.currency.as_str(), "basis": run.group.basis.as_str(),
                "source_total": run.source_total.to_string(),
                "allocated_total": run.allocated_total.to_string(),
                "unallocated_total": run.unallocated_total.to_string(),
                "lines": run.lines.len(), "source_class": "synthetic_fixture",
            })
        })
        .collect();
    Ok(Value::from(runs).to_string())
}

async fn budgets_report(path: &str) -> Result<String, Box<dyn Error>> {
    let budgets = Budgets::parse(&read(path, MAX_CONFIG_BYTES)?)?;
    let database = connect().await?;
    let start = Instant::now();
    let result = evaluate_budgets(&database, &budgets, Uuid::new_v4()).await;
    let results = counted(
        &database,
        Operation::BudgetEvaluation,
        start,
        result,
        |results| {
            results
                .iter()
                .map(|result| match result.state.as_str() {
                    "below_thresholds" => OperationOutcome::BelowThresholds,
                    "threshold_reached" => OperationOutcome::ThresholdReached,
                    _ => OperationOutcome::BudgetReached,
                })
                .collect()
        },
    )
    .await?;
    Ok(serde_json::to_string(&results)?)
}

async fn export_evidence(scope: &str, through: Option<i64>) -> Result<String, Box<dyn Error>> {
    let workload = match scope {
        "--all" => None,
        name => Some(Slug::parse(name.to_owned())?),
    };
    let database = connect().await?;
    let start = Instant::now();
    let result = database.export_evidence(workload.as_ref(), through).await;
    let outcome = export_outcome(&result);
    database
        .record_operation(Operation::EvidenceExport, &[outcome], start)
        .await;
    let (through, entries) = result?;
    Ok(export(
        workload.as_ref().map(Slug::as_str),
        through,
        &entries,
    )?)
}

/// Only a failure raises an alert, so a refused argument must not look like one.
fn export_outcome<T>(result: &Result<T, PlanError>) -> OperationOutcome {
    match result {
        Ok(_) => OperationOutcome::Succeeded,
        Err(PlanError::InvalidRequest) => OperationOutcome::Rejected,
        Err(_) => OperationOutcome::Failed,
    }
}

/// A report that contradicts itself or an earlier one is refused. Everything else is a failure.
fn recovery_outcome<T>(result: &Result<T, PlanError>) -> OperationOutcome {
    match result {
        Ok(_) => OperationOutcome::Succeeded,
        Err(PlanError::InvalidRequest | PlanError::EvidenceIntegrity) => OperationOutcome::Rejected,
        Err(_) => OperationOutcome::Failed,
    }
}

/// Prints the report even when verification fails, and then fails the command.
async fn verify_integrity() -> Result<String, Box<dyn Error>> {
    let database = connect().await?;
    let start = Instant::now();
    let result = database.verify_integrity().await;
    let verified = result.as_ref().is_ok_and(|report| report.verified);
    let outcome = match &result {
        Ok(_) if verified => OperationOutcome::Succeeded,
        Ok(_) => OperationOutcome::Rejected,
        Err(_) => OperationOutcome::Failed,
    };
    database
        .record_operation(Operation::IntegrityVerification, &[outcome], start)
        .await;
    let report = serde_json::to_string(&result?)?;
    if verified {
        return Ok(report);
    }
    println!("{report}");
    Err("stored state does not verify".into())
}

async fn record_recovery(path: &str) -> Result<String, Box<dyn Error>> {
    let bytes = read(path, MAX_REPORT_BYTES)?;
    let database = connect().await?;
    let start = Instant::now();
    let report = RecoveryReport::parse(&bytes);
    let result = match &report {
        Ok(report) => database.record_recovery(report, Uuid::new_v4()).await,
        Err(_) => Err(PlanError::InvalidRequest),
    };
    database
        .record_operation(
            Operation::RecoveryRecord,
            &[recovery_outcome(&result)],
            start,
        )
        .await;
    // A refused report is explained by its own error.
    report?;
    let evidence = result?;
    Ok(json!({
        "evidence_id": evidence.evidence_id, "kind": evidence.kind,
        "source_class": evidence.source_class, "content_digest": evidence.content_digest,
    })
    .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed<T>() -> Result<T, PlanError> {
        Err(PlanError::storage(std::io::Error::other("unavailable")))
    }

    #[test]
    fn storage_failures_are_never_counted_as_refusals() {
        use OperationOutcome::{Failed, Rejected, Succeeded};
        assert_eq!(recovery_outcome(&Ok(())), Succeeded);
        assert_eq!(recovery_outcome(&failed::<()>()), Failed);
        assert_eq!(export_outcome(&Ok(())), Succeeded);
        assert_eq!(export_outcome(&failed::<()>()), Failed);
        let refused = || Err::<(), _>(PlanError::InvalidRequest);
        assert_eq!(recovery_outcome(&refused()), Rejected);
        assert_eq!(export_outcome(&refused()), Rejected);
        // A report that contradicts recorded evidence is refused. A damaged registry is a failure.
        let integrity = || Err::<(), _>(PlanError::EvidenceIntegrity);
        assert_eq!(recovery_outcome(&integrity()), Rejected);
        assert_eq!(export_outcome(&integrity()), Failed);
    }
}
