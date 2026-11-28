# ADR 0006 — Combine expected versions with durable command receipts

**Status** Accepted

## Context

Clients can retry after connection loss, and simultaneous requests can target the same name or expected version. The write path needs an unambiguous result in each case.

## Decision

In a `READ COMMITTED` transaction, obtain the event-table write lock mode used by normal appends, then claim the command ID with a unique receipt. Compare canonical intent if the ID already exists. Equivalent retries return the original event before inspecting the current version. Conflicting reuse returns `409 command_id_conflict`. New claims take a transaction-scoped advisory lock for their stream. Load the history after locking and require the expected version before appending. The event ID and `(stream_id, stream_version)` are unique. A deferred foreign key binds each receipt to its matching event at commit.

## Consequences

Two clients with fresh IDs and the same expected version produce one winner and one stale conflict. An equivalent retry can succeed after a later write because it returns the first result and creates no event. Failures release the claim through rollback. The lock hash can serialize unrelated streams on collision. Direct SQL writers need the same integrity discipline and should be excluded from ordinary runtime access in any shared deployment.
