# Roadmap

Phases 1–4 implement the local foundation, declarative intent, durable execution and offline Azure planning. Phases 5–7 describe intended deliverables and acceptance criteria. The local development path remains subscription-free across phases. Cloud work requires explicit approval for the target tenant, subscription and operation.

| Phase | Status | Planned outcome |
| --- | --- | --- |
| 1. Platform foundation | Implemented | Rust workspace, workload catalog, PostgreSQL, operational HTTP contract, Docker and build pipelines |
| 2. Declarative intent | Implemented and hosted CI verified | Versioned YAML manifests, CQRS, event sourcing and replayable query models |
| 3. Durable execution | Implemented and hosted CI verified | Transactional outbox, leased jobs, idempotent local desired state, retries, reconciliation and failure drills |
| 4. Azure landing zones | Offline implementation verified locally | Bicep landing zones and private networking, Entra-format token validation, scoped roles and durable planning and approval |
| 5. Governance and cost | Planned | Azure Policy, ISO/IEC 27001 mappings, audit evidence and FinOps |
| 6. Observability and operations | Planned | OpenTelemetry, Prometheus, Grafana, SLOs and incident response |
| 7. Developer experience | Planned | React and TypeScript portal, documented AI-assisted workflows and scoped MCP tools |

## Phase 1 — Platform foundation

Register and retrieve a workload with a validated name and owner. Use the Rust workspace and Docker Compose to verify the HTTP and database contracts, readiness behavior, duplicate handling, and locked builds. GitHub Actions and Azure DevOps define build and test jobs. Use the [competency matrix](docs/competency-matrix.md) to find the current implementation and tests.

## Phase 2 — Declarative intent

The API accepts `platform.fabric/v1` YAML for one workload kind. Commands use durable receipts and expected stream versions. Queries read a synchronously updated PostgreSQL projection, with event history available through version-cursor pagination. Phase 1 ownership is backfilled as one deterministic registration event per workload. The catalog HTTP contract remains compatible. [API and cutover](docs/declarative-intent.md)

The local exit criteria covered manifest submission to query, deterministic projection rebuild, validation errors, and stale writes rejected under concurrency. The [Phase 2 PR](https://github.com/kris7011/azure-platform-fabric/pull/1) merged and the [hosted main CI run](https://github.com/kris7011/azure-platform-fabric/actions/runs/46152674134) passed for `4ab053c`.

## Phase 3 — Durable execution

New manifest commands atomically record events, receipts, projections, and execution outbox messages. The worker materializes and claims durable jobs, fences expired leases, applies monotonic local desired state, and persists retries and terminal failures. Local administration reconciles supported discrepancies and explicitly requeues dead letters without discarding their attempt history. [Durable execution](docs/durable-execution.md)

Local validation passed 35 automated tests and the containerized drills for worker interruption, graceful drain, database outage recovery, duplicate delivery with one logical effect, and dead-letter requeue. Phase 3 merged in [PR #2](https://github.com/kris7011/azure-platform-fabric/pull/2). [PR CI](https://github.com/kris7011/azure-platform-fabric/actions/runs/46246334977) and [hosted main CI for `83019d2`](https://github.com/kris7011/azure-platform-fabric/actions/runs/46246919199) passed. [Failure demo](scripts/phase3-demo.mjs) · [Worker recovery](docs/runbooks/worker-recovery.md)

## Phase 4 — Azure landing zones

Implemented a tenant hierarchy and subscription placement graph, hub and spokes, private Blob networking, and scoped Azure RBAC templates. The Rust API validates Entra-format access tokens with trusted keys and server-owned team entitlements. It generates a durable offline plan from a completed local receipt, with separate what-if and apply approvals bound to the exact workload revision, target and artifacts. [Azure landing zones](docs/azure-landing-zones.md) · [Planning contract](docs/azure-planning.md)

The [fixture demo](scripts/phase4-demo.mjs) exercises compilation, signed identities, approvals and disabled cloud execution. PIM, federation, provider permissions and sandbox deployment and teardown are designed for future verification. [Azure identity matrix](docs/azure-identity.md) · [Sandbox runbook](docs/runbooks/azure-sandbox.md)

## Phase 5 — Governance and cost

Define Azure Policy initiatives for allowed regions, required ownership and cost tags, and network exposure. Record policy exceptions with expiry, an owner and approval. Model a cost allocation schema and use Azure Cost Management budgets or exports when approved. Correlate deployment changes, actors, approvals, policy results and costs in an evidence inventory. Map candidate evidence to scoped ISO/IEC 27001 control objectives and document integrity, retention and reviewer responsibilities.

Exit criteria include reproducible evidence generation from labeled fixtures, an explicit distinction between observed and fixture data, and reviewable mappings from a policy result and a cost item to a workload owner.

## Phase 6 — Observability and operations

Propagate OpenTelemetry trace context through commands, projections and jobs. Expose bounded-cardinality metrics for request latency, event projection lag, queue depth, retries and job duration. Build Prometheus queries and Grafana dashboards around defined service objectives. Practice PostgreSQL backup and restore, replay and recovery from partial outages.

Exit criteria include a local fault drill with a trace, actionable dashboard, recovery measurement and an updated incident runbook.

## Phase 7 — Developer experience

Build a React and TypeScript portal for manifest submission, catalog lookup, validation feedback, job history and evidence access. Document AI-assisted manifest review and diagnostics with human review for proposed changes. Expose scoped MCP tools for read-only catalog, status and evidence queries. Treat tool output and manifests as untrusted input. Approved cloud execution stays behind the platform's existing approval boundary.

Exit criteria include a local walkthrough from draft to recorded intent, accessible error handling, tested entitlement checks where identities are available, and a reviewable inventory of MCP tools and their capabilities.
