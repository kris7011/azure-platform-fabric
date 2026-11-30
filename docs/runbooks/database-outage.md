# Database outage

Signals: readiness returns 503, `FabricDatabaseUnavailable` or `FabricWorkerStorageUnavailable` fires, failed database operations rise and the durable gauges disappear. The gauges disappear on purpose. An old backlog value is not evidence about the current one.

1. Confirm from outside the platform with `docker compose ps db` and `docker compose exec db pg_isready -U fabric -d fabric`.
2. If the container stopped, read `docker compose logs --tail 100 db` before starting it. Look for a full disk, an out-of-memory kill or a failed recovery. Check free space on the host.
3. Start it with `docker compose up --no-build --wait db`. Do not remove the volume and do not run `docker compose down --volumes`.
4. If PostgreSQL runs and the platform cannot reach it, check the number of sessions against `max_connections` and look for a session that holds a lock on a platform table.
5. The API and worker reconnect without a restart. Readiness returns to 200, the worker logs `worker storage recovered` and the alerts end.
6. Attempts that were running when the database stopped keep their lease until it expires. They are then recovered and repeated, and fencing prevents a second effect. Follow [worker recovery](worker-recovery.md) if jobs stay in `running`.
7. After an unclean stop, run `docker compose exec -T api platform-api verify-integrity`. If it reports a violation, stop writes, keep the volume and follow [backup and restore](backup-and-restore.md).

Commands that returned an error during the outage were not recorded, or their outcome is unknown because the response was lost. Repeat them with the same `X-Command-Id`. A recorded command replays its stored result instead of running twice.

The state sampler runs one query set at a time with a two second deadline and a 1.5 second statement timeout, so an outage cannot accumulate telemetry sessions. [Implementation](../../crates/platform-infrastructure/src/postgres/operations.rs)
