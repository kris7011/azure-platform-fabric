use platform_domain::{
    finops::CostAllocationId,
    governance::{Effect, Outcome, Rule},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    arm::{Graph, Node, Resource},
    bundle::{Bundle, EffectName},
};

const STORAGE: &str = "Microsoft.Storage/storageAccounts";
const ENDPOINT: &str = "Microsoft.Network/privateEndpoints";

#[derive(Clone, Copy, PartialEq)]
enum Location {
    Regional,
    Global,
    Inherited,
}

/// Every resource type the workload graph may deploy, with its tag and location behavior. Any other
/// type is unsupported and makes the artifact indeterminate.
const SUPPORTED: [(&str, bool, Location); 8] = [
    (STORAGE, true, Location::Regional),
    (ENDPOINT, true, Location::Regional),
    (
        "Microsoft.Network/privateEndpoints/privateDnsZoneGroups",
        false,
        Location::Inherited,
    ),
    (
        "Microsoft.Network/networkSecurityGroups",
        true,
        Location::Regional,
    ),
    (
        "Microsoft.Network/virtualNetworks",
        true,
        Location::Regional,
    ),
    (
        "Microsoft.Network/virtualNetworks/virtualNetworkPeerings",
        false,
        Location::Inherited,
    ),
    ("Microsoft.Network/privateDnsZones", true, Location::Global),
    (
        "Microsoft.Network/privateDnsZones/virtualNetworkLinks",
        true,
        Location::Global,
    ),
];

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum OutcomeName {
    Compliant,
    NonCompliant,
    Exempt,
    NotApplicable,
    Indeterminate,
}

impl From<OutcomeName> for Outcome {
    fn from(value: OutcomeName) -> Self {
        match value {
            OutcomeName::Compliant => Self::Compliant,
            OutcomeName::NonCompliant => Self::NonCompliant,
            OutcomeName::Exempt => Self::Exempt,
            OutcomeName::NotApplicable => Self::NotApplicable,
            OutcomeName::Indeterminate => Self::Indeterminate,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Finding {
    pub rule: String,
    pub rule_version: String,
    pub effect: EffectName,
    pub resource: String,
    pub resource_type: String,
    pub outcome: OutcomeName,
    /// A fixed sentence. Template values never appear here.
    pub explanation: String,
    pub exception_id: Option<Uuid>,
}

impl Finding {
    pub fn blocks(&self) -> bool {
        Outcome::from(self.outcome).blocks(Effect::from(self.effect))
    }
}

/// Values the plan derives from trusted workload history and configuration.
pub struct Expected<'a> {
    pub owner: &'a str,
    pub environment: &'a str,
    pub cost_allocation: &'a CostAllocationId,
    pub scope: &'a str,
}

type Verdict = (OutcomeName, &'static str);

pub fn evaluate(bundle: &Bundle, graph: &Graph, expected: &Expected<'_>) -> Vec<Finding> {
    let mut findings = Vec::new();
    let mut add = |rule: Rule, resource: String, kind: &str, (outcome, explanation): Verdict| {
        let (version, effect) = bundle.rule(rule);
        findings.push(Finding {
            rule: rule.as_str().into(),
            rule_version: version.into(),
            effect,
            resource,
            resource_type: kind.into(),
            outcome,
            explanation: explanation.into(),
            exception_id: None,
        });
    };

    let structure = Rule::ArtifactStructure;
    let scope = expected.scope;
    for (pointer, reason) in &graph.problems {
        let resource = format!("{scope}#{pointer}");
        let verdict = (OutcomeName::Indeterminate, *reason);
        add(structure, resource, "template", verdict);
    }
    if graph.problems.is_empty() && graph.resources.is_empty() {
        let verdict = (
            OutcomeName::Indeterminate,
            "the template deploys no resources",
        );
        add(structure, scope.into(), "template", verdict);
    }
    for resource in &graph.resources {
        let id = format!("{scope}{}", resource.relative_id().unwrap_or_default());
        let supported = SUPPORTED.iter().find(|(kind, ..)| resource.is(kind));
        let Some((kind, taggable, location)) = supported else {
            let verdict = (OutcomeName::Indeterminate, "unsupported resource type");
            add(structure, id, &resource.kind, verdict);
            continue;
        };
        let verdict = (OutcomeName::Compliant, "the resource can be evaluated");
        add(structure, id.clone(), kind, verdict);
        for rule in Rule::ALL.into_iter().filter(|rule| *rule != structure) {
            let verdict = check(
                rule, bundle, graph, resource, expected, *taggable, *location,
            );
            add(rule, id.clone(), kind, verdict);
        }
    }
    findings
}

fn check(
    rule: Rule,
    bundle: &Bundle,
    graph: &Graph,
    resource: &Resource,
    expected: &Expected<'_>,
    taggable: bool,
    location: Location,
) -> Verdict {
    const NOT_APPLICABLE: Verdict = (
        OutcomeName::NotApplicable,
        "the rule does not apply to this resource type",
    );
    match rule {
        Rule::ArtifactStructure => NOT_APPLICABLE,
        Rule::AllowedLocations => match (location, &resource.location) {
            (Location::Inherited, None) => NOT_APPLICABLE,
            (Location::Global, Some(Node::Text(value))) if value.eq_ignore_ascii_case("global") => {
                (OutcomeName::NotApplicable, "the resource type is global")
            }
            (Location::Regional, Some(Node::Text(value))) if bundle.allows_location(value) => {
                (OutcomeName::Compliant, "the location is allowed")
            }
            (_, Some(Node::Unresolved)) => UNRESOLVED,
            _ => (OutcomeName::NonCompliant, "the location is not allowed"),
        },
        Rule::OwnerTag | Rule::EnvironmentTag | Rule::CostAllocationTag if !taggable => {
            NOT_APPLICABLE
        }
        Rule::OwnerTag => tag(resource, "owner", expected.owner),
        Rule::EnvironmentTag => tag(resource, "environment", expected.environment),
        Rule::CostAllocationTag => tag(
            resource,
            "costAllocation",
            &expected.cost_allocation.to_string(),
        ),
        _ if !resource.is(STORAGE) => NOT_APPLICABLE,
        Rule::StoragePublicNetwork => property(resource, &["publicNetworkAccess"], &["disabled"]),
        Rule::StorageAnonymousBlob => flag(resource, "allowBlobPublicAccess", false),
        Rule::StorageSharedKey => flag(resource, "allowSharedKeyAccess", false),
        Rule::StorageNetworkDefault => {
            property(resource, &["networkAcls", "defaultAction"], &["deny"])
        }
        Rule::StorageSecureTransport => {
            let https = flag(resource, "supportsHttpsTrafficOnly", true);
            if https.0 == OutcomeName::Compliant {
                property(resource, &["minimumTlsVersion"], &["tls1_2", "tls1_3"])
            } else {
                https
            }
        }
        Rule::StoragePrivateEndpoint => private_endpoint(graph, resource),
    }
}

const UNRESOLVED: Verdict = (
    OutcomeName::Indeterminate,
    "the required value uses an unsupported or unresolved expression",
);
const SATISFIED: Verdict = (
    OutcomeName::Compliant,
    "the required value is present in the artifact",
);
const VIOLATED: Verdict = (
    OutcomeName::NonCompliant,
    "the required value is missing or different",
);

fn tag(resource: &Resource, name: &str, value: &str) -> Verdict {
    match resource.tags.as_ref() {
        Some(Node::Unresolved) => UNRESOLVED,
        tags => match tags.and_then(|tags| tags.get(name)) {
            Some(Node::Unresolved) => UNRESOLVED,
            Some(Node::Text(actual)) if actual == value => SATISFIED,
            _ => VIOLATED,
        },
    }
}

fn lookup<'a>(resource: &'a Resource, path: &[&str]) -> Option<&'a Node> {
    path.iter()
        .try_fold(resource.properties.as_ref()?, |node, key| node.get(key))
}

fn property(resource: &Resource, path: &[&str], accepted: &[&str]) -> Verdict {
    match lookup(resource, path) {
        Some(Node::Unresolved) => UNRESOLVED,
        Some(Node::Text(value)) if accepted.iter().any(|v| value.eq_ignore_ascii_case(v)) => {
            SATISFIED
        }
        _ => VIOLATED,
    }
}

fn flag(resource: &Resource, name: &str, required: bool) -> Verdict {
    match lookup(resource, &[name]) {
        // ARM may coerce strings to booleans. The reader does not guess the result.
        Some(Node::Unresolved | Node::Text(_)) => UNRESOLVED,
        Some(Node::Bool(value)) if *value == required => SATISFIED,
        _ => VIOLATED,
    }
}

fn private_endpoint(graph: &Graph, storage: &Resource) -> Verdict {
    let mut unresolved = false;
    for endpoint in graph.resources.iter().filter(|other| other.is(ENDPOINT)) {
        let connections = match lookup(endpoint, &["privateLinkServiceConnections"]) {
            Some(Node::List(connections)) => connections,
            Some(Node::Unresolved) => {
                unresolved = true;
                continue;
            }
            _ => continue,
        };
        for connection in connections {
            let properties = connection.get("properties");
            let target = properties.and_then(|node| node.get("privateLinkServiceId"));
            let groups = properties.and_then(|node| node.get("groupIds"));
            match (target, groups) {
                (Some(Node::ResourceId { kind, name }), Some(Node::List(groups)))
                    if kind.eq_ignore_ascii_case(STORAGE)
                        && name.eq_ignore_ascii_case(&storage.name)
                        && groups.contains(&Node::Text("blob".into())) =>
                {
                    return SATISFIED;
                }
                (Some(Node::Unresolved), _) | (_, Some(Node::Unresolved)) => unresolved = true,
                _ => {}
            }
        }
    }
    if unresolved { UNRESOLVED } else { VIOLATED }
}

#[cfg(test)]
mod tests;
