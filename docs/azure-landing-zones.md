# Azure landing zones

Phase 4 implements a Bicep example for one Azure tenant. The hierarchy follows the Cloud Adoption Framework separation between platform and application landing zones. Environment-specific management groups are a choice for this example. Real organizations should place policy boundaries where their workloads need different governance. [Azure landing zone guidance](https://learn.microsoft.com/en-us/azure/cloud-adoption-framework/ready/landing-zone/) · [Sandbox guidance](https://learn.microsoft.com/en-us/azure/cloud-adoption-framework/ready/considerations/sandbox-environments)

```mermaid
flowchart TD
    Root["Tenant root management group"] --> Platform["Platform"]
    Root --> LZ["Landing Zones"]
    Root --> Sandbox["Sandbox"]
    Platform --> Management["Management"]
    Platform --> Connectivity["Connectivity"]
    Platform --> Identity["Identity"]
    LZ --> Dev["Development"]
    LZ --> Prod["Production"]
```

| Management group | Existing subscription placement | Responsibility |
| --- | --- | --- |
| Tenant root | Existing organizational root | Governance inheritance and tightly scoped hierarchy administration |
| Platform | None directly | Inheritance boundary for shared platform services |
| Management | One management subscription | Design boundary for centralized logging, security operations and platform tooling |
| Connectivity | One connectivity subscription | Owns the shared hub VNet and its peering ends |
| Identity | One identity subscription | Design boundary for hybrid identity infrastructure. Entra directory objects live in the tenant. |
| Landing Zones | None directly | Governance boundary for application subscriptions |
| Development / Production | One application subscription each | Workload groups owned by application teams, shared spoke and private DNS owned by network administrators |
| Sandbox | One isolated sandbox subscription | Disposable samples with an independent spoke and no hub peering |

```mermaid
flowchart LR
    Tenant["One Entra tenant"] --> Management["Management and identity subscriptions"]
    Tenant --> Connectivity["Connectivity subscription"]
    Tenant --> Dev["Development subscription"]
    Tenant --> Prod["Production subscription"]
    Tenant --> Sandbox["Sandbox subscription"]
    Connectivity --> Hub["Shared hub resource group"]
    Dev --> DevRG["Spoke group and workload groups"]
    Prod --> ProdRG["Spoke group and workload groups"]
    Sandbox --> SandboxRG["Isolated spoke group and workload groups"]
```

The tenant entry point creates management groups and associates explicitly named existing subscriptions. Billing, subscription creation, policy initiatives, directory identities, centralized monitoring and organizational controls require separate decisions and authorization. Use one distinct existing subscription per leaf. Review inheritance and source and destination move permissions before placement. [Management group authorization](https://learn.microsoft.com/en-us/azure/governance/management-groups/overview) · [Management group subscription placement resource](https://learn.microsoft.com/en-us/azure/templates/microsoft.management/2020-05-01/managementgroups/subscriptions)

## Template graph

| Entry point | Scope | Resources and outputs | Parameter examples |
| --- | --- | --- | --- |
| [bootstrap.bicep](../infra/azure/bootstrap.bicep) | Tenant | Management groups and subscription placements. Outputs placement IDs. | `bootstrap.bicepparam` |
| [resource-group.bicep](../infra/azure/resource-group.bicep) | Subscription | One tagged group. Outputs its ID. Use to pre-create each workload group. | `resource-group.bicepparam` |
| [hub.bicep](../infra/azure/hub.bicep) | Connectivity subscription | Resource group, VNet, subnets and NSG. Outputs hub VNet ID. | `hub.bicepparam` |
| [spoke.bicep](../infra/azure/spoke.bicep) | Environment subscription | Group and networking, environment Blob private DNS zone and VNet link, conditional peering modules scoped to both subscriptions. Outputs spoke and zone IDs. | `spoke-{development,production,sandbox}.bicepparam` |
| [workload.bicep](../infra/azure/workload.bicep) | Existing workload resource group | Private Blob account, endpoint and DNS zone group. Outputs account ID, Blob URL and endpoint ID. | `workload-{development,production,sandbox}.bicepparam` |
| [access-group.bicep](../infra/azure/access-group.bicep) | Management group | Assigns Reader to an inspection group. | `access-group.bicepparam` |
| [access-resource-group.bicep](../infra/azure/access-resource-group.bicep) | Network resource group | Assigns Network Contributor to the network administration group. | `access-resource-group.bicepparam` |
| [workload-roles.bicep](../infra/azure/workload-roles.bicep) | Environment subscription | Defines two custom roles without assigning them. Outputs role IDs. | No parameters |
| [access-workload.bicep](../infra/azure/access-workload.bicep) | Existing workload resource group | Assigns a dedicated deployment principal rights on that group and attachment rights on two network resources. Outputs assignment IDs. | `access-workload.bicepparam` |

The [governance templates](../infra/azure/governance) add five more entry points. [Azure Policy as code](azure-policy.md)

All references are local. The reusable [modules](../infra/azure/modules) cover network and subnet rules, peering, private DNS, private Storage and scoped attachment rights. The [parameter examples](../infra/azure/parameters) and [target registry](../infra/azure/targets.example.json) use synthetic IDs. Real subscription locations, consumed address space and repository variables are organizational inputs. Use the plan's exact deployment scope for a workload group. [Bicep deployment scopes](https://learn.microsoft.com/en-us/azure/azure-resource-manager/bicep/deploy-to-resource-group) · [Scope RBAC in Bicep](https://learn.microsoft.com/en-us/azure/azure-resource-manager/bicep/scenarios-rbac)

Run `node scripts/validate-bicep.mjs`. The script downloads Bicep **0.47.16** for the host on first use, checks its published SHA-256, lints and builds every template, builds all parameter examples, verifies their environment and networking values against the target registry, and checks policy traceability and the compiled fixture. Output defaults to `.local-tools/phase4-bicep`. Cached builds use `--no-restore` and disable CLI telemetry. [Pinned release](https://github.com/Azure/bicep/releases/tag/v0.47.16) · [Validation script](../scripts/validate-bicep.mjs)

Management group and placement references use API versions [2023-04-01](https://learn.microsoft.com/en-us/azure/templates/microsoft.management/2023-04-01/managementgroups) and [2020-05-01](https://learn.microsoft.com/en-us/azure/templates/microsoft.management/2020-05-01/managementgroups/subscriptions). Other versions are [resource groups 2024-03-01](https://learn.microsoft.com/en-us/azure/templates/microsoft.resources/2024-03-01/resourcegroups), [VNet 2024-05-01](https://learn.microsoft.com/en-us/azure/templates/microsoft.network/2024-05-01/virtualnetworks), [peering 2024-05-01](https://learn.microsoft.com/en-us/azure/templates/microsoft.network/2024-05-01/virtualnetworks/virtualnetworkpeerings), [NSG 2024-05-01](https://learn.microsoft.com/en-us/azure/templates/microsoft.network/2024-05-01/networksecuritygroups), [endpoint 2024-05-01](https://learn.microsoft.com/en-us/azure/templates/microsoft.network/2024-05-01/privateendpoints), [DNS zone group 2024-05-01](https://learn.microsoft.com/en-us/azure/templates/microsoft.network/2024-05-01/privateendpoints/privatednszonegroups), [private zones and links 2024-06-01](https://learn.microsoft.com/en-us/azure/templates/microsoft.network/2024-06-01/privatednszones/virtualnetworklinks), [Storage 2023-05-01](https://learn.microsoft.com/en-us/azure/templates/microsoft.storage/2023-05-01/storageaccounts), and [RBAC 2022-04-01](https://learn.microsoft.com/en-us/azure/templates/microsoft.authorization/2022-04-01/roleassignments).

Compilation checks syntax, analyzer rules, known resource types, declared parameters and module scopes. Runtime permissions, global storage name availability, quotas, policy, provider registration, resource existence, actual CIDR allocation, route behavior and DNS resolution require evidence from an approved environment.

## Hub, spokes and private Blob

```mermaid
flowchart LR
    Hub["Hub 10.0.0.0/16"] <-->|"Two peerings"| Dev["Development 10.10.0.0/16"]
    Hub <-->|"Two peerings"| Prod["Production 10.20.0.0/16"]
    Dev --> DevDNS["Development Blob private zone"]
    Prod --> ProdDNS["Production Blob private zone"]
    Sandbox["Sandbox 10.30.0.0/16"] --> SandDNS["Sandbox Blob private zone"]
    Sandbox --> PE["Private endpoint in 10.30.2.0/24"]
    PE --> Blob["Workload storage account, private Blob access"]
    PE --> SandDNS
```

| Network | VNet | Workload subnet | Private endpoint subnet |
| --- | --- | --- | --- |
| Hub | `10.0.0.0/16` | `10.0.1.0/24` | `10.0.2.0/24` |
| Development | `10.10.0.0/16` | `10.10.1.0/24` | `10.10.2.0/24` |
| Production | `10.20.0.0/16` | `10.20.1.0/24` | `10.20.2.0/24` |
| Sandbox | `10.30.0.0/16` | `10.30.1.0/24` | `10.30.2.0/24` |

Peerings permit direct VNet access in both directions for their pair. Azure peering is non-transitive. Gateway transit, forwarded traffic, centralized inspection and spoke-to-spoke routing are outside this design. Azure Firewall, VPN Gateway, Bastion and Private DNS Resolver are optional future components. The workload subnet NSG overrides default allow-inbound rules with deny-all ingress, and subnets disable default outbound access. A future design needs explicit egress and inspection rules. The endpoint subnet disables Private Endpoint network policies, so use environment network boundaries and Storage data-plane authorization. [Azure peering](https://learn.microsoft.com/en-us/azure/virtual-network/virtual-network-peering-overview) · [Default outbound access](https://learn.microsoft.com/en-us/azure/virtual-network/ip-services/default-outbound-access) · [Endpoint network policies](https://learn.microsoft.com/en-us/azure/private-link/disable-private-endpoint-network-policy)

Each spoke links only its own private Blob zone with registration disabled. The workload deployment attaches the endpoint to that zone through a zone group. The hub has no links to same-name environment zones. Spoke clients use Azure-provided DNS for this example. The account disables public network access, anonymous Blob access and shared-key authentication. Blob authorization still requires data-plane roles for clients. Other storage subresources would require dedicated endpoints and DNS. [Storage private endpoints](https://learn.microsoft.com/en-us/azure/storage/common/storage-private-endpoints) · [Private endpoint DNS](https://learn.microsoft.com/en-us/azure/private-link/private-endpoint-dns)
