# Project walkthrough

This is a reading guide for explaining and defending the system. Details stay in the linked documents.

## System overview

Teams declare workload intent as YAML. The API stores it as events, a worker turns it into local desired state, and the API seals an offline Azure plan from that evidence. Governance evaluates the plan, people approve it independently, and synthetic costs are attributed to the same workloads. Nothing contacts Azure.

| Status | Scope |
| --- | --- |
| Implemented and tested locally | Catalog, manifests, event store, worker, planning, token validation, policy evaluation, exceptions, governed approvals, evidence, control report, cost import, allocation, budgets, traces, metrics, objectives, alerts, dashboards, backup, restore, integrity verification |
| Implemented, compiled and linted only | Bicep landing zones, RBAC, Azure Policy, exemption and budget templates |
| Proposed | Live what-if and apply, federation, PIM, provider policy state, Cost Management import, alert delivery, point-in-time recovery |
| Future phases | Portal and MCP tools (7) |

## Structure and technologies

Five Rust crates follow the dependency direction API and worker → infrastructure → application → domain, checked by [check-boundaries.ps1](../scripts/check-boundaries.ps1). Axum serves HTTP, Tokio runs tasks, SQLx accesses PostgreSQL 17, and Bicep describes Azure. [Architecture](architecture.md)

| Concern | Start reading at |
| --- | --- |
| Authentication and authorization | `Entra::verify` in [auth.rs](../crates/platform-api/src/auth.rs), `Principal::allows` in [access.rs](../crates/platform-application/src/access.rs) |
| Commands and events | `WorkloadCommands::execute` in [commands.rs](../crates/platform-application/src/commands.rs) |
| Durable execution | [execution.rs](../crates/platform-infrastructure/src/postgres/execution.rs) and the [worker](../crates/platform-worker/src/main.rs) |
| Planning | `Planner::artifacts` in [artifact.rs](../crates/platform-application/src/planning/artifact.rs) |
| Policy evaluation | `arm::read`, `rules::evaluate` in [governance/](../crates/platform-application/src/governance) |
| Approval gate | `Planning::validate`, `Planning::clearance`, `Governor::clear` |
| Evidence | `Evidence::seal` in [evidence.rs](../crates/platform-application/src/evidence.rs) |
| Cost allocation | `allocate_lines`, `owner_during` in [allocation.rs](../crates/platform-application/src/finops/allocation.rs) |
| Local commands | [admin.rs](../crates/platform-api/src/admin.rs) |
| Traces | `TraceParent::parse`, `Origin::attempt_span` in [trace.rs](../crates/platform-infrastructure/src/telemetry/trace.rs) |
| Metrics | `Metrics`, `RequestGuard` in [metrics.rs](../crates/platform-infrastructure/src/telemetry/metrics.rs) and `Postgres::settle` in [execution.rs](../crates/platform-infrastructure/src/postgres/execution.rs) |
| Durable state sampling | `sample_state` in [operations.rs](../crates/platform-infrastructure/src/postgres/operations.rs) |
| Recovery | `verify_integrity` in [integrity.rs](../crates/platform-infrastructure/src/postgres/integrity.rs) and [recovery.mjs](../scripts/recovery.mjs) |

## Persistence

PostgreSQL holds everything. Migrations `0001`–`0004` cover catalog, events, execution and planning. `0005` adds policy, exceptions, approval bindings and evidence. `0006` adds costs, allocation and budgets. `0007` adds the trace position of outbox messages and the totals of local commands. Migrations are append-only and run at API startup. Phase 5 tables reject update, delete and truncate except the activation row.

## Core workflows

1. Manifest → event, receipt, projection and outbox message in one transaction → worker job → execution receipt.
2. Completed revision → sealed plan with exact parameter bytes, digests and a derived cost identifier.
3. Plan → evaluation snapshot → allowed, or blocked by violations or unresolved values.
4. Violation → exception request → independent review → new evaluation.
5. Evaluation → approval by a second person → consumption by a third, with everything revalidated.
6. Dataset → import → allocation using events and plans → reports and budgets.
7. Any of these → evidence → export and control report.
8. Request → spans and counters after commits → collector → Tempo and Prometheus → rules, dashboards and alerts.
9. Snapshot → dump and fingerprint → new database → comparison, integrity, replay → recovery report → evidence.

## Testing

Domain and application tests need no services. The PostgreSQL suite runs real transactions, locks and upgrades. Five container demos cover Phases 2–6 and the smoke test covers failures. Prometheus rules have unit tests on synthetic series, and the recovery tool has refusal tests without Docker. The [CI script](../scripts/ci.sh) runs the checks in GitHub Actions and Azure Pipelines. For Phase 5, 27 deliberate source mutations were applied one at a time to check that the tests notice them. The result is recorded with the phase's verification notes and the mutation script is not part of the repository. Phase 6 repeated this with 87 mutations of telemetry, rules and recovery. A failure counts only when the intended assertion reports it. Two mutations survived at first. One test looked only at the first failed sample of a blocked database. No test produced a span of a dependency, so exporting such spans went unnoticed although a broader mutation of the same filter was detected. Both gaps now have tests that detect them. Another mutation reverts a fix from the final review, where integrity verification counted cost records outside the import lock.

## Local development, deployment, backup and restore

Follow the [README](../README.md#start-locally) for local use. There is no hosted deployment. All state is in the PostgreSQL volume. [recovery.mjs](../scripts/recovery.mjs) takes a backup from one snapshot and restores it into a new database that it compares, verifies and replays. Keep policy bundle, targets, template and identity files with the backup, because evaluations and approvals depend on their digests. Everything after the backup is lost, including evidence. The [Phase 6 drill](recovery.md#observed-drill) restored a backup on a second server and measured it. [Runbook](runbooks/backup-and-restore.md)

## Design decisions

The [ADRs](adr) record the decisions. ADRs 0015–0018 cover Phase 5 and 0019–0022 cover Phase 6. The most debatable ones are the purpose-built evaluator instead of a policy engine (0015), advisory locks instead of serializable transactions (0016), digests without a hash chain or signature (0017), and integer money with strict precision (0018).

## Known limitations

Offline policy results and synthetic costs describe no real tenant. The identity registry and signing keys are local files. A database or host administrator is trusted. Approvals need three people for one change but do not prevent collusion. Reads are not audited. Cost allocation supports weights and no measured usage. Alerts notify nobody. Objectives are illustrative. Backups are logical, local and started by hand. There is no portal yet. [Security boundaries](security.md)

## Ownership

The requirements, scope limits, review and merge decisions belong to the repository owner. Implementation, tests and documentation were written with AI assistance, and the Git history credits it. Passing checks show that the code meets its tests. Being able to explain it is a separate step, and the exercise below is one way to practice.

## Phase 5 interview preparation

**Without technical terms.** Before a change to the cloud can be approved, the platform checks the change against the company's rules. If a rule is broken, someone has to ask for a time-limited exception and a different person has to agree. The platform also shows what each team costs, to the last fraction, and keeps a record of who decided what.

**To a developer.** The API reads the compiled Bicep output and its parameters, evaluates typed rules and stores a snapshot. Approvals reference that snapshot and recheck it when used, inside the same lock as workload changes. Costs are integers, allocated with the largest-remainder method from event history.

**To an architect.** Governance evidence is revalidated at the point of use, so time-of-check and time-of-use cannot diverge. Enforcement is a database fact instead of instance configuration. The evaluator prefers a false block over a false pass. Attribution depends on immutable history instead of mutable ownership. The trust boundary ends at the database administrator, and the documents say so.

1. *Why not use OPA or the Azure Policy language?* Both need a second language and neither reproduces provider behavior offline. Eleven rules fit in typed Rust that the compiler checks. With many teams writing rules, OPA would be the better choice. (`rules.rs`, ADR 0015)
2. *What happens if an exception is revoked while an approval is being consumed?* Both take the workload's advisory lock. Either consumption commits first and the revocation applies later, or the revocation commits first and consumption fails with `policy_exception_inactive`. (`exception_decisions_serialize_with_each_other_and_with_consumption`)
3. *How can you tell that an approval is not based on an old policy?* The active digest is read under a shared lock that activation takes exclusively. The approval stores the digest, and consumption recomputes the findings. (`policy_activation_waits_for_decisions_in_flight`)
4. *Why not `f64` or `decimal` for money?* `f64` cannot represent most decimal fractions. A decimal type is exact but leaves scale and remainder rules implicit. Integer millionths make both explicit and need no dependency. A provider import with more digits would need another representation. (`Amount::split`, ADR 0018)
5. *Is the audit trail tamper-proof?* No. It detects changes that were not resealed and stops application-level rewrites. A database owner can defeat both. Stronger guarantees need external immutable storage and signatures. ([audit-evidence.md](audit-evidence.md))

**Hands-on exercise.** Add a rule that requires `defaultToOAuthAuthentication: true` on Storage accounts. Extend `Rule` and follow the compiler to every place that needs a decision. Add it to the bundle, the Bicep definitions and the rule tests, then increase the bundle and evaluator versions. Run `cargo test` and `node scripts/validate-bicep.mjs`, and explain why existing evaluations and approvals stop being usable.

## Phase 6 walkthrough

**Problem.** The platform could lose a worker or its database and recover, but nobody could see it, follow one request across the queue, or show that a backup is usable.

**How it works.** `correlate` in [correlation.rs](../crates/platform-api/src/correlation.rs) opens the server span and a `RequestGuard`. `PostgresCommand::append` stores the span position with the outbox message in the event transaction. `claim_traced` returns it to the worker, and `Origin::attempt_span` decides how the attempt relates to it. `settle` counts an attempt after its transaction ended. The API samples durable state in `sample_periodically`. `Telemetry` exports both signals with bounded queues. Prometheus rules turn counters into ratios, budgets and alerts, and refuse to answer with too few events. `recovery.mjs` copies, compares and replays.

**Security.** Telemetry is off by default and refuses public endpoints. Labels are `&'static str`. `traceparent` grants nothing. A restore cannot name an existing database. Authorization, governance and fencing rules did not change, although fencing statements moved into private functions. Their earlier tests pass unchanged except that two upgrade tests seed the older schemas with the new column present during seeding.

**Failure modes.** A slow collector drops spans. A crash between commit and export loses counter increments. A lost commit response is counted as failed although it may have succeeded. A discrepancy in a large catalog is found after several samples. A backup loses everything after its snapshot.

**Improvements.** Alert delivery, an off-host encrypted backup on a schedule, WAL archiving, per-team telemetry access, and a separate database role for backups.

## Phase 6 interview preparation

**Without technical terms.** The platform now has instruments and a fire drill. The instruments show whether it works, how fast it is and how much failure is left before a promise is broken. The drill stops parts on purpose and rebuilds the data from a copy, and then checks every record of the copy.

**To a developer.** One W3C trace follows a request through PostgreSQL to the worker, because the outbox row stores the producer's position. Counters increase only after a commit. Gauges about the queue come from the database and not from process memory. Restores are compared with digests that were taken in the same snapshot as the dump.

**To an architect.** Telemetry is an optional adapter behind the dependency boundary and cannot change an outcome. Indicators are classified where the outcome is known, with explicit eligibility and minimum sample sizes. Global state has one owner and is aggregated with `max`. Missing data is a state of its own, with alerts that distinguish it from an outage. Recovery claims come from measurements, and evidence says who observed them.

1. *Why is a retry not a child of the failed attempt?* The failed attempt did not cause the retry, and after a crash it may have exported no span. Both attempts were caused by the message, so both are children of its producer. An operator requeue has another cause and gets a link. (`Origin::attempt_span`, ADR 0020)
2. *How do you know that a success counter is not too high?* `settle` calls `try_settle`, which returns only after commit. A constraint that fails the receipt and a lease that expired are both tested to leave the counter at zero. (`attempts_count_after_their_commit_and_logical_executions_count_once`)
3. *What does the dashboard show when nothing happens?* No ratio. The rules require a minimum number of events, and the panels say that there were not enough. An empty window reported as 100 percent would hide an outage of the traffic itself. (`slo.yaml`, ADR 0021)
4. *Why OTLP to a collector instead of a `/metrics` endpoint?* One path for both signals, one place to filter attributes, and no operational listener in an API that has no separate administrative network. With an existing Prometheus platform and no traces, an endpoint would be simpler. (ADR 0019)
5. *How do you know that a restore worked?* Not from the exit status. Every table, sequence, constraint and trigger is compared with the snapshot, digests and relations are recomputed, and the projection is rebuilt twice. Twenty-four kinds of damage are tested to be detected. (`integrity_verification_accepts_history_and_detects_each_kind_of_damage`, ADR 0022)

**Hands-on exercise.** Add the metric `fabric.execution.handler.rejections` with a label `failure` from `Failure::as_str`. Add it to [metrics.json](../infra/observability/metrics.json) and watch `counters_start_at_zero_and_match_the_reviewed_inventory` and the validator. Add a panel and an alert with a rule test and a runbook link. Then explain what happens in the demo if no handler ever rejects anything, and why the inventory check there needs a decision from you.
