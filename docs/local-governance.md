# Local governance evaluation

The API evaluates the exact compiled template and parameter bytes behind a sealed plan. The caller names a plan and supplies no resource properties, findings or outcomes.

```mermaid
flowchart LR
    Template["Operator-owned compiled template"] --> Reader["Constrained ARM reader"]
    Params["Sealed parameter bytes"] --> Reader
    Reader --> Graph["Resources and problems"]
    Bundle["Activated policy bundle"] --> Rules["Typed Rust rules"]
    Graph --> Rules
    History["Owner, environment and cost identifier from the plan"] --> Rules
    Rules --> Findings["Findings and artifact digest"]
    Exceptions["Active exceptions at database time"] --> Decision["Allowed or blocked"]
    Findings --> Decision
    Decision --> Snapshot[("Immutable evaluation snapshot")]
```

## Reader

[arm.rs](../crates/platform-application/src/governance/arm.rs) resolves literals, `parameters`, `variables`, `format` with plain placeholders, `concat` of strings and two-argument `resourceId`. It follows nested deployments only when they are inline, use inner scope and incremental mode. Depth, resource count, text length and evaluation steps are bounded. It is not an ARM interpreter.

Anything else is unresolved or a structural problem: conditions, copy loops, linked templates, cross-scope deployments, child resources, other functions, property access, unknown template sections, undeclared or invalid parameters, duplicate resource identities, and property names that differ only by case. Neither is ever treated as compliant.

## Outcomes

| Outcome | Meaning | Deny rule | Audit rule |
| --- | --- | --- | --- |
| `compliant` | The artifact contains the required value | Passes | Passes |
| `non_compliant` | The value is missing or different | Blocks | Reported |
| `exempt` | A violation is covered by an active, exactly scoped local exception | Passes | Reported |
| `not_applicable` | The rule does not apply to the resource type, or the type is global | Passes | Passes |
| `indeterminate` | The required value or structure cannot be resolved | Blocks | Reported |

An exception can only cover `non_compliant`. A template that deploys nothing, or that contains an unsupported resource type, is indeterminate. Explanations are fixed sentences and never repeat template values. `artifact-structure` and the three tag rules always deny and can never be exempted, because they protect integrity, ownership and cost attribution. [Domain rules](../crates/platform-domain/src/governance.rs)

## Policy bundle

[policy-bundle.json](../infra/azure/governance/policy-bundle.json) lists every rule with a version and effect, the allowed locations, the maximum evaluation age and the maximum exception lifetime. The bundle digest covers the canonical document and the evaluator version, so formatting and list order do not matter and any rule change does. Startup activates the configured bundle in PostgreSQL. Versions only increase, and the same version with different content is refused.

The activated row applies to every API instance on the database. An instance with another bundle, or with none, refuses to issue or consume approvals. Deploy a new version by increasing `version` and replacing all instances together. During a rolling change the older instances fail closed.

| Variable | Values |
| --- | --- |
| `GOVERNANCE_MODE` | `enforced` or `legacy-ungoverned`. Required whenever Azure planning is configured. |
| `GOVERNANCE_POLICY` | Path to the bundle, required with `enforced` |

## Snapshot

Each evaluation stores its ID, plan ID and digest, workload, owner, revision, event, tenant, subscription, scope, template and parameter digests, policy name, version and digest, evaluator version, evaluator principal, correlation ID, database time, provenance, all findings and two digests. `artifact_findings_digest` covers the findings before exceptions and is equal for equal inputs. `evaluation_digest` covers the whole record. Repeating an evaluation creates a new snapshot. Update, delete and truncate are rejected by a trigger.

## HTTP reference

| Method and path | Permission |
| --- | --- |
| `POST /v1/workloads/{name}/azure-plans/{plan_id}/policy-evaluations` with `{}` | `policy_evaluator` |
| `GET /v1/workloads/{name}/policy-evaluations` | `governance_reader` |
| `GET /v1/workloads/{name}/policy-evaluations/{id}` | `governance_reader` |

Collections accept `after` and `limit` (1–50) and return `items` and `next_after`. All routes require the permission for the workload's current owner, and every row must also belong to one of the caller's teams.

An allowed offline result describes one artifact under one bundle. It does not show that a resource exists, that Azure Policy would accept it or that a tenant is compliant. [Azure definitions](azure-policy.md) · [Approval gate](governance-approvals.md) · [Evaluator tests](../crates/platform-application/src/governance/rules/tests.rs)
