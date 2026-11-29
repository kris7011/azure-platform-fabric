# FinOps data model and allocation

Cost data in this repository is synthetic. Amounts are invented for the examples and are not Azure prices, estimates from a price sheet or billing data.

```mermaid
flowchart LR
    File["Versioned synthetic dataset"] --> Validate["Typed validation"]
    Targets["Trusted target registry"] --> Validate
    Validate --> Import["Atomic idempotent import"]
    Import --> Records[("Append-only cost records")]
    Records --> Allocate["Allocation by period, currency and basis"]
    Events["Workload event history"] --> Allocate
    Plans["Sealed plan scopes and cost identifiers"] --> Allocate
    Policy["Shared cost policy"] --> Allocate
    Allocate --> Lines[("Run and lines")]
    Lines --> Reports["Workload, team and audit reports"]
    Lines --> Budgets["Budget evaluation"]
```

## Money

`Amount` is an `i64` count of millionths of a currency unit. Input is a plain decimal string with at most six fractional digits and an absolute limit of one billion units per record. JSON numbers, exponents, signs other than a leading minus, separators and extra digits are rejected. Sums are checked for overflow. No floating-point type is used. Currencies are `DKK`, `EUR` and `USD`, and nothing converts or adds across them. [Implementation](../crates/platform-domain/src/finops.rs)

| Basis | Meaning |
| --- | --- |
| `actual` | Charges as invoiced |
| `amortized` | Prepaid charges spread over their usage |
| `estimated` | Estimated charges |

A dataset has one basis. Costs are stored, allocated, reported and budgeted per billing month, currency and basis, and the groups are never combined. `usage` amounts cannot be negative, `credit` amounts cannot be positive, and `adjustment` may be either. Credits and adjustments follow the same allocation as usage, so they reduce the workload or pool they name.

## Import

`platform-api import-costs FILE` is a local command with no HTTP route. A dataset states its schema, ID, `synthetic_fixture` provenance, basis and 1–5,000 records of at most 4 MiB in total. Each record holds a stable ID, usage period, billing month, tenant, subscription, environment, resource group, resource ID, service and charge category, currency, amount and either an allocation tag, a shared pool or neither. [Example](../examples/finops/synthetic-costs.v1.json)

Validation requires the configured tenant, a known landing zone subscription with its own environment, a resource ID inside its subscription and group, and a half-open usage period inside the billing month. The caller's environment is compared with the registry and is never trusted on its own.

| Situation | Result |
| --- | --- |
| Same dataset again | Replayed. Nothing is inserted. |
| Same dataset ID, other content | Rejected |
| Known record ID, same content, other dataset | Skipped |
| Known record ID, other content | The whole dataset is rejected |
| Correction | A new `adjustment` record with its own ID |

Records, dataset and evidence commit together under the FinOps lock.

## Allocation

`platform-api allocate-costs YYYY-MM POLICY` processes each currency and basis of a month.

A direct cost needs three agreeing sources: the tag `team--workload`, the workload's event history with that team as its only owner in the usage period, and a sealed plan for the same resource group and cost identifier created before the period ended. The tag alone has no authority. The current owner is never consulted, so a later transfer does not move earlier costs.

A shared cost names a pool. The [allocation policy](../examples/finops/allocation-policy.v1.json) lists its eligible workloads with equal or whole-number weights. Each share is `amount × weight ÷ total weight` rounded down to a millionth. Remaining millionths go one each to the largest remainders, and ties go to the workload name that sorts first. Negative amounts use the same rule on their magnitude. A target whose historical owner is unresolved keeps its share as unallocated instead of increasing the others.

| Unallocated reason | Cause |
| --- | --- |
| `untagged` | No tag or pool |
| `no_ownership_evidence` | No event before the end of the period |
| `ownership_changed_in_period` | Several owners in the period |
| `ownership_time_unknown` | Migrated registration without a recorded time |
| `tag_team_does_not_match_history` | Tag names another team |
| `no_plan_evidence_for_resource` | No matching sealed plan |
| `unknown_shared_pool` | Pool missing from the policy |
| `shared_target_…` | One of the reasons above for a shared target |

Every run verifies that the source total equals allocated plus unallocated, and a database check repeats it. A run stores its policy digest and version, input digest, totals and lines. Each line has its source record, historical owner, ownership event, amount and reason. Equal inputs return the existing run, and changed inputs add a new one. Reports use the latest run and name it. [Tests](../crates/platform-api/tests/postgres/finops.rs)

## Reports

| Path | Permission |
| --- | --- |
| `GET /v1/workloads/{name}/costs?billing_period=YYYY-MM` | `cost_reader` for the current owner. Rows are limited to the caller's teams. |
| `GET /v1/teams/{team}/costs?billing_period=YYYY-MM` | `cost_reader` for that team |
| `GET /v1/audit/costs?billing_period=YYYY-MM` | Global `auditor`. Includes unallocated costs. |

The cost page cursor is a position within the latest run. Compare `run_id` across pages and start again if it changes.

## Azure Cost Management and FOCUS

A future adapter would read a Cost Management export under separate authorization, store it as provider evidence and keep synthetic data apart. Azure offers actual, amortized and FOCUS cost exports. The table shows the intended mapping, which is unimplemented. [FOCUS schema](https://learn.microsoft.com/en-us/azure/cost-management-billing/dataset-schema/cost-usage-details-focus) · [Exports](https://learn.microsoft.com/en-us/azure/cost-management-billing/costs/tutorial-improved-exports)

| Local field | FOCUS column |
| --- | --- |
| Amount, `actual` basis | `BilledCost` |
| Amount, `amortized` basis | `EffectiveCost` |
| Currency | `BillingCurrency` |
| Billing month | `BillingPeriodStart`, `BillingPeriodEnd` |
| Usage period | `ChargePeriodStart`, `ChargePeriodEnd` |
| Charge category | `ChargeCategory` |
| Subscription | `SubAccountId` |
| Resource | `ResourceId` |
| Allocation tag | `Tags` |

FOCUS amounts can carry more digits than this model, exports can restate earlier days and one export can contain several currencies. An adapter needs explicit rules for each before any provider value is imported. Azure cost allocation rules redistribute costs in reports without changing the invoice and are separate from this local allocation. [Azure cost allocation](https://learn.microsoft.com/en-us/azure/cost-management-billing/costs/allocate-costs) · [Budgets](budgets.md)
