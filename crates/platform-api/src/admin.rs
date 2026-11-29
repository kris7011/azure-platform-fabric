//! Local administrative commands. They need a shell in the API environment and database access, and
//! none of them is reachable over HTTP.

use std::{error::Error, fs::File, io::Read, path::Path};

use platform_application::{
    compliance::ControlReport,
    evidence::export,
    finops::{
        AllocationPolicy, Budgets, Dataset, MAX_DATASET_BYTES, allocate, evaluate_budgets, import,
    },
};
use platform_domain::{Slug, finops::BillingPeriod};
use platform_infrastructure::{config::ApiConfig, postgres::Postgres};
use serde_json::{Value, json};
use uuid::Uuid;

pub const USAGE: &str = "Usage: platform-api [rebuild-projection
  | import-costs DATASET | allocate-costs YYYY-MM POLICY | evaluate-budgets BUDGETS
  | export-evidence (--all | WORKLOAD) [THROUGH] | control-report]";

const MAX_CONFIG_BYTES: u64 = 256 * 1024;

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
    let dataset = Dataset::parse(&read(path, MAX_DATASET_BYTES)?, &targets)?;
    let report = import(&connect().await?, &dataset, Uuid::new_v4()).await?;
    Ok(serde_json::to_string(&report)?)
}

async fn allocate_costs(period: &str, policy: &str) -> Result<String, Box<dyn Error>> {
    let period: BillingPeriod = period.parse()?;
    let policy = AllocationPolicy::parse(&read(policy, MAX_CONFIG_BYTES)?)?;
    let runs = allocate(&connect().await?, period, &policy, Uuid::new_v4()).await?;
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
    let results = evaluate_budgets(&connect().await?, &budgets, Uuid::new_v4()).await?;
    Ok(serde_json::to_string(&results)?)
}

async fn export_evidence(scope: &str, through: Option<i64>) -> Result<String, Box<dyn Error>> {
    let workload = match scope {
        "--all" => None,
        name => Some(Slug::parse(name.to_owned())?),
    };
    let (through, entries) = connect()
        .await?
        .export_evidence(workload.as_ref(), through)
        .await?;
    Ok(export(
        workload.as_ref().map(Slug::as_str),
        through,
        &entries,
    )?)
}
