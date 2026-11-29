# Budgets and threshold evaluation

`platform-api evaluate-budgets FILE` compares configured budgets with the latest allocation runs and stores the result. Budgets report. They are not spending caps, send no notifications and never stop or delete a resource.

```mermaid
flowchart LR
    Config["Versioned budget configuration"] --> Evaluate["Evaluate budget"]
    Runs[("Latest allocation runs")] --> Select["Lines for scope, months, currency and basis"]
    Select --> Evaluate
    Evaluate --> State{"Highest reached threshold"}
    State -->|"none"| Below["below_thresholds"]
    State -->|"under 100 percent"| Reached["threshold_reached"]
    State -->|"100 percent or more"| Exhausted["budget_reached"]
    Below --> Store[("Append-only evaluation and evidence")]
    Reached --> Store
    Exhausted --> Store
```

## Configuration

A budget has an ID, a version, a scope, a first and last billing month (at most 12 months), a currency, a basis, an amount and one to five strictly increasing percentage thresholds from 1 to 1000. The [example](../examples/finops/budgets.v1.json) uses 50, 80 and 100. Reusing an ID and version with other content is rejected. Increase the version to change a budget.

| Scope | Included allocation lines |
| --- | --- |
| `workload` | Direct and shared lines of the workload |
| `team` | Lines whose historical owner is the team |
| `environment` | Lines in the environment, including unallocated costs of its subscription |
| `subscription` | Lines whose source record belongs to the subscription, including unallocated costs |

Shared costs belong to the consuming workload's environment and to the source record's subscription. The sum over subscriptions and the sum over environments therefore divide the same total differently.

## Calculation

A threshold is reached when `cost × 100 ≥ amount × percent` in exact integers, so the boundary itself counts. Utilization is in hundredths of a percent, rounded toward zero. A zero budget has no utilization, and any positive cost reaches every threshold. Zero or negative cost reaches none. Negative budgets are rejected. `remaining` is negative after an overrun.

A month without a matching allocation run is listed in `missing_periods`. Its cost is unknown, so a result with missing months is incomplete and not zero spend.

Each evaluation stores the budget digest, scope, months, currency, basis, amount, allocated cost, remaining amount, utilization, thresholds, state, allocation run IDs, missing months, source class and time. Unchanged inputs return the stored evaluation. [Domain](../crates/platform-domain/src/finops.rs) · [Service](../crates/platform-application/src/finops/budget.rs)

## Access

| Path | Permission |
| --- | --- |
| `GET /v1/workloads/{name}/budgets` | `cost_reader` for the current owner. Results that span several historical teams are excluded. |
| `GET /v1/teams/{team}/budgets` | `cost_reader` for that team |
| `GET /v1/audit/budgets` | Global `auditor` |

## Azure budgets

[budget.bicep](../infra/azure/governance/budget.bicep) is a reviewable subscription budget with the same thresholds. It uses a placeholder contact and is not deployed. Azure evaluates budgets about once a day on actual cost and sends notifications. It does not stop consumption, and amortization is not included. A provider budget and a local evaluation can therefore differ. [Azure budgets](https://learn.microsoft.com/en-us/azure/cost-management-billing/costs/tutorial-acm-create-budgets) · [Cost Management](https://learn.microsoft.com/en-us/azure/cost-management-billing/costs/overview-cost-management) · [Breach runbook](runbooks/budget-breach.md)
