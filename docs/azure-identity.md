# Identity and access

The API and Azure evaluate separate permissions. The API validates tenant-bound tokens against locally configured public keys and evaluates server-owned permissions. Azure Resource Manager and Azure service data planes evaluate Azure RBAC on their own resources. Phase 4 verifies API behavior offline with ephemeral signing keys. Entra metadata retrieval, Azure assignments, PIM and workload identity federation require future provider verification.

## API mode

```mermaid
flowchart LR
    Request["HTTP request"] --> Correlation["Correlation middleware"]
    Correlation --> Auth["Bearer validation"]
    Keys["Trusted RSA public keys"] --> Auth
    Auth --> Policy["Server permission and team check"]
    Registry["Server principal registry"] --> Policy
    Policy --> Operation["Workload, plan or approval use case"]
```

| Mode | Configuration | Behavior |
| --- | --- | --- |
| Trusted local | `API_AUTH_MODE=trusted-local` | Retains Phase 1–3 catalog and execution routes for loopback demos. Azure planning and approval routes require authentication. |
| Entra validation | `API_AUTH_MODE=entra` and `API_AUTH_CONFIG` | Startup fails closed on missing or invalid configuration. Every existing workload and job route requires a validated token. Only health probes and routing errors are public. |

The JSON file contains `tenant_id`, `audience` (API application ID), `allowed_clients` (client application IDs), `keys` (entries with `kid`, `kty: RSA`, `alg: RS256`, public JWK `n` and `e`), and `principals` (each with `object_id`, `permissions` and `teams`). The authentication middleware verifies RS256 against the key selected by `kid` in the trusted file. It matches the tenant-specific public-cloud v2 issuer, exact audience, `tid`, `ver`, `azp`, required `exp` and `nbf` and the configured Entra object ID `oid`. It rejects token-supplied key locations and embedded keys. Delegated callers need the `Fabric.Access` scope. Application callers need `idtyp=app` and matching service app roles, intersected with the server's configured permissions. The [demo](../scripts/phase4-demo.mjs) constructs the configuration from a public JWK and signs ephemeral tokens in memory. [Entra access token validation](https://learn.microsoft.com/en-us/entra/identity-platform/access-tokens) · [Claims validation](https://learn.microsoft.com/en-us/entra/identity-platform/claims-validation)

| API actor | Server permission | Allowed action and scope |
| --- | --- | --- |
| Workload reader | `reader` | Read configured teams' workloads, history, executions, plans and approvals |
| Workload contributor | `contributor` | Create or update a workload for a configured team. An update requires both target and current event owner to equal the authorized team. Ownership stays fixed in Entra mode. |
| Infrastructure planner | `planner` | Generate an offline plan for a team workload at a specific completed revision |
| Infrastructure approver | `approver` | Issue an expiring `what_if` or `apply` approval for a team workload. Requires delegated access and a principal other than the recorded plan author. |
| Platform operator | `operator` | Inspect the global dead-letter list and consume a team-scoped approval issued by a different principal |
| Policy evaluator | `policy_evaluator` | Evaluate a team plan against the activated policy |
| Governance reader | `governance_reader` | Read evaluations, exceptions and evidence of configured teams |
| Exception requester | `exception_requester` | Request a local policy exception. Requires delegated access. |
| Exception approver | `exception_approver` | Review or revoke an exception. A review requires delegated access, and excludes the requester and the plan author. |
| Cost reader | `cost_reader` | Read costs and budget evaluations of configured teams |
| Auditor | `auditor` | Read evidence, costs, budgets and the control report across all teams. Grants no workload access. |
| Host administrator | Local process and database access | Rebuild the projection, recover worker state, import and allocate costs, evaluate budgets and export evidence through CLI commands |

Phase 5 permissions are separate, so no Phase 4 permission includes one of them and trusted-local mode has none. No permissions are inferred from request headers or manifest ownership. An administrator assigns team membership in the config. The workload's registered owner determines access to its stream and history. Keep trusted-local and authenticated deployments on separate databases and protect startup files and database access with host controls. Relevant code lives in [auth.rs](../crates/platform-api/src/auth.rs), [access.rs](../crates/platform-application/src/access.rs) and the [command handler](../crates/platform-application/src/commands.rs).

A live deployment would register the API for v2 tokens, configure delegated scope and app role assignments, enable the `idtyp` optional claim for application tokens, set permitted clients, and use TLS at the API edge. An operator-managed rotation job would obtain metadata from the configured tenant's version-specific OIDC endpoint, validate its issuer against the expected tenant, use only the trusted HTTPS `jwks_uri` and issuer-compatible signing keys, and publish current and overlapping previous keys atomically before restarting API instances. A future dynamic implementation should cache by issuer and key ID, bound refresh on key misses, and fail closed on disagreement. The current implementation consumes a static public-key set. [Microsoft Entra key rollover](https://learn.microsoft.com/en-us/entra/identity-platform/signing-key-rollover)

## Azure permission matrix

The role definitions and assignment templates are reviewable artifacts. Integration review must validate action coverage and effective scopes using the intended identities. [Azure RBAC overview](https://learn.microsoft.com/en-us/azure/role-based-access-control/overview) · [Networking actions](https://learn.microsoft.com/en-us/azure/role-based-access-control/permissions/networking) · [Storage actions](https://learn.microsoft.com/en-us/azure/role-based-access-control/permissions/storage)

| Azure actor | Role or permission | Allowed action | Scope |
| --- | --- | --- | --- |
| Landing zone bootstrap administrator | Eligible Management Group Contributor plus approved source/destination move permissions | Create governance groups and place already provisioned subscriptions. Validate the tenant deployment record permissions too. | Explicit root branch and the affected groups/subscriptions |
| Network administrator | Network Contributor; separately approved group and deployment record permissions for bootstrap | Manage hub/spoke VNets, peering and DNS. Peering needs rights at both VNet ends. | Exact network groups or VNets involved |
| Workload deployment operator or pipeline | Fabric workload deployer | Validate, preview with what-if and write RG deployments, and manage private Storage and private endpoints. No role assignments, deletes, cancellation, key listing or data access are granted by the role. [What-if needs the permissions of a deployment](https://learn.microsoft.com/en-us/azure/azure-resource-manager/bicep/deploy-what-if), and no provider has confirmed this set. | Exact workload resource group |
| Same deployment principal | Fabric private link attachment | Read/join the designated subnet and private zone | Exact endpoint subnet and private DNS zone |
| Infrastructure inspector | Reader | Read control-plane resources and deployment metadata | Selected management group, subscription or resource group |
| Role assignment administrator | Eligible Role Based Access Control Administrator for assignments; separately scoped custom role-definition rights when authoring roles | Create approved assignment or role definitions with applicable assignment conditions | Assignment target, subscription for role definitions |
| Blob client | Storage Blob Data Reader or Blob Data Contributor, per need | Read or write Blob data using Entra | Account or narrower container |
| Ordinary CI | Repository contents read | Compile, lint, test and run local fixtures | GitHub or Azure DevOps build job |

[Network group assignment](../infra/azure/access-resource-group.bicep) · [Inspection assignment](../infra/azure/access-group.bicep) · [Workload role definitions](../infra/azure/workload-roles.bicep) · [Pipeline assignments](../infra/azure/access-workload.bicep)

## PIM operating model

Use eligible Azure resource roles for routine human bootstrap and network maintenance, with active access limited to the activation period. A proposed baseline is one hour, MFA at activation, change ticket and written justification, and independent approval for management-group, production network and role-assignment changes. Review privileges quarterly, record activation, actor, time, scope and linked deployment/audit events, and remove obsolete eligibilities. Maintain separately monitored emergency access accounts with documented responsibilities, periodic exercise and after-action review. Use separate federated automation identities with constrained active roles for reviewed deployment operations. Confirm Entra ID P2 or Entra ID Governance licensing for participants, tenant enrollment, authorized role administrators, approval coverage and audit retention before configuring PIM. [PIM licensing](https://learn.microsoft.com/en-us/entra/id-governance/privileged-identity-management/pim-getting-started) · [Azure resource role settings](https://learn.microsoft.com/en-us/entra/id-governance/privileged-identity-management/pim-resource-roles-configure-role-settings) · [Emergency access](https://learn.microsoft.com/en-us/entra/identity/role-based-access-control/security-emergency-access)

## Proposed deployment federation

```mermaid
flowchart LR
    PR["Ordinary CI, contents read"] --> Artifact["Reviewed immutable artifacts"]
    Artifact --> Protected["Future protected environment or service connection"]
    WhatIf["Reviewed target and explicit what-if approval"] --> Protected
    Apply["Reviewed result and separate apply approval"] --> Protected
    Protected --> Token["Environment-bound OIDC assertion"]
    Token --> Exchange["Entra federated credential exchange"]
    Exchange --> ARM["ARM RBAC at approved scopes"]
```

Use an existing Entra application/service principal or a user-assigned managed identity in the designated tenant. Use separate identities for each repository/environment and isolate production from sandbox. Trust the exact issuer, subject and `api://AzureADTokenExchange` audience. For GitHub, bind the credential to the protected repository environment subject, restrict release branches and require reviewer approval. Grant `id-token: write` only to a future approved deployment job. For Azure DevOps, use an individually authorized ARM workload identity service connection. Copy the exact issuer and subject emitted by that connection. New connections default to the Microsoft Entra issuer. Restrict pipeline permissions, environments and branch checks. Avoid organization-wide pipeline authorization. Grant the resulting service principal object ID the documented workload and attachment roles only within its environment. [GitHub OIDC with Azure](https://learn.microsoft.com/en-us/azure/developer/github/connect-from-azure-openid-connect) · [Azure DevOps service connection](https://learn.microsoft.com/en-us/azure/devops/pipelines/release/configure-workload-identity) · [Issuer migration](https://learn.microsoft.com/en-us/azure/devops/pipelines/release/convert-service-connections)

The [GitHub](../infra/azure/federation/github-sandbox.example.json) and [Azure DevOps](../infra/azure/federation/azure-devops-sandbox.example.json) JSON examples contain synthetic values for review. Normal CI has no federated deployment job.
