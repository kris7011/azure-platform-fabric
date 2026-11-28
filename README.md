# Azure Platform Fabric

Azure Platform Fabric is an Internal Developer Platform portfolio project. The local Rust API records workload ownership and versioned declarative intent. PostgreSQL stores the event history and serves a rebuildable read projection. Local development requires no Azure subscription.

## Platform engineering objectives

- Give teams a self-service contract for declaring workload intent.
- Make infrastructure changes reviewable and eventually tie them to identity, policy, cost, and audit evidence.
- Start with a verifiable local foundation that covers dependency boundaries, durable storage, and service behavior during failures.

## Implementation status

| Scope | Implementation and verification |
| --- | --- |
| Phase 1 foundation | Implemented and locally verified. The [first hosted GitHub Actions run](https://github.com/kris7011/azure-platform-fabric/actions/runs/46147122032) passed for `bee1d4e`. |
| Phase 2 declarative intent | Implemented and locally verified on the feature branch. Phase 2 hosted CI is pending. |
| Phases 3–7 | Planned in the [roadmap](ROADMAP.md). |

### Architecture and stack

```mermaid
flowchart LR
    Client["Developer or test client"] --> API["Axum API"]
    API --> Commands["Command handler"]
    API --> Queries["Query handler"]
    Commands --> Domain["Workload aggregate"]
    Commands --> Events["Event store and receipts"]
    Queries --> Projection["Read projection"]
    Queries --> Events
    Events --> Database[("PostgreSQL 17")]
    Projection --> Database
    Worker["Optional worker process"] --> Runtime["Shared logging and shutdown"]
    API --> Runtime
```

The five-crate workspace uses Rust, Axum, Tokio, Serde, SQLx, PostgreSQL 17, and `tracing`. Docker Compose runs the local services. GitHub Actions and Azure DevOps define the build and test jobs. The optional worker exercises process startup and shutdown. Job execution is planned for Phase 3. [Architecture and crate dependencies](docs/architecture.md)

## Start locally

Install Docker with Compose and a running Linux container engine. Rust is needed only for native development. Generate the local database password once in the repository root. Reuse the same password when restarting a stack with its existing volume.

**Bash**

```bash
if [ ! -e .env ]; then
  (umask 077; printf 'POSTGRES_PASSWORD=%s\n' "$(openssl rand -hex 24)" > .env)
fi
docker compose up --build --wait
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
docker compose up --build --wait
Invoke-RestMethod http://127.0.0.1:8080/health/live
Invoke-RestMethod http://127.0.0.1:8080/health/ready
Invoke-RestMethod -Method Post -ContentType application/json `
    -Body '{"name":"payments","owner":"checkout-team"}' `
    -Uri http://127.0.0.1:8080/v1/workloads
Invoke-RestMethod http://127.0.0.1:8080/v1/workloads/payments
```

Use `docker compose logs -f api` to see request IDs, route templates, response statuses and durations. To run the worker process, use `docker compose --profile worker up --build --wait`. The worker logs startup and waits for a shutdown signal.

If the Docker engine has limited memory, build with one compiler job using `docker compose --profile worker build --build-arg CARGO_BUILD_JOBS=1`, then start the stack with `docker compose --profile worker up --wait`.

`docker compose down` stops the stack and preserves catalog data. Set `API_PORT` in the environment or `.env` if port 8080 is in use.

## Try declarative intent

With Compose running, use Node.js 22 or later to run the demo from the repository root. It generates a fresh synthetic workload name, submits YAML, reads the projection, updates at version 1, checks a stale write and an idempotent retry, pages through the history, and runs an administrative rebuild in the API container.

```console
node scripts/phase2-demo.mjs
```

The [manifest schema, HTTP reference and Bash and PowerShell walkthroughs](docs/declarative-intent.md) also show each request separately. When upgrading a Phase 1 database, stop the old API and back up PostgreSQL before starting Phase 2. The [migration and recovery procedure](docs/declarative-intent.md#upgrade-and-recovery) describes the cutover.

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
| `DATABASE_URL` | Required for API | PostgreSQL URL with an explicit host, username and database. The port defaults to 5432. Optional parameters are `sslmode`, `sslrootcert`, `sslcert` and `sslkey`. The default TLS mode is `verify-full`. |
| `API_LISTEN_ADDR` | `127.0.0.1:8080` | An IPv4 or bracketed IPv6 socket address with a nonzero port |
| `DATABASE_MAX_CONNECTIONS` | `10` | 1–100 |
| `DATABASE_ACQUIRE_TIMEOUT_MS` | `3000` | 100–60000 ms |
| `API_READINESS_TIMEOUT_MS` | `1000` | 50–10000 ms |
| `API_SHUTDOWN_TIMEOUT_SECS` | `10` | 1–60 seconds |
| `RUST_LOG` | `info` | A tracing filter such as `info,platform_api=debug`. Also used by the worker. |

Compose binds the published API port to host loopback and keeps PostgreSQL on the container network. The application rejects `PGHOSTADDR` because SQLx can otherwise use it to override the URL host. Startup connects to PostgreSQL and applies the embedded migrations before binding HTTP. On shutdown, the API cancels in-progress startup or drains active requests and closes the pool within its configured deadline.

## Native development and validation

Install Rust through [rustup](https://rustup.rs/). The repository pins Rust 1.100.0 with `rustfmt` and Clippy. On Windows, the MSVC Rust host also needs Visual Studio C++ Build Tools and a Windows SDK. Stop the Compose API before starting a native API on the same port.

```bash
docker compose -f compose.yaml -f compose.host-db.yaml up --build -d --wait db
# For the generated one-line .env and the default PostgreSQL port.
password="$(sed -n 's/^POSTGRES_PASSWORD=//p' .env)"
export DATABASE_URL="postgresql://fabric:${password}@127.0.0.1:5432/fabric?sslmode=disable"
cargo run --locked -p platform-api
```

The optional [Compose overlay](compose.host-db.yaml) publishes PostgreSQL to loopback for native development and integration tests. Set `POSTGRES_PORT` in the environment or `.env` to change the host port. Run the same Compose command in PowerShell, then use the following environment assignment in the shell running Cargo. Adjust the connection URL if you changed `POSTGRES_PORT`.

```powershell
$password = (Get-Content -LiteralPath .env | Where-Object { $_ -like 'POSTGRES_PASSWORD=*' }) -replace '^POSTGRES_PASSWORD=', ''
$env:DATABASE_URL = "postgresql://fabric:${password}@127.0.0.1:5432/fabric?sslmode=disable"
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

The local Phase 2 review passed 18 database-free tests and seven opt-in PostgreSQL tests with zero failures. The Compose smoke run passed the declarative demo, the database-outage recovery check, shutdown during a migration lock, in-flight request draining, and log redaction.

GitHub Actions and Azure Pipelines use the same [validation script](scripts/ci.sh) and run on pushes to `main` or `master`. The script starts a disposable Compose database, runs the opt-in PostgreSQL tests, then runs the smoke test. See `azure-pipelines.yml` for the Microsoft-hosted Ubuntu job. For Azure Repos, configure PR validation through the target branch's build validation policy.

## Security limitations

Use synthetic workload metadata. Host HTTP is loopback-only by default. PostgreSQL is private to the Compose network unless the optional loopback overlay is enabled. The API accepts local requests without authentication or authorization. Local HTTP and Compose database traffic use plaintext. Microsoft Entra authentication, scoped authorization, and approved cloud execution are planned. [Security boundaries](docs/security.md) · [Container advisory review](docs/container-security.md)

## Roadmap and portfolio evidence

The seven-phase roadmap covers declarative intent, durable execution, Azure landing zones, governance and cost, observability, and developer experience. The competency matrix links each implemented skill to source or test evidence and identifies the planned artifacts for the remaining phases. [Roadmap](ROADMAP.md) · [Competency-to-evidence matrix](docs/competency-matrix.md)

## Project documentation

- [Architecture and Mermaid diagrams](docs/architecture.md)
- [Declarative intent API, walkthrough and recovery](docs/declarative-intent.md)
- [Architecture decision records](docs/adr/)
- [Security boundaries](docs/security.md)
- [Rust for C# and .NET developers](docs/rust-for-dotnet.md)
- [Roadmap and phase exit criteria](ROADMAP.md)
- [Competency-to-evidence matrix](docs/competency-matrix.md)
- [Engineering guidelines](AGENTS.md)
