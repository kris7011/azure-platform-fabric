# Competency-to-evidence matrix

Implemented evidence links to source or test definitions. Planned evidence describes artifacts to produce in its roadmap phase. The matrix does not substitute for CI run records, cloud operation records, or an audit.

| Competency | Status | Evidence |
| --- | --- | --- |
| Rust backend and clean architecture | Implemented | [Cargo workspace](../Cargo.toml), [architecture](architecture.md), [boundary check](../scripts/check-boundaries.ps1) |
| Axum, Tokio, Serde, SQLx and PostgreSQL | Implemented | [HTTP routes](../crates/platform-api/src/lib.rs), [manifest transport](../crates/platform-api/src/intent.rs), [storage adapter](../crates/platform-infrastructure/src/postgres/events.rs) |
| Automated verification | Implemented | [Domain tests](../crates/platform-domain/src/intent.rs), [configuration tests](../crates/platform-infrastructure/src/config.rs), [HTTP tests](../crates/platform-api/tests/http.rs), [PostgreSQL integration suite](../crates/platform-api/tests/postgres.rs) |
| Local reliability | Implemented | [Bounded readiness and HTTP behavior](../crates/platform-api/src/lib.rs), [shutdown sequence](../crates/platform-api/src/main.rs), [concurrent conflict test](../crates/platform-api/tests/postgres.rs), [Compose smoke test](../scripts/smoke.mjs) |
| Logging and correlation | Implemented | [Correlation middleware](../crates/platform-api/src/correlation.rs), [JSON tracing setup](../crates/platform-infrastructure/src/runtime.rs) |
| GitHub Actions and Azure DevOps | Build definitions implemented | [GitHub workflow](../.github/workflows/ci.yml), [Azure pipeline](../azure-pipelines.yml), [shared CI checks](../scripts/ci.sh), [hosted Phase 1 run](https://github.com/kris7011/azure-platform-fabric/actions/runs/46147122032) |
| Docker | Implemented | [Multi-stage images](../Dockerfile), [Compose stack](../compose.yaml) |
| Declarative YAML and input security | Phase 2 implemented | [Bounded parser and validation tests](../crates/platform-api/src/manifest.rs), [manifest fixtures](../examples/workloads/), [Compose demo](../scripts/phase2-demo.mjs) |
| CQRS and domain events | Phase 2 implemented | [Command handler and event-store port](../crates/platform-application/src/commands.rs), [query handler and projection port](../crates/platform-application/src/queries.rs), [aggregate and event schema](../crates/platform-domain/src/intent.rs) |
| Durable writes and optimistic concurrency | Phase 2 implemented | [PostgreSQL adapter](../crates/platform-infrastructure/src/postgres/events.rs), [constraints and receipts](../migrations/0002_event_sourced_workloads.sql), [concurrency and rollback tests](../crates/platform-api/tests/postgres.rs) |
| Data migration and replay | Phase 2 implemented | [Backfill](../migrations/0002_event_sourced_workloads.sql), [rebuild CLI](../crates/platform-api/src/main.rs), [legacy upgrade and replay tests](../crates/platform-api/tests/postgres.rs), [recovery procedure](declarative-intent.md#upgrade-and-recovery) |
| Transactional outbox and durable dispatch | Phase 3 locally verified | [Outbox insertion](../crates/platform-infrastructure/src/postgres/events.rs), [schema](../migrations/0003_durable_execution.sql), [historical cutover, concurrent dispatch and rollback tests](../crates/platform-api/tests/postgres/execution.rs) |
| Concurrent execution, leases and failure recovery | Phase 3 locally verified | [Tokio worker](../crates/platform-worker/src/main.rs), [fencing and interrupted retry tests](../crates/platform-api/tests/postgres/execution.rs), [container interruption and graceful drain](../scripts/phase3-demo.mjs), [database outage drill](../scripts/smoke.mjs) |
| Idempotent effects, dead letters and reconciliation | Phase 3 locally verified | [Execution adapter](../crates/platform-infrastructure/src/postgres/execution.rs), [execution HTTP](../crates/platform-api/src/execution.rs), [effect rollback and concurrent repair tests](../crates/platform-api/tests/postgres/execution.rs), [worker recovery](runbooks/worker-recovery.md), [dead-letter recovery](runbooks/dead-letter-recovery.md) |
| Azure Landing Zones and Bicep | Phase 4 | Design, versioned Bicep modules, offline builds and approval-bound change plans |
| Azure networking | Phase 4 | Hub-and-spoke, address plan, routing and segmentation diagram, NSG and private DNS tests |
| Microsoft Entra ID, Azure RBAC and PIM | Phase 4 | Token boundary tests, role and permission matrix, PIM activation and review procedure |
| Workload identity federation | Phase 4 | Scoped federated identity configuration, service connection checks, approval evidence |
| Azure Policy | Phase 5 | Policy definitions, assignment scopes, exception workflow and compliance snapshots |
| ISO/IEC 27001 mapping and audit evidence | Phase 5 | Scoped control matrix, evidence inventory, integrity metadata, retention and reviewer records |
| FinOps and cost governance | Phase 5 | Tagging schema, cost allocation report, budget thresholds and ownership examples |
| OpenTelemetry, Prometheus and Grafana | Phase 6 | Trace propagation tests, metric queries, dashboards and documented fault drill |
| React and TypeScript | Phase 7 | Portal, generated API client or typed contracts, accessibility and user workflow tests |
| AI-assisted workflows and MCP | Phase 7 | Reviewed manifest workflow, tool inventory, read-only access checks and approval boundary tests |
