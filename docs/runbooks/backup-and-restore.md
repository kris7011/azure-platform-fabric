# Backup and restore

The [recovery tool](../../scripts/recovery.mjs) takes logical backups and restores them into new databases that it creates itself. It cannot restore over an existing database. A logical backup contains one moment. Nothing between two backups can be restored, because WAL archiving and point-in-time recovery are not implemented. [Design and measurements](../recovery.md)

The commands use the database container of the named Compose project. Add `--file compose.yaml --file other.yaml` when the project uses an overlay.

## Back up

```console
node scripts/recovery.mjs identity --project azure-platform-fabric
node scripts/recovery.mjs backup --project azure-platform-fabric --source SYSTEM_IDENTIFIER/fabric
```

The identity has to be repeated exactly, so a backup of the wrong server is refused. The dump and its metadata are written to `backups/`, which Git and the image build ignore. A backup contains every record of the platform, including justifications and principal IDs. Store it with the same protection as the database, encrypt it before it leaves the host and delete it according to your retention rules.

## Verify a backup

```console
node scripts/recovery.mjs verify backups/FILE.dump
```

This recomputes the checksums of the file and its metadata. They detect damage and careless edits. They are not signatures, and they do not show that a restore works. Only a restore shows that.

## Restore

1. Choose the server. Prefer a separate Compose project, because a restore on the failed server depends on that server. Read the identity of the server with `identity --project NAME --database postgres`.
2. Set `POSTGRES_PASSWORD` to the password of that project in your shell environment and run the restore. Choose a name that begins with `fabric_restore_`.

   ```console
   node scripts/recovery.mjs restore backups/FILE.dump --project NAME --target SYSTEM_IDENTIFIER/fabric_restore_2026a
   ```

3. The tool checks the checksum, creates the database, restores in one transaction, compares every table, sequence, column, constraint and trigger with the snapshot, runs `verify-integrity`, rebuilds the projection twice and compares it with the restored one. Any difference fails the command.
4. If it fails, keep the target for investigation and try an older backup. Do not edit the metadata or the dump.
5. To serve from the restored database, stop the writers of the old database first. Then start the API with a `DATABASE_URL` that names the restored database, wait for readiness, run one read and one idempotent command, and start the worker last. Two active copies of the platform would accept conflicting events.
6. Tell the workload owners the consistency point and the last included event. Later commands are missing and have to be repeated. Repeating a command that the backup contains is harmless.
7. Record the exercise with `platform-api record-recovery REPORT`. The [Phase 6 demo](../../scripts/phase6-demo.mjs) shows how the report is produced.

```console
node scripts/recovery.mjs drop --project NAME --target SYSTEM_IDENTIFIER/fabric_restore_2026a
```

`drop` deletes only a database that carries the marker of this tool.

## Integrity verification

`docker compose exec -T api platform-api verify-integrity` reads cost records under the import lock and everything else in one snapshot, and prints counts and digests. It replays every stream, recomputes the digests of plans, evaluations, evidence and cost records, and checks the relations that constraints cannot express. It changes nothing except its own durable counter. It exits with an error when a check has a violation.

## Projection differs from history

`FabricProjectionInconsistent` is a defect, because events and projections commit together.

1. Run `verify-integrity` and keep its output. Take a backup for the investigation.
2. If `workload_events` has no violation, history is intact. Run `docker compose exec -T api platform-api rebuild-projection` and verify again.
3. If `workload_events` has violations, do not rebuild. Stop writes and restore the latest backup that verifies.
4. Find out how the rows changed. Check who used a privileged database session, because the application has no path that writes one without the other.
