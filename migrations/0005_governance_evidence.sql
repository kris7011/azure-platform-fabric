-- Accidental and application-level rewrites fail. A database owner can still disable a trigger.
CREATE FUNCTION fabric_reject_mutation() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'table % is append-only', TG_TABLE_NAME USING ERRCODE = 'restrict_violation';
END $$;

CREATE TABLE policy_bundles (
    policy_digest text PRIMARY KEY CHECK (policy_digest COLLATE "C" ~ '^[a-f0-9]{64}$'),
    policy_name varchar(63) NOT NULL,
    policy_version integer NOT NULL CHECK (policy_version > 0),
    evaluator_version integer NOT NULL CHECK (evaluator_version > 0),
    document text NOT NULL,
    registered_at_ms bigint NOT NULL CHECK (registered_at_ms > 0)
);
CREATE TRIGGER policy_bundles_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON policy_bundles
    FOR EACH STATEMENT EXECUTE FUNCTION fabric_reject_mutation();

-- A row here enables enforcement for every API instance that shares the database.
CREATE TABLE policy_enforcement (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    policy_digest text NOT NULL REFERENCES policy_bundles (policy_digest),
    activated_at_ms bigint NOT NULL CHECK (activated_at_ms > 0)
);

CREATE TABLE policy_evaluations (
    sequence bigint GENERATED ALWAYS AS IDENTITY UNIQUE,
    evaluation_id uuid PRIMARY KEY,
    plan_id text NOT NULL REFERENCES azure_infrastructure_plans (plan_id),
    policy_digest text NOT NULL REFERENCES policy_bundles (policy_digest),
    workload varchar(63) COLLATE "C" NOT NULL,
    owner varchar(63) COLLATE "C" NOT NULL,
    record jsonb NOT NULL CHECK (jsonb_typeof(record) = 'object' AND record->>'id' = evaluation_id::text
        AND record->>'plan_id' = plan_id AND record->>'policy_digest' = policy_digest
        AND record->>'provenance' = 'offline_evaluation')
);
CREATE INDEX policy_evaluations_by_workload ON policy_evaluations (workload, sequence);
CREATE TRIGGER policy_evaluations_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON policy_evaluations
    FOR EACH STATEMENT EXECUTE FUNCTION fabric_reject_mutation();

CREATE TABLE policy_exceptions (
    sequence bigint GENERATED ALWAYS AS IDENTITY UNIQUE,
    exception_id uuid PRIMARY KEY,
    evaluation_id uuid NOT NULL REFERENCES policy_evaluations (evaluation_id),
    plan_id text NOT NULL REFERENCES azure_infrastructure_plans (plan_id),
    workload varchar(63) COLLATE "C" NOT NULL,
    owner varchar(63) COLLATE "C" NOT NULL,
    requester_tenant uuid NOT NULL,
    requester_object uuid NOT NULL,
    expires_at_ms bigint NOT NULL CHECK (expires_at_ms > 0),
    record jsonb NOT NULL CHECK (jsonb_typeof(record) = 'object' AND record->>'id' = exception_id::text
        AND record->>'plan_id' = plan_id AND (record->>'expires_at_ms')::bigint = expires_at_ms),
    UNIQUE (exception_id, requester_tenant, requester_object)
);
CREATE INDEX policy_exceptions_by_plan ON policy_exceptions (plan_id);
CREATE INDEX policy_exceptions_by_workload ON policy_exceptions (workload, sequence);
CREATE TRIGGER policy_exceptions_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON policy_exceptions
    FOR EACH STATEMENT EXECUTE FUNCTION fabric_reject_mutation();

-- The requester columns repeat the request so that the database itself rejects self-approval.
CREATE TABLE policy_exception_reviews (
    exception_id uuid PRIMARY KEY,
    requester_tenant uuid NOT NULL,
    requester_object uuid NOT NULL,
    approved boolean NOT NULL,
    reviewer_tenant uuid NOT NULL,
    reviewer_object uuid NOT NULL,
    reason text NOT NULL CHECK (length(reason) BETWEEN 10 AND 500),
    decided_at_ms bigint NOT NULL CHECK (decided_at_ms > 0),
    correlation_id uuid NOT NULL,
    FOREIGN KEY (exception_id, requester_tenant, requester_object)
        REFERENCES policy_exceptions (exception_id, requester_tenant, requester_object),
    CHECK ((reviewer_tenant, reviewer_object) <> (requester_tenant, requester_object))
);
CREATE TRIGGER policy_exception_reviews_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON policy_exception_reviews
    FOR EACH STATEMENT EXECUTE FUNCTION fabric_reject_mutation();

CREATE TABLE policy_exception_revocations (
    exception_id uuid PRIMARY KEY REFERENCES policy_exception_reviews (exception_id),
    actor_tenant uuid NOT NULL,
    actor_object uuid NOT NULL,
    reason text NOT NULL CHECK (length(reason) BETWEEN 10 AND 500),
    decided_at_ms bigint NOT NULL CHECK (decided_at_ms > 0),
    correlation_id uuid NOT NULL
);
CREATE TRIGGER policy_exception_revocations_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON policy_exception_revocations
    FOR EACH STATEMENT EXECUTE FUNCTION fabric_reject_mutation();

-- Approvals created before this migration have no row and gain no authority from it.
CREATE TABLE approval_governance (
    approval_id uuid PRIMARY KEY REFERENCES azure_infrastructure_approvals (approval_id),
    evaluation_id uuid NOT NULL REFERENCES policy_evaluations (evaluation_id),
    evaluation_digest text NOT NULL CHECK (evaluation_digest COLLATE "C" ~ '^[a-f0-9]{64}$'),
    policy_digest text NOT NULL REFERENCES policy_bundles (policy_digest)
);
CREATE TRIGGER approval_governance_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON approval_governance
    FOR EACH STATEMENT EXECUTE FUNCTION fabric_reject_mutation();

-- provider_observed is intentionally absent. Accepting it requires a provider adapter and a migration.
CREATE TABLE audit_evidence (
    sequence bigint GENERATED ALWAYS AS IDENTITY UNIQUE,
    evidence_id text PRIMARY KEY CHECK (evidence_id COLLATE "C" ~ '^[a-f0-9]{64}$'),
    schema_version text NOT NULL CHECK (schema_version = 'platform.fabric/evidence/v1'),
    kind text NOT NULL,
    source_id text NOT NULL CHECK (length(source_id) BETWEEN 1 AND 256),
    source_class text NOT NULL CHECK (source_class IN ('local_observed', 'offline_evaluation', 'synthetic_fixture')),
    workload varchar(63) COLLATE "C",
    team varchar(63) COLLATE "C",
    stream_version bigint CHECK (stream_version > 0),
    actor_tenant uuid,
    actor_object uuid,
    occurred_at_ms bigint NOT NULL CHECK (occurred_at_ms >= 0),
    correlation_id uuid,
    content text NOT NULL CHECK (length(content) <= 16384),
    content_digest text NOT NULL CHECK (content_digest COLLATE "C" ~ '^[a-f0-9]{64}$'),
    record_digest text NOT NULL CHECK (record_digest COLLATE "C" ~ '^[a-f0-9]{64}$'),
    UNIQUE (kind, source_id),
    CHECK ((actor_tenant IS NULL) = (actor_object IS NULL))
);
CREATE INDEX audit_evidence_by_workload ON audit_evidence (workload, sequence);
CREATE TRIGGER audit_evidence_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON audit_evidence
    FOR EACH STATEMENT EXECUTE FUNCTION fabric_reject_mutation();

CREATE VIEW policy_exception_status AS
SELECT e.sequence, e.exception_id, e.plan_id, e.workload, e.owner, e.record, r.approved, r.reviewer_tenant,
       r.reviewer_object, r.reason AS review_reason, r.decided_at_ms AS reviewed_at_ms,
       r.correlation_id AS review_correlation, v.actor_tenant AS revoker_tenant, v.actor_object AS revoker_object,
       v.reason AS revocation_reason, v.decided_at_ms AS revoked_at_ms, v.correlation_id AS revocation_correlation
FROM policy_exceptions e
LEFT JOIN policy_exception_reviews r ON r.exception_id = e.exception_id
LEFT JOIN policy_exception_revocations v ON v.exception_id = e.exception_id;

CREATE VIEW azure_approval_status AS
SELECT a.approval_id, a.plan_id, a.operation, a.binding, a.approver_tenant, a.approver_object, a.expires_at_ms,
       a.consumed_at_ms, a.consumer_tenant, a.consumer_object, g.evaluation_id, g.evaluation_digest, g.policy_digest
FROM azure_infrastructure_approvals a
LEFT JOIN approval_governance g ON g.approval_id = a.approval_id;
