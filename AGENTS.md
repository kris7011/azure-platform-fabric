# Engineering guidelines

## Scope and evidence

- Read [README.md](README.md), [ROADMAP.md](ROADMAP.md), and the relevant ADRs before changing platform behavior.
- Phases 1–7 cover the local foundation, declarative intent, durable execution, offline Azure planning, local governance and FinOps, local observability and recovery, and the portal, advisory assistance and read-only MCP tools.
- Keep offline policy results, synthetic costs and candidate control evidence labeled as such. Never record `provider_observed` evidence without an authorized provider result, and never describe the ISO mapping as conformity.
- Describe implemented behavior and planned work accurately. Report executed checks, skipped checks, and their outcomes separately.
- Obtain explicit approval before any operation against an Azure subscription or Entra tenant, including live what-if calls. Keep routine development, tests, and CI subscription-free.

## Architecture and code

- Keep value invariants in `platform-domain`, use cases and ports in `platform-application`, SQLx and shared runtime adapters in `platform-infrastructure`, and HTTP and process wiring in the API and worker crates.
- Keep Axum, Tokio, SQLx and Azure SDKs out of the domain and application crates. Changes to the crate dependency rules require an architectural reason and an update to `scripts/check-boundaries.ps1`.
- Prefer typed errors, explicit dependencies, parameterized SQL, and simple types. Keep framework concerns at the edges. Maintain migration files as append-only once shared.
- Preserve API response codes and the correlation contract unless documenting a deliberate compatibility change.
- Route workload mutations through the command handler. Commit events, receipts and the synchronous projection together. Use the administrative rebuild command to replace projection state from history.
- Enqueue executable intent in the event transaction. Fence execution state changes with a valid lease, and commit local effects, execution receipts and acknowledgement together. Keep administrative recovery local.
- Bind Azure plans and approvals to immutable events, local receipts and exact artifact digests. Serialize approval consumption with workload writes and keep the API and worker free of Azure execution.
- Read policy values from compiled artifacts, and keep unsupported template constructs indeterminate. Increase `EVALUATOR_VERSION` when evaluator behavior changes and the bundle version when policy changes.
- Write governed decisions and their evidence in one transaction. Take locks in the order stream, policy, evidence. Keep evidence, exception and cost tables append-only.
- Use `Amount` for money. Keep currency, basis and billing month separate, and attribute costs from historical evidence.
- Keep OpenTelemetry in `platform-infrastructure`. List every metric, label and label value in `infra/observability/metrics.json`, and use constants or route templates as label values. Count a success only after its commit.
- Never let telemetry change a durable outcome. Keep it disabled by default, bounded and local. Export no names, identities, bodies, tokens, SQL or error text.
- Treat absent or sparse data as unknown in rules, dashboards and reports. Label SLO targets as illustrative and recovery times as observations.
- Keep business rules out of the portal. Check every API answer against `contracts.ts`, send requests through the client only, render text only, and keep tokens in memory. Send a write once for each confirmed command and reuse its command ID on a retry.
- Keep assistance advisory. Collect facts with the caller's permissions, give providers no tools, discard an answer that fails validation, and label its origin. Never describe rules or scripted fixtures as model output.
- Keep MCP tools read-only and listed in `docs/mcp.md`. Add no dependency to `platform-mcp` that can reach the database, and no tool that takes a path, a query or a command.
- Restore only into a database that the recovery tool created. Record recovery evidence only from an exercise that was run.
- Avoid credentials in code, Compose defaults, test fixtures, logs, and commits. Use generated local credentials and synthetic workload names. Use a disposable database for SQLx integration tests.

## Change verification

- Run format, Clippy with warnings denied, workspace tests, release build, boundary checks, and quiet Compose validation before merging.
- Run the opt-in PostgreSQL suite, Compose smoke test and durable execution demo when a Docker engine and disposable database are available. Exercise the normal HTTP entry point for changes to API behavior.
- Run `node --test scripts/tests/recovery.test.mjs`, `node scripts/validate-observability.mjs` and the Phase 6 demo after changes to telemetry, rules, dashboards, the overlay or recovery.
- Run `bash scripts/portal-ci.sh`, or its steps, after changes to the portal, the API contract, assistance or MCP. The Phase 7 drill needs Docker, Rust and Node.js.
- Validate the pinned Bicep graph and run the Phase 4 and 5 demos with synthetic identities. Refresh `crates/platform-api/tests/fixtures/workload.json` when the compiled workload template changes. Report offline compiler and fixture results separately from any future Azure provider evidence.
- Commit Cargo.lock for reproducibility and use `--locked` on CI and container builds. Update documentation alongside changes to configuration or behavior.
