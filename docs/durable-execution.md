# Durable local execution

A successful manifest command commits the versioned workload event, command receipt, catalog projection, and one execution outbox message together. The response confirms accepted intent. The separate worker eventually produces a durable local desired state containing the latest successfully processed version, owner and environment. These values describe a local result.

Phase 6 adds a nullable trace position to outbox messages and metrics to the worker. Neither takes part in claiming, fencing or acknowledgement. [Trace propagation and metrics](observability.md)

## Upgrade and event selection

Back up the local database and stop previous API and worker processes before upgrading. Start the Phase 3 API to apply `0003`. The migration adds execution tables, indexes and a read view. It schedules zero historical events, including Phase 2 manifests. The catalog and event history remain available. A workload with historical intent alone returns `no_execution`. Submit a fresh, version-checked manifest update to start execution for it. A retry of an already accepted command returns the original response and creates zero messages. Projection rebuild reads historical events and likewise schedules zero jobs.

New `WorkloadManifestSubmitted` and `WorkloadManifestUpdated` events enqueue `reconcile_workload` schema `1`. `WorkloadRegistered` is catalog-only. The outbox message references the immutable source event, which supplies the workload stream, version, original correlation ID and command causation ID. One outbox ID becomes one job ID and serves as the handler idempotency key.

## Execution and failure boundaries

The dispatcher claims outbox rows with `FOR UPDATE SKIP LOCKED`, creates their jobs and marks messages dispatched in one statement. Workers likewise lock eligible jobs, install a bounded lease and append an attempt before committing the claim. Handler computation runs after that transaction closes. The worker renews a lease while handler computation is pending. Completion, failure and renewal require the job ID, owning worker ID, generation and an unexpired lease. Durable eligibility and lease checks use PostgreSQL time.

Delivery is at least once for work retried after failure, within its durable attempt budget. Each claim consumes an attempt and advances the fencing generation. A process can stop after dispatch, after claiming, or during a database write. An interrupted dispatch is atomic. An abandoned claim becomes eligible after lease expiry and backoff, or moves to dead letter when its budget is exhausted. Local effect, receipt, attempt result and the job acknowledgement share one transaction. A lost commit response is safe to retry with the same fence. A stale attempt cannot modify the re-claimed job. Distributed exactly-once delivery is outside this guarantee.

The local handler builds a typed owner and environment result. The database links the desired-state pointer to the durable receipt. A stream-version compare-and-set prevents an older or equal version from replacing a newer result. An older job finishing second can succeed with `superseded` while preserving its receipt. External APIs would need stable request identity, outcome discovery and reconciliation around ambiguous responses. That integration belongs to later work.

| Classification | Behavior |
| --- | --- |
| `transient_storage` | Retry selected connectivity, serialization, lock, cancellation, resource exhaustion or database availability failures when a budget remains. |
| `lease_expired` | Retry an abandoned claim when a budget remains. |
| `unsupported_handler` | Dead letter immediately for an unknown handler type or schema. |
| `invalid_intent` | Dead letter immediately for unsupported or invalid stored intent. |
| `permanent_handler` | Dead letter an unclassified permanent execution failure. |

An attempt that reaches its budget ends in `dead_lettered` even when its last error is transient. Exponential backoff uses deterministic job-and-attempt jitter up to one quarter of the delay before applying the cap. The next eligible timestamp is written to PostgreSQL. Requeue retains the stable job ID and all attempt generations, opens a new budget of the original size, and schedules the job immediately. Read attempt history to see earlier failures after requeue.

## Worker configuration

Set the worker's validated `DATABASE_URL` before starting it natively. It shares the API's TLS, host and pool validation. The API applies migrations. The worker checks the latest migration version and checksum and fails with a safe diagnostic if the schema is incompatible. In Compose, the worker profile waits for API readiness. The worker has no published ports.

| Variable | Default | Valid values |
| --- | --- | --- |
| `WORKER_ID` | Random per process | Non-nil hyphenated UUID. Set natively for named instances. Compose replicas generate independent IDs. |
| `WORKER_POLL_MS` | `250` | `25–10000` milliseconds |
| `WORKER_LEASE_SECS` | `20` | `2–300` seconds |
| `WORKER_RETRY_BASE_MS` | `500` | `25–60000` milliseconds |
| `WORKER_RETRY_MAX_MS` | `30000` | `25–3600000` milliseconds and at least the base delay |
| `WORKER_MAX_ATTEMPTS` | `4` | `1–20`. Stored when a job is first materialized. |
| `WORKER_CONCURRENCY` | `2` | `1–16` tasks per process |
| `WORKER_SHUTDOWN_SECS` | `8` | `1–60` seconds |

For multiple workers, use `docker compose --profile worker up --build --wait --scale worker=2`. Workers share the same database clock and compete for eligible rows. A small connection pool may constrain throughput. On shutdown the worker stops its polling loop, drains in-flight tasks within its configured deadline and aborts unfinished tasks at the deadline. The database lease then recovers them. A claim whose commit is interrupted by the shutdown is recovered the same way and consumes an attempt. Configure a stop grace period longer than the worker shutdown timeout. The supplied Compose file allows 65 seconds.

## HTTP contract

All routes below are read-only `GET`. Success returns `200 application/json` and `Cache-Control: no-store`. The HTTP correlation ID uses the existing request contract. Job details separately expose the original manifest command correlation ID. UUID inputs must be hyphenated and non-nil. Unknown or repeated parameters, negative cursors and invalid limits return `400 invalid_execution_page`. Invalid job IDs return `400 invalid_job_id`. Missing workloads and jobs return `404 workload_not_found` and `404 job_not_found`. Errors use the existing correlation envelope. Storage failures return `500 internal_error`.

| Path | Response fields | Cursor |
| --- | --- | --- |
| `/v1/workloads/{name}/execution` | `stream_id`, `intent_version`, `state`, nullable `message_id` and `job_id`, nullable `desired_state` | — |
| `/v1/workloads/{name}/jobs` | `jobs`, `next_after_version` | `after_version`, default `0` |
| `/v1/jobs/{id}` | Job details below | — |
| `/v1/jobs/{id}/attempts` | `attempts`, `next_after_generation` | `after_generation`, default `0` |
| `/v1/jobs/dead-letter` | `jobs`, `next_after_id` | `after_id`, default beginning of UUID order |

Pages default to `20` records and accept `limit=1–50`. The returned cursor is exclusive. A `null` cursor indicates the end at read time. Each page reads current committed state. A newly terminal or requeued job can change membership of the dead-letter list between requests.

An execution status can be `no_execution` or `accepted` before materialization, followed by the persisted job states `pending`, `running`, `retry_scheduled`, `succeeded`, or `dead_lettered`. `desired_state` contains `stream_version`, `job_id`, `owner` and `environment` of the highest completed local result. That artifact can precede `intent_version` while newer work is waiting, running, or failed.

Job details include `job_id`, `source_event_id`, `stream_id`, `stream_version`, `command_id`, `correlation_id`, `handler`, `handler_schema_version`, `state`, `attempt_count`, `max_attempts`, `attempt_limit`, and nullable `error_class`. Timestamps are Unix milliseconds in `eligible_at_ms`, `created_at_ms`, `updated_at_ms` and nullable `completed_at_ms`. An active `lease` contains `worker_id`, `generation` and `expires_at_ms`. A successful `result` contains `disposition`, `owner` and `environment`. `lease` and `result` are nullable. Each attempt includes `generation`, `worker_id`, `outcome`, `error_class`, `started_at_ms` and nullable `ended_at_ms`.

## Reconciliation and scale

The worker processes pending messages and expired leases each polling cycle. The local `platform-worker reconcile` command also recovers a dispatched message missing its never-started job, and reconstructs missing or behind desired-state pointers from durable successful receipts. It works in bounded batches and is safe to repeat alongside normal workers. Version checks keep repair from overwriting newer effects. Constraints protect durable receipts and attempts from accidental job deletion, and reconciliation leaves event history untouched. Malformed history, inconsistent receipt and job state created by direct SQL, or repaired pointers ahead of the receipt history require manual investigation. [Worker recovery](runbooks/worker-recovery.md)

All workers poll one PostgreSQL database. Indexes limit normal dispatch, claim, expiration and history queries. A heavily updated workload contends on its desired-state row. Administrative repair can scan receipt history to locate inconsistencies. Storage retention, observability beyond structured logs, and cluster-level tuning are later operations work.
