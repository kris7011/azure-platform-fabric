# Policy exception review and expiry

Use this when someone requests a local exception or an active one nears its expiry. It never authorizes an Azure Policy exemption.

## Review

1. Read the request with `GET /v1/workloads/{name}/policy-exceptions/{id}` and the cited evaluation. Confirm rule, resource, plan, revision and policy digest.
2. Check that the violation is intended, that a compliant alternative was considered and that the lifetime is the shortest that works.
3. Confirm that you neither requested the exception nor authored the plan. The API refuses both, and a refusal is not a reason to share an identity.
4. Decide with `POST …/decision` and a reason of 10–500 characters without secrets or personal data. The reason is stored permanently.
5. After approval, evaluate the plan again. Only the new evaluation can support an approval. Confirm that the finding is `exempt` and that nothing else blocks.

## Expiry and revocation

Expiry is automatic and uses the database clock. Nothing renews an exception. Before expiry, remove the violation or request a new exception against a fresh evaluation. List exceptions weekly and review every active one.

Revoke when the justification ends, the artifact is withdrawn or the review was wrong. Issued approvals that relied on the exception stop being consumable at once. An approval consumed earlier stays recorded, so decide whether follow-up is needed.

## Conflicts

| Code | Action |
| --- | --- |
| `stale_stream_version` | The workload changed. Create and evaluate a new plan. |
| `policy_changed` | A new bundle is active. Evaluate again and request a new exception. |
| `policy_exception_decided` | Another reviewer decided first. Read the record. |
| `policy_exception_inactive` | Expired, revoked or rejected. Request again if still needed. |
| `policy_rule_not_exemptable` | Fix the artifact. |
| `evidence_integrity_failure` | Stop and follow the [evidence runbook](evidence-export.md). |

[Lifecycle](../policy-exceptions.md)
