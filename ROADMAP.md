# Roadmap

Phases 1–3 implement the local foundation, declarative intent and durable execution. Phases 4–7 describe intended deliverables and acceptance criteria. The local development path remains subscription-free across phases. Cloud work is opt-in and requires explicit approval for the target tenant, subscription and operation.

| Phase | Status | Planned outcome |
| --- | --- | --- |
| 1. Platform foundation | Implemented | Rust workspace, workload catalog, PostgreSQL, operational HTTP contract, Docker and build pipelines |
| 2. Declarative intent | Implemented and hosted CI verified | Versioned YAML manifests, CQRS, event sourcing and replayable query models |
| 3. Durable execution | Implemented and locally verified | Transactional outbox, leased jobs, idempotent local desired state, retries, reconciliation and failure drills |
| 4. Azure landing zones | Planned | Bicep modules, Azure networking, identity and an explicitly approved deployment path |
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

Local validation passed 35 automated tests and the containerized drills for worker interruption, graceful drain, database outage recovery, duplicate delivery with one logical effect, and dead-letter requeue. Phase 3 hosted CI is pending. [Failure demo](scripts/phase3-demo.mjs) · [Worker recovery](docs/runbooks/worker-recovery.md)

## Phase 4 — Azure landing zones

Design management group and subscription boundaries, a hub-and-spoke Azure networking example, subnet and NSG rules, private DNS and private endpoints. Build Bicep modules and validate them offline by default. Use Microsoft Entra ID for platform authentication, Azure RBAC for least privilege, PIM for privileged human access, and workload identity federation for automation. Keep live plan and apply as separate explicitly approved operations. Bind approvals to the target, artifact and reviewed plan. [Azure landing zone design areas](https://learn.microsoft.com/en-us/azure/cloud-adoption-framework/ready/landing-zone/design-areas) · [Azure DevOps security guidance](https://learn.microsoft.com/en-us/azure/cloud-adoption-framework/ready/considerations/security-considerations-overview)

Exit criteria include an offline module and parameter build, a documented permission matrix, demonstrable approval checks, and a reviewed deployment and teardown runbook for a designated sandbox. Archive live evidence only after an approved execution. ARM what-if requires Azure access and approval. [Bicep what-if permissions and behavior](https://learn.microsoft.com/en-us/azure/azure-resource-manager/bicep/deploy-what-if)

## Phase 5 — Governance and cost

Define Azure Policy initiatives for allowed regions, required ownership and cost tags, and network exposure. Record policy exceptions with expiry, an owner and approval. Model a cost allocation schema and use Azure Cost Management budgets or exports when approved. Correlate deployment changes, actors, approvals, policy results and costs in an evidence inventory. Map candidate evidence to scoped ISO/IEC 27001 control objectives and document integrity, retention and reviewer responsibilities.

Exit criteria include reproducible evidence generation from labeled fixtures, an explicit distinction between observed and fixture data, and reviewable mappings from a policy result and a cost item to a workload owner.

## Phase 6 — Observability and operations

Propagate OpenTelemetry trace context through commands, projections and jobs. Expose bounded-cardinality metrics for request latency, event projection lag, queue depth, retries and job duration. Build Prometheus queries and Grafana dashboards around defined service objectives. Practice PostgreSQL backup and restore, replay and recovery from partial outages.

Exit criteria include a local fault drill with a trace, actionable dashboard, recovery measurement and an updated incident runbook.

## Phase 7 — Developer experience

Build a React and TypeScript portal for manifest submission, catalog lookup, validation feedback, job history and evidence access. Document AI-assisted manifest review and diagnostics with human review for proposed changes. Expose scoped MCP tools for read-only catalog, status and evidence queries. Treat tool output and manifests as untrusted input. Approved cloud execution stays behind the platform's existing approval boundary.

Exit criteria include a local walkthrough from draft to recorded intent, accessible error handling, tested entitlement checks where identities are available, and a reviewable inventory of MCP tools and their capabilities.
