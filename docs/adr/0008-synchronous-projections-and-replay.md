# ADR 0008 — Project synchronously and rebuild in an administrative transaction

**Status** Accepted

## Context

Phase 2 needs read-after-write consistency and safe rebuilds alongside an operational local API.

## Decision

Commit the event, receipt and projection in one transaction. Use the same aggregate transition for normal writes and replay. Rebuild through `platform-api rebuild-projection`, which takes `SHARE ROW EXCLUSIVE` on the event table. Commands take `ROW EXCLUSIVE` before claiming a receipt. Rebuilds read keyset batches in `(stream_id, stream_version)` order and replace projection rows in one transaction. Leave the previous projection visible to readers through PostgreSQL MVCC. Roll back the full replacement on any failure.

## Consequences

The API makes new state visible at the same commit as the event. A rebuild temporarily pauses appends across all streams, and its delete-and-insert transaction grows with projection size. The CLI requires database access with the projection privileges and an initialized event store. This locking model is suitable for the local scope. Asynchronous delivery and outbox work remain in Phase 3.
