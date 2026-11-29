# Engineering guidelines

## Scope and evidence

- Read [README.md](README.md), [ROADMAP.md](ROADMAP.md), and the relevant ADRs before changing platform behavior.
- Phases 1–4 cover the local foundation, declarative intent, durable execution and offline Azure planning. Treat Phase 5 and later phases as design until their implementation is authorized.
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
- Avoid credentials in code, Compose defaults, test fixtures, logs, and commits. Use generated local credentials and synthetic workload names. Use a disposable database for SQLx integration tests.

## Change verification

- Run format, Clippy with warnings denied, workspace tests, release build, boundary checks, and quiet Compose validation before merging.
- Run the opt-in PostgreSQL suite, Compose smoke test and durable execution demo when a Docker engine and disposable database are available. Exercise the normal HTTP entry point for changes to API behavior.
- Validate the pinned Bicep graph and run the Phase 4 demo with synthetic identities. Report offline compiler and fixture results separately from any future Azure provider evidence.
- Commit Cargo.lock for reproducibility and use `--locked` on CI and container builds. Update documentation alongside changes to configuration or behavior.
