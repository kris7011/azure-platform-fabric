use platform_domain::finops::Budget;
use serde::Deserialize;
use serde_json::json;

use super::*;
use crate::evidence::SourceClass;

const SCHEMA: &str = "platform.fabric/budgets/v1";
const EVALUATION_SCHEMA: &str = "platform.fabric/budget-evaluation/v1";

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum BudgetScope {
    Workload(String),
    Team(String),
    Environment(String),
    Subscription(Uuid),
}

impl BudgetScope {
    fn valid(&self) -> bool {
        match self {
            Self::Workload(value) | Self::Team(value) => Slug::parse(value.clone()).is_ok(),
            Self::Environment(value) => {
                ["development", "production", "sandbox", "shared"].contains(&value.as_str())
            }
            Self::Subscription(id) => !id.is_nil(),
        }
    }

    fn includes(&self, line: &Line) -> bool {
        match self {
            Self::Workload(value) => line.workload.as_ref() == Some(value),
            Self::Team(value) => line.team.as_ref() == Some(value),
            Self::Environment(value) => line.environment.as_ref() == Some(value),
            Self::Subscription(id) => line.subscription_id == *id,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BudgetFile {
    id: String,
    version: i32,
    scope: BudgetScope,
    from: String,
    to: String,
    currency: String,
    basis: String,
    amount: String,
    thresholds: Vec<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    schema: String,
    budgets: Vec<BudgetFile>,
}

struct Definition {
    id: Slug,
    file: BudgetFile,
    digest: String,
    document: String,
    months: Vec<BillingPeriod>,
    currency: Currency,
    basis: CostBasis,
    amount: Amount,
    budget: Budget,
}

pub struct Budgets(Vec<Definition>);

impl Budgets {
    pub fn parse(bytes: &[u8]) -> Result<Self, FinOpsFailure> {
        const INVALID: FinOpsFailure = FinOpsFailure::Document("invalid budget configuration");
        let file: File = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
        if file.schema != SCHEMA || file.budgets.is_empty() || file.budgets.len() > 200 {
            return Err(INVALID);
        }
        let mut definitions: Vec<Definition> = Vec::new();
        for file in file.budgets {
            let id = slug(file.id.clone(), "invalid budget ID")?;
            let duplicate = definitions.iter().any(|existing| existing.id == id);
            if duplicate || file.version < 1 || !file.scope.valid() {
                return Err(INVALID);
            }
            let from: BillingPeriod = file.from.parse()?;
            let amount: Amount = file.amount.parse()?;
            let document = serde_json::to_string(&file).map_err(FinOpsFailure::storage)?;
            definitions.push(Definition {
                id,
                digest: digest(&(SCHEMA, &file))?,
                document,
                months: from.through(file.to.parse()?)?,
                currency: file.currency.parse()?,
                basis: file.basis.parse()?,
                amount,
                budget: Budget::new(amount, file.thresholds.clone())?,
                file,
            });
        }
        Ok(Self(definitions))
    }
}

/// Informational only. Reaching a threshold changes no resource and stops no spending.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BudgetEvaluation {
    pub schema: String,
    pub id: Uuid,
    pub budget_id: String,
    pub budget_version: i32,
    pub budget_digest: String,
    pub scope: BudgetScope,
    /// The only team whose costs are included, or `None` when the result spans teams.
    pub team: Option<String>,
    pub from: String,
    pub to: String,
    pub currency: String,
    pub basis: String,
    pub amount: String,
    pub allocated_cost: String,
    pub remaining: String,
    pub utilization_basis_points: Option<i64>,
    pub thresholds: Vec<u32>,
    pub reached_threshold: Option<u32>,
    pub state: String,
    pub allocation_runs: Vec<Uuid>,
    /// Months without an allocation run. Their costs are unknown, not zero.
    pub missing_periods: Vec<String>,
    pub source_class: SourceClass,
    pub input_digest: String,
    pub evaluated_at_ms: i64,
}

/// Evaluates every budget against the latest allocation runs. Unchanged inputs return the stored
/// evaluation.
pub async fn evaluate_budgets(
    store: &impl FinOpsStore,
    budgets: &Budgets,
    correlation_id: Uuid,
) -> Result<Vec<BudgetEvaluation>, FinOpsFailure> {
    let mut tx = store.begin_finops().await?;
    let mut results = Vec::new();
    for definition in &budgets.0 {
        let version = definition.file.version;
        match tx.budget_digest(&definition.id, version).await? {
            Some(stored) if stored == definition.digest => {}
            Some(_) => return Err(FinOpsFailure::BudgetConflict),
            None => {
                let (digest, document) = (&definition.digest, &definition.document);
                tx.insert_budget(&definition.id, version, digest, document)
                    .await?;
            }
        }
        let evaluation = evaluate(&mut tx, definition).await?;
        if let Some(latest) = tx.latest_budget_evaluation(&definition.id).await?
            && latest.input_digest == evaluation.input_digest
        {
            results.push(latest);
            continue;
        }
        tx.insert_budget_evaluation(&evaluation).await?;
        let workload = match &evaluation.scope {
            BudgetScope::Workload(name) => Some(name.clone()),
            _ => None,
        };
        let evidence = finops_evidence(
            EvidenceKind::BudgetEvaluation,
            evaluation.id.to_string(),
            (workload, evaluation.team.clone()),
            evaluation.evaluated_at_ms,
            correlation_id,
            &json!({
                "evaluation_id": evaluation.id, "budget_id": evaluation.budget_id,
                "budget_digest": evaluation.budget_digest, "input_digest": evaluation.input_digest,
                "state": evaluation.state, "reached_threshold": evaluation.reached_threshold,
                "allocation_runs": evaluation.allocation_runs,
            }),
        )?;
        tx.record(&evidence).await?;
        results.push(evaluation);
    }
    tx.commit().await?;
    Ok(results)
}

async fn evaluate(
    tx: &mut impl FinOpsTransaction,
    definition: &Definition,
) -> Result<BudgetEvaluation, FinOpsFailure> {
    let mut cost = Amount::ZERO;
    let (mut runs, mut inputs, mut missing) = (Vec::new(), Vec::new(), Vec::new());
    let mut teams = Vec::new();
    for period in &definition.months {
        let group = CostGroup {
            period: *period,
            currency: definition.currency,
            basis: definition.basis,
        };
        let Some(run) = tx.latest_run(group).await? else {
            missing.push(period.to_string());
            continue;
        };
        for line in &run.lines {
            if definition.file.scope.includes(line) {
                cost = cost.checked_add(Amount::from_micros(line.amount_micros))?;
                if !teams.contains(&line.team) {
                    teams.push(line.team.clone());
                }
            }
        }
        runs.push(run.id);
        inputs.push(run.input_digest);
    }
    let team = match (&definition.file.scope, teams.as_slice()) {
        (BudgetScope::Team(team), _) => Some(team.clone()),
        (BudgetScope::Workload(_), [team]) => team.clone(),
        _ => None,
    };
    let result = definition.budget.evaluate(cost)?;
    let state = match result.reached {
        None => "below_thresholds",
        Some(percent) if percent < 100 => "threshold_reached",
        Some(_) => "budget_reached",
    };
    let file = &definition.file;
    Ok(BudgetEvaluation {
        schema: EVALUATION_SCHEMA.into(),
        id: Uuid::new_v4(),
        budget_id: definition.id.to_string(),
        budget_version: file.version,
        budget_digest: definition.digest.clone(),
        scope: file.scope.clone(),
        team,
        from: file.from.clone(),
        to: file.to.clone(),
        currency: file.currency.clone(),
        basis: file.basis.clone(),
        amount: definition.amount.to_string(),
        allocated_cost: cost.to_string(),
        remaining: result.remaining.to_string(),
        utilization_basis_points: result.utilization_basis_points,
        thresholds: file.thresholds.clone(),
        reached_threshold: result.reached,
        state: state.into(),
        allocation_runs: runs,
        input_digest: digest(&(EVALUATION_SCHEMA, &definition.digest, inputs, &missing))?,
        missing_periods: missing,
        source_class: SourceClass::SyntheticFixture,
        evaluated_at_ms: tx.now().await?,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    const FIXTURE: &[u8] = include_bytes!("../../../../examples/finops/budgets.v1.json");

    #[test]
    fn budget_configuration_is_validated_before_storage() {
        assert!(Budgets::parse(FIXTURE).is_ok());
        for (path, invalid) in [
            ("/schema", json!("platform.fabric/budgets/v2")),
            ("/budgets", json!([])),
            ("/budgets/0/id", json!("Bad Id")),
            ("/budgets/0/version", json!(0)),
            ("/budgets/0/scope", json!({"kind": "global", "value": "*"})),
            (
                "/budgets/0/scope",
                json!({"kind": "environment", "value": "staging"}),
            ),
            (
                "/budgets/0/scope",
                json!({"kind": "subscription", "value": Uuid::nil()}),
            ),
            ("/budgets/0/from", json!("2027-01")),
            ("/budgets/0/to", json!("2028-12")),
            ("/budgets/0/currency", json!("eur")),
            ("/budgets/0/basis", json!("billed")),
            ("/budgets/0/amount", json!("-1")),
            ("/budgets/0/amount", json!(100)),
            ("/budgets/0/amount", json!("1.0000001")),
            ("/budgets/0/thresholds", json!([100, 50])),
            ("/budgets/0/thresholds", json!([])),
        ] {
            let mut value: Value = serde_json::from_slice(FIXTURE).unwrap();
            *value.pointer_mut(path).unwrap() = invalid;
            let bytes = serde_json::to_vec(&value).unwrap();
            assert!(Budgets::parse(&bytes).is_err(), "{path}");
        }
    }
}
