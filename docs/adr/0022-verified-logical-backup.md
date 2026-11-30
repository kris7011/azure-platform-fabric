# ADR 0022 — Verify logical backups by restoring them

**Status** Accepted

## Decision

Export one snapshot, dump from it with `pg_dump`, and fingerprint every table, sequence, column, constraint and trigger in the same snapshot. Restore only into a database that the tool creates under a disposable name on a server that the operator names. A restore passes when every fingerprint matches, `verify-integrity` recomputes digests and relations, and two rebuilds from history reproduce the projection. Record exercises as `local_observed` evidence from a versioned report that the application validates.

## Alternatives

A filesystem snapshot is faster for large databases but ties the copy to a version and a volume, and a partial copy is hard to recognize. WAL archiving gives point-in-time recovery and needs continuous storage and monitoring that a local project cannot demonstrate honestly. Trusting the exit status of `pg_restore` would miss a wrong file, a wrong database and damage that was already in the source. Restoring in place would make the exercise itself a risk.

## Consequences

Fingerprints read every row, so time grows with the database, and the snapshot stays open meanwhile. Data between two backups is lost. Checksums detect damage and not a forger who can also rewrite the metadata. The operator who runs the exercise also records it. [Recovery](../recovery.md)
