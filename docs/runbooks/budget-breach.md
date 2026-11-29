# Budget breach investigation

Use this when an evaluation is `threshold_reached` or `budget_reached`. All current cost data is synthetic, so these steps are exercised with fixtures only.

1. Read the evaluation with `GET /v1/teams/{team}/budgets` or the audit path. Note the budget version, months, currency, basis, `allocation_runs` and `missing_periods`.
2. Resolve missing months first. A missing month is unknown cost.
3. Read the cost report for the same month and compare `run_id` with the evaluation. Evaluate again if a newer run exists.
4. Separate direct from shared cost. For shared cost, check the pool, weights and policy version of the run. For direct cost, trace the record to its resource, plan and ownership event.
5. Check unallocated cost. A growing unallocated amount can hide a breach elsewhere.
6. Look for an import or allocation error before acting on the workload: a new dataset, a changed policy, a missing credit or an ownership transfer. Follow the [reconciliation runbook](cost-reconciliation.md).
7. Discuss options with the owner: reduce usage, change the design, accept the cost or raise the budget with a new version. Record the decision in the change system.

Never delete, stop or scale a resource because of an evaluation alone. A local evaluation is not a bill, and an Azure budget does not stop spending either. [Budget semantics](../budgets.md)
