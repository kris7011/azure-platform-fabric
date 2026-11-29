use std::collections::BTreeMap;

use platform_domain::governance::{Effect, Rule};
use serde::{Deserialize, Serialize};

use crate::planning::{PlanError, sha256};

pub const SCHEMA: &str = "platform.fabric/policy-bundle/v1";
/// Part of the bundle digest. Increase it whenever evaluator behavior changes.
pub const EVALUATOR_VERSION: u32 = 1;
pub const MAX_BUNDLE_BYTES: u64 = 64 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum EffectName {
    Deny,
    Audit,
}

impl From<EffectName> for Effect {
    fn from(value: EffectName) -> Self {
        match value {
            EffectName::Deny => Self::Deny,
            EffectName::Audit => Self::Audit,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RuleConfig {
    id: String,
    version: String,
    effect: EffectName,
    /// `policyDefinitionReferenceId` in the Azure initiative. Absent for local-only rules.
    azure_reference: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Document {
    schema: String,
    name: String,
    version: i32,
    allowed_locations: Vec<String>,
    max_evaluation_age_seconds: i64,
    max_exception_seconds: i64,
    rules: Vec<RuleConfig>,
}

/// A validated, versioned policy configuration. Formatting and list order do not affect its digest.
#[derive(Clone, Debug)]
pub struct Bundle {
    document: Document,
    digest: String,
    rules: BTreeMap<Rule, (String, EffectName)>,
}

fn version_valid(value: &str) -> bool {
    let parts = value.split('.').collect::<Vec<_>>();
    parts.len() == 3 && parts.iter().all(|part| part.parse::<u16>().is_ok())
}

impl Bundle {
    pub fn parse(bytes: &[u8]) -> Result<Self, PlanError> {
        let mut document: Document =
            serde_json::from_slice(bytes).map_err(|_| PlanError::Configuration)?;
        document.allowed_locations.sort();
        document.rules.sort_by(|a, b| a.id.cmp(&b.id));
        let mut rules = BTreeMap::new();
        for rule in &document.rules {
            let id: Rule = rule.id.parse().map_err(|_| PlanError::Configuration)?;
            if !version_valid(&rule.version)
                || (id.always_denies() && rule.effect != EffectName::Deny)
                || rules
                    .insert(id, (rule.version.clone(), rule.effect))
                    .is_some()
            {
                return Err(PlanError::Configuration);
            }
        }
        let locations = &document.allowed_locations;
        let location_valid = |value: &String| {
            !value.is_empty()
                && value
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        };
        if document.schema != SCHEMA
            || platform_domain::Slug::parse(document.name.clone()).is_err()
            || document.version < 1
            || locations.is_empty()
            || !locations.iter().all(location_valid)
            || locations.windows(2).any(|pair| pair[0] == pair[1])
            || !(1..=86_400).contains(&document.max_evaluation_age_seconds)
            || !(1..=7_776_000).contains(&document.max_exception_seconds)
            || Rule::ALL.iter().any(|rule| !rules.contains_key(rule))
        {
            return Err(PlanError::Configuration);
        }
        let canonical = serde_json::to_vec(&(SCHEMA, EVALUATOR_VERSION, &document))
            .map_err(PlanError::storage)?;
        Ok(Self {
            digest: sha256(&canonical),
            document,
            rules,
        })
    }

    pub fn digest(&self) -> &str {
        &self.digest
    }

    pub fn name(&self) -> &str {
        &self.document.name
    }

    pub fn version(&self) -> i32 {
        self.document.version
    }

    pub fn max_evaluation_age_ms(&self) -> i64 {
        self.document.max_evaluation_age_seconds * 1_000
    }

    pub fn max_exception_seconds(&self) -> i64 {
        self.document.max_exception_seconds
    }

    pub fn allows_location(&self, value: &str) -> bool {
        // ARM accepts display names such as "West Europe" for the canonical "westeurope".
        let canonical = value.replace(' ', "").to_ascii_lowercase();
        self.document.allowed_locations.contains(&canonical)
    }

    pub fn rule(&self, rule: Rule) -> (&str, EffectName) {
        let (version, effect) = &self.rules[&rule];
        (version, *effect)
    }

    /// The canonical document stored beside its digest when the bundle is activated.
    pub fn canonical_json(&self) -> Result<String, PlanError> {
        serde_json::to_string(&self.document).map_err(PlanError::storage)
    }
}

#[cfg(test)]
pub(super) const FIXTURE: &[u8] =
    include_bytes!("../../../../infra/azure/governance/policy-bundle.json");

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn digest_is_deterministic_and_covers_every_policy_change() {
        let bundle = Bundle::parse(FIXTURE).unwrap();
        let mut value: Value = serde_json::from_slice(FIXTURE).unwrap();
        for list in ["rules", "allowed_locations"] {
            value[list].as_array_mut().unwrap().reverse();
        }
        let reordered = serde_json::to_vec_pretty(&value).unwrap();
        assert_eq!(Bundle::parse(&reordered).unwrap().digest(), bundle.digest());
        for (path, changed) in [
            ("/version", json!(2)),
            ("/allowed_locations", json!(["northeurope"])),
            ("/max_evaluation_age_seconds", json!(60)),
            ("/rules/0/version", json!("1.0.1")),
        ] {
            let mut value: Value = serde_json::from_slice(FIXTURE).unwrap();
            *value.pointer_mut(path).unwrap() = changed;
            let other = Bundle::parse(&serde_json::to_vec(&value).unwrap()).unwrap();
            assert_ne!(other.digest(), bundle.digest(), "{path}");
        }
        assert!(bundle.allows_location("West Europe"));
        assert!(!bundle.allows_location("eastus"));
    }

    #[test]
    fn invalid_or_weakened_bundles_are_rejected() {
        let index = |id: &str| {
            let value: Value = serde_json::from_slice(FIXTURE).unwrap();
            let rules = value["rules"].as_array().unwrap();
            rules.iter().position(|rule| rule["id"] == id).unwrap()
        };
        let protected = format!("/rules/{}/effect", index("artifact-structure"));
        let owner = format!("/rules/{}/effect", index("require-owner-tag"));
        for (path, invalid) in [
            ("/schema", json!("platform.fabric/policy-bundle/v2")),
            ("/version", json!(0)),
            ("/allowed_locations", json!([])),
            ("/allowed_locations", json!(["*"])),
            ("/max_exception_seconds", json!(0)),
            ("/rules", json!([])),
            ("/rules/0/id", json!("unknown")),
            ("/rules/0/version", json!("1")),
            ("/rules/0/effect", json!("disabled")),
            (&protected, json!("audit")),
            (&owner, json!("audit")),
        ] {
            let mut value: Value = serde_json::from_slice(FIXTURE).unwrap();
            *value.pointer_mut(path).unwrap() = invalid;
            assert!(
                Bundle::parse(&serde_json::to_vec(&value).unwrap()).is_err(),
                "{path}"
            );
        }
    }
}
