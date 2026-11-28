# Engineering guidelines

## Scope and evidence

- Read [README.md](README.md), [ROADMAP.md](ROADMAP.md), and the relevant ADRs before changing platform behavior.
- Phase 1 covers the local catalog and platform foundation. Treat later phases as design until their implementation is authorized.
- Describe implemented behavior and planned work accurately. Report executed checks, skipped checks, and their outcomes separately.
- Obtain explicit approval before any operation against an Azure subscription or Entra tenant, including live what-if calls. Keep routine development, tests, and CI subscription-free.

## Architecture and code

- Keep value invariants in `platform-domain`, use cases and ports in `platform-application`, SQLx and shared runtime adapters in `platform-infrastructure`, and HTTP and process wiring in the API and worker crates.
- Keep Axum, Tokio, SQLx and Azure SDKs out of the domain and application crates. Changes to the crate dependency rules require an architectural reason and an update to `scripts/check-boundaries.ps1`.
- Prefer typed errors, explicit dependencies, parameterized SQL, and simple types. Keep framework concerns at the edges. Maintain migration files as append-only once shared.
- Preserve API response codes and the correlation contract unless documenting a deliberate compatibility change.
- Avoid credentials in code, Compose defaults, test fixtures, logs, and commits. Use generated local credentials and synthetic workload names. Use a disposable database for SQLx integration tests.

## Change verification

- Run format, Clippy with warnings denied, workspace tests, release build, boundary checks, and quiet Compose validation before merging.
- Run the opt-in PostgreSQL test when a Docker engine and disposable database are available. Exercise the normal HTTP entry point for changes to API behavior.
- Commit Cargo.lock for reproducibility and use `--locked` on CI and container builds. Update documentation alongside changes to configuration or behavior.
