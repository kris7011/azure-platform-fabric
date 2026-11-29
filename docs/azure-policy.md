# Azure Policy as code

The [governance templates](../infra/azure/governance) define custom policies, one initiative, a landing zone assignment, an example exemption and a subscription budget. They compile and lint with the pinned Bicep toolchain. The repository has no deployment path for them, and no policy, assignment, exemption or budget has been created in Azure.

## Inventory

| File | Scope | Content |
| --- | --- | --- |
| [definitions.bicep](../infra/azure/governance/definitions.bicep) | Management group | 12 custom policy definitions |
| [initiative.bicep](../infra/azure/governance/initiative.bicep) | Management group | `fabric-baseline`, grouped by location, ownership and cost, and private data access |
| [assignment.bicep](../infra/azure/governance/assignment.bicep) | Landing zone management group | Reviewable assignment with explicit effect and enforcement mode |
| [exemption.example.bicep](../infra/azure/governance/exemption.example.bicep) | Resource group | One policy reference with a mandatory expiry |
| [budget.bicep](../infra/azure/governance/budget.bicep) | Subscription | Monthly budget with notification thresholds |
| [policy-bundle.json](../infra/azure/governance/policy-bundle.json) | Platform | Versioned configuration of the local evaluator and source of the initiative's reference IDs |

| Reference ID | Azure mode and effect | Condition that violates the Azure policy | Offline rule |
| --- | --- | --- | --- |
| `allowed-locations` | Indexed, deny | Location outside the list and not `global` | Same ID |
| `require-owner-tag` | Indexed, deny | `owner` missing or empty | Same ID, and the value must equal the recorded workload owner |
| `require-environment-tag` | Indexed, deny | `environment` missing or empty | Same ID, and the value must equal the plan environment |
| `require-cost-allocation-tag` | Indexed, deny | `costAllocation` missing or empty | Same ID, and the value must equal the derived identifier |
| `storage-public-network-access` | Indexed, deny | `publicNetworkAccess` not `Disabled` | Same ID |
| `storage-anonymous-blob-access` | Indexed, deny | `allowBlobPublicAccess` not false | Same ID |
| `storage-shared-key-access` | Indexed, deny | `allowSharedKeyAccess` not false | Same ID |
| `storage-network-default-deny` | Indexed, deny | `networkAcls.defaultAction` not `Deny` | Same ID |
| `storage-secure-transport` | Indexed, deny | HTTPS not required or TLS below 1.2 | Same ID |
| `storage-private-endpoint` | Indexed, audit if not exists | No approved private endpoint connection | Same ID, audit. Checks a matching endpoint in the template. |
| `resource-group-tags` | All, deny | Resource group without the three tags | None. Workload plans contain no resource groups. |
| `private-subnets` | All, deny | Subnet without `defaultOutboundAccess: false` | None. Workload plans contain no subnets. |
| None | None | None | `artifact-structure`, local only. It rejects anything the evaluator cannot read. |

[validate-bicep.mjs](../scripts/validate-bicep.mjs) fails when a bundle rule has no definition, a definition is neither mapped nor declared Azure-only, or the locations differ.

## Modes and effects

`Indexed` evaluates only resource types that support tags and location, which fits tag, location and Storage rules. Resource groups and subnets are outside it, so those two rules use `All` with an explicit type. The location rule exempts `global` resources such as private DNS zones. [Definition modes](https://learn.microsoft.com/en-us/azure/governance/policy/concepts/definition-structure-basics) · [Built-in allowed locations rule](https://github.com/Azure/azure-policy/blob/master/built-in-policies/policyDefinitions/General/AllowedLocations_Deny.json)

Deny rejects a create or update request and leaves existing violations in place as noncompliant. Audit records them without rejecting. Each definition defaults to audit, the initiative exposes one effect parameter, and the production example uses deny together with `DoNotEnforce` so that a first assignment would only report. The private endpoint rule cannot use deny because the connection is created after the account.

Aliases follow the published built-in definitions for [public network access](https://github.com/Azure/azure-policy/blob/master/built-in-policies/policyDefinitions/Storage/StoragePublicNetworkAccess_AuditDeny.json), [anonymous access](https://github.com/Azure/azure-policy/blob/master/built-in-policies/policyDefinitions/Storage/ASC_Storage_DisallowPublicBlobAccess_Audit.json), [shared keys](https://github.com/Azure/azure-policy/blob/master/built-in-policies/policyDefinitions/Storage/StorageAccountAllowSharedKeyAccess_Audit.json) and [network rules](https://github.com/Azure/azure-policy/blob/master/built-in-policies/policyDefinitions/Storage/Storage_NetworkAcls_Audit.json). The built-in public access rule also accepts `SecuredByPerimeter`. This baseline does not. Alias availability in a real tenant is unverified. [Initiative structure](https://learn.microsoft.com/en-us/azure/governance/policy/concepts/initiative-definition-structure)

## Limits of the comparison

The offline evaluator reads one compiled template and its parameters. Azure Policy evaluates requests and existing resources in a real scope, with inheritance, exclusions, exemptions and provider defaults. Equal rule names do not mean equal results. Offline evidence is stored as `offline_evaluation`, and no provider compliance state is collected. [Local evaluation](local-governance.md)
