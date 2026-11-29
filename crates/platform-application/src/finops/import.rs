use platform_domain::finops::{BillingPeriod, ChargeCategory};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::*;
use crate::planning::Targets;

pub const MAX_DATASET_BYTES: u64 = 4 * 1024 * 1024;
const MAX_RECORDS: usize = 5_000;
const SCHEMA: &str = "platform.fabric/synthetic-costs/v1";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DatasetFile {
    schema: String,
    dataset_id: String,
    provenance: String,
    basis: String,
    records: Vec<RecordFile>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordFile {
    record_id: String,
    usage_start: String,
    usage_end: String,
    billing_period: String,
    tenant_id: Uuid,
    subscription_id: Uuid,
    environment: String,
    resource_group: String,
    resource_id: String,
    service_category: ServiceCategory,
    charge_category: ChargeName,
    currency: String,
    /// A string keeps JSON parsers from rounding the amount.
    amount: String,
    allocation_tag: Option<String>,
    shared_pool: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
enum ServiceCategory {
    Storage,
    PrivateEndpoint,
    Networking,
    Compute,
    Other,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
enum ChargeName {
    Usage,
    Credit,
    Adjustment,
}

/// A validated record. Every monetary field is exact and typed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CostRecord {
    pub record_id: Slug,
    pub record_digest: String,
    pub usage_start: Date,
    pub usage_end: Date,
    pub group: CostGroup,
    pub tenant_id: Uuid,
    pub subscription_id: Uuid,
    pub environment: String,
    pub resource_group: String,
    pub resource_id: String,
    pub service_category: String,
    pub charge_category: String,
    pub amount: Amount,
    pub attribution: Attribution,
}

#[derive(Clone, Debug)]
pub struct Dataset {
    pub id: Slug,
    pub digest: String,
    pub basis: CostBasis,
    pub records: Vec<CostRecord>,
}

fn name(value: &impl Serialize) -> Result<String, FinOpsFailure> {
    match serde_json::to_value(value).map_err(FinOpsFailure::storage)? {
        serde_json::Value::String(name) => Ok(name),
        _ => Err(FinOpsFailure::Document("invalid category")),
    }
}

impl Dataset {
    pub fn parse(bytes: &[u8], targets: &Targets) -> Result<Self, FinOpsFailure> {
        let file: DatasetFile = serde_json::from_slice(bytes)
            .map_err(|_| FinOpsFailure::Document("invalid cost dataset JSON or field"))?;
        if file.schema != SCHEMA {
            return Err(FinOpsFailure::Document("unsupported dataset schema"));
        }
        if file.provenance != "synthetic_fixture" {
            return Err(FinOpsFailure::Document(
                "only synthetic_fixture provenance can be imported",
            ));
        }
        if file.records.is_empty() || file.records.len() > MAX_RECORDS {
            return Err(FinOpsFailure::Document("unsupported dataset size"));
        }
        let id = slug(file.dataset_id, "invalid dataset ID")?;
        let basis: CostBasis = file.basis.parse()?;
        let mut records = file
            .records
            .into_iter()
            .enumerate()
            .map(|(index, record)| record.validate(index + 1, basis, targets))
            .collect::<Result<Vec<_>, _>>()?;
        records.sort_by(|a, b| a.record_id.as_str().cmp(b.record_id.as_str()));
        if records
            .windows(2)
            .any(|pair| pair[0].record_id == pair[1].record_id)
        {
            return Err(FinOpsFailure::Document("duplicate record ID in dataset"));
        }
        let digests = records
            .iter()
            .map(|record| record.record_digest.as_str())
            .collect::<Vec<_>>();
        Ok(Self {
            digest: digest(&(SCHEMA, id.as_str(), basis.as_str(), digests))?,
            id,
            basis,
            records,
        })
    }
}

impl RecordFile {
    fn validate(
        self,
        record: usize,
        basis: CostBasis,
        targets: &Targets,
    ) -> Result<CostRecord, FinOpsFailure> {
        let invalid = |source| FinOpsFailure::Record { record, source };
        let target = |reason| FinOpsFailure::Target { record, reason };
        let record_id = Slug::parse(self.record_id).map_err(|_| target("invalid record ID"))?;
        let period: BillingPeriod = self.billing_period.parse().map_err(invalid)?;
        let usage_start: Date = self.usage_start.parse().map_err(invalid)?;
        let usage_end: Date = self.usage_end.parse().map_err(invalid)?;
        period.contains(usage_start, usage_end).map_err(invalid)?;
        let currency: Currency = self.currency.parse().map_err(invalid)?;
        let amount: Amount = self.amount.parse().map_err(invalid)?;
        let charge = match self.charge_category {
            ChargeName::Usage => ChargeCategory::Usage,
            ChargeName::Credit => ChargeCategory::Credit,
            ChargeName::Adjustment => ChargeCategory::Adjustment,
        };
        charge.check(amount).map_err(invalid)?;
        if self.tenant_id != targets.tenant_id() {
            return Err(target("unknown tenant"));
        }
        match targets.environment_of(self.subscription_id) {
            None => return Err(target("unknown subscription")),
            Some(environment) if environment != self.environment => {
                return Err(target("environment does not match the subscription"));
            }
            Some(_) => {}
        }
        let safe = |value: &str| {
            !value.is_empty()
                && value.len() <= 512
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_./()".contains(&b))
        };
        let scope = format!(
            "/subscriptions/{}/resourceGroups/{}/providers/",
            self.subscription_id, self.resource_group
        );
        if !safe(&self.resource_group)
            || self.resource_group.contains('/')
            || !safe(&self.resource_id)
            || !self.resource_id.starts_with(&scope)
        {
            return Err(target("resource does not belong to its resource group"));
        }
        let attribution = match (self.allocation_tag, self.shared_pool) {
            (Some(tag), None) => Attribution::Direct(tag.parse().map_err(invalid)?),
            (None, Some(pool)) => Attribution::Shared(
                Slug::parse(pool).map_err(|_| target("invalid shared cost pool"))?,
            ),
            (None, None) => Attribution::Untagged,
            (Some(_), Some(_)) => return Err(target("a record is either direct or shared")),
        };
        let group = CostGroup {
            period,
            currency,
            basis,
        };
        let mut result = CostRecord {
            record_id,
            record_digest: String::new(),
            usage_start,
            usage_end,
            group,
            tenant_id: self.tenant_id,
            subscription_id: self.subscription_id,
            environment: self.environment,
            resource_group: self.resource_group,
            resource_id: self.resource_id,
            service_category: name(&self.service_category)?,
            charge_category: name(&self.charge_category)?,
            amount,
            attribution,
        };
        result.record_digest = result.digest()?;
        Ok(result)
    }
}

impl CostRecord {
    pub fn scope(&self) -> String {
        format!(
            "/subscriptions/{}/resourceGroups/{}",
            self.subscription_id, self.resource_group
        )
    }

    pub fn digest(&self) -> Result<String, FinOpsFailure> {
        digest(&(
            SCHEMA,
            self.record_id.as_str(),
            (self.usage_start.to_string(), self.usage_end.to_string()),
            self.group.period.to_string(),
            self.group.currency.as_str(),
            self.group.basis.as_str(),
            (self.tenant_id, self.subscription_id),
            (&self.environment, &self.resource_group, &self.resource_id),
            (&self.service_category, &self.charge_category),
            self.amount.micros(),
            self.attribution.columns(),
        ))
    }
}

#[derive(Debug, Serialize, Eq, PartialEq)]
pub struct ImportReport {
    pub dataset_id: String,
    pub dataset_digest: String,
    pub records: usize,
    pub inserted: usize,
    pub replayed: bool,
}

/// All records, the dataset row and its evidence commit together or not at all.
pub async fn import(
    store: &impl FinOpsStore,
    dataset: &Dataset,
    correlation_id: Uuid,
) -> Result<ImportReport, FinOpsFailure> {
    let mut tx = store.begin_finops().await?;
    let mut report = ImportReport {
        dataset_id: dataset.id.to_string(),
        dataset_digest: dataset.digest.clone(),
        records: dataset.records.len(),
        inserted: 0,
        replayed: true,
    };
    match tx.dataset_digest(&dataset.id).await? {
        Some(stored) if stored == dataset.digest => return Ok(report),
        Some(_) => return Err(FinOpsFailure::DatasetConflict),
        None => report.replayed = false,
    }
    report.inserted = tx.insert_dataset(dataset).await?;
    let now = tx.now().await?;
    let evidence = finops_evidence(
        EvidenceKind::CostDatasetImported,
        dataset.id.to_string(),
        (None, None),
        now,
        correlation_id,
        &json!({
            "dataset_digest": dataset.digest, "records": report.records, "inserted": report.inserted,
            "basis": dataset.basis.as_str(), "provenance": "synthetic_fixture",
        }),
    )?;
    tx.record(&evidence).await?;
    tx.commit().await?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    const TARGETS: &[u8] = include_bytes!("../../../../infra/azure/targets.example.json");
    const FIXTURE: &[u8] = include_bytes!("../../../../examples/finops/synthetic-costs.v1.json");

    fn parse(value: &Value) -> Result<Dataset, FinOpsFailure> {
        let targets = serde_json::from_slice(TARGETS).unwrap();
        Dataset::parse(&serde_json::to_vec(value).unwrap(), &targets)
    }

    fn fixture() -> Value {
        serde_json::from_slice(FIXTURE).unwrap()
    }

    #[test]
    fn versioned_fixture_is_valid_and_its_digest_ignores_record_order() {
        let dataset = parse(&fixture()).unwrap();
        assert_eq!(dataset.basis, CostBasis::Estimated);
        let mut reversed = fixture();
        reversed["records"].as_array_mut().unwrap().reverse();
        assert_eq!(parse(&reversed).unwrap().digest, dataset.digest);
        let mut changed = fixture();
        changed["records"][0]["amount"] = json!("0.000001");
        assert_ne!(parse(&changed).unwrap().digest, dataset.digest);
        let has = |text: &str| {
            let contains = |record: &CostRecord| record.service_category == text;
            dataset.records.iter().any(contains)
        };
        assert!(has("storage") && has("private_endpoint") && has("networking"));
        let untagged = |r: &CostRecord| r.attribution == Attribution::Untagged;
        assert!(dataset.records.iter().any(untagged));
    }

    #[test]
    fn import_validation_rejects_untrusted_or_inconsistent_records() {
        for (path, invalid) in [
            ("/schema", json!("platform.fabric/synthetic-costs/v2")),
            ("/provenance", json!("provider_observed")),
            ("/dataset_id", json!("Not A Slug")),
            ("/basis", json!("billed")),
            ("/records", json!([])),
            ("/records/0/record_id", json!("")),
            ("/records/0/currency", json!("XXX")),
            ("/records/0/amount", json!(12.5)),
            ("/records/0/amount", json!("1.0000001")),
            ("/records/0/amount", json!("1000000000.1")),
            ("/records/0/amount", json!("-1")),
            ("/records/0/charge_category", json!("credit")),
            ("/records/0/service_category", json!("unknown")),
            ("/records/0/usage_end", json!("2026-13-01")),
            ("/records/0/usage_start", json!("2020-01-01")),
            ("/records/0/billing_period", json!("2020-01")),
            ("/records/0/tenant_id", json!(Uuid::new_v4())),
            ("/records/0/subscription_id", json!(Uuid::new_v4())),
            ("/records/0/environment", json!("production")),
            ("/records/0/resource_group", json!("other-group")),
            ("/records/0/resource_id", json!("/subscriptions/x")),
            ("/records/0/allocation_tag", json!("not-an-allocation-id")),
        ] {
            let mut value = fixture();
            *value.pointer_mut(path).unwrap() = invalid;
            assert!(parse(&value).is_err(), "{path}");
        }
        let mut both = fixture();
        both["records"][0]["shared_pool"] = json!("hub-networking");
        assert!(parse(&both).is_err());
        let mut unknown = fixture();
        unknown["records"][0]["price"] = json!("1");
        assert!(parse(&unknown).is_err());
        let mut duplicate = fixture();
        let first = duplicate["records"][0].clone();
        duplicate["records"].as_array_mut().unwrap().push(first);
        assert!(parse(&duplicate).is_err());
        let mut large = fixture();
        let first = large["records"][0].clone();
        large["records"] = json!(vec![first; MAX_RECORDS + 1]);
        assert!(parse(&large).is_err());
    }
}
