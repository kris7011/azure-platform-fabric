# Evidence collection and export

Use this for a scheduled evidence collection, a review request or a suspected integrity problem. It needs shell access to the API environment.

## Export and verify

1. Confirm that the API and database run the same version. The command refuses another schema.
2. Run `platform-api export-evidence --all > evidence.jsonl`, or name one workload. In Compose, prefix it with `docker compose exec -T api /usr/local/bin/`.
3. Run `node scripts/verify-evidence.mjs evidence.jsonl` on another machine when possible.
4. Record `through_sequence`, `export_digest`, the operator and the time in the review ticket. Passing the sequence later reproduces the same bytes.
5. Run `platform-api control-report > controls.json` for the candidate control mapping.
6. Store both files where the platform operators cannot change them. The export is unsigned.

Exports contain owners, principal IDs and correlation IDs. Restrict access and follow the organization's retention period. The platform deletes nothing.

## Integrity failure

`evidence_integrity_failure`, or a failed verification, means that a stored row does not reproduce its digests, or that a source record was recorded again with different content.

1. Stop governed operations for the affected workload. Do not edit, delete or reseal rows, and do not disable the triggers.
2. Take a backup and preserve database logs and the failing output.
3. Compare with the last verified export to find the first differing sequence.
4. Treat the cause as a security incident until it is explained. Review who had database and host access.
5. Restore from a verified backup only with approval from the data owner, and keep the original database for investigation.

[Evidence model and limits](../audit-evidence.md)
