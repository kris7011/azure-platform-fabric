# Azure Platform Fabric

Azure Platform Fabric is an Internal Developer Platform portfolio project. Its goal is to let teams provision, govern, monitor, and manage Azure infrastructure through declarative YAML, with explicit approval for live cloud operations. Phase 1 delivers a local Rust service for registering and retrieving workload ownership records. It requires no Azure subscription.

## Platform engineering objectives

- Give teams a self-service contract for declaring workload intent.
- Make infrastructure changes reviewable and eventually tie them to identity, policy, cost, and audit evidence.
- Start with a verifiable local foundation that covers dependency boundaries, durable storage, and service behavior during failures.

## Implementation status

| Available in Phase 1 | Planned in [the roadmap](ROADMAP.md) |
| --- | --- |
| Axum JSON API, PostgreSQL catalog and embedded migrations | Declarative YAML, CQRS, event sourcing, outbox and job execution |
| Liveness, database readiness, JSON logs, correlation IDs, bounded HTTP shutdown | Azure landing zones, Bicep, identity, policy, audit evidence and FinOps |
| Compose, unit and integration tests, GitHub Actions and Azure Pipelines definitions | OpenTelemetry, Prometheus, Grafana, React portal and approved MCP workflows |

### Architecture and stack

```mermaid
flowchart LR
    Client["Developer or test client"] --> API["Axum API"]
    API --> Catalog["Workload catalog use cases"]
    Catalog --> Domain["Domain validation"]
    Catalog --> Port["Repository trait"]
    PostgresAdapter["SQLx PostgreSQL adapter"] -. implements .-> Port
    PostgresAdapter --> Database[("PostgreSQL 17")]
    API --> PostgresAdapter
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

## HTTP API

| Method and path | Success | Behavior |
| --- | --- | --- |
| GET `/health/live` | `200 {"status":"live"}` | Reports that the HTTP process can respond. |
| GET `/health/ready` | `200 {"status":"ready"}` | Executes a bounded PostgreSQL query or returns `503`. |
| POST `/v1/workloads` | `201` | Accepts `name` and `owner` as strings. Returns the stored record and a `Location` header. A duplicate name returns `409`. |
| GET `/v1/workloads/{name}` | `200` | Returns the record by name or `404`. |

A name or owner must be 1–63 characters, with lowercase ASCII letters or digits and single hyphens between segments. The owner is a team identifier for catalog metadata. The JSON request limit is 4 KiB. API errors use the envelope below. Malformed or unexpected fields return `400`, invalid slugs return `422`, unsupported content types return `415`, and oversized bodies return `413`.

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

The local release review on 28 November 2026 verified formatting, Clippy with warnings denied, the release build, crate boundaries, and Compose configuration. The database-free workspace suite passed nine tests with zero failures. It skips the database integration test by default.

With `DATABASE_URL` pointing to disposable local PostgreSQL and a role allowed to create databases, explicitly run the isolated database integration test.

```bash
cargo test --locked -p platform-api --test postgres -- --ignored
```

The PostgreSQL integration run passed one test with zero failures. It verified migrations, persistence, and atomic conflict handling for concurrent requests.

Run the [Compose smoke test](scripts/smoke.mjs) with Node.js 22 or later and a running Docker engine. The script builds and starts its own project with a generated password and a dynamically assigned loopback port. It exercises the HTTP contract, database recovery, migration and request shutdown, and log redaction. Cleanup removes the containers and volume created by that smoke run.

```bash
node scripts/smoke.mjs
```

The smoke run passed against the same Compose configuration. It verified the published loopback address, the unbound database port, successful and failed readiness probes, recovery after a database outage, and graceful shutdown during migration and with a request in flight.

GitHub Actions and Azure Pipelines use the same [validation script](scripts/ci.sh) and run on pushes to `main` or `master`. The script starts a disposable Compose database with a generated password and runs the PostgreSQL test. See `azure-pipelines.yml` for the Microsoft-hosted Ubuntu job. For Azure Repos, configure PR validation through the target branch's build validation policy. Hosted execution is pending.

## Security limitations

Phase 1 is a local portfolio implementation for synthetic workload metadata. Host HTTP is loopback-only by default. PostgreSQL is private to the Compose network unless the optional loopback overlay is enabled. The API accepts local requests without authentication or authorization. Microsoft Entra authentication, scoped authorization, and cloud execution are planned. Local HTTP and Compose database traffic use plaintext. No service or pipeline provisions cloud resources. [Security boundaries](docs/security.md) · [Container advisory review](docs/container-security.md)

## Roadmap and portfolio evidence

The seven-phase roadmap covers declarative intent, durable execution, Azure landing zones, governance and cost, observability, and developer experience. The competency matrix links each implemented skill to source or test evidence and identifies the planned artifacts for the remaining phases. [Roadmap](ROADMAP.md) · [Competency-to-evidence matrix](docs/competency-matrix.md)

## Project documentation

- [Architecture and Mermaid diagrams](docs/architecture.md)
- [Architecture decision records](docs/adr/)
- [Security boundaries](docs/security.md)
- [Rust for C# and .NET developers](docs/rust-for-dotnet.md)
- [Roadmap and phase exit criteria](ROADMAP.md)
- [Competency-to-evidence matrix](docs/competency-matrix.md)
- [Engineering guidelines](AGENTS.md)
