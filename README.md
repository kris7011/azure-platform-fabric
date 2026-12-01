# Azure Platform Fabric

Azure Platform Fabric is an Internal Developer Platform portfolio project. The local Rust API records versioned workload intent. PostgreSQL stores the event history and a transactional outbox. A Rust worker reconciles the intent into inspectable local desired state. A React portal offers self-service on the same API, and a read-only MCP server lets AI clients inspect it. Local development requires no Azure subscription, no AI subscription and no API key.

![Workload catalog of the developer portal](docs/images/portal-catalog.png)

## Platform engineering objectives

- Give teams a self-service contract for declaring workload intent.
- Make infrastructure changes reviewable and eventually tie them to identity, policy, cost, and audit evidence.
- Start with a verifiable local foundation that covers dependency boundaries, durable storage, and service behavior during failures.

## Implementation status

| Scope | Implementation and verification |
| --- | --- |
| Phase 1 foundation | Implemented and locally verified. The [first hosted GitHub Actions run](https://github.com/kris7011/azure-platform-fabric/actions/runs/46147122032) passed for `bee1d4e`. |
| Phase 2 declarative intent | Merged in [PR #1](https://github.com/kris7011/azure-platform-fabric/pull/1). The [hosted main CI run](https://github.com/kris7011/azure-platform-fabric/actions/runs/46152674134) passed for `4ab053c`. |
| Phase 3 durable execution | Merged in [PR #2](https://github.com/kris7011/azure-platform-fabric/pull/2). [PR CI](https://github.com/kris7011/azure-platform-fabric/actions/runs/46246334977) and [hosted main CI](https://github.com/kris7011/azure-platform-fabric/actions/runs/46246919199) passed. The latter verified `83019d2`. |
| Phase 4 Azure landing zones | Merged in [PR #3](https://github.com/kris7011/azure-platform-fabric/pull/3). [PR CI](https://github.com/kris7011/azure-platform-fabric/actions/runs/46256051443) and [hosted main CI](https://github.com/kris7011/azure-platform-fabric/actions/runs/46256855825) passed. The latter verified `410e09b`. Bicep landing zones, offline plans and operation-bound approvals with Entra-format tokens. Live Azure execution is disabled. |
| Phase 5 governance and FinOps | Merged in [PR #4](https://github.com/kris7011/azure-platform-fabric/pull/4). [PR CI](https://github.com/kris7011/azure-platform-fabric/actions/runs/46274060538) and [hosted main CI](https://github.com/kris7011/azure-platform-fabric/actions/runs/46275271224) passed. The latter verified `78314b4`. Offline policy evaluation, exceptions, policy-bound approvals, audit evidence, a candidate ISO/IEC 27001 mapping and synthetic FinOps. |
| Phase 6 observability and operations | Merged in [PR #5](https://github.com/kris7011/azure-platform-fabric/pull/5). [PR CI](https://github.com/kris7011/azure-platform-fabric/actions/runs/46415588715) and [hosted main CI](https://github.com/kris7011/azure-platform-fabric/actions/runs/46418448733) passed. The latter verified `2cc0a18`. OpenTelemetry traces and metrics, Prometheus, Tempo, Grafana, illustrative SLOs, alerts, verified backup and restore, and recovery drills. |
| Phase 7 developer experience | Implemented and locally verified. React and TypeScript portal, advisory assistance that works without a model, and a read-only MCP server. Hosted CI results are in the pull request. |

### Architecture and stack

```mermaid
flowchart LR
    Portal["React portal"] --> API["Axum API"]
    Mcp["Read-only MCP server"] --> API
    Client["Developer or test client"] --> API
    API --> Commands["Command handler"]
    API --> Queries["Query handler"]
    Commands --> Domain["Workload aggregate"]
    Commands --> Events["Event store and receipts"]
    Queries --> Projection["Read projection"]
    Queries --> Events
    Events --> Database[("PostgreSQL 17")]
    Projection --> Database
    Worker["Rust execution worker"] --> Database
    Worker --> Runtime["Shared logging and shutdown"]
    API --> Runtime
```

The seven-crate workspace uses Rust, Axum, Tokio, Serde, SQLx, PostgreSQL 17, and `tracing`. The portal uses React, TypeScript, Vite, TanStack Query and Zod. Docker Compose runs the local services. GitHub Actions and Azure DevOps use a shared validation script. The worker uses leased PostgreSQL jobs with fenced acknowledgements, durable retries, and inspectable dead letters. [Architecture and crate dependencies](docs/architecture.md)

## Start locally

Install Docker with Compose and a running Linux container engine. Rust is needed only for native development. Generate the local database password once in the repository root. Reuse the same password when restarting a stack with its existing volume.

**Bash**

```bash
if [ ! -e .env ]; then
  (umask 077; printf 'POSTGRES_PASSWORD=%s\n' "$(openssl rand -hex 24)" > .env)
fi
docker compose --profile worker up --build --wait
curl --fail http://127.0.0.1:8080/health/live
curl --fail http://127.0.0.1:8080/health/ready
curl -i -H 'Content-Type: application/json' \
  --data '{"name":"payments","owner":"checkout-team"}' \
  http://127.0.0.1:8080/v1/workloads
curl --fail http://127.0.0.1:8080/v1/workloads/payments
```

**PowerShell**

```powershell
if (-not (Test-Path -LiteralPath .env)) {
    $bytes = New-Object byte[] 24
    $rng = [Security.Cryptography.RandomNumberGenerator]::Create()
    try { $rng.GetBytes($bytes) } finally { $rng.Dispose() }
    $password = [BitConverter]::ToString($bytes).Replace('-', '').ToLowerInvariant()
    Set-Content -LiteralPath .env -Value "POSTGRES_PASSWORD=$password" -Encoding ascii
}
docker compose --profile worker up --build --wait
Invoke-RestMethod http://127.0.0.1:8080/health/live
Invoke-RestMethod http://127.0.0.1:8080/health/ready
Invoke-RestMethod -Method Post -ContentType application/json `
    -Body '{"name":"payments","owner":"checkout-team"}' `
    -Uri http://127.0.0.1:8080/v1/workloads
Invoke-RestMethod http://127.0.0.1:8080/v1/workloads/payments
```

Use `docker compose logs -f api worker` to trace request and execution correlation IDs. The worker profile starts processing after the API applies migrations and becomes healthy. Without that profile, the API can still accept manifests and outbox messages wait for a worker.

If the Docker engine has limited memory, build with one compiler job using `docker compose --profile worker build --build-arg CARGO_BUILD_JOBS=1`, then start the stack with `docker compose --profile worker up --wait`.

`docker compose down` stops the stack and preserves catalog data. Set `API_PORT` in the environment or `.env` if port 8080 is in use.

## Try declarative intent

With Compose running, use Node.js 22 or later to run the demo from the repository root. It generates a fresh synthetic workload name, submits YAML, reads the projection, updates at version 1, checks a stale write and an idempotent retry, pages through the history, and runs an administrative rebuild in the API container.

```console
node scripts/phase2-demo.mjs
```

The [manifest schema, HTTP reference and Bash and PowerShell walkthroughs](docs/declarative-intent.md) also show each request separately. When upgrading a Phase 1 database, stop the old API and back up PostgreSQL before starting Phase 2. The [migration and recovery procedure](docs/declarative-intent.md#upgrade-and-recovery) describes the cutover.

## Try durable execution

Run the demo from the repository root with Node.js 22 or later and Docker. It creates a disposable Compose stack and demonstrates accepted intent, job dispatch, a local result, command retry, transient failure, worker interruption, and dead-letter inspection and recovery.

```console
node scripts/phase3-demo.mjs
```

On your own stack, submit one of the Phase 2 manifests and read `/v1/workloads/{name}/execution`. `succeeded` means this worker committed a local desired-state result. [Execution semantics and configuration](docs/durable-execution.md) · [Worker recovery](docs/runbooks/worker-recovery.md) · [Dead-letter recovery](docs/runbooks/dead-letter-recovery.md)

## Try offline Azure planning

Run `node scripts/phase4-demo.mjs` with Docker and Node.js 22 or newer. The demo builds the pinned Bicep graph, submits a workload to the authenticated API, waits for the local receipt and verifies plan and approval behavior using ephemeral local signing keys. Run `node scripts/validate-bicep.mjs` to compile and lint the templates and parameter files on their own.

[Landing zone architecture and Bicep inventory](docs/azure-landing-zones.md) · [Identity and permissions](docs/azure-identity.md) · [Planning and approval API](docs/azure-planning.md) · [Future sandbox runbook](docs/runbooks/azure-sandbox.md)

## Try governance and FinOps

Run `node scripts/phase5-demo.mjs` with Docker and Node.js 22 or newer. In a disposable stack it evaluates a plan, blocks a violating artifact, reviews an exception, gates an approval, imports and allocates synthetic costs, evaluates budgets and verifies an evidence export. Each of its 18 steps asserts its result.

[Azure Policy as code](docs/azure-policy.md) · [Local evaluation](docs/local-governance.md) · [Exceptions](docs/policy-exceptions.md) · [Approval gate](docs/governance-approvals.md) · [Audit evidence](docs/audit-evidence.md) · [ISO/IEC 27001 mapping](docs/iso27001-evidence.md) · [FinOps](docs/finops.md) · [Budgets](docs/budgets.md)

| Local command | Purpose |
| --- | --- |
| `platform-api import-costs DATASET` | Import a synthetic dataset. Needs `AZURE_PLAN_TARGETS`. |
| `platform-api allocate-costs YYYY-MM POLICY` | Allocate one billing month |
| `platform-api evaluate-budgets BUDGETS` | Evaluate and store budget thresholds |
| `platform-api export-evidence (--all \| WORKLOAD) [THROUGH]` | Write a reproducible evidence export |
| `platform-api control-report` | Write the candidate control report |

## Try observability and recovery

Run `node scripts/phase6-demo.mjs` with Docker and Node.js 22 or newer. In a disposable stack it follows one request through a distributed trace, queries real metrics and objectives, stops the database, a worker and the collector, and restores a verified backup into a separate server. Each of its 26 steps asserts its result.

To explore the dashboards, add a generated password to `.env` and start the optional overlay. The ordinary Compose commands stay as light as before.

```bash
(umask 077; printf 'GRAFANA_ADMIN_PASSWORD=%s\n' "$(openssl rand -hex 24)" >> .env)
docker compose -f compose.yaml -f compose.observability.yaml --profile worker up --build --wait
```

[Local observability](docs/observability.md) · [Service objectives and alerts](docs/slo.md) · [Recovery](docs/recovery.md) · [Runbooks](docs/runbooks)

| Local command | Purpose |
| --- | --- |
| `platform-api verify-integrity` | Replay history and recompute every digest and relation |
| `platform-api record-recovery REPORT` | Record a validated backup, restore or drill report as evidence |
| `node scripts/recovery.mjs` | Back up, verify, restore and drop disposable databases |

## Try the developer portal

Build the portal with Node.js 22.12 or later and open `http://127.0.0.1:8080/portal/`.

```bash
npm ci --ignore-scripts --prefix portal
npm run build --prefix portal
docker compose -f compose.yaml -f compose.portal.yaml --profile worker up --build --wait
```

Planning, governance, evidence and cost pages need authenticated identities. With Rust, Node.js and Docker, this command starts a seeded platform with synthetic identities and prints where their tokens are. Ctrl+C removes everything.

```bash
node scripts/phase7-demo.mjs --serve
```

Without `--serve` the same script runs 14 asserted steps, including the MCP server, hostile model answers, a database outage and the browser tests. It uses its own database container and native processes.

| | |
| --- | --- |
| ![Manifest editor with preview and advisory review](docs/images/portal-manifest.png) | ![Offline policy evaluation with findings](docs/images/portal-governance.png) |

[Developer portal](docs/developer-portal.md) · [Assistance](docs/assistance.md) · [MCP server and client configuration](docs/mcp.md) · [Runbook](docs/runbooks/developer-portal.md)

## HTTP API

| Method and path | Success | Behavior |
| --- | --- | --- |
| GET `/health/live` | `200 {"status":"live"}` | Reports that the HTTP process can respond. |
| GET `/health/ready` | `200 {"status":"ready"}` | Executes a bounded PostgreSQL query or returns `503`. |
| POST `/v1/workloads` | `201` | Accepts `name` and `owner` as strings. Returns the stored record and a `Location` header. A duplicate name returns `409`. |
| GET `/v1/workloads/{name}` | `200` | Returns the record by name or `404`. |
| POST `/v1/workload-manifests` | `201` | Creates a workload from YAML with a command ID. |
| GET `/v1/workloads/{name}/manifest` | `200` | Returns the canonical manifest and stream version as JSON. |
| PUT `/v1/workloads/{name}/manifest` | `200` | Attaches or replaces a manifest with a command ID and expected stream version. |
| GET `/v1/workloads/{name}/events` | `200` | Returns an ordered, bounded history page. |
| GET `/v1/workloads/{name}/execution` | `200` | Returns the latest intent's execution state and current local desired state. |
| GET `/v1/workloads/{name}/jobs` | `200` | Lists jobs for the workload in stream-version order. |
| GET `/v1/jobs/{id}` | `200` | Returns state, lease, retry budget, and a sanitized result. |
| GET `/v1/jobs/{id}/attempts` | `200` | Lists the job's durable attempts in generation order. |
| GET `/v1/jobs/dead-letter` | `200` | Lists currently dead-lettered jobs in UUID order. |
| GET `/v1/workload-catalog` | `200` | Lists workloads that the caller may read, in name order. |
| POST `/v1/workload-manifests/validation` | `200` | Validates a manifest like a submission and records nothing. |
| GET `/v1/session` | `200` | Describes the caller's mode, permissions and configured capabilities. |
| POST `/v1/assistance` | `200` | Returns advisory text about a record or a draft. |

Planning, governance, evidence and cost routes need an authenticated principal and are described in their own documents. Trusted-local mode has no access to them. Requests that a browser sends from another origin receive `403 origin_not_allowed`. [Additions of Phase 7](docs/developer-portal.md#api-additions)

A name or owner must be 1–63 characters, with lowercase ASCII letters or digits and single hyphens between segments. The owner is a team identifier for catalog metadata. JSON and YAML writes each have a 4 KiB request limit. API errors use the envelope below. Malformed input or unexpected fields return `400`, invalid slugs return `422`, unsupported content types return `415`, and oversized bodies return `413`. [Phase 2 request headers, response schemas and error codes](docs/declarative-intent.md#http-contract)

```json
{
  "error": {
    "code": "workload_exists",
    "message": "A workload with this name already exists.",
    "correlation_id": "ba12e504-803e-467f-841a-80f8aeff0c18"
  }
}
```

Send one hyphenated UUID in `X-Correlation-Id` to carry an existing request identifier. The API normalizes UUIDs and generates a fresh UUID when the header is absent, invalid, or repeated. The response header, error body, and request span use the same identifier.

## Configuration

The API reads process environment variables. Compose reads `.env` for interpolation and passes the mapped values to the containers. Generate a hex password as shown above so it works directly in the Compose and native connection URLs.

| Compose variable | Default | Purpose |
| --- | --- | --- |
| `POSTGRES_PASSWORD` | Required | Generated, URL-safe local password. Keep it in the environment or the ignored `.env` file. |
| `API_PORT` | `8080` | Published API port on host loopback. |
| `POSTGRES_PORT` | `5432` | Host loopback port when the optional database overlay is used. |
| `RUST_LOG` | `info` | Filter passed to the API and worker. |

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
| `TELEMETRY_MODE` | `disabled` | `otlp` exports to a local collector. [All telemetry settings](docs/observability.md#configuration) |
| `PORTAL_DIR`, `PORTAL_GRAFANA_URL` | unset | Built portal and link target. [Portal settings](docs/developer-portal.md#start) |
| `ASSISTANCE_MODE` | `rules` | `disabled`, `rules` or `model`. [All assistance settings](docs/assistance.md#configuration) |
| `RUST_LOG` | `info` | A tracing filter such as `info,platform_api=debug`. Also used by the worker. |

Compose binds the published API port to host loopback and keeps PostgreSQL on the container network. The application rejects `PGHOSTADDR` because SQLx can otherwise use it to override the URL host. Startup connects to PostgreSQL and applies the embedded migrations before binding HTTP. On shutdown, the API cancels in-progress startup or drains active requests and closes the pool within its configured deadline.

Run `cargo run --locked -p platform-worker` in a separate shell with the same local `DATABASE_URL` after the API is ready. See the [worker environment variables](docs/durable-execution.md#worker-configuration) for lease, retry, concurrency, and shutdown limits.

## Native development and validation

Install Rust through [rustup](https://rustup.rs/). The repository pins Rust 1.100.0 with `rustfmt` and Clippy. On Windows, the MSVC Rust host also needs Visual Studio C++ Build Tools and a Windows SDK. Stop the Compose API before starting a native API on the same port.

```bash
docker compose -f compose.yaml -f compose.host-db.yaml up --build -d --wait db
# For the generated one-line .env and the default PostgreSQL port.
password="$(sed -n 's/^POSTGRES_PASSWORD=//p' .env)"
export DATABASE_URL="postgresql://fabric:${password}@127.0.0.1:5432/fabric?sslmode=disable"
export API_AUTH_MODE=trusted-local
cargo run --locked -p platform-api
```

The optional [Compose overlay](compose.host-db.yaml) publishes PostgreSQL to loopback for native development and integration tests. Set `POSTGRES_PORT` in the environment or `.env` to change the host port. Run the same Compose command in PowerShell, then use the following environment assignment in the shell running Cargo. Adjust the connection URL if you changed `POSTGRES_PORT`.

```powershell
$password = (Get-Content -LiteralPath .env | Where-Object { $_ -like 'POSTGRES_PASSWORD=*' }) -replace '^POSTGRES_PASSWORD=', ''
$env:DATABASE_URL = "postgresql://fabric:${password}@127.0.0.1:5432/fabric?sslmode=disable"
$env:API_AUTH_MODE = "trusted-local"
cargo run --locked -p platform-api
```

```bash
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-features
cargo build --locked --workspace --release
pwsh -NoProfile -File scripts/check-boundaries.ps1
docker compose config --quiet
```

The default workspace suite runs the database-free tests. With `DATABASE_URL` pointing to disposable local PostgreSQL and a role allowed to create databases, also run the opt-in SQLx tests. Each test gets an isolated database. The upgrade test applies migration `0001`, inserts Phase 1 records, and then applies `0002`.

```bash
cargo test --locked --workspace --all-features -- --ignored
```

Run the [Compose smoke test](scripts/smoke.mjs) with Node.js 22 or later and a running Docker engine. The script builds and starts its own project with a generated password and a dynamically assigned loopback port. It exercises both HTTP contracts, runs the declarative intent demo, interrupts the database, tests shutdown during startup and an in-flight request, and checks log redaction. Cleanup removes the containers and volume created by that smoke run.

```bash
node scripts/smoke.mjs
```

Phase 3 local validation passed 22 database-free tests and 13 opt-in PostgreSQL tests, including all 25 Phase 1 and 2 tests. The shared CI script and the standalone Phase 2 demo passed. The containerized checks covered worker recovery after a database outage, an interrupted job, graceful shutdown with work in flight, concurrent workers, retries, and dead-letter requeue.

Phase 4 local validation passed 31 database-free tests and 17 opt-in PostgreSQL tests, including all 35 baseline tests. The shared CI script and standalone Phase 2 demo passed. Bicep 0.47.16 linted and compiled 14 templates and built 12 parameter sets. The authenticated Phase 4 demo verified artifact digests and single-use approval through the containerized API and worker.

Phase 5 local validation passed 64 database-free tests and 36 opt-in PostgreSQL tests, including all 48 baseline tests. Bicep 0.47.16 linted and compiled 19 templates and built 16 parameter sets.

Phase 7 local validation passed 159 database-free and 60 PostgreSQL tests, including all 153 tests of Phases 1–6 without a change to them, 73 component tests and 30 browser tests. 94 deliberate source mutations, 61 in Rust and 33 in TypeScript, were applied one at a time. The tests noticed 93. The survivor showed that nothing checked the exclusion of assistance from the service level indicator, and a test now does.

GitHub Actions and Azure Pipelines use the same [validation script](scripts/ci.sh) and run on pushes to `main` or `master`. The script runs the opt-in suites against disposable PostgreSQL, then runs smoke and the Phase 3, 4 and 5 demos in separate Compose stacks. Separate jobs run the Phase 6 drill and the [portal validation](scripts/portal-ci.sh) with its dependency check. The Phase 4 and 5 demos run Bicep compile, lint and policy traceability checks. See `azure-pipelines.yml` for the Microsoft-hosted Ubuntu job. For Azure Repos, configure PR validation through the target branch's build validation policy.

## Security limitations

Use synthetic workload metadata. Host HTTP is loopback-only by default. PostgreSQL is private to the Compose network unless the optional loopback overlay is enabled. In trusted-local mode the API accepts catalog and execution requests without authentication. Local HTTP and Compose database traffic use plaintext. Entra mode validates signed tokens against configured keys and is verified with local identities only. The portal has no sign-in and takes a token from the user. Assistance is advisory. Approved cloud execution is planned. [Security boundaries](docs/security.md) · [Container advisory review](docs/container-security.md)

## Roadmap and portfolio evidence

The [project walkthrough](docs/PROJECT_WALKTHROUGH.md) explains the system and its decisions. The seven-phase roadmap covers declarative intent, durable execution, Azure landing zones, governance and cost, observability, and developer experience. The competency matrix links each implemented skill to source or test evidence and identifies what needs a real provider. [Roadmap](ROADMAP.md) · [Competency-to-evidence matrix](docs/competency-matrix.md)

## Project documentation

- [Architecture and Mermaid diagrams](docs/architecture.md)
- [Declarative intent API, walkthrough and recovery](docs/declarative-intent.md)
- [Durable execution API, worker settings and failure semantics](docs/durable-execution.md)
- [Architecture decision records](docs/adr/)
- [Governance-aware approvals](docs/governance-approvals.md) and [audit evidence](docs/audit-evidence.md)
- [FinOps model](docs/finops.md) and [budgets](docs/budgets.md)
- [Developer portal](docs/developer-portal.md), [assistance](docs/assistance.md) and [MCP server](docs/mcp.md)
- [Project walkthrough](docs/PROJECT_WALKTHROUGH.md)
- [Security boundaries](docs/security.md)
- [Rust for C# and .NET developers](docs/rust-for-dotnet.md)
- [Roadmap and phase exit criteria](ROADMAP.md)
- [Competency-to-evidence matrix](docs/competency-matrix.md)
- [Engineering guidelines](AGENTS.md)
