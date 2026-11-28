# ADR 0007 — Backfill the Phase 1 catalog into event streams

**Status** Accepted

## Context

Phase 1 stored only workload names and owners. Existing catalog data and HTTP compatibility must survive the change in write model.

## Decision

Keep migration `0001` immutable. Apply `0002` as one SQLx transaction before Phase 2 starts accepting traffic. Lock the original table and create one `WorkloadRegistered` event at stream version `1` plus a receipt and projection row for each record. Generate deterministic, purpose-separated UUIDv8 values from SHA-256 of the workload name and encode the unknown timestamp as `0`. Drop the original catalog table after the copy. Fresh databases take the same path with an empty legacy table.

## Consequences

Operators stop Phase 1 binaries before the upgrade. The migration preserves the original name and owner, supports fresh JSON registrations through the new write path, and retains duplicate-name HTTP conflicts. A migration failure rolls back and can be retried. SQLx applies the version once. Older binaries require a restore from the pre-upgrade backup. [Upgrade runbook](../declarative-intent.md#upgrade-and-recovery) · [Migration test](../../crates/platform-api/tests/postgres.rs)
