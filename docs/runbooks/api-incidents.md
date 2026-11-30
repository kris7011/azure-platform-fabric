# API incidents

Start with the [platform overview dashboard](../../infra/observability/grafana/dashboards/platform-overview.json). Check the collector panel first. When the collector is unavailable, every other panel is unknown, so follow the [collector runbook](collector-outage.md) and use the direct checks below.

```console
docker compose ps
curl --silent --show-error http://127.0.0.1:8080/health/live
curl --silent --show-error http://127.0.0.1:8080/health/ready
docker compose logs --tail 100 api
```

Record the start time, the first failing check, each action and its result. Keep the correlation IDs of affected responses. They join a response to its log line, whose `trace_id` field finds the trace in Grafana under Explore, Tempo.

## API unavailable

`FabricApiUnavailable` fires when the collector is healthy and no API process has reported for about a minute.

1. Liveness answers and readiness answers: the API works and its exporter does not. Look for `telemetry export failed` in the API log and check that `TELEMETRY_MODE` and the endpoint are set. Treat this as a telemetry problem.
2. Liveness answers and readiness returns 503: follow the [database runbook](database-outage.md).
3. Neither answers: read the last log line. Startup stops on invalid configuration, on a migration failure, and when a newer policy version is already active. Correct the cause and start the same image again with `docker compose up --no-build --wait api`.
4. After recovery, confirm that readiness is 200, that the alert has ended and that [`platform-api verify-integrity`](backup-and-restore.md) passes if the process stopped during writes.

## Elevated server errors

`FabricServerErrorRate` fires above 5 percent failed eligible requests. Rejected input, missing credentials, conflicts and disabled features are not part of it.

1. Find the affected routes with `sum by (http_route) (rate(http_server_request_duration_seconds_count{outcome="server_error"}[5m]))`.
2. Compare with the failed database operations panel. A matching rise points to storage.
3. Open one failed trace and find the first span with an error. The log line with the same correlation ID has the sanitized reason.
4. If errors began with a deployment, return to the previous image only if it contains the same migrations. An older image refuses to start against a newer schema, so a rollback across a migration needs a corrected forward release or a [restore](backup-and-restore.md).
5. If evidence could not be recorded, governed operations fail on purpose. Follow the [evidence runbook](evidence-export.md) and do not bypass the check.

## High latency

`FabricHighLatency` fires when the 95th percentile of successful requests exceeds 300 ms for 5 minutes.

1. Compare with database operation latency. The measured time includes the wait for a connection, so check whether used connections have reached the limit.
2. Look for a blocked session with `SELECT pid, wait_event_type, wait_event, state FROM pg_stat_activity WHERE datname = 'fabric'`. The statement text can contain stored values, so do not copy it into a ticket.
3. A projection rebuild and a policy activation hold locks that writes wait for. Let them finish.
4. Check the host for processor, memory and disk pressure before changing pool limits. A larger pool moves the wait into PostgreSQL.

Objectives and their limits are described in [service objectives](../slo.md).
