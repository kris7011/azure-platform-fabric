use platform_domain::Slug;
use serde_json::{Value, json};

use super::*;
use crate::governance::{arm, bundle::FIXTURE};

/// The exact output of the pinned Bicep compiler. `scripts/validate-bicep.mjs` checks the copy.
const TEMPLATE: &[u8] = include_bytes!("../../../../platform-api/tests/fixtures/workload.json");
const ACCOUNT: &str = "/resources/storage/properties/template/resources/0";
const SCOPE: &str = "/subscriptions/s/resourceGroups/rg";

fn template() -> Value {
    serde_json::from_slice(TEMPLATE).unwrap()
}

fn parameters() -> Value {
    json!({"parameters": {
        "environment": {"value": "development"}, "location": {"value": "westeurope"},
        "owner": {"value": "ledger-team"}, "workload": {"value": "ledger"},
        "storageAccountName": {"value": "stledger"},
        "costAllocation": {"value": "ledger-team--ledger"}}})
}

fn run(template: &Value, parameters: &Value) -> Vec<Finding> {
    let slug = |value: &str| Slug::parse(value.into()).unwrap();
    let expected = Expected {
        owner: "ledger-team",
        environment: "development",
        cost_allocation: &CostAllocationId::new(&slug("ledger-team"), &slug("ledger")),
        scope: SCOPE,
    };
    evaluate(
        &Bundle::parse(FIXTURE).unwrap(),
        &arm::read(template, parameters),
        &expected,
    )
}

fn outcome(findings: &[Finding], rule: Rule, kind: &str) -> OutcomeName {
    let finding = findings
        .iter()
        .find(|finding| finding.rule == rule.as_str() && finding.resource_type == kind);
    finding.unwrap().outcome
}

fn account(findings: &[Finding], rule: Rule) -> OutcomeName {
    outcome(findings, rule, STORAGE)
}

#[test]
fn compiled_workload_graph_is_compliant_through_its_nested_template() {
    let findings = run(&template(), &parameters());
    let blocking = findings.iter().filter(|finding| finding.blocks()).count();
    assert_eq!(blocking, 0, "{findings:#?}");
    for rule in Rule::ALL {
        assert_eq!(account(&findings, rule), OutcomeName::Compliant, "{rule:?}");
    }
    let dns_group = "Microsoft.Network/privateEndpoints/privateDnsZoneGroups";
    for rule in [
        Rule::AllowedLocations,
        Rule::OwnerTag,
        Rule::CostAllocationTag,
        Rule::StorageSharedKey,
    ] {
        assert_eq!(
            outcome(&findings, rule, dns_group),
            OutcomeName::NotApplicable
        );
    }
    let storage = format!("{SCOPE}/providers/{STORAGE}/stledger");
    assert!(findings.iter().any(|finding| finding.resource == storage));
    assert_eq!(findings, run(&template(), &parameters()));
}

#[test]
fn storage_controls_detect_violations_and_unresolved_values() {
    use OutcomeName::{Compliant, Indeterminate, NonCompliant};
    let unresolved = json!("[reference('other').value]");
    for (rule, path, value, expected) in [
        (
            Rule::StoragePublicNetwork,
            "publicNetworkAccess",
            json!("Enabled"),
            NonCompliant,
        ),
        (
            Rule::StoragePublicNetwork,
            "publicNetworkAccess",
            json!("disabled"),
            Compliant,
        ),
        (
            Rule::StoragePublicNetwork,
            "publicNetworkAccess",
            json!(null),
            NonCompliant,
        ),
        (
            Rule::StoragePublicNetwork,
            "publicNetworkAccess",
            unresolved.clone(),
            Indeterminate,
        ),
        (
            Rule::StorageAnonymousBlob,
            "allowBlobPublicAccess",
            json!(true),
            NonCompliant,
        ),
        (
            Rule::StorageAnonymousBlob,
            "allowBlobPublicAccess",
            json!("false"),
            Indeterminate,
        ),
        (
            Rule::StorageAnonymousBlob,
            "allowBlobPublicAccess",
            unresolved.clone(),
            Indeterminate,
        ),
        (
            Rule::StorageSharedKey,
            "allowSharedKeyAccess",
            json!(true),
            NonCompliant,
        ),
        (
            Rule::StorageSharedKey,
            "allowSharedKeyAccess",
            unresolved.clone(),
            Indeterminate,
        ),
        (
            Rule::StorageNetworkDefault,
            "networkAcls",
            json!({"defaultAction": "Allow"}),
            NonCompliant,
        ),
        (
            Rule::StorageNetworkDefault,
            "networkAcls",
            unresolved.clone(),
            Indeterminate,
        ),
        (
            Rule::StorageSecureTransport,
            "supportsHttpsTrafficOnly",
            json!(false),
            NonCompliant,
        ),
        (
            Rule::StorageSecureTransport,
            "minimumTlsVersion",
            json!("TLS1_0"),
            NonCompliant,
        ),
        (
            Rule::StorageSecureTransport,
            "minimumTlsVersion",
            unresolved,
            Indeterminate,
        ),
    ] {
        let mut changed = template();
        changed.pointer_mut(ACCOUNT).unwrap()["properties"][path] = value;
        let findings = run(&changed, &parameters());
        assert_eq!(account(&findings, rule), expected, "{path}");
        let blocked = findings.iter().any(Finding::blocks);
        assert_eq!(blocked, expected != Compliant, "{path}");
    }
    for (property, rule) in [
        ("publicNetworkAccess", Rule::StoragePublicNetwork),
        ("allowBlobPublicAccess", Rule::StorageAnonymousBlob),
        ("allowSharedKeyAccess", Rule::StorageSharedKey),
        ("networkAcls", Rule::StorageNetworkDefault),
    ] {
        let mut changed = template();
        let properties = changed.pointer_mut(ACCOUNT).unwrap()["properties"].as_object_mut();
        properties.unwrap().remove(property);
        assert_eq!(account(&run(&changed, &parameters()), rule), NonCompliant);
    }
}

#[test]
fn locations_and_trusted_tags_are_compared_with_plan_values() {
    for (location, expected) in [
        ("eastus", OutcomeName::NonCompliant),
        ("global", OutcomeName::NonCompliant),
        ("West Europe", OutcomeName::Compliant),
        ("[resourceGroup().location]", OutcomeName::Indeterminate),
    ] {
        let mut changed = template();
        changed.pointer_mut(ACCOUNT).unwrap()["location"] = json!(location);
        let findings = run(&changed, &parameters());
        assert_eq!(
            account(&findings, Rule::AllowedLocations),
            expected,
            "{location}"
        );
    }
    for (rule, name) in [
        (Rule::OwnerTag, "owner"),
        (Rule::EnvironmentTag, "environment"),
        (Rule::CostAllocationTag, "costAllocation"),
    ] {
        for (value, expected) in [
            (None, OutcomeName::NonCompliant),
            (Some(""), OutcomeName::NonCompliant),
            (Some("other"), OutcomeName::NonCompliant),
            (Some("[utcNow()]"), OutcomeName::Indeterminate),
        ] {
            let mut changed = template();
            let tags = changed["variables"]["tags"].as_object_mut().unwrap();
            match value {
                Some(value) => tags.insert(name.into(), json!(value)),
                None => tags.remove(name),
            };
            let findings = run(&changed, &parameters());
            assert_eq!(account(&findings, rule), expected, "{name} {value:?}");
            let endpoint = outcome(&findings, rule, ENDPOINT);
            assert_eq!(endpoint, expected, "{name} {value:?}");
            assert!(findings.iter().any(Finding::blocks));
        }
    }
    // Another team's valid identifier cannot redirect the cost of this workload.
    let mut redirected = parameters();
    redirected["parameters"]["costAllocation"]["value"] = json!("other-team--ledger");
    let findings = run(&template(), &redirected);
    let tag = account(&findings, Rule::CostAllocationTag);
    assert_eq!(tag, OutcomeName::NonCompliant);
}

#[test]
fn private_endpoint_rule_requires_a_matching_blob_connection() {
    const ENDPOINT_PATH: &str = "/resources/storage/properties/template/resources/1";
    let connection = format!("{ENDPOINT_PATH}/properties/privateLinkServiceConnections/0");
    for (path, value, expected) in [
        (
            format!("{connection}/properties/groupIds"),
            json!(["file"]),
            OutcomeName::NonCompliant,
        ),
        (
            format!("{connection}/properties/privateLinkServiceId"),
            json!("[resourceId('Microsoft.Storage/storageAccounts', 'other')]"),
            OutcomeName::NonCompliant,
        ),
        (
            format!("{connection}/properties/privateLinkServiceId"),
            json!("[reference('storage').id]"),
            OutcomeName::Indeterminate,
        ),
    ] {
        let mut changed = template();
        *changed.pointer_mut(&path).unwrap() = value;
        let findings = run(&changed, &parameters());
        let actual = account(&findings, Rule::StoragePrivateEndpoint);
        assert_eq!(actual, expected, "{path}");
        // The bundle audits this rule, so it reports without blocking.
        assert!(!findings.iter().any(Finding::blocks));
    }
}

#[test]
fn unsupported_structure_is_indeterminate_and_blocks() {
    let structure = |findings: &[Finding]| {
        findings.iter().any(|finding| {
            finding.rule == Rule::ArtifactStructure.as_str()
                && finding.outcome == OutcomeName::Indeterminate
                && finding.blocks()
        })
    };
    let mut unknown_type = template();
    unknown_type.pointer_mut(ACCOUNT).unwrap()["type"] = json!("Microsoft.Compute/virtualMachines");
    let mut conditional = template();
    conditional.pointer_mut(ACCOUNT).unwrap()["condition"] = json!(false);
    let mut empty = template();
    empty["resources"] = json!({});
    let mut linked = template();
    linked["resources"]["storage"]["properties"]["templateLink"] = json!({"id": "x"});
    for changed in [unknown_type, conditional, empty, linked] {
        assert!(structure(&run(&changed, &parameters())));
    }
    assert!(structure(&run(&template(), &json!({}))));
    let mut outside = parameters();
    outside["parameters"]["location"]["value"] = json!("eastus");
    assert!(structure(&run(&template(), &outside)));
}

#[test]
fn explanations_never_echo_template_values() {
    let secret = "synthetic-sensitive-marker";
    let mut changed = template();
    changed.pointer_mut(ACCOUNT).unwrap()["properties"]["publicNetworkAccess"] = json!(secret);
    changed["variables"]["tags"]["owner"] = json!(secret);
    let text = serde_json::to_string(&run(&changed, &parameters())).unwrap();
    assert!(!text.contains(secret));
}
