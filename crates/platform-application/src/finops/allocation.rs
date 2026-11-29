use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::json;

use super::*;

const POLICY_SCHEMA: &str = "platform.fabric/allocation-policy/v1";
const RUN_SCHEMA: &str = "platform.fabric/cost-allocation/v1";

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Attribution {
    Direct(CostAllocationId),
    Shared(Slug),
    Untagged,
}

impl Attribution {
    pub fn columns(&self) -> (Option<String>, Option<String>) {
        match self {
            Self::Direct(id) => (Some(id.to_string()), None),
            Self::Shared(pool) => (None, Some(pool.to_string())),
            Self::Untagged => (None, None),
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PolicyFile {
    schema: String,
    version: i32,
    pools: Vec<PoolFile>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PoolFile {
    id: String,
    method: Method,
    targets: Vec<TargetFile>,
}

#[derive(Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Method {
    Equal,
    Weighted,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TargetFile {
    workload: String,
    weight: Option<u32>,
}

/// Explicitly eligible workloads and weights for each shared cost pool.
pub struct AllocationPolicy {
    digest: String,
    version: i32,
    pools: BTreeMap<String, Vec<(Slug, u32)>>,
}

impl AllocationPolicy {
    pub fn parse(bytes: &[u8]) -> Result<Self, FinOpsFailure> {
        const INVALID: FinOpsFailure = FinOpsFailure::Document("invalid allocation policy");
        let mut file: PolicyFile = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
        if file.schema != POLICY_SCHEMA || file.version < 1 || file.pools.len() > 50 {
            return Err(INVALID);
        }
        // A fixed target order makes tie-breaking independent of the file's layout.
        file.pools.sort_by(|a, b| a.id.cmp(&b.id));
        let mut pools = BTreeMap::new();
        for pool in &mut file.pools {
            pool.targets.sort_by(|a, b| a.workload.cmp(&b.workload));
            let mut targets = Vec::new();
            for target in &pool.targets {
                let weight = match (&pool.method, target.weight) {
                    (Method::Equal, None) => 1,
                    (Method::Weighted, Some(weight @ 1..=1_000_000)) => weight,
                    _ => return Err(INVALID),
                };
                let workload = slug(target.workload.clone(), "invalid shared cost target")?;
                if targets.iter().any(|(existing, _)| *existing == workload) {
                    return Err(INVALID);
                }
                targets.push((workload, weight));
            }
            let id = slug(pool.id.clone(), "invalid shared cost pool")?.to_string();
            if targets.is_empty() || targets.len() > 200 || pools.insert(id, targets).is_some() {
                return Err(INVALID);
            }
        }
        Ok(Self {
            digest: digest(&(POLICY_SCHEMA, &file))?,
            version: file.version,
            pools,
        })
    }
}

/// One immutable workload event as ownership evidence.
#[derive(Clone, Debug)]
pub struct OwnershipEvent {
    pub event_id: Uuid,
    pub at_ms: i64,
    pub owner: Slug,
    pub environment: Option<Environment>,
}

/// The exact deployment scope and allocation tag recorded in a sealed plan.
#[derive(Clone, Debug)]
pub struct PlanScope {
    pub scope: String,
    pub cost_allocation: Option<String>,
    pub created_at_ms: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LineKind {
    Direct,
    Shared,
    Unallocated,
}

impl LineKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Shared => "shared",
            Self::Unallocated => "unallocated",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [Self::Direct, Self::Shared, Self::Unallocated]
            .into_iter()
            .find(|kind| kind.as_str() == value)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Line {
    pub record_id: String,
    pub kind: LineKind,
    pub workload: Option<String>,
    pub team: Option<String>,
    pub environment: Option<String>,
    pub subscription_id: Uuid,
    pub amount_micros: i64,
    /// The event that proves ownership for the usage period.
    pub ownership_event_id: Option<Uuid>,
    pub reason: String,
}

#[derive(Clone, Debug)]
pub struct Run {
    pub id: Uuid,
    pub group: CostGroup,
    pub policy_digest: String,
    pub policy_version: i32,
    pub input_digest: String,
    pub created_at_ms: i64,
    pub source_total: Amount,
    pub allocated_total: Amount,
    pub unallocated_total: Amount,
    pub lines: Vec<Line>,
}

/// Returns the owner in force for the whole half-open period. The current owner field is never
/// consulted, and several owners or an unknown event time leave the cost unresolved.
fn owner_during(
    history: &[OwnershipEvent],
    start: Date,
    end: Date,
) -> Result<&OwnershipEvent, &'static str> {
    let (start, end) = (start.unix_ms(), end.unix_ms());
    let before = history.iter().rev().find(|event| event.at_ms <= start);
    let during = history
        .iter()
        .filter(|event| event.at_ms > start && event.at_ms < end);
    let mut relevant = before.into_iter().chain(during);
    let first = relevant.next().ok_or("no_ownership_evidence")?;
    // Migrated Phase 1 registrations carry zero because their time was never recorded.
    if first.at_ms == 0 {
        return Err("ownership_time_unknown");
    }
    relevant.try_fold(first, |current, event| {
        if event.owner == current.owner {
            Ok(event)
        } else {
            Err("ownership_changed_in_period")
        }
    })
}

struct Evidence<'a, T> {
    tx: &'a mut T,
    ownership: BTreeMap<String, Vec<OwnershipEvent>>,
    scopes: BTreeMap<String, Vec<PlanScope>>,
}

impl<T: FinOpsTransaction> Evidence<'_, T> {
    async fn load(&mut self, workload: &Slug) -> Result<(), FinOpsFailure> {
        if !self.ownership.contains_key(workload.as_str()) {
            let history = self.tx.ownership(workload).await?;
            let scopes = self.tx.plan_scopes(workload).await?;
            self.ownership.insert(workload.to_string(), history);
            self.scopes.insert(workload.to_string(), scopes);
        }
        Ok(())
    }

    fn owner(&self, workload: &Slug, record: &CostRecord) -> Result<&OwnershipEvent, &'static str> {
        let history = &self.ownership[workload.as_str()];
        owner_during(history, record.usage_start, record.usage_end)
    }

    fn direct(
        &self,
        id: &CostAllocationId,
        record: &CostRecord,
    ) -> Result<&OwnershipEvent, &'static str> {
        let event = self.owner(&id.workload, record)?;
        if event.owner != id.team {
            return Err("tag_team_does_not_match_history");
        }
        let (scope, tag) = (record.scope(), id.to_string());
        let planned = self.scopes[id.workload.as_str()].iter().any(|plan| {
            plan.scope.eq_ignore_ascii_case(&scope)
                && plan.cost_allocation.as_deref() == Some(&tag)
                && plan.created_at_ms < record.usage_end.unix_ms()
        });
        if planned {
            Ok(event)
        } else {
            Err("no_plan_evidence_for_resource")
        }
    }
}

fn unallocated(record: &CostRecord, amount: Amount, reason: &str) -> Line {
    Line {
        record_id: record.record_id.to_string(),
        kind: LineKind::Unallocated,
        workload: None,
        team: None,
        environment: Some(record.environment.clone()),
        subscription_id: record.subscription_id,
        amount_micros: amount.micros(),
        ownership_event_id: None,
        reason: reason.into(),
    }
}

/// Allocates every group of one billing month. Unchanged inputs return the existing latest run.
pub async fn allocate(
    store: &impl FinOpsStore,
    period: BillingPeriod,
    policy: &AllocationPolicy,
    correlation_id: Uuid,
) -> Result<Vec<(Run, bool)>, FinOpsFailure> {
    let mut tx = store.begin_finops().await?;
    let mut runs = Vec::new();
    for group in tx.groups(period).await? {
        let records = tx.cost_records(group).await?;
        let lines = allocate_lines(&mut tx, &records, policy).await?;
        let run = seal(group, policy, &records, lines, tx.now().await?)?;
        if let Some(latest) = tx.latest_run(group).await?
            && latest.input_digest == run.input_digest
        {
            runs.push((latest, true));
            continue;
        }
        tx.insert_run(&run).await?;
        record_run(&mut tx, &run, correlation_id).await?;
        runs.push((run, false));
    }
    tx.commit().await?;
    Ok(runs)
}

async fn allocate_lines<T: FinOpsTransaction>(
    tx: &mut T,
    records: &[CostRecord],
    policy: &AllocationPolicy,
) -> Result<Vec<Line>, FinOpsFailure> {
    let mut evidence = Evidence {
        tx,
        ownership: BTreeMap::new(),
        scopes: BTreeMap::new(),
    };
    let mut lines = Vec::new();
    for record in records {
        match &record.attribution {
            Attribution::Untagged => lines.push(unallocated(record, record.amount, "untagged")),
            Attribution::Direct(id) => {
                evidence.load(&id.workload).await?;
                lines.push(match evidence.direct(id, record) {
                    Ok(event) => Line {
                        kind: LineKind::Direct,
                        workload: Some(id.workload.to_string()),
                        team: Some(event.owner.to_string()),
                        ownership_event_id: Some(event.event_id),
                        ..unallocated(record, record.amount, "tag_history_and_plan_agree")
                    },
                    Err(reason) => unallocated(record, record.amount, reason),
                });
            }
            Attribution::Shared(pool) => {
                let Some(targets) = policy.pools.get(pool.as_str()) else {
                    lines.push(unallocated(record, record.amount, "unknown_shared_pool"));
                    continue;
                };
                let weights = targets
                    .iter()
                    .map(|(_, weight)| *weight)
                    .collect::<Vec<_>>();
                let shares = record.amount.split(&weights)?;
                for ((workload, weight), share) in targets.iter().zip(shares) {
                    evidence.load(workload).await?;
                    // An unresolved target keeps its share visible instead of moving it to others.
                    lines.push(match evidence.owner(workload, record) {
                        Ok(event) => Line {
                            kind: LineKind::Shared,
                            workload: Some(workload.to_string()),
                            team: Some(event.owner.to_string()),
                            environment: event.environment.map(|env| landing_zone(env).into()),
                            ownership_event_id: Some(event.event_id),
                            ..unallocated(record, share, &format!("pool_{pool}_weight_{weight}"))
                        },
                        Err(reason) => {
                            unallocated(record, share, &format!("shared_target_{reason}"))
                        }
                    });
                }
            }
        }
    }
    Ok(lines)
}

fn seal(
    group: CostGroup,
    policy: &AllocationPolicy,
    records: &[CostRecord],
    lines: Vec<Line>,
    created_at_ms: i64,
) -> Result<Run, FinOpsFailure> {
    let total = |unallocated: bool| {
        let selected = lines
            .iter()
            .filter(|line| (line.kind == LineKind::Unallocated) == unallocated);
        Amount::sum(selected.map(|line| Amount::from_micros(line.amount_micros)))
    };
    let source_total = Amount::sum(records.iter().map(|record| record.amount))?;
    let (allocated_total, unallocated_total) = (total(false)?, total(true)?);
    if allocated_total.checked_add(unallocated_total)? != source_total {
        return Err(FinOpsFailure::Conservation);
    }
    let inputs = records
        .iter()
        .map(|record| record.record_digest.as_str())
        .collect::<Vec<_>>();
    let input_digest = digest(&(
        RUN_SCHEMA,
        group.period.to_string(),
        group.currency.as_str(),
        group.basis.as_str(),
        &policy.digest,
        inputs,
        &lines,
    ))?;
    Ok(Run {
        id: Uuid::new_v4(),
        group,
        policy_digest: policy.digest.clone(),
        policy_version: policy.version,
        input_digest,
        created_at_ms,
        source_total,
        allocated_total,
        unallocated_total,
        lines,
    })
}

async fn record_run(
    tx: &mut impl FinOpsTransaction,
    run: &Run,
    correlation_id: Uuid,
) -> Result<(), FinOpsFailure> {
    let evidence = finops_evidence(
        EvidenceKind::CostAllocationRun,
        run.id.to_string(),
        (None, None),
        run.created_at_ms,
        correlation_id,
        &json!({
            "run_id": run.id, "input_digest": run.input_digest, "policy_digest": run.policy_digest,
            "billing_period": run.group.period.to_string(),
            "currency": run.group.currency.as_str(), "basis": run.group.basis.as_str(),
            "source_total": run.source_total.to_string(),
            "allocated_total": run.allocated_total.to_string(),
            "unallocated_total": run.unallocated_total.to_string(),
        }),
    )?;
    tx.record(&evidence).await?;
    let mut totals = BTreeMap::new();
    for line in &run.lines {
        if let (Some(workload), Some(team)) = (&line.workload, &line.team) {
            let total = totals.entry((workload, team)).or_insert(Amount::ZERO);
            *total = total.checked_add(Amount::from_micros(line.amount_micros))?;
        }
    }
    for ((workload, team), total) in totals {
        let evidence = finops_evidence(
            EvidenceKind::CostAllocation,
            format!("{}/{workload}/{team}", run.id),
            (Some(workload.clone()), Some(team.clone())),
            run.created_at_ms,
            correlation_id,
            &json!({
                "run_id": run.id, "input_digest": run.input_digest,
                "billing_period": run.group.period.to_string(),
                "currency": run.group.currency.as_str(), "basis": run.group.basis.as_str(),
                "amount": total.to_string(),
            }),
        )?;
        tx.record(&evidence).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(at_ms: i64, owner: &str) -> OwnershipEvent {
        OwnershipEvent {
            event_id: Uuid::from_u128(u128::from(at_ms.unsigned_abs())),
            at_ms,
            owner: Slug::parse(owner.into()).unwrap(),
            environment: Some(Environment::Development),
        }
    }

    #[test]
    fn ownership_is_resolved_for_the_usage_period_not_the_present() {
        let (start, end): (Date, Date) =
            ("2026-03-10".parse().unwrap(), "2026-03-11".parse().unwrap());
        let day = 86_400_000;
        let before = event(start.unix_ms() - day, "team-a");
        let during = event(start.unix_ms() + 1, "team-a");
        let transferred = event(start.unix_ms() + 2, "team-b");
        let after = event(end.unix_ms(), "team-b");
        let owner = |history: &[OwnershipEvent]| {
            owner_during(history, start, end).map(|event| event.owner.to_string())
        };
        assert_eq!(owner(std::slice::from_ref(&before)), Ok("team-a".into()));
        // A later transfer does not rewrite who owned the earlier usage.
        assert_eq!(owner(&[before.clone(), after.clone()]), Ok("team-a".into()));
        assert_eq!(owner(std::slice::from_ref(&during)), Ok("team-a".into()));
        assert_eq!(
            owner(&[before.clone(), transferred.clone()]),
            Err("ownership_changed_in_period")
        );
        assert_eq!(
            owner(&[before, transferred, event(start.unix_ms() + 3, "team-a")]),
            Err("ownership_changed_in_period")
        );
        assert_eq!(owner(&[after]), Err("no_ownership_evidence"));
        assert_eq!(owner(&[]), Err("no_ownership_evidence"));
        assert_eq!(owner(&[event(0, "team-a")]), Err("ownership_time_unknown"));
    }

    #[test]
    fn allocation_policies_are_explicit_and_layout_independent() {
        let policy = |text: &str| AllocationPolicy::parse(text.as_bytes());
        let valid = r#"{"schema":"platform.fabric/allocation-policy/v1","version":1,"pools":[
            {"id":"hub","method":"weighted","targets":[{"workload":"b","weight":2},{"workload":"a","weight":1}]},
            {"id":"dns","method":"equal","targets":[{"workload":"a"}]}]}"#;
        let reordered = r#"{"version":1,"schema":"platform.fabric/allocation-policy/v1","pools":[
            {"id":"dns","method":"equal","targets":[{"workload":"a"}]},
            {"id":"hub","method":"weighted","targets":[{"workload":"a","weight":1},{"workload":"b","weight":2}]}]}"#;
        let parsed = policy(valid).unwrap();
        assert_eq!(parsed.digest, policy(reordered).unwrap().digest);
        assert_eq!(parsed.pools["hub"][0].0.as_str(), "a");
        for (from, to) in [
            ("v1", "v2"),
            (r#""version":1"#, r#""version":0"#),
            (r#""weight":2"#, r#""weight":0"#),
            (r#","weight":2"#, ""),
            (r#""equal""#, r#""weighted""#),
            (r#""workload":"b""#, r#""workload":"a""#),
            (r#""workload":"b""#, r#""workload":"*""#),
            (r#"[{"workload":"a"}]"#, "[]"),
            (r#""id":"dns""#, r#""id":"hub""#),
        ] {
            assert!(policy(&valid.replacen(from, to, 1)).is_err(), "{from}");
        }
    }
}
