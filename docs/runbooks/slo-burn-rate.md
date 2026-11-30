# SLO burn rate

`FabricErrorBudgetBurn` carries the objective in `slo` and the urgency in `pace`.

| Pace | Windows | Burn rate | Meaning for a 30 day budget |
| --- | --- | --- | --- |
| fast | 1 hour and 5 minutes | above 14.4 | Spent in about two days. Act now. |
| medium | 6 hours and 30 minutes | above 6 | Spent in about five days. Act today. |
| slow | 3 days and 6 hours | above 1 | Spent before the window ends. Plan a correction. |

1. Read the observed share of the 30 day window and the number of eligible events on the [SLO dashboard](../../infra/observability/grafana/dashboards/slo-recovery.json). With a small share, the remaining budget is provisional. With few events, one failure moves the ratio a lot.
2. Confirm that the failure continues. The short window ends the alert soon after the failure stops, while the long window keeps showing the spent budget.
3. Follow the runbook for the objective.

   | Objective | Next step |
   | --- | --- |
   | `api_availability` | [Server errors](api-incidents.md#elevated-server-errors) |
   | `api_latency` | [High latency](api-incidents.md#high-latency). Failed requests also miss this objective, so check availability first. |
   | `execution_reliability` | [Dead letters](dead-letter-recovery.md) |
   | `queue_timeliness` | [Queue backlog](queue-backlog.md) |

4. If both API objectives burn together with the database alerts, the database is the likely cause and needs one response.
5. Do not change an objective, an exclusion or a minimum event count during an incident. A requeue after correction adds a later success and does not remove the recorded failure.
6. Afterwards, record the start, the end, the spent share of the budget and the change that prevents a repetition. When a budget is overspent, reliability work takes priority over new features for that indicator.

The objectives are illustrative. They describe no agreement with a user and no production measurement. [Definitions and limits](../slo.md)
