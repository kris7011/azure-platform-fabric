-- Historical Phase 1 and 2 events are deliberately left outside the execution queue.
CREATE TABLE execution_outbox (
    message_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    source_event_id uuid NOT NULL UNIQUE REFERENCES workload_events (event_id),
    message_type text NOT NULL CHECK (length(message_type) BETWEEN 1 AND 64),
    schema_version smallint NOT NULL CHECK (schema_version > 0),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    dispatched_at timestamptz
);
-- The immutable event envelope supplies stream, correlation and command causation metadata.
CREATE INDEX execution_outbox_pending ON execution_outbox (created_at, message_id)
    WHERE dispatched_at IS NULL;

CREATE TABLE execution_jobs (
    job_id uuid PRIMARY KEY REFERENCES execution_outbox (message_id),
    state text NOT NULL DEFAULT 'pending'
        CHECK (state IN ('pending', 'running', 'retry_scheduled', 'succeeded', 'dead_lettered')),
    attempt_count bigint NOT NULL DEFAULT 0 CHECK (attempt_count >= 0),
    max_attempts smallint NOT NULL CHECK (max_attempts BETWEEN 1 AND 20),
    attempt_limit bigint NOT NULL CHECK (attempt_limit >= max_attempts AND attempt_limit >= attempt_count),
    eligible_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    lease_owner uuid,
    lease_expires_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    updated_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    completed_at timestamptz,
    error_class text CHECK (error_class IN ('transient_storage', 'lease_expired', 'unsupported_handler', 'invalid_intent', 'permanent_handler')),
    CHECK ((state = 'running' AND lease_owner IS NOT NULL AND lease_expires_at IS NOT NULL)
        OR (state <> 'running' AND lease_owner IS NULL AND lease_expires_at IS NULL)),
    CHECK ((state IN ('succeeded', 'dead_lettered')) = (completed_at IS NOT NULL)),
    CHECK ((state IN ('retry_scheduled', 'dead_lettered')) = (error_class IS NOT NULL)),
    CHECK (state IN ('succeeded', 'dead_lettered', 'running') OR attempt_count < attempt_limit)
);
CREATE INDEX execution_jobs_ready ON execution_jobs (eligible_at, job_id) WHERE state IN ('pending', 'retry_scheduled');
CREATE INDEX execution_jobs_expired ON execution_jobs (lease_expires_at, job_id) WHERE state = 'running';
CREATE INDEX execution_jobs_dead_letter ON execution_jobs (job_id) WHERE state = 'dead_lettered';

CREATE TABLE execution_attempts (
    job_id uuid NOT NULL REFERENCES execution_jobs (job_id),
    generation bigint NOT NULL CHECK (generation > 0),
    worker_id uuid NOT NULL,
    started_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    ended_at timestamptz,
    outcome text NOT NULL DEFAULT 'running' CHECK (outcome IN ('running', 'retry_scheduled', 'succeeded', 'dead_lettered')),
    error_class text CHECK (error_class IN ('transient_storage', 'lease_expired', 'unsupported_handler', 'invalid_intent', 'permanent_handler')),
    PRIMARY KEY (job_id, generation),
    CHECK ((outcome = 'running') = (ended_at IS NULL)),
    CHECK ((outcome IN ('retry_scheduled', 'dead_lettered')) = (error_class IS NOT NULL))
);

CREATE TABLE execution_receipts (
    job_id uuid PRIMARY KEY REFERENCES execution_jobs (job_id),
    owner varchar(63) NOT NULL CHECK (owner COLLATE "C" ~ '^[a-z0-9]+(-[a-z0-9]+)*$'),
    environment text NOT NULL CHECK (environment IN ('development', 'staging', 'production')),
    disposition text NOT NULL CHECK (disposition IN ('applied', 'superseded')),
    recorded_at timestamptz NOT NULL DEFAULT clock_timestamp()
);

CREATE TABLE workload_desired_state (
    stream_id varchar(63) COLLATE "C" PRIMARY KEY,
    stream_version bigint NOT NULL CHECK (stream_version > 0),
    job_id uuid NOT NULL UNIQUE REFERENCES execution_receipts (job_id) DEFERRABLE INITIALLY DEFERRED
);

CREATE VIEW execution_job_status AS
SELECT j.job_id, o.source_event_id, e.stream_id, e.stream_version, e.correlation_id, e.command_id,
       o.message_type, o.schema_version, j.state, j.attempt_count, j.max_attempts, j.attempt_limit,
       j.lease_owner, j.error_class,
       floor(extract(epoch FROM j.eligible_at) * 1000)::bigint AS eligible_at_ms,
       floor(extract(epoch FROM j.lease_expires_at) * 1000)::bigint AS lease_expires_at_ms,
       floor(extract(epoch FROM j.created_at) * 1000)::bigint AS created_at_ms,
       floor(extract(epoch FROM j.updated_at) * 1000)::bigint AS updated_at_ms,
       floor(extract(epoch FROM j.completed_at) * 1000)::bigint AS completed_at_ms,
       r.disposition, r.owner, r.environment
FROM execution_jobs j
JOIN execution_outbox o ON o.message_id = j.job_id
JOIN workload_events e ON e.event_id = o.source_event_id
LEFT JOIN execution_receipts r ON r.job_id = j.job_id;
