# Policy exception lifecycle

A local exception lets one violated rule on one resource of one sealed plan pass the platform's gate for a limited time. It is not an Azure Policy exemption and creates nothing in Azure.

```mermaid
stateDiagram-v2
    [*] --> Requested: requester cites a non-compliant finding
    Requested --> Active: independent approver approves
    Requested --> Rejected: independent approver rejects
    Requested --> Expired: database time reaches expiry
    Active --> Revoked: exception approver revokes
    Active --> Expired: database time reaches expiry
    Rejected --> [*]
    Revoked --> [*]
    Expired --> [*]
```

## Binding and authority

The requester names a plan, an evaluation, a rule, a resource, a justification of 10–500 characters and a lifetime. The service requires a `non_compliant` finding with exactly that rule and resource in that evaluation. It copies the workload, owner, revision, tenant, subscription, scope, template and parameter digests, rule version and policy digest from trusted records. There is no wildcard form, and only one open exception can cover a finding.

| Rule | Enforcement |
| --- | --- |
| Requester and approver are different principals | Service check and a database check constraint |
| The plan author cannot approve | Service check |
| Request and review need a delegated user | Service check |
| Permissions and team match the recorded owner | Service check on current and recorded owner |
| Plan, revision and policy are current at request and review | Rechecked under the stream and policy locks |
| Expiry uses the database clock | Domain lifecycle, checked at evaluation, approval and consumption |
| One review and one revocation | Primary keys and the stream lock |
| Requests and decisions are append-only | Triggers. A decision never changes the request row. |

Exempt: `allowed-locations` and the six Storage rules. Never exempt: `artifact-structure`, `require-owner-tag`, `require-environment-tag` and `require-cost-allocation-tag`. Authentication, team authorization, artifact digests, approval identity checks and the absence of cloud execution are code, not rules, so no exception can refer to them.

A revocation removes authority, so it needs neither a current plan nor independence. An exception approver who reviewed a request may also revoke it.

## HTTP reference

| Method and path | Permission |
| --- | --- |
| `POST /v1/workloads/{name}/policy-exceptions` | `exception_requester` |
| `POST /v1/workloads/{name}/policy-exceptions/{id}/decision` with `decision` (`approve`, `reject`, `revoke`) and `reason` | `exception_approver` |
| `GET /v1/workloads/{name}/policy-exceptions` and `/{id}` | `governance_reader` |

Conflicts use `policy_exception_exists`, `policy_exception_decided`, `policy_exception_inactive`, `policy_rule_not_exemptable`, `azure_binding_mismatch`, `policy_changed` and `stale_stream_version`. [Review runbook](runbooks/policy-exceptions.md)

## Azure exemptions

A real exemption is a `Microsoft.Authorization/policyExemptions` resource at a scope, has the category `Waiver` or `Mitigated`, and needs `exempt/Action` on the assignment. Azure keeps the object after `expiresOn` and stops honoring it. The [example template](../infra/azure/governance/exemption.example.bicep) accepts exactly one reference ID and requires an expiry. Creating one would need separate authorization and provider evidence. [Exemption structure](https://learn.microsoft.com/en-us/azure/governance/policy/concepts/exemption-structure)
