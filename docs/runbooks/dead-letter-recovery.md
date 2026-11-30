# Dead-letter recovery

1. List `/v1/jobs/dead-letter`, then inspect `/v1/jobs/{id}` and `/v1/jobs/{id}/attempts`. Record the failed generation, safe error code, workload stream version and original correlation ID. Compare the workload's current intent version with the failed one.
2. Resolve the failure before replaying. For exhausted transient failures, restore database access and verify recovery with database readiness. For an unsupported handler or schema, restore an appropriate compatible worker. For invalid historical intent, preserve the evidence and submit a corrected manifest as a fresh command where appropriate.
3. If the same intent should run again, explicitly requeue its job from a shell with the intended database access. Replace `<job-id>` with the inspected UUID.

```console
docker compose --profile worker run --rm --no-deps -T worker requeue <job-id>
```

The native command is `cargo run --locked -p platform-worker -- requeue <job-id>`. Only a dead-lettered job without an execution receipt is eligible. The original job ID, previous attempt results, and prior generations are preserved. A fresh attempt gets a new generation and a new retry budget for this recovery cycle. If newer desired state already exists, the older result is recorded as `superseded`.

Verify that the job reached `succeeded` or inspect the latest failure. A successful `result` represents the local desired-state artifact. Review earlier attempts to confirm that the original failure evidence is still present.

## Escalation

`FabricDeadLetters` fires for any terminal failure in the last 15 minutes. One message with `unsupported_handler` or `invalid_intent` is a defect of that message. Several messages with `transient_storage` within minutes point to the database, so follow the [database runbook](database-outage.md) before requeuing anything. Stop the workers if each new message fails, because retries otherwise consume the attempt budget of healthy work. Each dead letter has counted against the [execution objective](../slo.md#logical-executions-and-attempts), and a later success does not remove it. The requeued attempt has a new trace with a link to the original request.
