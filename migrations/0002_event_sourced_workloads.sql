-- The Phase 1 process must be stopped before running this migration.
LOCK TABLE workloads IN ACCESS EXCLUSIVE MODE;

CREATE TABLE workload_command_receipts (
    command_id uuid PRIMARY KEY,
    request jsonb NOT NULL CHECK (jsonb_typeof(request) = 'object'),
    event_id uuid NOT NULL UNIQUE
);

CREATE TABLE workload_events (
    event_id uuid PRIMARY KEY,
    stream_id varchar(63) COLLATE "C" NOT NULL CHECK (stream_id ~ '^[a-z0-9]+(-[a-z0-9]+)*$'),
    stream_version bigint NOT NULL CHECK (stream_version > 0),
    event_type text NOT NULL CHECK (event_type <> ''),
    event_schema_version smallint NOT NULL CHECK (event_schema_version > 0),
    timestamp_unix_ms bigint NOT NULL DEFAULT (floor(EXTRACT(EPOCH FROM clock_timestamp()) * 1000)::bigint)
        CHECK (timestamp_unix_ms >= 0),
    command_id uuid NOT NULL UNIQUE REFERENCES workload_command_receipts (command_id),
    correlation_id uuid NOT NULL,
    payload jsonb NOT NULL CHECK (jsonb_typeof(payload) = 'object'),
    UNIQUE (stream_id, stream_version),
    UNIQUE (command_id, event_id)
);

ALTER TABLE workload_command_receipts ADD CONSTRAINT workload_receipt_event_fk
    FOREIGN KEY (command_id, event_id) REFERENCES workload_events (command_id, event_id)
    DEFERRABLE INITIALLY DEFERRED;

CREATE TABLE workload_projection (
    name varchar(63) COLLATE "C" PRIMARY KEY CHECK (name ~ '^[a-z0-9]+(-[a-z0-9]+)*$'),
    owner varchar(63) NOT NULL CHECK (owner COLLATE "C" ~ '^[a-z0-9]+(-[a-z0-9]+)*$'),
    environment text CHECK (environment IN ('development', 'staging', 'production')),
    stream_version bigint NOT NULL CHECK (stream_version > 0)
);

-- Phase 1 stored no timestamp or request IDs. Use deterministic synthetic IDs
-- reserved in version-8 UUID space and zero to encode an unknown timestamp.
WITH legacy_ids AS (
    SELECT name, owner,
           sha256(convert_to('platform.fabric/phase1/event/' || name, 'UTF8')) AS event_hash,
           sha256(convert_to('platform.fabric/phase1/command/' || name, 'UTF8')) AS command_hash
    FROM workloads
)
INSERT INTO workload_command_receipts (command_id, request, event_id)
SELECT encode(set_byte(set_byte(substring(command_hash FOR 16), 6, (get_byte(command_hash, 6) & 15) | 128),
                      8, (get_byte(command_hash, 8) & 63) | 128), 'hex')::uuid,
       jsonb_build_object('request_version', 1, 'intent', 'register', 'name', name, 'owner', owner),
       encode(set_byte(set_byte(substring(event_hash FOR 16), 6, (get_byte(event_hash, 6) & 15) | 128),
                      8, (get_byte(event_hash, 8) & 63) | 128), 'hex')::uuid
FROM legacy_ids;

WITH legacy_ids AS (
    SELECT name, owner,
           sha256(convert_to('platform.fabric/phase1/correlation/' || name, 'UTF8')) AS correlation_hash
    FROM workloads
)
INSERT INTO workload_events
    (event_id, stream_id, stream_version, event_type, event_schema_version,
     timestamp_unix_ms, command_id, correlation_id, payload)
SELECT receipt.event_id, legacy.name, 1, 'WorkloadRegistered', 1, 0, receipt.command_id,
       encode(set_byte(set_byte(substring(legacy.correlation_hash FOR 16), 6,
                               (get_byte(legacy.correlation_hash, 6) & 15) | 128),
                      8, (get_byte(legacy.correlation_hash, 8) & 63) | 128), 'hex')::uuid,
       jsonb_build_object('owner', legacy.owner)
FROM legacy_ids AS legacy
JOIN workload_command_receipts AS receipt ON receipt.request->>'name' = legacy.name;

INSERT INTO workload_projection (name, owner, stream_version)
SELECT name, owner, 1 FROM workloads;

DROP TABLE workloads;
