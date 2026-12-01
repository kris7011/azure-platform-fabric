# Roadmap

Phases 1–7 implement the local foundation, declarative intent, durable execution, offline Azure planning, local governance and FinOps, local observability and recovery, and the developer experience. The local development path remains subscription-free across phases. Cloud work requires explicit approval for the target tenant, subscription and operation.

| Phase | Status | Outcome |
| --- | --- | --- |
| 1. Platform foundation | Implemented and hosted CI verified | Rust workspace, workload catalog, PostgreSQL, operational HTTP contract, Docker and build pipelines |
| 2. Declarative intent | Implemented and hosted CI verified | Versioned YAML manifests, CQRS, event sourcing and replayable query models |
| 3. Durable execution | Implemented and hosted CI verified | Transactional outbox, leased jobs, idempotent local desired state, retries, reconciliation and failure drills |
| 4. Azure landing zones | Offline implementation, hosted CI verified | Bicep landing zones and private networking, Entra-format token validation, scoped roles and durable planning and approval |
| 5. Governance and cost | Implemented and hosted CI verified | Azure Policy as code, local evaluation, exceptions, governed approvals, audit evidence, candidate ISO/IEC 27001 mapping and FinOps |
| 6. Observability and operations | Implemented and hosted CI verified | OpenTelemetry, Prometheus, Tempo, Grafana, SLOs, alerts, backup and restore, and incident drills |
| 7. Developer experience | Implemented and hosted CI verified | React and TypeScript portal, documented AI-assisted workflows and scoped MCP tools |

## Phase 1 — Platform foundation

Register and retrieve a workload with a validated name and owner. Use the Rust workspace and Docker Compose to verify the HTTP and database contracts, readiness behavior, duplicate handling, and locked builds. GitHub Actions and Azure DevOps define build and test jobs. Use the [competency matrix](docs/competency-matrix.md) to find the current implementation and tests. The [first hosted run](https://github.com/kris7011/azure-platform-fabric/actions/runs/46147122032) passed for `bee1d4e`.

## Phase 2 — Declarative intent

The API accepts `platform.fabric/v1` YAML for one workload kind. Commands use durable receipts and expected stream versions. Queries read a synchronously updated PostgreSQL projection, with event history available through version-cursor pagination. Phase 1 ownership is backfilled as one deterministic registration event per workload. The catalog HTTP contract remains compatible. [API and cutover](docs/declarative-intent.md)

The local exit criteria covered manifest submission to query, deterministic projection rebuild, validation errors, and stale writes rejected under concurrency. The [Phase 2 PR](https://github.com/kris7011/azure-platform-fabric/pull/1) merged and the [hosted main CI run](https://github.com/kris7011/azure-platform-fabric/actions/runs/46152674134) passed for `4ab053c`.

## Phase 3 — Durable execution

New manifest commands atomically record events, receipts, projections, and execution outbox messages. The worker materializes and claims durable jobs, fences expired leases, applies monotonic local desired state, and persists retries and terminal failures. Local administration reconciles supported discrepancies and explicitly requeues dead letters without discarding their attempt history. [Durable execution](docs/durable-execution.md)

Local validation passed 35 automated tests and the containerized drills for worker interruption, graceful drain, database outage recovery, duplicate delivery with one logical effect, and dead-letter requeue. Phase 3 merged in [PR #2](https://github.com/kris7011/azure-platform-fabric/pull/2). [PR CI](https://github.com/kris7011/azure-platform-fabric/actions/runs/46246334977) and [hosted main CI for `83019d2`](https://github.com/kris7011/azure-platform-fabric/actions/runs/46246919199) passed. [Failure demo](scripts/phase3-demo.mjs) · [Worker recovery](docs/runbooks/worker-recovery.md)

## Phase 4 — Azure landing zones

Implemented a tenant hierarchy and subscription placement graph, hub and spokes, private Blob networking, and scoped Azure RBAC templates. The Rust API validates Entra-format access tokens with trusted keys and server-owned team entitlements. It generates a durable offline plan from a completed local receipt, with separate what-if and apply approvals bound to the exact workload revision, target and artifacts. [Azure landing zones](docs/azure-landing-zones.md) · [Planning contract](docs/azure-planning.md)

The [fixture demo](scripts/phase4-demo.mjs) exercises compilation, signed identities, approvals and disabled cloud execution. PIM, federation, provider permissions and sandbox deployment and teardown are designed for future verification. [Azure identity matrix](docs/azure-identity.md) · [Sandbox runbook](docs/runbooks/azure-sandbox.md)

Phase 4 merged in [PR #3](https://github.com/kris7011/azure-platform-fabric/pull/3). [PR CI](https://github.com/kris7011/azure-platform-fabric/actions/runs/46256051443) and [hosted main CI for `410e09b`](https://github.com/kris7011/azure-platform-fabric/actions/runs/46256855825) passed.

## Phase 5 — Governance and cost

Implemented [Azure Policy definitions, an initiative and reviewable assignments](docs/azure-policy.md), and a [local evaluator](docs/local-governance.md) that reads the exact compiled artifacts and fails closed on anything it cannot resolve. [Exceptions](docs/policy-exceptions.md) bind one finding of one plan to an independent approval and an expiry. [Approvals](docs/governance-approvals.md) require current governance evidence when issued and again when consumed. The [evidence registry](docs/audit-evidence.md) connects events, receipts, plans, evaluations, exceptions, approvals, costs and budgets, and the [candidate ISO/IEC 27001 mapping](docs/iso27001-evidence.md) reports from it. [FinOps](docs/finops.md) imports synthetic records, allocates them exactly with historical ownership and evaluates [budgets](docs/budgets.md).

Local exit criteria covered reproducible evidence from labeled fixtures, a source classification on every record, and traces from a policy result and a cost item to the workload owner. Local validation passed 64 database-free tests and 36 opt-in PostgreSQL tests, including all 48 baseline tests. The [demo](scripts/phase5-demo.mjs) exercises the governance and cost flows end to end. Policy assignment, exemptions, compliance state, Cost Management exports and budgets in a real tenant remain unverified and need separate authorization. Phase 5 merged in [PR #4](https://github.com/kris7011/azure-platform-fabric/pull/4). [PR CI](https://github.com/kris7011/azure-platform-fabric/actions/runs/46274060538) and [hosted main CI for `78314b4`](https://github.com/kris7011/azure-platform-fabric/actions/runs/46275271224) passed.

## Phase 6 — Observability and operations

Implemented [OpenTelemetry traces and metrics](docs/observability.md) for the API and worker, with one trace from the HTTP command through the outbox to the attempt, also after a worker restart. A local collector, Prometheus, Tempo and Grafana run in an optional overlay. [Service objectives](docs/slo.md) have tested recording rules, error budgets and multiwindow alerts, and every alert has a runbook. [Recovery](docs/recovery.md) takes logical backups from one snapshot, restores them into new databases and verifies content, digests and replay.

Local exit criteria covered a fault drill with a trace, provisioned dashboards that answer from real data, measured recovery and updated runbooks. Local validation passed 100 database-free tests and 53 opt-in PostgreSQL tests, including all 100 earlier tests. The [demo](scripts/phase6-demo.mjs) exercises database, worker and collector interruption and a restore with a known post-backup change. Targets are illustrative, rule tests use synthetic series, and one short local drill says nothing about 30 day reliability or production recovery. Alert delivery, point-in-time recovery, off-host backups and provider monitoring are not implemented. Phase 6 merged in [PR #5](https://github.com/kris7011/azure-platform-fabric/pull/5). [PR CI](https://github.com/kris7011/azure-platform-fabric/actions/runs/46415588715) and [hosted main CI for `2cc0a18`](https://github.com/kris7011/azure-platform-fabric/actions/runs/46418448733) passed.

## Phase 7 — Developer experience

Implemented a [React and TypeScript portal](docs/developer-portal.md) on the API's own origin for catalog, registration, manifest editing with server validation and preview, history, execution, dead letters, plans, governance, evidence and costs. [Assistance](docs/assistance.md) explains drafts, executions, plans and findings with deterministic rules, or with a model server on the host whose answers are validated and labeled. A [read-only MCP server](docs/mcp.md) offers twelve tools in front of the API and acts with one identity. Approved cloud execution stays behind the platform's existing approval boundary.

The exit criteria were a local walkthrough from draft to recorded intent, accessible error handling, tested entitlement checks and a reviewable inventory of MCP tools. The [drill](scripts/phase7-demo.mjs) covers them with real processes, a real browser and synthetic identities. Local validation passed 159 database-free and 60 PostgreSQL tests, including all 153 earlier tests, 73 component tests and 30 browser tests. No sign-in, no hosted model, no run against a real model and no production deployment is part of this phase. Phase 7 merged in [PR #6](https://github.com/kris7011/azure-platform-fabric/pull/6). [PR CI](https://github.com/kris7011/azure-platform-fabric/actions/runs/46605948971) and [hosted main CI for `b96238f`](https://github.com/kris7011/azure-platform-fabric/actions/runs/46613292286) passed.

## Final engineering review

All seven phases are complete. A review of the whole repository against its own contracts followed. Code defects were reproduced by a failing test or check before their fix wherever one was possible. Its findings, the fixes, what was checked without a finding and what stays unverified are in the [engineering review](docs/engineering-review.md). No further phase is planned. Work that needs a real provider is listed in the [competency matrix](docs/competency-matrix.md) and needs separate authorization.
