-- The producer position in a W3C trace, used only to relate asynchronous execution to its request.
-- Messages written by earlier phases, or while tracing is disabled, keep NULL.
ALTER TABLE execution_outbox ADD COLUMN traceparent text CHECK (
    traceparent COLLATE "C" ~ '^00-[0-9a-f]{32}-[0-9a-f]{16}-0[01]$'
    AND substr(traceparent, 4, 32) <> repeat('0', 32)
    AND substr(traceparent, 37, 16) <> repeat('0', 16)
);

-- Administrative commands are short-lived processes, so their outcomes are counted durably.
CREATE TABLE operation_totals (
    operation text NOT NULL CHECK (operation IN ('projection_rebuild', 'cost_import', 'cost_allocation',
        'budget_evaluation', 'evidence_export', 'job_requeue', 'integrity_verification', 'recovery_record')),
    outcome text NOT NULL CHECK (outcome IN ('succeeded', 'replayed', 'rejected', 'conflict',
        'reconciliation_failed', 'failed', 'below_thresholds', 'threshold_reached', 'budget_reached')),
    total bigint NOT NULL CHECK (total > 0),
    last_duration_ms bigint NOT NULL CHECK (last_duration_ms >= 0),
    last_completed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (operation, outcome)
);
