# Queue backlog

`FabricQueueBacklog` counts undispatched messages and pending jobs. `FabricOldWaitingWork` measures the oldest of them that is due. A retry that waits for its scheduled time is not due and does not count. Use the [durable execution dashboard](../../infra/observability/grafana/dashboards/durable-execution.json).

1. No worker telemetry: follow [worker recovery](worker-recovery.md).
2. Worker storage unavailable: follow the [database runbook](database-outage.md).
3. Messages grow and pending jobs do not: dispatch is not running. Look for `worker storage operation failed` in the worker log.
4. Pending jobs grow while attempts continue: arrival exceeds capacity. Compare attempts with accepted commands. Add workers with `docker compose --profile worker up --no-build --detach --scale worker=2 worker`. Leases keep them from repeating each other's work, and durable gauges do not change with the number of replicas.
5. Retries dominate: open one job with `GET /v1/jobs/{id}/attempts` and read its error class. Repeated `transient_storage` points to lock contention or an unstable database.
6. Fenced attempts or lost renewals rise: attempts outlive their lease. Check for a paused host before increasing `WORKER_LEASE_SECS`, because a longer lease also delays recovery after a crash.
7. Every attempt ends as a dead letter: stop adding capacity and follow [dead-letter recovery](dead-letter-recovery.md).

Counts stop at 10,000, so a larger backlog shows as 10,000. Read the exact number with `SELECT count(*) FROM execution_outbox WHERE dispatched_at IS NULL`.

The incident is over when the oldest due work stays below 5 seconds, the [queue timeliness](../slo.md) threshold. Work that waited longer has already counted against that objective and remains counted.
