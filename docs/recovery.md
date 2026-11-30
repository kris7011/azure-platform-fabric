# Backup, restore and recovery

[recovery.mjs](../scripts/recovery.mjs) takes logical backups of the platform database with `pg_dump` and restores them with `pg_restore`, through the database container of an explicitly named Compose project. A backup contains one moment. There is no WAL archiving and no point-in-time recovery, so everything after the snapshot is lost in a restore. [Runbook](runbooks/backup-and-restore.md) · [ADR 0022](adr/0022-verified-logical-backup.md)

```mermaid
flowchart TD
    A["Operator repeats the source identity"] --> B["Read-only transaction exports its snapshot"]
    B --> C["pg_dump from that snapshot"]
    B --> D["Fingerprint of tables, sequences and structure"]
    C --> E["Checksum"]
    D --> F["Sealed metadata"]
    E --> F
    F --> G{"Metadata and checksum valid?"}
    G -- no --> X["Refuse, target untouched"]
    G -- yes --> H{"New disposable name on the named server?"}
    H -- no --> X
    H -- yes --> I["Create and mark the database, pg_restore in one transaction"]
    I --> J{"Every fingerprint equal?"}
    J -- no --> Y["Fail and keep the target for investigation"]
    J -- yes --> K["verify-integrity"]
    K --> L["Rebuild the projection twice and compare"]
    L --> M["Start a service and measure readiness"]
    M --> N["Versioned report and evidence"]
```

## Identity and isolation

A database is identified by the system identifier that PostgreSQL generated for its cluster, and its name. The operator passes the identity that the tool printed earlier, so a wrong project, server or port is refused.

| Refusal | Reason |
| --- | --- |
| Source identity differs | A backup of the wrong database looks valid |
| Source is a disposable restore | It would become the newest backup by accident |
| Checksum, size or metadata digest differs | Damage or a careless edit |
| Target is not named `fabric_restore_` with 4 to 32 characters | Active databases cannot be named |
| Target already exists | Nothing is overwritten |
| Target equals the source, or the server differs | Explicit isolation |
| `drop` without the marker comment | Only restores that this tool created can be deleted |

Commands run over the local socket of the container. No password appears in an argument, a file, a log or an error, and client error text is replaced because it can contain stored values. Dumps get mode 0600, and Git and the image build ignore `backups/`. A dump is not encrypted.

## Verification

The fingerprint holds the row count and a SHA-256 digest over the sorted digests of every row of every table, the position of every sequence, and digests of columns, constraints and triggers. It is computed in the transaction that exported the snapshot, so the dump and the fingerprint describe the same moment even while commands continue. A restore passes when all of them are equal.

`platform-api verify-integrity` then reads the restored database and recomputes what can be recomputed. It checks damage that was already in the source, which a comparison with the source cannot see.

| Area | Check |
| --- | --- |
| Events and projection | Every stream is replayed. The replayed state must equal the stored projection. |
| Command receipts | Each receipt has its event |
| Outbox and jobs | Dispatched messages have jobs. Attempt counts and states agree with attempts and receipts. |
| Execution receipts and desired state | Receipts match the event's owner and environment. The desired state is the latest receipt. |
| Plans and approvals | Digests are recomputed, and bindings decode and refer to matching evaluations |
| Evaluations, exceptions, policy | Digests are recomputed, records decode, the activated bundle exists |
| Evidence | Content and record digests are recomputed |
| Costs, allocation, budgets | Record digests are recomputed, lines add up exactly, records decode |

The [damage test](../crates/platform-api/tests/postgres/recovery.rs) changes one thing at a time in 24 ways, with triggers and foreign keys disabled, and requires detection each time. Cost records are read under the import lock and everything else in one snapshot, so a concurrent import cannot hide a damaged record. `cost_datasets` cannot detect a missing record by itself, because overlapping datasets legitimately store fewer records. The fingerprint detects it.

Finally, the projection is rebuilt twice from history and has to equal the restored rows each time.

## Recovery objectives

The targets are illustrative. Nothing schedules a backup, so the first one depends on an operator.

| Objective | Illustrative target | What limits it |
| --- | --- | --- |
| Recovery point | 24 hours, with one backup a day | Time since the last backup. Zero cannot be promised by logical backups. |
| Recovery time | 1 hour from the decision to restore until readiness | Finding the backup, its size, and starting a service |

A measured recovery point exists only when a write followed the backup. Without one, the report contains `null` and not zero, and the application refuses a report that claims otherwise.

## Observed drill

Steps 19–24 of the [Phase 6 demo](../scripts/phase6-demo.mjs) on 29 November 2026, on one Windows host with Docker Desktop, with synthetic data.

| Measurement | Observed |
| --- | --- |
| Backup | 100,443 bytes, 26 tables, 13 events, 23 evidence records, 11 cost records |
| Consistency point | 2026-11-29 17:39:47 UTC |
| Changes after the backup | Two workload commands with their jobs, both accepted before the incident |
| Incident | The source database container was killed |
| Observed recovery point | 2 events lost, the last one 0.8 seconds after the consistency point |
| Restore into another server | 1.3 seconds |
| Restore, comparison, integrity and two rebuilds | 5.4 seconds |
| Incident until a service answered readiness from the restored database | 19.1 seconds, including the start of a new database server and the three deliberate refusals |
| Verified | All 26 tables identical to the snapshot, 17 integrity checks with records and without violations |
| Service check | A command from before the backup replayed its stored result, and a workload from after it did not exist |

One drill with a small database and a backup that was seconds old says nothing about a large database, a lost host, a backup of unknown age or an operator who has to be woken. Times come from the database clocks of two containers on the same host. Each run measures new values.

The drill also exercises a database, a worker and a collector interruption.

```mermaid
stateDiagram-v2
    [*] --> Detected: Alert, dashboard or user report
    Detected --> Unknown: Collector unavailable
    Unknown --> Detected: Direct checks
    Detected --> Diagnosed: Runbook of the alert
    Diagnosed --> Mitigated: Restart, scale, requeue or restore
    Mitigated --> Verified: Readiness, integrity and alert ended
    Verified --> Recorded: Report, evidence and follow-up
    Recorded --> [*]
```

## Evidence

`platform-api record-recovery REPORT` validates a `platform.fabric/recovery-report/v1` document of at most 12 KiB and appends it to the [evidence registry](audit-evidence.md) as `local_observed`.

| Kind | Requires |
| --- | --- |
| `backup_verification` | Source identity, checksum, size, consistency point, event count and last event |
| `restore_verification` | The above, a different target, ordered times, compared tables and a matching rebuild |
| `recovery_drill` | The above and the data-loss facts |

Unknown fields, contradictory counts, times out of order, an unverified restore and a recovery point without a later write are refused. The report ID makes recording idempotent, and a different report under the same ID is a conflict. Reports contain no names, paths, addresses or credentials. The registry cannot know whether the operator told the truth, and the same operator runs and records the exercise. The records support the [candidate ISO mapping](iso27001-evidence.md) within those limits.
