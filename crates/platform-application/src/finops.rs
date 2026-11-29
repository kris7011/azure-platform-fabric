mod allocation;
mod budget;
mod import;

use std::future::Future;

use platform_domain::{
    Environment, Slug,
    finops::{Amount, BillingPeriod, CostAllocationId, CostBasis, Currency, Date, FinOpsError},
};
use serde::Serialize;
use thiserror::Error;
use uuid::Uuid;

pub use allocation::{
    AllocationPolicy, Attribution, Line, LineKind, OwnershipEvent, PlanScope, Run, allocate,
};
pub use budget::{BudgetEvaluation, BudgetFile, BudgetScope, Budgets, evaluate_budgets};
pub use import::{CostRecord, Dataset, ImportReport, MAX_DATASET_BYTES, import};

use crate::{
    evidence::{Evidence, EvidenceKind, EvidenceSource},
    planning::sha256,
};

#[derive(Debug, Error)]
pub enum FinOpsFailure {
    #[error("invalid FinOps document: {0}")]
    Document(&'static str),
    #[error("record {record}: {source}")]
    Record {
        record: usize,
        #[source]
        source: FinOpsError,
    },
    #[error("record {record}: {reason}")]
    Target { record: usize, reason: &'static str },
    #[error("dataset ID is already bound to different content")]
    DatasetConflict,
    #[error("a source record ID is already bound to different content")]
    RecordConflict,
    #[error("a budget ID and version are already bound to different content")]
    BudgetConflict,
    #[error(transparent)]
    Money(#[from] FinOpsError),
    #[error("allocated and unallocated lines do not equal the source total")]
    Conservation,
    #[error("stored evidence does not match its digest")]
    Evidence,
    #[error("FinOps storage failed")]
    Storage(#[source] Box<dyn std::error::Error + Send + Sync>),
}

impl FinOpsFailure {
    pub fn storage(error: impl std::error::Error + Send + Sync + 'static) -> Self {
        Self::Storage(Box::new(error))
    }
}

pub(crate) fn digest(value: &impl Serialize) -> Result<String, FinOpsFailure> {
    let bytes = serde_json::to_vec(value).map_err(FinOpsFailure::storage)?;
    Ok(sha256(&bytes))
}

/// Evidence from a local administrative command. It has no authenticated principal.
pub(crate) fn finops_evidence(
    kind: EvidenceKind,
    source_id: String,
    (workload, team): (Option<String>, Option<String>),
    occurred_at_ms: i64,
    correlation_id: Uuid,
    content: &impl Serialize,
) -> Result<Evidence, FinOpsFailure> {
    let source = EvidenceSource {
        kind,
        source_id,
        workload,
        team,
        stream_version: None,
        actor: None,
        occurred_at_ms,
        correlation_id: Some(correlation_id),
    };
    Evidence::seal(source, content).map_err(FinOpsFailure::storage)
}

/// Costs are only ever summed inside one group.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct CostGroup {
    pub period: BillingPeriod,
    pub currency: Currency,
    pub basis: CostBasis,
}

pub trait FinOpsStore: Send + Sync {
    type Transaction: FinOpsTransaction;
    /// Serializes FinOps administration with one transaction-scoped lock.
    fn begin_finops(&self)
    -> impl Future<Output = Result<Self::Transaction, FinOpsFailure>> + Send;
}

pub trait FinOpsTransaction: Send {
    fn now(&mut self) -> impl Future<Output = Result<i64, FinOpsFailure>> + Send;
    fn dataset_digest(
        &mut self,
        id: &Slug,
    ) -> impl Future<Output = Result<Option<String>, FinOpsFailure>> + Send;
    /// Returns the number of inserted records. Identical records from another dataset are skipped.
    fn insert_dataset(
        &mut self,
        dataset: &Dataset,
    ) -> impl Future<Output = Result<usize, FinOpsFailure>> + Send;
    fn groups(
        &mut self,
        period: BillingPeriod,
    ) -> impl Future<Output = Result<Vec<CostGroup>, FinOpsFailure>> + Send;
    fn cost_records(
        &mut self,
        group: CostGroup,
    ) -> impl Future<Output = Result<Vec<CostRecord>, FinOpsFailure>> + Send;
    fn ownership(
        &mut self,
        workload: &Slug,
    ) -> impl Future<Output = Result<Vec<OwnershipEvent>, FinOpsFailure>> + Send;
    fn plan_scopes(
        &mut self,
        workload: &Slug,
    ) -> impl Future<Output = Result<Vec<PlanScope>, FinOpsFailure>> + Send;
    fn latest_run(
        &mut self,
        group: CostGroup,
    ) -> impl Future<Output = Result<Option<Run>, FinOpsFailure>> + Send;
    fn insert_run(&mut self, run: &Run) -> impl Future<Output = Result<(), FinOpsFailure>> + Send;
    fn budget_digest(
        &mut self,
        id: &Slug,
        version: i32,
    ) -> impl Future<Output = Result<Option<String>, FinOpsFailure>> + Send;
    fn insert_budget(
        &mut self,
        id: &Slug,
        version: i32,
        digest: &str,
        document: &str,
    ) -> impl Future<Output = Result<(), FinOpsFailure>> + Send;
    fn latest_budget_evaluation(
        &mut self,
        id: &Slug,
    ) -> impl Future<Output = Result<Option<BudgetEvaluation>, FinOpsFailure>> + Send;
    fn insert_budget_evaluation(
        &mut self,
        evaluation: &BudgetEvaluation,
    ) -> impl Future<Output = Result<(), FinOpsFailure>> + Send;
    fn record(
        &mut self,
        evidence: &Evidence,
    ) -> impl Future<Output = Result<(), FinOpsFailure>> + Send;
    fn commit(self) -> impl Future<Output = Result<(), FinOpsFailure>> + Send;
}

#[derive(Serialize)]
pub struct CostSummary {
    pub run_id: Uuid,
    pub input_digest: String,
    pub currency: String,
    pub basis: String,
    pub workload: Option<String>,
    pub team: Option<String>,
    pub environment: Option<String>,
    pub kind: String,
    pub amount: String,
    pub source_class: &'static str,
}

/// Reads the latest allocation run of each group. `teams` limits rows to their historical owner and
/// `None` is reserved for auditors.
pub struct CostQuery<'a> {
    pub period: BillingPeriod,
    pub workload: Option<&'a str>,
    pub teams: Option<&'a [String]>,
    pub after: i64,
    pub limit: i64,
}

pub enum BudgetQuery<'a> {
    Workload(&'a str, &'a [String]),
    Team(&'a str),
    All,
}

#[derive(Serialize)]
pub struct BudgetEntry {
    pub sequence: i64,
    pub evaluation: BudgetEvaluation,
}

pub trait FinOpsReader: Send + Sync {
    fn cost_summary(
        &self,
        query: CostQuery<'_>,
    ) -> impl Future<Output = Result<Vec<CostSummary>, FinOpsFailure>> + Send;
    fn budget_evaluations(
        &self,
        query: BudgetQuery<'_>,
        after: i64,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<BudgetEntry>, FinOpsFailure>> + Send;
}

fn slug(value: String, reason: &'static str) -> Result<Slug, FinOpsFailure> {
    Slug::parse(value).map_err(|_| FinOpsFailure::Document(reason))
}

/// The landing zone environment a manifest environment deploys to.
fn landing_zone(environment: Environment) -> &'static str {
    match environment {
        Environment::Development => "development",
        Environment::Staging => "sandbox",
        Environment::Production => "production",
    }
}
