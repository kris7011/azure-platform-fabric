# ADR 0001 — Organize the workspace around use cases and adapters

**Status** Accepted

## Context

The catalog needs to validate domain values independently of HTTP and PostgreSQL. The eventual platform will add new entry points and execution adapters, while Phase 1 needs only one repository implementation.

## Decision

Use five Cargo crates with explicit dependencies. The application owns a repository trait. PostgreSQL implements it in infrastructure, and the API wires the concrete adapter into a generic catalog service. Keep process wiring in the API and worker. Check dependency direction in both CI pipelines.

## Consequences

Catalog validation and service behavior compile without Axum or SQLx. Rust uses static dispatch for the repository. Adding a second runtime-selectable implementation would require another composition choice. Infrastructure contains both database and shared process helpers today, so the worker inherits that crate's dependency graph. Splitting infrastructure is a future decision if the worker needs a materially different footprint.
