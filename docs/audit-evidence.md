# Audit evidence and provenance

`audit_evidence` links durable records through stable identities. Each row names its source record, owner, actor, time, correlation and content digest.

```mermaid
flowchart TD
    Event["Workload event"] --> Receipt["Execution receipt"]
    Receipt --> Plan["Infrastructure plan and author"]
    Bundle["Policy bundle activation"] --> Evaluation["Policy evaluation"]
    Plan --> Evaluation
    Evaluation --> Request["Exception request"]
    Request --> Review["Review or revocation"]
    Review --> Evaluation
    Evaluation --> Issued["Approval issued by approver"]
    Issued --> Consumed["Approval consumed by operator"]
    Dataset["Synthetic cost dataset"] --> Run["Allocation run"]
    Plan --> Run
    Event --> Run
    Run --> Costs["Workload cost allocation"]
    Run --> Budget["Budget evaluation"]
```

## Record

| Field | Rule |
| --- | --- |
| `evidence_id` | SHA-256 of the JSON tuple `[schema, kind, source_id]`. The same source always has the same ID. |
| `schema` | `platform.fabric/evidence/v1` |
| `source_class` | Determined by `kind` in code |
| `workload`, `team`, `stream_version` | Recorded owner and revision where applicable |
| `actor` | Verified principal. Absent for events, receipts, bundle activation and local administration. |
| `occurred_at_ms` | UTC Unix milliseconds from the source record |
| `correlation_id` | Request or command correlation. Absent on records that earlier phases stored without one. |
| `content`, `content_digest` | Exact compact JSON and its SHA-256 |
| `record_digest` | SHA-256 of the JSON tuple of every other field, with `content_digest` in place of `content` |

| Source class | Kinds |
| --- | --- |
| `local_observed` | Events, receipts, plans, approvals, exceptions, bundle activation, and since Phase 6 [backup verifications, restore verifications and recovery drills](recovery.md#evidence) |
| `offline_evaluation` | Policy evaluations |
| `synthetic_fixture` | Cost datasets, allocation runs, workload allocations, budget evaluations |
| `provider_observed` | Reserved. No kind maps to it, and a database check rejects it. |

Governed operations write evidence in their own transaction. Events and worker receipts are sealed later, when a plan is evaluated or an export runs, so the command and worker paths stay unchanged. The registry is therefore complete for a workload only as of its latest collection. A fact that differs from an existing record under the same identity is an error. For Phase 4 approvals the issue time was not stored, so their evidence uses the plan time, which is the earliest possible one.

Content holds identifiers, digests and outcomes. Justifications, review reasons, tokens, keys, templates and database errors are not copied into it.

## Reading and exporting

`GET /v1/workloads/{name}/evidence` needs `governance_reader` and returns rows for the caller's teams. `GET /v1/audit/evidence` needs the global `auditor` permission. Pages hold at most 50 rows and every row is verified when read. A page shows committed rows only, so use an export when a fixed range matters.

`platform-api export-evidence (--all | WORKLOAD) [THROUGH]` is a local command. It collects missing evidence, waits for evidence writers to finish, fixes the highest sequence and prints JSON Lines: a header, one record per line and a trailer with the SHA-256 of all preceding bytes. Passing an earlier sequence reproduces that export byte for byte. [verify-evidence.mjs](../scripts/verify-evidence.mjs) recomputes every digest without the platform. [Runbook](runbooks/evidence-export.md)

## Integrity boundary

Append-only triggers stop accidental and application-level rewrites. Digests expose a changed row that was not resealed. Neither stops a database owner or host administrator, who can disable triggers, recompute digests, delete rows or restore an older backup. Exports are unsigned and have no trusted timestamp. Stronger assurance needs separate database roles, external immutable storage and signing outside the platform's control. No such control is implemented, and the registry is not described as tamper-proof.
