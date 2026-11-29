# Project walkthrough

This is a reading guide for explaining and defending the system. Details stay in the linked documents.

## System overview

Teams declare workload intent as YAML. The API stores it as events, a worker turns it into local desired state, and the API seals an offline Azure plan from that evidence. Governance evaluates the plan, people approve it independently, and synthetic costs are attributed to the same workloads. Nothing contacts Azure.

| Status | Scope |
| --- | --- |
| Implemented and tested locally | Catalog, manifests, event store, worker, planning, token validation, policy evaluation, exceptions, governed approvals, evidence, control report, cost import, allocation, budgets |
| Implemented, compiled and linted only | Bicep landing zones, RBAC, Azure Policy, exemption and budget templates |
| Proposed | Live what-if and apply, federation, PIM, provider policy state, Cost Management import |
| Future phases | Observability (6), portal and MCP tools (7) |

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

## Persistence

PostgreSQL holds everything. Migrations `0001`–`0004` cover catalog, events, execution and planning. `0005` adds policy, exceptions, approval bindings and evidence. `0006` adds costs, allocation and budgets. Migrations are append-only and run at API startup. Phase 5 tables reject update, delete and truncate except the activation row.

## Core workflows

1. Manifest → event, receipt, projection and outbox message in one transaction → worker job → execution receipt.
2. Completed revision → sealed plan with exact parameter bytes, digests and a derived cost identifier.
3. Plan → evaluation snapshot → allowed, or blocked by violations or unresolved values.
4. Violation → exception request → independent review → new evaluation.
5. Evaluation → approval by a second person → consumption by a third, with everything revalidated.
6. Dataset → import → allocation using events and plans → reports and budgets.
7. Any of these → evidence → export and control report.

## Testing

Domain and application tests need no services. The PostgreSQL suite runs real transactions, locks and upgrades. Four container demos cover Phases 2–5 and the smoke test covers failures. The [CI script](../scripts/ci.sh) runs the checks in GitHub Actions and Azure Pipelines. For Phase 5, 27 deliberate source mutations were applied one at a time to check that the tests notice them. The result is recorded with the phase's verification notes and the mutation script is not part of the repository.

## Local development, deployment, backup and restore

Follow the [README](../README.md#start-locally) for local use. There is no hosted deployment. All state is in the PostgreSQL volume, so `docker compose exec db pg_dump -U fabric -Fc fabric > fabric.dump` takes a backup, and `pg_restore` into an empty database restores it before the API starts. Keep policy bundle, targets, template and identity files with the backup, because evaluations and approvals depend on their digests. A restore to an older backup also removes later evidence. A scripted restore drill is planned for Phase 6 and has not been performed.

## Design decisions

The [ADRs](adr) record the decisions. ADRs 0015–0018 cover Phase 5. The most debatable ones are the purpose-built evaluator instead of a policy engine (0015), advisory locks instead of serializable transactions (0016), digests without a hash chain or signature (0017), and integer money with strict precision (0018).

## Known limitations

Offline policy results and synthetic costs describe no real tenant. The identity registry and signing keys are local files. A database or host administrator is trusted. Approvals need three people for one change but do not prevent collusion. Reads are not audited. Cost allocation supports weights and no measured usage. There is no monitoring, portal or restore automation yet. [Security boundaries](security.md)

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
