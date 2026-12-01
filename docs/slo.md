# Service level indicators and objectives

The objectives are illustrative engineering targets for the local measurement model. They are not service level agreements, and a local run does not show 30 day reliability. Rules: [slo.yaml](../infra/observability/prometheus/slo.yaml). Tests with synthetic series: [tests/slo.yaml](../infra/observability/prometheus/tests/slo.yaml). Dashboard: [slo-recovery.json](../infra/observability/grafana/dashboards/slo-recovery.json).

| | API availability | API latency | Execution reliability | Queue timeliness |
| --- | --- | --- | --- | --- |
| Objective | 99.9 percent | 95 percent | 99 percent | 95 percent |
| Numerator | Eligible requests that succeeded | Eligible requests that succeeded within 300 ms | Terminal outcomes `succeeded` | First attempts that began within 5 seconds of the recorded intent |
| Denominator | Eligible requests | Eligible requests | Terminal outcomes `succeeded` and `dead_lettered` | First attempts |
| Source | `fabric_api_sli_requests_total` | `fabric_api_sli_requests_total` | `fabric_execution_completed_total` | `fabric_execution_sli_starts_total` |
| Measured by | API middleware | API middleware | Worker, after the transaction committed | Worker, after the first claim committed |
| Minimum events in a window | 20 | 20 | 5 | 5 |

The window is 30 days. Ratios are calculated over 5 minutes, 30 minutes, 1 hour, 6 hours, 3 days and 30 days with `increase`, which handles counter resets and process restarts. Both thresholds are inclusive and are applied in the process that measured, so histogram bucket boundaries do not affect them. Every counter starts at an exported zero.

## Eligibility of API requests

A request is eligible when it matched a `/v1` route other than `/v1/assistance` and ended as a success or a service failure. Assistance is advisory and can wait for a model that is not part of the platform.

| Outcome | Eligible | Counts as | Reason |
| --- | --- | --- | --- |
| 2xx, 3xx | Yes | Good | |
| 5xx | Yes | Bad | Includes evidence that could not be recorded |
| Panic in a handler | Yes | Bad | The caller gets no response |
| Caller left after more than 300 ms | Yes | Bad | The service was too slow for that caller |
| Caller left within 300 ms | No | | The service had no fair chance to answer |
| 401 | No | | The caller had no valid credentials |
| Other 4xx | No | | Invalid input, conflicts, stale versions, policy rejections and missing records are correct answers |
| 503 for a subsystem that the operator left unconfigured | No | | Documented behavior of the configuration |
| Health probes and unmatched routes | No | | They carry no user work, and probes would dilute real failures |

A failed request also misses the latency objective, so failures are never hidden by excluding them from the denominator. A caller can cause 4xx responses and cannot change either indicator with them. The measurement starts in the API process. Requests that never reach it, for example during a host outage, are not in any denominator, and `FabricApiUnavailable` covers that case.

## Logical executions and attempts

`fabric_execution_attempts_total` counts attempts and `fabric_execution_completed_total` counts terminal outcomes of a job. A retry is an attempt and not a failure of the objective. A superseded result succeeded, because the newer intent had already been applied. A fenced attempt and a rolled-back transaction count as neither.

A dead letter counts as a failure when it happens. If an operator corrects the cause and requeues the job, its later outcome counts as a second terminal outcome. The first failure stays, because users experienced it. One job can therefore contribute more than one event. A first start is counted once for each job, with attempt generation 1.

Counters are kept in the worker process after the commit. A worker that stops between the commit and the next export loses those increments, so short runs can undercount. Durable rows in `execution_jobs` and `execution_receipts` remain the authority.

## No data and low traffic

A window with fewer events than the minimum has no ratio, no burn rate and no alert. Dashboards show an explicit text instead of a number. An empty window is never reported as success. `slo:window_coverage:30d` states which share of the 30 days this Prometheus observed, and a remaining budget has to be read together with it. Prometheus keeps 35 days or 1 GB, whichever is reached first. The coverage has a point at every fifth minute of the clock, so a new Prometheus has no value for up to six minutes, which also means unknown.

## Error budget and burn rate

```text
allowed failure fraction = 1 - objective
burn rate                = observed failure fraction / allowed failure fraction
remaining budget         = 1 - burn rate over 30 days
```

The allowed fraction is a constant above zero, and the observed fraction exists only when the denominator reached its minimum, so neither division can be by zero. A remaining budget below zero is overspent.

`FabricErrorBudgetBurn` combines a long and a short window: 14.4 over 1 hour and 5 minutes, 6 over 6 hours and 30 minutes, and 1 over 3 days and 6 hours. The long window prevents alerts on brief noise. The short one ends the alert soon after the failure stops. The thresholds follow the multiwindow method in the [Google SRE Workbook](https://sre.google/workbook/alerting-on-slos/). For the two 95 percent objectives the largest possible burn rate is 20, so a fast alert needs at least 72 percent failures.

```mermaid
flowchart LR
    A[API and worker counters] --> B[increase per window]
    B --> C{Enough events?}
    C -- no --> D[No ratio and no alert]
    C -- yes --> E[Error ratio]
    E --> F[Burn rate]
    G[Objective] --> F
    F --> H{Both windows above threshold?}
    H -- yes, for the duration --> I[FabricErrorBudgetBurn]
    H -- no --> J[No alert]
    F --> K[Remaining budget and coverage panels]
```

## Alerts

All rules are in [alerts.yaml](../infra/observability/prometheus/alerts.yaml), and each is tested below its threshold, before its duration, while firing and after recovery in [tests/alerts.yaml](../infra/observability/prometheus/tests/alerts.yaml). Every alert names a runbook, and [validate-observability.mjs](../scripts/validate-observability.mjs) fails if the runbook or its section does not exist.

| Alert | Condition | For | Severity |
| --- | --- | --- | --- |
| `FabricTelemetryCollectorUnavailable` | Collector cannot be scraped, or is not known | 30 s | warning |
| `FabricTraceBackendUnavailable` | Tempo cannot be scraped, or is not known | 2 min | info |
| `FabricDurableStateUnknown` | API reports without a recent durable sample | 1 min | warning |
| `FabricApiUnavailable` | Healthy collector and no API process | 1 min | critical |
| `FabricWorkerUnavailable` | Healthy collector and no worker process | 1 min | critical |
| `FabricDatabaseUnavailable` | A state sample failed in any API process | 30 s | critical |
| `FabricWorkerStorageUnavailable` | Any worker failed its latest poll | 30 s | critical |
| `FabricServerErrorRate` | More than 5 percent failed over 5 minutes, at least 20 requests | 2 min | warning |
| `FabricHighLatency` | 95th percentile above 300 ms, at least 20 requests | 5 min | warning |
| `FabricQueueBacklog` | More than 100 waiting messages and pending jobs | 5 min | warning |
| `FabricOldWaitingWork` | Oldest due work above 60 seconds | 1 min | warning |
| `FabricDeadLetters` | Any terminal failure in 15 minutes | none | warning |
| `FabricProjectionInconsistent` | Any projection differs from its event head | 30 s | critical |
| `FabricEvidenceFailure` | Evidence not recorded or not matching its digests | none | critical |
| `FabricOperationFailed` | An administrative operation failed or did not reconcile | none | warning |
| `FabricErrorBudgetBurn` | Both windows above a burn threshold | 2 min, 15 min, 1 h | by pace |

Durations, inclusive windows and `keep_firing_for` limit flapping. There is no Alertmanager and no notification channel, so someone has to look. Thresholds are starting points for a small local workload and were not derived from production traffic.
