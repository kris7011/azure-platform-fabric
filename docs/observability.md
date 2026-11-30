# Local observability

Traces and metrics leave the API and worker over OTLP, pass one collector and are stored by Tempo and Prometheus. Grafana is the only user interface. Everything runs in Docker on one host. Telemetry is off by default, nothing is sent to an external service, and no correctness depends on an export. [Service objectives and alerts](slo.md) · [Recovery](recovery.md)

```mermaid
flowchart LR
    subgraph ingest ["ingest network, internal"]
        API["platform-api"] -- OTLP gRPC --> C["OpenTelemetry Collector"]
        W["platform-worker"] -- OTLP gRPC --> C
    end
    subgraph telemetry ["telemetry network, internal"]
        C -- traces --> T["Tempo"]
        P["Prometheus"] -- scrapes --> C
        G["Grafana"] --> P
        G --> T
    end
    API --> DB[("PostgreSQL")]
    W --> DB
    Browser["Browser on this host"] -- "127.0.0.1" --> G
```

The collector is on both internal networks. Grafana, Prometheus and Tempo have no route to the applications or the database. Prometheus, Tempo and the collector publish no host port.

## Start

Add a generated Grafana password to `.env` next to `POSTGRES_PASSWORD`, then start the overlay. `docker compose --profile worker up` without the overlay works as before and starts no telemetry component.

```bash
(umask 077; printf 'GRAFANA_ADMIN_PASSWORD=%s\n' "$(openssl rand -hex 24)" >> .env)
docker compose -f compose.yaml -f compose.observability.yaml --profile worker up --build --wait
```

Open `http://127.0.0.1:3000`, sign in as `admin` and choose the folder Azure Platform Fabric. `node scripts/phase6-demo.mjs` starts the same stack in an isolated project, drives it and removes it.

## Configuration

| Variable | Default | Accepted values |
| --- | --- | --- |
| `TELEMETRY_MODE` | `disabled` | `disabled` or `otlp` |
| `TELEMETRY_OTLP_ENDPOINT` | `http://127.0.0.1:4317` | `http://host:port` with a loopback or private address, `localhost` or a single-label service name. No path, query or credentials. |
| `TELEMETRY_SAMPLE_RATIO` | `1` | 0 to 1 |
| `TELEMETRY_EXPORT_TIMEOUT_MS` | `2000` | 100–10000 |
| `TELEMETRY_QUEUE_SIZE` | `2048` | 64–8192 finished spans |
| `TELEMETRY_METRIC_INTERVAL_MS` | `5000` | 500–60000 |
| `TELEMETRY_STATE_INTERVAL_MS` | `5000` | 500–60000, sampling of durable state by the API |
| `GRAFANA_ADMIN_PASSWORD` | Required by the overlay | Generated local password |
| `GRAFANA_PORT` | `3000` | Loopback port |

Invalid values stop the process at startup. While telemetry is enabled, any `OTEL_` variable also stops it, because the SDK would read endpoints, headers and attributes from them past this validation. [Configuration](../crates/platform-infrastructure/src/config.rs)

Resource attributes are `service.namespace`, `service.name` (`platform-api`, `platform-worker`, or `platform-api-admin` for local commands), `service.version` and a random `service.instance.id` for each process. No host name, user or command line is read.

## Failure behavior

| Situation | Behavior | Test |
| --- | --- | --- |
| Telemetry disabled | No exporter, thread or socket | `disabled_telemetry_creates_no_exporter` |
| Collector missing at startup | Startup continues, because the connection is lazy | `an_unavailable_collector_neither_delays_work_nor_shutdown` |
| Collector accepts and never answers | Each export ends at its timeout and is not retried within the same batch | `the_export_timeout_ends_an_export_that_gets_no_answer` |
| Export queue full | New spans are dropped, and callers do not wait | `a_full_queue_drops_spans_instead_of_growing_or_blocking` |
| Shutdown during an outage | The flush gets 3 seconds on its own thread and is then abandoned | `the_shutdown_limit_holds_when_an_export_does_not_end` |
| Collector gone during work | Commands, jobs and readiness continue | `an_unreachable_collector_changes_no_durable_outcome`, demo steps 17–18 |

Each process logs the first failed export and the recovery, not every attempt. JSON logs are unchanged in format. The request log line gained a `trace_id` field and the span fields `otel.name` and `otel.kind`. [Adapters](../crates/platform-infrastructure/src/telemetry.rs) · [Lifecycle tests](../crates/platform-infrastructure/tests/telemetry.rs)

## Trace propagation

```mermaid
sequenceDiagram
    participant Client
    participant API
    participant DB as PostgreSQL
    participant Worker
    Client->>API: traceparent (optional)
    Note over API: POST /v1/workload-manifests
    Note over API: command.execute, then event.persist
    API->>DB: event, receipt and projection (projection.update)
    API->>DB: outbox message with the position of outbox.enqueue
    API->>DB: commit (transaction.commit)
    Worker->>DB: materialize a batch of jobs
    Note over Worker: execution.dispatch, own trace with one link per message
    Worker->>DB: claim, which returns the stored position
    Note over Worker: execution.attempt, child of outbox.enqueue
    Note over Worker: execution.handle
    Worker->>DB: effect, receipt and acknowledgement (execution.settle)
```

- **Input.** One `traceparent` header of 55 to 128 characters in lowercase W3C form is accepted. A malformed, oversized or repeated header starts a new trace. `tracestate` and `baggage` are never read, stored or forwarded. The header is not an authorization signal and is not returned.
- **Correlation.** `X-Correlation-Id` keeps its contract and is unrelated to the trace ID. It is a span attribute and a log field, and the log line of each request carries both.
- **Storage.** [Migration 0007](../migrations/0007_observability.sql) adds one nullable column to `execution_outbox`. A constraint accepts only the normalized 55 character form. Event payloads, receipts and historical rows are unchanged.
- **Historical messages.** A job without stored context runs normally and starts a new trace without a parent.
- **Attempts.** Within the original attempt budget, each attempt is a child of `outbox.enqueue`. A retry is therefore a sibling of the attempt before it, which did not cause it. After an operator requeues a dead letter, the attempt starts a new trace with a link to the producer, because the operator caused it, possibly days later.
- **Dispatch.** One batch serves many requests and cannot be the child of one of them, so it has a trace of its own with a link to each producer. The SDK keeps 64 links, which is also the batch limit.
- **Restart.** The position is read from the row at every claim. A worker that takes over an expired lease continues the same trace.
- **Sampling.** `ParentBased` with the local ratio for every remote parent, decided by trace ID. A caller can neither force nor prevent recording, and the API and worker decide alike.
- **Instrumented operations.** Requests, commands, event append, projection, outbox, commit, dispatch, attempts, planning, evaluation, exceptions, approvals and local commands such as imports and allocation.

The stored position is written even when the trace was not sampled, with the flag cleared. Anyone who can choose a `traceparent` can choose a trace ID that already exists, so a trace ID identifies nothing securely. [Implementation and parser tests](../crates/platform-infrastructure/src/telemetry/trace.rs) · [PostgreSQL tests](../crates/platform-api/tests/postgres/telemetry.rs) · [W3C Trace Context](https://www.w3.org/TR/trace-context/) · [ADR 0020](adr/0020-trace-context-and-span-relations.md)

## Metric path and ownership

There is one path: application, OTLP, collector, Prometheus exporter, scrape. The applications have no metrics endpoint, so nothing can be collected twice. The [inventory](../infra/observability/metrics.json) lists every instrument with its type, owner, aggregation and every permitted label value. A test fails if the code exports something else, the validator fails if a rule or dashboard uses something else, and the demo fails if Prometheus stored something else or a listed metric was never observed.

```mermaid
flowchart TD
    A["Process counters and histograms<br/>recorded after the commit"] --> B["rate or increase per process"]
    B --> C["sum across replicas"]
    D["Durable gauges and totals<br/>sampled by each API from PostgreSQL"] --> E["max across replicas"]
    F["Process gauges<br/>pool, in flight, storage"] --> G["sum, min or per instance"]
    C --> H["Recording rules"]
    E --> H
    G --> H
    H --> I["Dashboards and alerts"]
```

| Group | Metrics | Notes |
| --- | --- | --- |
| HTTP | `http_server_request_duration_seconds`, `http_server_active_requests`, `fabric_api_sli_requests_total`, `fabric_api_readiness_checks_total` | Counted once for each exchange under its route template. Unmatched paths share `<unmatched>`. The method is a span attribute only, because as a label it would let a caller multiply the series. |
| Commands and events | `fabric_commands_total`, `fabric_events_appended_total` | Events count after their transaction committed. Replays and conflicts are outcomes of their own. |
| Storage | `fabric_db_operation_duration_seconds`, `fabric_db_pool_connections`, `fabric_database_available` | Seven named operations. No statement, argument or address. |
| Execution | `fabric_execution_dispatched_total`, `_attempts_total`, `_attempt_duration_seconds`, `_completed_total`, `_queue_wait_seconds`, `_sli_starts_total`, `_lease_renewals_total`, `_lease_recoveries_total` | `attempts` counts durable results of attempts and `completed` counts terminal outcomes of jobs. |
| Worker | `fabric_worker_storage_available`, `fabric_worker_polls_total`, `fabric_worker_in_flight`, `fabric_process_up` | |
| Durable state | `fabric_execution_outbox_pending`, `fabric_execution_jobs`, `fabric_execution_oldest_age_seconds`, `fabric_projection_discrepancies` | Read from PostgreSQL by the API only. |
| Governance | `fabric_governance_operations_total`, `fabric_governance_operation_duration_seconds`, `fabric_governance_decisions_total`, `fabric_governance_exception_transitions_total`, `fabric_evidence_failures_total` | A rejection has its own outcome and never counts as `failed`. |
| Local commands | `fabric_operations_total`, `fabric_operations_last_duration_seconds` | Rebuild, import, allocation, budgets, export, requeue, verification and recovery. Counted in the table `operation_totals`, because the processes end before a scrape. |

**Success means committed.** Attempt, event, decision and transition counters increase after the commit returned. A rolled-back effect counts as `commit_failed` and a lost lease as `fenced`, and both leave every success counter unchanged. If the connection fails while a commit is in flight, its outcome is unknown and the worker records `commit_failed`, so the counter can be too low by one and never too high. The second settlement that the worker then attempts is counted as its own result.

**Durable gauges.** Each API process samples every 5 seconds in one read-only transaction with a 1.5 second statement timeout, a 2 second deadline and no overlap. Counts use partial indexes and stop at 10,000. A sample older than three intervals is withdrawn instead of repeated. All replicas read the same rows, so the rules take the maximum. Adding them would multiply the backlog.

**Projection consistency.** The projection commits with its event, so there is no lag to measure. The indicator compares event heads with projection rows in one statement, 200 streams per sample in name order, and reports streams that are missing, behind or ahead. It reports nothing until the first complete sweep and shows a discrepancy as soon as it is found. A sweep of N streams takes N / 200 samples, so detection in a large catalog is delayed. It compares versions and not contents. `verify-integrity` compares contents.

**Money.** PostgreSQL and `Amount` remain the only source of financial truth. Metrics count operations and never carry an amount.

## Cardinality and privacy

Label values are constants in the code or router templates. One process can produce at most 4,109 series, which the validator calculates from the inventory. The scrape limit admits five processes at that maximum, because exceeding it would drop the whole scrape. `labelkeep` in the [scrape configuration](../infra/observability/prometheus/prometheus.yaml) removes any label that is not listed, and the collector keeps only listed span and resource attributes. Each process start adds one `instance` value, which ages out with retention.

Never a label: workload, team, owner, user, tenant, subscription, correlation, job or trace identifiers, URLs, bodies, headers. Never in a span: bodies, headers, tokens, SQL, error text, names of workloads, teams or principals. Spans carry correlation, job and worker IDs, which are random UUIDs. Log events are not exported, and spans of libraries are excluded because they could contain statements or addresses.

## Useful queries

| Question | Query |
| --- | --- |
| Which route fails? | `sum by (http_route) (rate(http_server_request_duration_seconds_count{outcome="server_error"}[5m]))` |
| Is work waiting? | `fabric:outbox_pending:max + on () fabric:jobs:max{state="pending"}` |
| Did a worker crash? | `sum(increase(fabric_execution_lease_recoveries_total[15m]))` |
| Are approvals rejected, and why? | `sum by (outcome) (increase(fabric_governance_operations_total{operation="approval_issue", outcome!="succeeded"}[1h]))` |
| How fast is a budget spent? | `slo:burn_rate:1h` |

## Dashboards

| Dashboard | Content |
| --- | --- |
| [Platform overview](../infra/observability/grafana/dashboards/platform-overview.json) | Telemetry state, traffic, latency, failures, readiness, database, firing alerts |
| [Durable execution](../infra/observability/grafana/dashboards/durable-execution.json) | Queue, age, attempts, leases, dead letters, workers, commands, projection consistency |
| [Governance and operations](../infra/observability/grafana/dashboards/governance-operations.json) | Decisions, rejection reasons, exceptions, evidence, FinOps and recovery operations |
| [SLO and recovery](../infra/observability/grafana/dashboards/slo-recovery.json) | Indicators, budgets, burn rates, denominators, observed share of the window, recovery totals |

They are provisioned from files, cannot be edited in the interface and have fixed UIDs. Restart Grafana after changing a file, because Docker Desktop does not report changes of mounted files to it. Every panel has a unit, a description and a text for missing data. Colors follow the series and not its rank.

## Access and production differences

Anyone who can reach the Docker engine or knows the Grafana password sees all telemetry of every team. There is no separation by team inside it, which is one reason why it carries no team data. OTLP, scrapes and queries are unauthenticated plaintext inside internal Docker networks. A shared environment would need TLS and client authentication between components, single sign-on and roles in Grafana, network policy, retention rules, an alert route with an on-call owner, storage that survives the host, and a review of who may read traces.

Tempo and Prometheus are single instances with local volumes. Traces are kept for 48 hours, metrics for 35 days or 1 GB. Losing the volume loses the telemetry and nothing else. [Security boundaries](security.md)

## Validate

```console
node scripts/validate-observability.mjs
node scripts/phase6-demo.mjs
```

The first command checks the collector, Tempo and Prometheus files with their own tools in containers without network access, runs the rule tests on synthetic series, parses every dashboard query, and compares names, labels, links, pins and ports. The second measures the real path end to end.
