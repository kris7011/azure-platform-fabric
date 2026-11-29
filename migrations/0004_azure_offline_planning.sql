CREATE TABLE azure_infrastructure_plans (
    plan_id text PRIMARY KEY CHECK (plan_id COLLATE "C" ~ '^[a-f0-9]{64}$'),
    source_event_id uuid NOT NULL REFERENCES workload_events (event_id),
    receipt_job_id uuid NOT NULL REFERENCES execution_receipts (job_id),
    record jsonb NOT NULL CHECK (jsonb_typeof(record) = 'object' AND record ? 'id' AND record->>'id' = plan_id)
);

CREATE TABLE azure_infrastructure_approvals (
    approval_id uuid PRIMARY KEY,
    plan_id text NOT NULL REFERENCES azure_infrastructure_plans (plan_id),
    operation text NOT NULL CHECK (operation IN ('what_if', 'apply')),
    binding jsonb NOT NULL CHECK (jsonb_typeof(binding) = 'object'),
    approver_tenant uuid NOT NULL,
    approver_object uuid NOT NULL,
    expires_at_ms bigint NOT NULL CHECK (expires_at_ms > 0),
    consumed_at_ms bigint,
    consumer_tenant uuid,
    consumer_object uuid,
    CHECK (
        (consumed_at_ms IS NULL AND consumer_tenant IS NULL AND consumer_object IS NULL)
        OR (consumed_at_ms IS NOT NULL AND consumed_at_ms < expires_at_ms
            AND consumer_tenant IS NOT NULL AND consumer_object IS NOT NULL
            AND (consumer_tenant, consumer_object) <> (approver_tenant, approver_object))
    )
);
