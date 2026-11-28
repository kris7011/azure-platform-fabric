# Competency-to-evidence matrix

Implemented evidence links to source or test definitions. Planned evidence describes artifacts to produce in its roadmap phase. The matrix does not substitute for CI run records, cloud operation records, or an audit.

| Competency | Status | Evidence |
| --- | --- | --- |
| Rust backend and clean architecture | Implemented | [Cargo workspace](../Cargo.toml), [architecture](architecture.md), [boundary check](../scripts/check-boundaries.ps1) |
| Axum, Tokio, Serde, SQLx and PostgreSQL | Implemented | [HTTP routes](../crates/platform-api/src/lib.rs), [storage adapter](../crates/platform-infrastructure/src/postgres.rs), [migration](../migrations/0001_create_workloads.sql) |
| Automated verification | Implemented | [Domain tests](../crates/platform-domain/src/lib.rs), [configuration tests](../crates/platform-infrastructure/src/config.rs), [HTTP tests](../crates/platform-api/tests/http.rs), [PostgreSQL test](../crates/platform-api/tests/postgres.rs) |
| Local reliability | Implemented | [Bounded readiness and HTTP behavior](../crates/platform-api/src/lib.rs), [shutdown sequence](../crates/platform-api/src/main.rs), [concurrent conflict test](../crates/platform-api/tests/postgres.rs), [Compose smoke test](../scripts/smoke.mjs) |
| Logging and correlation | Implemented | [Correlation middleware](../crates/platform-api/src/correlation.rs), [JSON tracing setup](../crates/platform-infrastructure/src/runtime.rs) |
| GitHub Actions and Azure DevOps | Build definitions implemented | [GitHub workflow](../.github/workflows/ci.yml), [Azure pipeline](../azure-pipelines.yml), [shared CI checks](../scripts/ci.sh) |
| Docker | Implemented | [Multi-stage images](../Dockerfile), [Compose stack](../compose.yaml) |
| Declarative YAML, CQRS and event sourcing | Phase 2 | Versioned schema and specimens, command tests, event stream, replay and concurrency evidence |
| Event-driven architecture and distributed reliability | Phase 3 | Transactional outbox, retry and duplicate-delivery cases, interrupted-worker recovery drill |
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
