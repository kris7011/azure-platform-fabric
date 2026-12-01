use std::collections::BTreeMap;

use platform_domain::{
    Environment, Slug,
    azure::{Cidr, InvalidNetwork, storage_name_valid, validate_subnets},
    finops::CostAllocationId,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{PlanError, Source};

/// Phase 4 contract: five parameters and no cost allocation tag.
const CONTRACT_V1: &str = "platform.fabric/azure-plan/v1";
/// Adds the `costAllocation` parameter and content field.
const CONTRACT_V2: &str = "platform.fabric/azure-plan/v2";

pub fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn digest(value: &impl Serialize) -> Result<String, PlanError> {
    let bytes = serde_json::to_vec(value).map_err(PlanError::storage)?;
    Ok(sha256(&bytes))
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Region {
    WestEurope,
    NorthEurope,
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Network {
    address: String,
    workloads: String,
    private_endpoints: String,
}

impl Network {
    fn validate(&self) -> Result<Cidr, InvalidNetwork> {
        let address = self.address.parse()?;
        validate_subnets(
            address,
            self.workloads.parse()?,
            self.private_endpoints.parse()?,
        )?;
        Ok(address)
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    subscription_id: Uuid,
    region: Region,
    network: Network,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Targets {
    tenant_id: Uuid,
    hub: Target,
    development: Target,
    production: Target,
    sandbox: Target,
}

impl Targets {
    pub fn validate(&self) -> Result<(), PlanError> {
        let all = [
            &self.hub,
            &self.development,
            &self.production,
            &self.sandbox,
        ];
        if self.tenant_id.is_nil() {
            return Err(PlanError::Configuration);
        }
        let mut previous = Vec::new();
        for target in all {
            let address = target
                .network
                .validate()
                .map_err(|_| PlanError::Configuration)?;
            if target.subscription_id.is_nil()
                || target.subscription_id == self.tenant_id
                || previous
                    .iter()
                    .any(|(sub, other)| *sub == target.subscription_id || address.overlaps(*other))
            {
                return Err(PlanError::Configuration);
            }
            previous.push((target.subscription_id, address));
        }
        Ok(())
    }

    pub fn tenant_id(&self) -> Uuid {
        self.tenant_id
    }

    /// The landing zone environment that owns a subscription. The hub is shared.
    pub fn environment_of(&self, subscription: Uuid) -> Option<&'static str> {
        [
            ("shared", &self.hub),
            ("development", &self.development),
            ("production", &self.production),
            ("sandbox", &self.sandbox),
        ]
        .into_iter()
        .find(|(_, target)| target.subscription_id == subscription)
        .map(|(name, _)| name)
    }

    fn landing_zones(&self) -> Vec<LandingZone> {
        let zone = |name, environment: Option<Environment>, target: &Target| LandingZone {
            name,
            workload_environment: environment.map(Environment::as_str),
            subscription_id: target.subscription_id,
            region: target.region,
            network: target.network.clone(),
        };
        let mut zones = vec![zone("shared", None, &self.hub)];
        for environment in Environment::ALL {
            let (name, target) = self.deployment(environment);
            zones.push(zone(name, Some(environment), target));
        }
        zones
    }

    fn deployment(&self, environment: Environment) -> (&'static str, &Target) {
        match environment {
            Environment::Development => ("development", &self.development),
            Environment::Production => ("production", &self.production),
            Environment::Staging => ("sandbox", &self.sandbox),
        }
    }
}

/// One configured deployment target. It describes configuration and says nothing about Azure.
#[derive(Serialize)]
pub struct LandingZone {
    pub name: &'static str,
    pub workload_environment: Option<&'static str>,
    pub subscription_id: Uuid,
    pub region: Region,
    pub network: Network,
}

pub struct Planner {
    targets: Targets,
    template: Value,
    template_digest: String,
    cost_allocation: bool,
}

impl Planner {
    pub fn new(targets: Targets, template: &[u8]) -> Result<Self, PlanError> {
        targets.validate()?;
        let compiled: Value =
            serde_json::from_slice(template).map_err(|_| PlanError::Configuration)?;
        // The template's declared parameters select the plan contract it is sealed under.
        let cost_allocation = compiled["parameters"].get("costAllocation").is_some();
        let mut expected = vec![
            ("environment", "string"),
            ("location", "string"),
            ("owner", "string"),
            ("storageAccountName", "string"),
            ("workload", "string"),
        ];
        if cost_allocation {
            expected.push(("costAllocation", "string"));
        }
        let compatible = compiled["parameters"]
            .as_object()
            .is_some_and(|parameters| {
                parameters.len() == expected.len()
                    && expected.iter().all(|(name, kind)| {
                        parameters.get(*name).is_some_and(|p| p["type"] == *kind)
                    })
            });
        if !compatible
            || compiled["$schema"]
                != "https://schema.management.azure.com/schemas/2019-04-01/deploymentTemplate.json#"
            || compiled["metadata"]["_generator"]["name"] != "bicep"
        {
            return Err(PlanError::Configuration);
        }
        Ok(Self {
            targets,
            template: compiled,
            template_digest: sha256(template),
            cost_allocation,
        })
    }

    pub fn landing_zones(&self) -> Vec<LandingZone> {
        self.targets.landing_zones()
    }

    pub fn tenant_id(&self) -> Uuid {
        self.targets.tenant_id
    }

    pub fn template_digest(&self) -> &str {
        &self.template_digest
    }

    pub(crate) fn template(&self) -> &Value {
        &self.template
    }

    pub(super) fn artifacts(&self, source: &Source) -> Result<(Content, String), PlanError> {
        let environment = source
            .event
            .event
            .environment()
            .ok_or(PlanError::SourceNotReady)?;
        let (target_environment, target) = self.targets.deployment(environment);
        let owner = source.event.event.owner();
        let workload = &source.event.stream_id;
        let name_digest = digest(&(
            self.targets.tenant_id,
            target.subscription_id,
            target_environment,
            workload.as_str(),
        ))?;
        let storage = format!("st{}", &name_digest[..22]);
        if !storage_name_valid(&storage) {
            return Err(PlanError::Configuration);
        }

        let group = group_name(target_environment, workload, &name_digest);
        let scope = format!(
            "/subscriptions/{}/resourceGroups/{group}",
            target.subscription_id
        );
        let cost_allocation = self
            .cost_allocation
            .then(|| CostAllocationId::new(owner, workload).to_string());
        let mut parameters = BTreeMap::from([
            ("environment", json!({"value": target_environment})),
            ("location", json!({"value": target.region})),
            ("owner", json!({"value": owner.as_str()})),
            ("storageAccountName", json!({"value": storage})),
            ("workload", json!({"value": workload.as_str()})),
        ]);
        if let Some(id) = &cost_allocation {
            parameters.insert("costAllocation", json!({"value": id}));
        }
        let parameters_json = serde_json::to_string(&json!({
            "$schema": "https://schema.management.azure.com/schemas/2019-04-01/deploymentParameters.json#",
            "contentVersion": "1.0.0.0",
            "parameters": parameters,
        })).map_err(PlanError::storage)?;

        let content = Content {
            contract: if cost_allocation.is_some() {
                CONTRACT_V2.into()
            } else {
                CONTRACT_V1.into()
            },
            workload: workload.to_string(),
            owner: owner.to_string(),
            workload_environment: environment.as_str().into(),
            environment: target_environment.into(),
            stream_version: source.event.stream_version,
            event_id: source.event.event_id,
            receipt_job_id: source.receipt_job_id,
            tenant_id: self.targets.tenant_id,
            subscription_id: target.subscription_id,
            deployment_scope: scope,
            region: target.region,
            network: target.network.clone(),
            template_digest: self.template_digest.clone(),
            parameter_digest: sha256(parameters_json.as_bytes()),
            cost_allocation,
        };
        Ok((content, parameters_json))
    }
}

fn group_name(environment: &str, workload: &Slug, digest: &str) -> String {
    let workload = workload.as_str();
    let short = workload[..workload.len().min(50)].trim_end_matches('-');
    format!("rg-fabric-{environment}-{short}-{}", &digest[..12])
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Content {
    pub contract: String,
    pub workload: String,
    pub owner: String,
    pub workload_environment: String,
    pub environment: String,
    pub stream_version: i64,
    pub event_id: Uuid,
    pub receipt_job_id: Uuid,
    pub tenant_id: Uuid,
    pub subscription_id: Uuid,
    pub deployment_scope: String,
    pub region: Region,
    pub network: Network,
    pub template_digest: String,
    pub parameter_digest: String,
    /// Absent on v1 plans. Skipping it keeps their serialized bytes and digests unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_allocation: Option<String>,
}

impl Content {
    pub(super) fn id(&self) -> Result<String, PlanError> {
        digest(&("platform.fabric/azure-artifact/v1", self))
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub id: String,
    pub content: Content,
    pub created_at_ms: i64,
    pub requested_by: crate::access::PrincipalId,
    pub plan_digest: String,
    pub parameters_json: String,
}

impl Plan {
    pub(super) fn seal(
        content: Content,
        parameters_json: String,
        created_at_ms: i64,
        requested_by: crate::access::PrincipalId,
    ) -> Result<Self, PlanError> {
        let id = content.id()?;
        let plan_digest = digest(&(
            "platform.fabric/offline-plan/v1",
            &id,
            &content,
            created_at_ms,
            requested_by,
        ))?;
        Ok(Self {
            id,
            content,
            created_at_ms,
            requested_by,
            plan_digest,
            parameters_json,
        })
    }

    pub fn evidence_content(&self) -> Value {
        json!({
            "plan_id": self.id, "plan_digest": self.plan_digest, "contract": self.content.contract,
            "event_id": self.content.event_id, "receipt_job_id": self.content.receipt_job_id,
            "deployment_scope": self.content.deployment_scope,
            "template_digest": self.content.template_digest,
            "parameter_digest": self.content.parameter_digest,
            "requested_by": self.requested_by,
        })
    }

    /// Recomputes the parameter and plan digests.
    pub fn verify(&self) -> Result<(), PlanError> {
        if sha256(self.parameters_json.as_bytes()) != self.content.parameter_digest
            || *self
                != Self::seal(
                    self.content.clone(),
                    self.parameters_json.clone(),
                    self.created_at_ms,
                    self.requested_by,
                )?
        {
            return Err(PlanError::Mismatch);
        }
        Ok(())
    }
}
