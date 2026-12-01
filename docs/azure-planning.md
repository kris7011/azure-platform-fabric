# Offline Azure planning and approvals

Phase 4 translates completed workload intent into a reviewable Azure artifact. An offline plan records intended parameters, target and constraints from local evidence. Bicep compilation emits ARM template JSON and lint diagnostics. Live ARM what-if would query Azure state and require provider permissions. Apply would mutate Azure. The API and worker have no Azure client, execution path or Azure credentials. [Bicep what-if behavior and permissions](https://learn.microsoft.com/en-us/azure/azure-resource-manager/bicep/deploy-what-if)

## Generate and inspect

```mermaid
flowchart LR
    Manifest["Versioned workload manifest"] --> Event["Immutable event"]
    Event --> Receipt["Durable local execution receipt"]
    Receipt --> Plan["Offline plan"]
    Target["Validated environment registry"] --> Plan
    Bicep["Offline Bicep build"] --> Template["Compiled workload JSON"]
    Template --> Plan
    Plan --> Artifacts["Scope, exact parameter bytes and digests"]
    Artifacts --> Review["Independent approval"]
```

Set `AZURE_PLAN_TARGETS` to an operator-owned JSON file matching [targets.example.json](../infra/azure/targets.example.json). Set `AZURE_PLAN_TEMPLATE` to `workload.json` compiled by the [validation script](../scripts/validate-bicep.mjs). Both settings are required when configuring planning. Keep them read-only. Any mismatch in schema, target isolation, region or network checks fails startup. The configured target and template are loaded once at startup. Deploy new configuration together across API replicas and retain the compiled bytes with review evidence. [Landing zones](azure-landing-zones.md) · [API authentication](azure-identity.md)

| Manifest environment | Azure environment | Subscription rule |
| --- | --- | --- |
| `development` | `development` | Explicit development subscription |
| `production` | `production` | Separate production subscription |
| `staging` | `sandbox` | Isolated sandbox subscription |

The registry uses West Europe and North Europe and enforces distinct non-nil subscription UUIDs and non-overlapping private IPv4 ranges. The workload and private endpoint subnets must fit inside their VNet and be disjoint. Set the corresponding network parameters in reviewed bootstrap artifacts. Azure network configuration remains a declared assumption in the workload plan. The API never takes routes, template names or target substitutions from an HTTP caller.

The service locks the workload stream and matches the requested revision to the head event and its successful, applied receipt. Legacy registrations and events without receipts are ineligible. The plan records the workload, owner, both environment names, stream version, event ID, receipt job ID, tenant and subscription, resource group scope, region, declared network, digests, author and creation time. It creates Azure-compliant names deterministically using tenant, subscription, environment and workload. Bicep adds environment, workload, owner and `costAllocation` tags. The cost identifier is derived as `team--workload` from recorded ownership, and the manifest contract is unchanged. A template that declares the `costAllocation` parameter produces `azure-plan/v2`. The Phase 4 template without it still produces `azure-plan/v1` with the original bytes and digests. Pre-create the group at the exact plan scope through the separately scoped resource group template.

### Digests

`template_digest` is lowercase SHA-256 of the exact compiled file. `parameter_digest` hashes the literal UTF-8 bytes of the returned `parameters_json` string after decoding the outer JSON response. Save those bytes verbatim with no newline or reformatting. The parameters use compact JSON in stable lexicographic key order. The artifact ID hashes the JSON tuple of the schema label `platform.fabric/azure-artifact/v1` and typed content. The plan digest hashes the tuple of `platform.fabric/offline-plan/v1`, artifact ID, typed content, database creation timestamp in Unix milliseconds and author. Typed content serializes using its declared field order and UUIDs in hyphenated form. These are repository-specific v1 serialization rules. Parallel or repeated creation returns the first persisted record for the same content, including its original author and timestamp.

The client recomputes artifact digests from the bytes it inspected. For validation, the service checks the submitted digest claims against the signed-in approver's stored binding, rehashes the stored parameters, and compares regenerated content from the current event, receipt, and trusted template/configuration. A modified review file has a different digest. Reusing a digest without recomputing it provides no evidence about a client's local bytes. A future executor must hash its own inputs and use those exact bytes for its provider call.

## HTTP reference

Routes stay under `/v1/workloads/{name}/azure-plans`. Requests use JSON and the existing 4 KiB limit. Point reads take one artifact ID (64 lowercase hex characters) or one approval ID (non-nil hyphenated UUID). Phase 7 added one collection, `GET` on the base path, which lists the plans of the caller's teams in creation order with the same 50-entry cap. [Plan list](developer-portal.md#api-additions)

| Method and suffix | Permission | Successful result |
| --- | --- | --- |
| `POST` | Planner with team access | `200` and the durable plan. Send `{"stream_version":1}`. |
| `GET /{plan_id}` | Reader with team access | `200` and the plan, including parameters and digests |
| `POST /{plan_id}/approvals` | Delegated approver with team access | `201` and the durable approval |
| `GET /{plan_id}/approvals/{approval_id}` | Reader with team access | `200`, binding, expiry flag, and consumption evidence |
| `POST /{plan_id}/approvals/{approval_id}/validate` | Operator with team access | `200` and `validated_offline`; consumes the approval |

Issuance takes `{"ttl_seconds":120,"check":{"operation":"what_if","binding":{...}}}`. Validation takes the `check` object alone. Copy `stream_version`, `tenant_id`, `subscription_id`, `deployment_scope`, `template_digest` and `parameter_digest` from plan content and `plan_digest` from the plan envelope into `binding`. Check your own artifact bytes before submitting. Use `what_if` or `apply` for the operation. Expiry is limited to 1–3600 seconds. Error envelopes preserve correlation IDs. Unauthenticated requests receive `401` and disallowed actors receive `403`. Missing evidence returns `404`. Stale streams, changed bindings, wrong operations, expiry and replay return distinct `409` codes.

With an activated policy, issuance also takes `evaluation_id`, and both operations revalidate governance evidence. [Governance-aware approvals](governance-approvals.md)

## Approval lifecycle

```mermaid
stateDiagram-v2
    [*] --> PlanCreated
    PlanCreated --> Approved: independent approver binds one operation
    Approved --> Expired: expiry reached
    Approved --> Stale: workload or artifact changed
    Approved --> Consumed: independent operator validates exact binding
    Consumed --> [*]: local validation recorded
```

Migration `0004` adds plan and approval tables. Existing events and receipts remain the sources of truth. The command handler and planning operations use the same advisory transaction lock for each stream. PostgreSQL checks expiry against its own clock and records the approver, consuming identity and consumption timestamp without a partial state. A repeated or concurrent attempt gets at most one success per approval. The recorded plan requester cannot approve their own plan. The approver cannot validate their own approval. Approval IDs are generated by the service and backed by durable rows; client-supplied identities have no authority.

The response always includes `cloud_execution_enabled: false`. An apply approval is distinct from a what-if approval. Before any future execution, require independent Azure authorization, a protected deployment identity, diagnostics and audit records, and a separately reviewed apply approval bound also to fresh provider what-if evidence. [Future sandbox runbook](runbooks/azure-sandbox.md)

## Demonstration

From the repository root with Docker and Node.js 22 or newer, run `node scripts/phase4-demo.mjs`. It builds the full Bicep graph, generates an in-memory fixture identity, starts an isolated Compose project, submits manifest intent through HTTP and waits for the worker receipt. It then verifies exact artifact bytes and exercises approval, replay and stale-revision checks. Cleanup removes the named project's containers, volume, local image tags and temporary files. [Demo source](../scripts/phase4-demo.mjs) · [PostgreSQL integration suite](../crates/platform-api/tests/postgres/planning.rs)
