# Configuration

The API and worker read process environment variables. Compose reads `.env` for interpolation and passes the mapped values to the containers. Generate a hex password as shown in the [quick start](../README.md#quick-start), so it works directly in the Compose and native connection URLs.

## Compose

| Compose variable | Default | Purpose |
| --- | --- | --- |
| `POSTGRES_PASSWORD` | Required | Generated, URL-safe local password. Keep it in the environment or the ignored `.env` file. |
| `API_PORT` | `8080` | Published API port on host loopback. |
| `POSTGRES_PORT` | `5432` | Host loopback port when the optional database overlay is used. |
| `RUST_LOG` | `info` | Filter passed to the API and worker. |

## API and worker

| API or worker variable | Default | Accepted values |
| --- | --- | --- |
| `DATABASE_URL` | Required for API and worker | PostgreSQL URL with an explicit host, username and database. The port defaults to 5432. Optional parameters are `sslmode`, `sslrootcert`, `sslcert` and `sslkey`. The default TLS mode is `verify-full`. |
| `API_LISTEN_ADDR` | `127.0.0.1:8080` | An IPv4 or bracketed IPv6 socket address with a nonzero port |
| `API_AUTH_MODE` | Required for native HTTP serving; Compose sets `trusted-local` | `trusted-local` for local demos or `entra` for bearer validation |
| `API_AUTH_CONFIG` | Required in `entra` mode | Operator-owned identity configuration containing trusted public keys and team permissions |
| `AZURE_PLAN_TARGETS`, `AZURE_PLAN_TEMPLATE` | Both unset by default | Operator-owned target registry and compiled workload template for offline planning |
| `GOVERNANCE_MODE` | Required when planning is configured | `enforced`, or `legacy-ungoverned` for Phase 4 regression |
| `GOVERNANCE_POLICY` | Required with `enforced` | Operator-owned versioned policy bundle |
| `DATABASE_MAX_CONNECTIONS` | `10` | 1–100 |
| `DATABASE_ACQUIRE_TIMEOUT_MS` | `3000` | 100–60000 ms |
| `API_READINESS_TIMEOUT_MS` | `1000` | 50–10000 ms |
| `API_SHUTDOWN_TIMEOUT_SECS` | `10` | 1–60 seconds |
| `TELEMETRY_MODE` | `disabled` | `otlp` exports to a local collector. [All telemetry settings](observability.md#configuration) |
| `PORTAL_DIR`, `PORTAL_GRAFANA_URL` | unset | Built portal and link target. [Portal settings](developer-portal.md#start) |
| `ASSISTANCE_MODE` | `rules` | `disabled`, `rules` or `model`. [All assistance settings](assistance.md#configuration) |
| `RUST_LOG` | `info` | A tracing filter such as `info,platform_api=debug`. Also used by the worker. |

The worker has its own lease, retry, concurrency and shutdown limits. [Worker configuration](durable-execution.md#worker-configuration) · [MCP server settings](mcp.md#connect-a-client)

## Behavior

Compose binds the published API port to host loopback and keeps PostgreSQL on the container network. The application rejects `PGHOSTADDR` because SQLx can otherwise use it to override the URL host. Startup connects to PostgreSQL and applies the embedded migrations before binding HTTP. On shutdown, the API cancels in-progress startup or drains active requests and closes the pool within its configured deadline.

## Local administrative commands

They need a shell in the API environment and database access. No HTTP route, portal page or MCP tool reaches them.

| Command | Purpose |
| --- | --- |
| `platform-api rebuild-projection` | Replace the workload projection from event history |
| `platform-api import-costs DATASET` | Import a synthetic dataset. Needs `AZURE_PLAN_TARGETS`. |
| `platform-api allocate-costs YYYY-MM POLICY` | Allocate one billing month |
| `platform-api evaluate-budgets BUDGETS` | Evaluate and store budget thresholds |
| `platform-api export-evidence (--all \| WORKLOAD) [THROUGH]` | Write a reproducible evidence export |
| `platform-api control-report` | Write the candidate control report |
| `platform-api verify-integrity` | Replay history and recompute every digest and relation |
| `platform-api record-recovery REPORT` | Record a validated backup, restore or drill report as evidence |
| `platform-worker reconcile` | Repair supported execution bookkeeping |
| `platform-worker requeue JOB` | Open a new attempt budget for one dead letter |
| `node scripts/recovery.mjs` | Back up, verify, restore and drop disposable databases |
