# Governance-aware approvals

When a policy is activated, an infrastructure approval is issued and consumed only with current governance evidence. The Phase 4 checks on operation, binding, independence, expiry and single use still apply.

```mermaid
sequenceDiagram
    actor Approver
    actor Operator
    participant API as Planning service
    participant DB as PostgreSQL transaction
    Approver->>API: Approve plan with evaluation_id
    API->>DB: Stream lock, then shared policy lock
    API->>DB: Head event, plan, active bundle, evaluation, exceptions
    API->>API: Verify digests, recompute findings, require allowed
    API->>DB: Approval, governance binding and evidence
    DB-->>Approver: Commit
    Operator->>API: Validate approval
    API->>DB: Same locks and reads
    API->>API: Recompute and compare with the bound evidence
    alt Everything still holds
        API->>DB: Conditional update at one clock reading, and evidence
        DB-->>Operator: validated_offline, cloud execution disabled
    else Policy, revision, artifact, age or exception changed
        API-->>Operator: Typed conflict and rollback
    end
```

## What is checked

Both operations verify, in one transaction:

1. The workload head, receipt, plan content and artifact digests are current.
2. The activated bundle equals the instance's bundle.
3. The evaluation belongs to this plan, reproduces its digest, uses the activated bundle and is younger than `max_evaluation_age_seconds`.
4. Findings recomputed from the current template and parameters equal the evaluated findings.
5. Every exception the snapshot relied on is active now.
6. The snapshot and the recomputed decision are both `allowed`.

The approval stores the evaluation ID, evaluation digest and policy digest. Consumption compares them again. The conditional update uses one database clock reading for the approval, evaluation and exception limits, so none of them can expire between check and write.

## Concurrency

Workload commands, evaluations, exception decisions, approvals and consumption take the same per-stream advisory lock. A revocation therefore commits either before consumption, which then fails, or after it. Decisions hold a shared policy lock and activation takes it exclusively, so a bundle cannot change during a decision. Lock order is stream, policy, evidence. Evidence is written in the same transaction, and a failure to write it rolls back the decision. [Tests](../crates/platform-api/tests/postgres/governance.rs)

## Compatibility

| Record | Behavior |
| --- | --- |
| Phase 4 plan (`azure-plan/v1`) | Readable with its original bytes and digests. Its template has no cost tag, so it cannot satisfy the baseline. |
| New plan (`azure-plan/v2`) | Adds `costAllocation` and `cost_allocation`. The contract follows from the parameters that the compiled template declares. |
| Approval without a governance binding | Consumable only while no policy is activated. Enforcement returns `governance_required`, and nothing upgrades the record. |
| `legacy-ungoverned` instance | Keeps Phase 4 behavior for regression. It refuses approvals as soon as a policy is activated in the same database. |
| Governed approval on an ungoverned instance | Refused |

Enforcement can be turned off only by removing the activation row with direct database access. That is outside the application boundary and belongs in database change control.

Consumption still records `validated_offline`. The API and worker contain no Azure client, credential or apply route. [Phase 4 planning contract](azure-planning.md) · [Evaluation](local-governance.md) · [Exceptions](policy-exceptions.md)
