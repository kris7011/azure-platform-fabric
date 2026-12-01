# Development and validation

## Prerequisites

| Task | Needs |
| --- | --- |
| Run the platform | Docker with Compose and a running Linux container engine |
| Run the Compose demos | The above and Node.js 22 or later |
| Build the portal | Node.js 22.12 or later |
| Build natively, run the Phase 7 drill or the MCP server | The above and Rust through [rustup](https://rustup.rs/). On Windows also Visual Studio C++ Build Tools and a Windows SDK. |
| Run the boundary check | PowerShell 7 |

The repository pins Rust 1.100.0 with `rustfmt` and Clippy. If the Docker engine has limited memory, build with one compiler job using `docker compose --profile worker build --build-arg CARGO_BUILD_JOBS=1`, then start the stack with `docker compose --profile worker up --wait`. On Windows, run the component tests from a path with an upper-case drive letter, because the test runner treats `c:` and `C:` as two copies of itself.

## Run natively

Stop the Compose API before starting a native API on the same port. The optional [Compose overlay](../compose.host-db.yaml) publishes PostgreSQL to loopback for native development and integration tests. Set `POSTGRES_PORT` in the environment or `.env` to change the host port.

```bash
docker compose -f compose.yaml -f compose.host-db.yaml up --build -d --wait db
# For the generated one-line .env and the default PostgreSQL port.
password="$(sed -n 's/^POSTGRES_PASSWORD=//p' .env)"
export DATABASE_URL="postgresql://fabric:${password}@127.0.0.1:5432/fabric?sslmode=disable"
export API_AUTH_MODE=trusted-local
cargo run --locked -p platform-api
```

Run the same Compose command in PowerShell, then use the following environment assignment in the shell running Cargo. Adjust the connection URL if you changed `POSTGRES_PORT`.

```powershell
$password = (Get-Content -LiteralPath .env | Where-Object { $_ -like 'POSTGRES_PASSWORD=*' }) -replace '^POSTGRES_PASSWORD=', ''
$env:DATABASE_URL = "postgresql://fabric:${password}@127.0.0.1:5432/fabric?sslmode=disable"
$env:API_AUTH_MODE = "trusted-local"
cargo run --locked -p platform-api
```

Run `cargo run --locked -p platform-worker` in a separate shell with the same local `DATABASE_URL` after the API is ready. [Worker settings](durable-execution.md#worker-configuration)

## Checks without a database

```bash
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-features
cargo build --locked --workspace --release
pwsh -NoProfile -File scripts/check-boundaries.ps1
node --test scripts/tests/recovery.test.mjs
docker compose config --quiet
npm ci --ignore-scripts --prefix portal
npm run lint --prefix portal
npm run typecheck --prefix portal
npm test --prefix portal
node scripts/validate-bicep.mjs
node scripts/audit-dependencies.mjs
```

## Checks with PostgreSQL

With `DATABASE_URL` pointing to disposable local PostgreSQL and a role allowed to create databases, run the opt-in SQLx tests. Each test gets an isolated database. The upgrade test applies migration `0001`, inserts Phase 1 records, and then applies `0002`.

```bash
cargo test --locked --workspace --all-features -- --ignored
```

## Drills

Except for Phase 2, which uses the running stack, each drill has its own project name, generated passwords and dynamically assigned loopback ports, asserts every step and removes what it created.

| Command | Covers |
| --- | --- |
| `node scripts/smoke.mjs` | HTTP contracts, database interruption, shutdown during startup and an in-flight request, log redaction |
| `node scripts/phase2-demo.mjs` | Manifests, stale writes, idempotent retry, history and rebuild on a running stack |
| `node scripts/phase3-demo.mjs` | Dispatch, retries, worker interruption, dead letters and recovery |
| `node scripts/phase4-demo.mjs` | Bicep compilation, signed identities, offline plans and single-use approvals |
| `node scripts/phase5-demo.mjs` | Policy evaluation, exceptions, governed approval, costs, budgets and evidence export |
| `node scripts/phase6-demo.mjs` | Distributed traces, metrics, outages, backup and restore |
| `node scripts/phase7-demo.mjs` | Portal, assistance, MCP and browser tests with native processes |

## Continuous integration

[GitHub Actions](../.github/workflows/ci.yml) runs three jobs on every pull request and every push to `main`. [Azure Pipelines](../azure-pipelines.yml) defines the same jobs with the same scripts and has not been executed. For Azure Repos, configure PR validation through the target branch's build validation policy.

| Job | Script | Content |
| --- | --- | --- |
| Format, lint, build and test | [ci.sh](../scripts/ci.sh) | Everything above except the portal, the PostgreSQL suite, smoke test and Phase 3–5 drills |
| Observability and recovery drill | [phase6-demo.mjs](../scripts/phase6-demo.mjs) | The 26 steps of Phase 6 |
| Developer portal, assistance and MCP | [portal-ci.sh](../scripts/portal-ci.sh) | Advisory check, portal checks, the 14 steps of Phase 7 with browser tests, Compose overlay |

## Test inventory

| Suite | Tests | Runs |
| --- | ---: | --- |
| Rust without a database | 163 | Every workspace test run |
| Rust against PostgreSQL | 61 | Opt-in, always in hosted CI |
| Portal component tests | 80 | `npm test` |
| Browser tests in Chromium | 30 | Phase 7 drill. One optional screenshot generator is skipped. |
| Workflow tests in Firefox and WebKit | 21 each | Hosted CI through `FABRIC_BROWSERS` |
| Recovery tool refusal tests | 13 | `node --test` |
| Prometheus rule tests | Every alert | `validate-observability.mjs` |
| Bicep | 19 templates, 16 parameter sets | `validate-bicep.mjs` |

Counts per phase are in the [roadmap](../ROADMAP.md). Mutation checks and their results are in the [walkthrough](PROJECT_WALKTHROUGH.md#testing) and the [engineering review](engineering-review.md#test-quality).
