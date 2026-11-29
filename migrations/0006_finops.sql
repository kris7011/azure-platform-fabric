-- Amounts are integers in millionths of one currency unit. provenance accepts synthetic data only.
CREATE TABLE cost_datasets (
    dataset_id varchar(63) COLLATE "C" PRIMARY KEY,
    dataset_digest text NOT NULL CHECK (dataset_digest COLLATE "C" ~ '^[a-f0-9]{64}$'),
    provenance text NOT NULL CHECK (provenance = 'synthetic_fixture'),
    basis text NOT NULL CHECK (basis IN ('actual', 'amortized', 'estimated')),
    record_count integer NOT NULL CHECK (record_count > 0),
    imported_at_ms bigint NOT NULL CHECK (imported_at_ms > 0)
);
CREATE TRIGGER cost_datasets_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON cost_datasets
    FOR EACH STATEMENT EXECUTE FUNCTION fabric_reject_mutation();

CREATE TABLE cost_records (
    record_id varchar(63) COLLATE "C" PRIMARY KEY,
    dataset_id varchar(63) COLLATE "C" NOT NULL REFERENCES cost_datasets (dataset_id),
    record_digest text NOT NULL CHECK (record_digest COLLATE "C" ~ '^[a-f0-9]{64}$'),
    usage_start text COLLATE "C" NOT NULL,
    usage_end text COLLATE "C" NOT NULL CHECK (usage_end > usage_start),
    billing_period text COLLATE "C" NOT NULL CHECK (billing_period ~ '^[0-9]{4}-[0-9]{2}$'),
    tenant_id uuid NOT NULL,
    subscription_id uuid NOT NULL,
    environment text NOT NULL CHECK (environment IN ('development', 'production', 'sandbox', 'shared')),
    resource_group text NOT NULL,
    resource_id text NOT NULL,
    service_category text NOT NULL,
    charge_category text NOT NULL CHECK (charge_category IN ('usage', 'credit', 'adjustment')),
    currency text NOT NULL CHECK (currency IN ('DKK', 'EUR', 'USD')),
    basis text NOT NULL CHECK (basis IN ('actual', 'amortized', 'estimated')),
    amount_micros bigint NOT NULL CHECK (amount_micros BETWEEN -1000000000000000 AND 1000000000000000),
    allocation_tag text,
    shared_pool text,
    CHECK (allocation_tag IS NULL OR shared_pool IS NULL),
    CHECK (charge_category <> 'usage' OR amount_micros >= 0),
    CHECK (charge_category <> 'credit' OR amount_micros <= 0)
);
CREATE INDEX cost_records_by_group ON cost_records (billing_period, currency, basis, record_id);
CREATE TRIGGER cost_records_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON cost_records
    FOR EACH STATEMENT EXECUTE FUNCTION fabric_reject_mutation();

CREATE TABLE cost_allocation_runs (
    sequence bigint GENERATED ALWAYS AS IDENTITY UNIQUE,
    run_id uuid PRIMARY KEY,
    billing_period text COLLATE "C" NOT NULL,
    currency text NOT NULL,
    basis text NOT NULL,
    policy_digest text NOT NULL,
    policy_version integer NOT NULL,
    input_digest text NOT NULL CHECK (input_digest COLLATE "C" ~ '^[a-f0-9]{64}$'),
    source_micros bigint NOT NULL,
    allocated_micros bigint NOT NULL,
    unallocated_micros bigint NOT NULL,
    created_at_ms bigint NOT NULL CHECK (created_at_ms > 0),
    CHECK (source_micros::numeric = allocated_micros::numeric + unallocated_micros::numeric)
);
CREATE INDEX cost_allocation_runs_latest ON cost_allocation_runs (billing_period, currency, basis, sequence DESC);
CREATE TRIGGER cost_allocation_runs_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON cost_allocation_runs
    FOR EACH STATEMENT EXECUTE FUNCTION fabric_reject_mutation();

CREATE TABLE cost_allocation_lines (
    run_id uuid NOT NULL REFERENCES cost_allocation_runs (run_id),
    line_number integer NOT NULL CHECK (line_number > 0),
    record_id varchar(63) COLLATE "C" NOT NULL REFERENCES cost_records (record_id),
    kind text NOT NULL CHECK (kind IN ('direct', 'shared', 'unallocated')),
    workload varchar(63) COLLATE "C",
    team varchar(63) COLLATE "C",
    environment text,
    subscription_id uuid NOT NULL,
    amount_micros bigint NOT NULL,
    ownership_event_id uuid REFERENCES workload_events (event_id),
    reason text NOT NULL,
    PRIMARY KEY (run_id, line_number),
    CHECK ((kind = 'unallocated') = (workload IS NULL)),
    CHECK ((workload IS NULL) = (team IS NULL)),
    CHECK ((workload IS NULL) = (ownership_event_id IS NULL))
);
CREATE TRIGGER cost_allocation_lines_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON cost_allocation_lines
    FOR EACH STATEMENT EXECUTE FUNCTION fabric_reject_mutation();

CREATE TABLE budget_definitions (
    budget_id varchar(63) COLLATE "C" NOT NULL,
    version integer NOT NULL CHECK (version > 0),
    budget_digest text NOT NULL CHECK (budget_digest COLLATE "C" ~ '^[a-f0-9]{64}$'),
    document text NOT NULL,
    PRIMARY KEY (budget_id, version)
);
CREATE TRIGGER budget_definitions_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON budget_definitions
    FOR EACH STATEMENT EXECUTE FUNCTION fabric_reject_mutation();

CREATE TABLE budget_evaluations (
    sequence bigint GENERATED ALWAYS AS IDENTITY UNIQUE,
    evaluation_id uuid PRIMARY KEY,
    budget_id varchar(63) COLLATE "C" NOT NULL,
    budget_version integer NOT NULL,
    workload varchar(63) COLLATE "C",
    team varchar(63) COLLATE "C",
    record jsonb NOT NULL CHECK (jsonb_typeof(record) = 'object' AND record->>'id' = evaluation_id::text
        AND record->>'source_class' = 'synthetic_fixture'),
    FOREIGN KEY (budget_id, budget_version) REFERENCES budget_definitions (budget_id, version)
);
CREATE INDEX budget_evaluations_by_budget ON budget_evaluations (budget_id, sequence DESC);
CREATE INDEX budget_evaluations_by_team ON budget_evaluations (team, sequence);
CREATE TRIGGER budget_evaluations_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON budget_evaluations
    FOR EACH STATEMENT EXECUTE FUNCTION fabric_reject_mutation();
