use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    evidence::EvidenceKind,
    planning::{PlanError, sha256},
};

const MAPPING: &str = include_str!("compliance/iso27001-2022.v2.json");
const REPORT_SCHEMA: &str = "platform.fabric/control-report/v1";

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
enum ImplementationStatus {
    Partial,
    Planned,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Control {
    reference: String,
    objective: String,
    scope: String,
    owner: String,
    expected_evidence: Vec<EvidenceKind>,
    repository_artifacts: Vec<String>,
    collection_method: String,
    collection_frequency: String,
    retention: String,
    reviewer: String,
    known_gaps: Vec<String>,
    implementation_status: ImplementationStatus,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Mapping {
    schema: String,
    version: u32,
    framework: String,
    statement: String,
    controls: Vec<Control>,
}

#[derive(Serialize)]
struct Observed {
    kind: EvidenceKind,
    source_class: crate::evidence::SourceClass,
    records: i64,
    first_at_ms: Option<i64>,
    last_at_ms: Option<i64>,
}

/// Availability counts records. It never states that a control is satisfied.
#[derive(Clone, Copy, Debug, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Availability {
    Available,
    Partial,
    Missing,
    NotCollected,
}

#[derive(Serialize)]
struct ControlEvidence {
    #[serde(flatten)]
    control: Control,
    evidence_availability: Availability,
    observed_evidence: Vec<Observed>,
}

#[derive(Serialize)]
pub struct ControlReport {
    schema: &'static str,
    mapping_schema: String,
    mapping_version: u32,
    mapping_digest: String,
    framework: String,
    statement: String,
    through_sequence: i64,
    controls: Vec<ControlEvidence>,
}

/// Counts, first and last occurrence per evidence kind at one registry cut.
pub type Inventory = BTreeMap<String, (i64, i64, i64)>;

impl ControlReport {
    /// The same mapping and registry cut always produce the same report.
    pub fn build(inventory: &Inventory, through_sequence: i64) -> Result<Self, PlanError> {
        let mapping: Mapping = serde_json::from_str(MAPPING).map_err(PlanError::storage)?;
        let controls = mapping
            .controls
            .into_iter()
            .map(|control| {
                let observed = control
                    .expected_evidence
                    .iter()
                    .map(|kind| {
                        let entry = inventory.get(kind.as_str());
                        Observed {
                            kind: *kind,
                            source_class: kind.source_class(),
                            records: entry.map_or(0, |(count, ..)| *count),
                            first_at_ms: entry.map(|(_, first, _)| *first),
                            last_at_ms: entry.map(|(.., last)| *last),
                        }
                    })
                    .collect::<Vec<_>>();
                let present = observed.iter().filter(|entry| entry.records > 0).count();
                let evidence_availability = match (present, observed.len()) {
                    (_, 0) => Availability::NotCollected,
                    (0, _) => Availability::Missing,
                    (present, total) if present == total => Availability::Available,
                    _ => Availability::Partial,
                };
                ControlEvidence {
                    control,
                    evidence_availability,
                    observed_evidence: observed,
                }
            })
            .collect();
        Ok(Self {
            schema: REPORT_SCHEMA,
            mapping_schema: mapping.schema,
            mapping_version: mapping.version,
            mapping_digest: sha256(MAPPING.as_bytes()),
            framework: mapping.framework,
            statement: mapping.statement,
            through_sequence,
            controls,
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn report(inventory: &Inventory) -> Value {
        json!(ControlReport::build(inventory, 10).unwrap())
    }

    fn control<'a>(report: &'a Value, reference: &str) -> &'a Value {
        let controls = report["controls"].as_array().unwrap();
        let matches = |control: &&Value| control["reference"] == reference;
        controls.iter().find(matches).unwrap()
    }

    #[test]
    fn mapping_is_complete_and_repository_artifacts_exist() {
        let mapping: Mapping = serde_json::from_str(MAPPING).unwrap();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut references = Vec::new();
        for control in &mapping.controls {
            assert!(!references.contains(&control.reference));
            references.push(control.reference.clone());
            assert!(!control.known_gaps.is_empty(), "{}", control.reference);
            for text in [
                &control.objective,
                &control.scope,
                &control.owner,
                &control.collection_method,
                &control.collection_frequency,
                &control.retention,
                &control.reviewer,
            ] {
                assert!(!text.is_empty(), "{}", control.reference);
            }
            for path in &control.repository_artifacts {
                assert!(root.join(path).exists(), "{path}");
            }
        }
    }

    #[test]
    fn report_separates_available_partial_missing_and_planned_evidence() {
        let empty = report(&Inventory::new());
        assert_eq!(control(&empty, "A.8.9")["evidence_availability"], "missing");
        let planned = control(&empty, "A.5.18");
        assert_eq!(planned["evidence_availability"], "not_collected");
        assert_eq!(planned["implementation_status"], "planned");

        let mut inventory = Inventory::from([("policy_evaluation".into(), (2, 100, 200))]);
        let partial = report(&inventory);
        assert_eq!(
            control(&partial, "A.8.9")["evidence_availability"],
            "partial"
        );
        inventory.insert("policy_bundle_activated".into(), (1, 50, 50));
        let available = report(&inventory);
        let configuration = control(&available, "A.8.9");
        assert_eq!(configuration["evidence_availability"], "available");
        assert_eq!(configuration["observed_evidence"][1]["records"], 2);
        assert_eq!(available, report(&inventory));
        // Availability never upgrades the assessed status, and nothing is declared satisfied.
        assert_eq!(configuration["implementation_status"], "partial");
        let text = available.to_string();
        assert!(!text.contains("satisfied") && !text.contains("\"compliant\""));
    }
}
