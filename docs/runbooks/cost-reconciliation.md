# Cost dataset reconciliation

Use this when an import is rejected, totals look wrong or a correction is needed. Cost data is append-only.

## Rejected import

Nothing is stored when an import fails.

| Message | Action |
| --- | --- |
| `invalid FinOps document` | Fix the schema, provenance, size or duplicate record IDs. |
| `record N: …` | Fix that record. Check amount format, sign, period, subscription, environment and resource group. |
| `dataset ID is already bound to different content` | Use a new dataset ID for new content. Keep the original file for comparison. |
| `a source record ID is already bound to different content` | Do not reuse the ID. Submit the difference as an `adjustment` record. |

## Correction

1. Find the original record, its dataset and the runs that used it.
2. Create a dataset with a new ID holding one `adjustment` record per correction. Use the same period, currency, basis and attribution, and the signed difference as amount.
3. Import it, then run `allocate-costs` for the month. A new run replaces the previous one in reports, and the previous run stays stored.
4. Run `evaluate-budgets` so that budgets refer to the new run.

## Reconcile totals

1. Add the amounts of the source files per month, currency and basis, counting each record ID once.
2. Compare with `source_total` of the latest run. A difference means a missing import or a run older than the latest import.
3. Confirm `source_total = allocated_total + unallocated_total`. The service and the database both enforce it.
4. Review unallocated lines by reason. `no_plan_evidence_for_resource` and `tag_team_does_not_match_history` usually mean a resource created outside the platform or a wrong tag. Fix the source and do not edit history.
5. `stored evidence does not match its digest` means a record changed outside the importer. Stop and follow the [evidence runbook](evidence-export.md#integrity-failure).

[Import and allocation rules](../finops.md)
