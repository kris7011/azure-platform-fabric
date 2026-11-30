# Worker recovery

1. Check `docker compose ps` and `docker compose logs --tail 100 worker`. The API readiness probe checks database connectivity. A worker startup schema error requires starting the matching API and completing its migrations before starting the worker.
2. Read the workload's `/execution` response, then `/v1/jobs/{id}` and `/v1/jobs/{id}/attempts`. Compare the persisted lease expiry or eligible timestamp with database time. A waiting retry and a running lease have different recovery paths.
3. Restart stopped worker instances with `docker compose --profile worker up --no-build --wait worker`. Workers dispatch pending messages and recover expired claims. A living worker with a valid lease can still acknowledge its attempt. Wait for lease expiry before declaring its work abandoned.
4. Run a bounded reconciliation pass when a job or desired-state pointer appears missing. Repeat if a batch returns its limit. Counts of zero mean this pass found no supported repair.

```console
docker compose --profile worker run --rm --no-deps -T worker reconcile
```

Native recovery uses `cargo run --locked -p platform-worker -- reconcile` with the intended local database URL. The command restores missing job bookkeeping or reconstructs a desired-state pointer from receipts. If a live workload shows contradictory IDs, a pointer ahead of the receipt history, or corrupt event history, capture the job and event IDs and preserve a database backup for investigation. Use the [dead-letter procedure](dead-letter-recovery.md) for terminal jobs.

The [isolated execution demo](../../scripts/phase3-demo.mjs) kills the worker while PostgreSQL holds its effect transaction behind a fixture lock. It then restarts the worker and verifies an expired attempt plus a successful attempt with one durable receipt.

## Signals

`FabricWorkerUnavailable` fires when the collector is healthy and no worker has reported for about a minute. `FabricWorkerStorageUnavailable` means that a worker runs and cannot reach PostgreSQL, so follow the [database runbook](database-outage.md). Recovered leases, fenced attempts and lost renewals are on the [durable execution dashboard](../../infra/observability/grafana/dashboards/durable-execution.json). A few recovered leases after a crash are expected. A steady rate means that attempts outlive their lease. [Queue backlog](queue-backlog.md)
