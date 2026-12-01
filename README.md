# Azure Platform Fabric

[![CI](https://github.com/kris7011/azure-platform-fabric/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/kris7011/azure-platform-fabric/actions/workflows/ci.yml)

Azure Platform Fabric is a portfolio implementation of an Internal Developer Platform. Teams declare workload intent as YAML. A Rust API records it as events, a worker reconciles it with durable jobs, and the platform derives offline Azure plans that have to pass policy, independent approval and cost attribution. A React portal and a read-only MCP server use the same API.

Everything runs on one machine. Nothing contacts Azure, and no Azure subscription, AI subscription or API key is needed.

![Workload catalog of the developer portal](docs/images/portal-catalog.png)

## What it demonstrates

| Area | What to look at | Evidence |
| --- | --- | --- |
| Event-sourced writes | Optimistic concurrency, idempotent commands, transactional outbox, synchronous projection and rebuild | [Command handler](crates/platform-application/src/commands.rs), [event store](crates/platform-infrastructure/src/postgres/events.rs), [ADRs 0004–0008](docs/adr) |
| Durable execution | Leased PostgreSQL jobs, fencing, retries, dead letters, reconciliation. At-least-once delivery with one logical effect. | [Execution semantics](docs/durable-execution.md), [failure drill](scripts/phase3-demo.mjs) |
| Azure landing zones | Bicep hierarchy, hub and spokes, private networking, scoped RBAC, sealed plans bound to exact artifacts | [Landing zones](docs/azure-landing-zones.md), [planning](docs/azure-planning.md) |
| Governance | Fail-closed policy evaluation of compiled templates, time-limited exceptions, approvals that are rechecked when used, digested evidence | [Local evaluation](docs/local-governance.md), [approval gate](docs/governance-approvals.md), [evidence](docs/audit-evidence.md) |
| FinOps | Exact integer money, allocation from historical ownership, budgets | [FinOps](docs/finops.md), [budgets](docs/budgets.md) |
| Observability and recovery | One trace across the queue, SLIs counted at the source, burn-rate alerts with tests, verified backup and restore | [Observability](docs/observability.md), [objectives](docs/slo.md), [recovery](docs/recovery.md) |
| Developer experience | Typed portal with runtime-checked contracts, advisory assistance that works without a model, twelve read-only MCP tools | [Portal](docs/developer-portal.md), [assistance](docs/assistance.md), [MCP](docs/mcp.md) |
| Engineering practice | Enforced crate boundaries, threat reviews, mutation checks, 26 decision records and a final engineering review with its findings | [Architecture](docs/architecture.md), [security](docs/security.md), [review](docs/engineering-review.md) |

The [competency matrix](docs/competency-matrix.md) links each skill to source and tests.

## What is real and what is not

| Status | Scope |
| --- | --- |
| Implemented and tested | API, worker, event store, planning, token validation, policy evaluation, exceptions, approvals, evidence, cost allocation, telemetry, recovery, portal, assistance rules, MCP server |
| Compiled and linted only | Bicep landing zones, role definitions, Azure Policy, exemption and budget templates |
| Synthetic | Workloads, identities, tenants, subscriptions and cost data |
| Simulated | Execution results. A succeeded job is local desired state and no Azure resource. |
| Not implemented | Azure deployment and what-if, Entra sign-in, PIM, federation, provider policy state and billing, alert delivery, a hosted model. No run against a real model is recorded. |

ISO/IEC 27001 mappings are candidates and no statement of conformity. Objectives and recovery times are local observations and no guarantees.

## Architecture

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

Seven Rust crates with checked dependency rules use Axum, Tokio, SQLx and `tracing`. The portal uses React, TypeScript, TanStack Query and Zod. [Architecture and sequence diagrams](docs/architecture.md)

## Quick start

Install Docker with Compose and a running Linux container engine. Generate the local database password once in the repository root, and reuse it when you restart a stack with its existing volume.

**Bash**

```bash
if [ ! -e .env ]; then
  (umask 077; printf 'POSTGRES_PASSWORD=%s\n' "$(openssl rand -hex 24)" > .env)
fi
docker compose --profile worker up --build --wait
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
Invoke-RestMethod http://127.0.0.1:8080/health/ready
Invoke-RestMethod -Method Post -ContentType application/json `
    -Body '{"name":"payments","owner":"checkout-team"}' `
    -Uri http://127.0.0.1:8080/v1/workloads
Invoke-RestMethod http://127.0.0.1:8080/v1/workloads/payments
```

`docker compose down` stops the stack and keeps its data. Set `API_PORT` if port 8080 is in use. The first build compiles the Rust workspace. [Less memory, native builds and prerequisites](docs/development.md) · [Configuration](docs/configuration.md)

### Open the portal

Build it with Node.js 22.12 or later and open `http://127.0.0.1:8080/portal/`.

```bash
npm ci --ignore-scripts --prefix portal
npm run build --prefix portal
docker compose -f compose.yaml -f compose.portal.yaml --profile worker up --build --wait
```

Planning, governance, evidence and cost pages need authenticated identities. With Rust, Node.js and Docker, `node scripts/phase7-demo.mjs --serve` starts a seeded platform with synthetic identities and prints where their tokens are. Ctrl+C removes everything.

| | |
| --- | --- |
| ![Manifest editor with preview and advisory review](docs/images/portal-manifest.png) | ![Offline policy evaluation with findings](docs/images/portal-governance.png) |

### Run a demonstration

Each command needs Docker and Node.js 22 or newer, works in a disposable stack, asserts every step and removes what it created. Phase 2 uses the running stack, and Phase 7 also needs Rust.

| Command | Shows |
| --- | --- |
| `node scripts/phase2-demo.mjs` | Manifests, stale writes, idempotent retry, history, projection rebuild |
| `node scripts/phase3-demo.mjs` | Dispatch, retry, worker interruption, dead letter and recovery |
| `node scripts/phase4-demo.mjs` | Compiled Bicep, offline plans, signed identities, single-use approvals |
| `node scripts/phase5-demo.mjs` | A blocked plan, an exception, a governed approval, costs, budgets and an evidence export in 18 steps |
| `node scripts/phase6-demo.mjs` | A distributed trace, real metrics, outages and a verified restore in 26 steps |
| `node scripts/phase7-demo.mjs` | Portal, MCP, hostile model answers, a database outage and the browser tests in 14 steps |

### Connect an MCP client

Build the server with `cargo build --locked --release -p platform-mcp` and add it to the client. It opens no port and can change nothing. [Client configuration and tools](docs/mcp.md#connect-a-client)

### Explore the dashboards

Add a generated Grafana password to `.env` and start the optional overlay. [Local observability](docs/observability.md)

```bash
(umask 077; printf 'GRAFANA_ADMIN_PASSWORD=%s\n' "$(openssl rand -hex 24)" >> .env)
docker compose -f compose.yaml -f compose.observability.yaml --profile worker up --build --wait
```

## Verification

Hosted GitHub Actions runs three jobs on every pull request and on `main`: the Rust suites with PostgreSQL, smoke test and container drills, the observability and recovery drill, and the portal with browser tests and dependency advisories.

| Phase | Pull request | Hosted CI on `main` |
| --- | --- | --- |
| 1. Platform foundation | Initial commits | [`bee1d4e`](https://github.com/kris7011/azure-platform-fabric/actions/runs/46147122032) |
| 2. Declarative intent | [#1](https://github.com/kris7011/azure-platform-fabric/pull/1) | [`4ab053c`](https://github.com/kris7011/azure-platform-fabric/actions/runs/46152674134) |
| 3. Durable execution | [#2](https://github.com/kris7011/azure-platform-fabric/pull/2) | [`83019d2`](https://github.com/kris7011/azure-platform-fabric/actions/runs/46246919199) |
| 4. Azure landing zones | [#3](https://github.com/kris7011/azure-platform-fabric/pull/3) | [`410e09b`](https://github.com/kris7011/azure-platform-fabric/actions/runs/46256855825) |
| 5. Governance and FinOps | [#4](https://github.com/kris7011/azure-platform-fabric/pull/4) | [`78314b4`](https://github.com/kris7011/azure-platform-fabric/actions/runs/46275271224) |
| 6. Observability and operations | [#5](https://github.com/kris7011/azure-platform-fabric/pull/5) | [`2cc0a18`](https://github.com/kris7011/azure-platform-fabric/actions/runs/46418448733) |
| 7. Developer experience | [#6](https://github.com/kris7011/azure-platform-fabric/pull/6) | [`b96238f`](https://github.com/kris7011/azure-platform-fabric/actions/runs/46613292286) |

[Phases, scope and exit criteria](ROADMAP.md) · [How to run the checks and the test inventory](docs/development.md) · [Findings of the final engineering review](docs/engineering-review.md)

## Security and limitations

Use synthetic workload metadata. In trusted-local mode the API accepts catalog and execution requests without authentication on host loopback, refuses browser requests of other origins and public host names, and has no access to planning, governance or costs. Entra mode validates signed tokens against configured keys and is verified with local identities only. Local HTTP and Compose database traffic use plaintext. The portal has no sign-in and takes a token from the user. The platform is not presented as ready for production. [Security boundaries and threat review](docs/security.md) · [Container advisory review](docs/container-security.md)

## Documentation

| Topic | Documents |
| --- | --- |
| Start here | [Project walkthrough](docs/PROJECT_WALKTHROUGH.md), [architecture](docs/architecture.md), [decision records](docs/adr), [roadmap](ROADMAP.md), [competency matrix](docs/competency-matrix.md) |
| Use | [HTTP API](docs/http-api.md), [declarative intent](docs/declarative-intent.md), [durable execution](docs/durable-execution.md), [developer portal](docs/developer-portal.md), [assistance](docs/assistance.md), [MCP server](docs/mcp.md) |
| Azure | [Landing zones](docs/azure-landing-zones.md), [identity](docs/azure-identity.md), [planning](docs/azure-planning.md), [Policy as code](docs/azure-policy.md), [sandbox runbook](docs/runbooks/azure-sandbox.md) |
| Governance and cost | [Local evaluation](docs/local-governance.md), [exceptions](docs/policy-exceptions.md), [approvals](docs/governance-approvals.md), [evidence](docs/audit-evidence.md), [ISO/IEC 27001 mapping](docs/iso27001-evidence.md), [FinOps](docs/finops.md), [budgets](docs/budgets.md) |
| Operate | [Configuration](docs/configuration.md), [observability](docs/observability.md), [objectives](docs/slo.md), [recovery](docs/recovery.md), [runbooks](docs/runbooks) |
| Develop | [Development and validation](docs/development.md), [engineering guidelines](AGENTS.md), [security](docs/security.md), [engineering review](docs/engineering-review.md), [Rust for C# and .NET developers](docs/rust-for-dotnet.md) |
