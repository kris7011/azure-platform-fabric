# Architecture

The five-crate Rust workspace runs an HTTP API, an optional lifecycle-only worker, and PostgreSQL. Workload streams are keyed by validated name. Commands reconstruct the aggregate from ordered events and commit each new event with its command receipt and the workload projection. Catalog and manifest queries read the projection. The bounded history query reads event envelopes directly.

## Crate dependencies

```mermaid
flowchart LR
    API["platform-api<br/>Axum routes, YAML and CLI"] --> Infra["platform-infrastructure<br/>SQLx and runtime adapters"]
    API --> App["platform-application<br/>Command and query handlers and ports"]
    API --> Domain["platform-domain<br/>Validated values, aggregate and events"]
    Worker["platform-worker<br/>Process lifecycle"] --> Infra
    Infra --> App
    Infra --> Domain
    App --> Domain
```

The application models command and correlation identifiers using `uuid`. The domain and application compile independently of Axum, Tokio, SQLx and Azure SDKs. The [boundary check](../scripts/check-boundaries.ps1) enforces direct workspace dependencies and an external dependency allowlist for the inner crates.

## Commands and persistence

```mermaid
sequenceDiagram
    actor Client
    participant API as HTTP transport
    participant Handler as WorkloadCommands
    participant Aggregate as Workload aggregate
    participant DB as PostgreSQL transaction
    Client->>API: YAML with command ID and expected version for PUT
    API->>API: Validate headers and bounded manifest
    API->>Handler: Execute typed command
    Handler->>DB: Acquire event table lock and claim command ID
    alt Receipt contains equivalent intent
        DB-->>Handler: Return original event
        Handler-->>API: Original version and intent
    else Claim is new
        Handler->>DB: Lock stream and load events in version order
        Handler->>Aggregate: Reconstruct, decide and apply next event
        alt Valid transition at expected version
            Handler->>DB: Append event, update projection and commit receipt
            DB-->>Handler: Committed event and version
            Handler-->>API: Updated intent
        else Invalid transition or stale version
            Handler-->>API: Typed error and transaction rollback
        end
    else Command ID is bound to different intent
        Handler-->>API: Conflict and transaction rollback
    end
    API-->>Client: JSON response and correlation ID
```

The event table lock coordinates rebuilds with normal commands. A unique receipt serializes uses of the same command ID. A transaction-scoped advisory lock serializes decisions for the same workload, including first writes. Commands check the client's expected version against reconstructed history. Table constraints provide a second uniqueness barrier. Legacy JSON registration uses the same path and retains its duplicate-name conflict. [Concurrency and idempotency](adr/0006-concurrency-and-command-idempotency.md)

## Queries

```mermaid
sequenceDiagram
    actor Client
    participant API as HTTP transport
    participant Queries as WorkloadQueries
    participant DB as PostgreSQL
    Client->>API: GET workload, manifest or bounded history
    API->>Queries: Validated name and optional version cursor
    Queries->>DB: Read committed projection by name
    DB-->>Queries: Catalog and optional manifest state
    opt Event history requested for a known workload
        Queries->>DB: Read ordered events after the cursor with a limit
        DB-->>Queries: Event page plus lookahead
    end
    Queries-->>API: Read model or typed error
    API-->>Client: JSON response and correlation ID
```

The write and read models share PostgreSQL and commit together. A new GET after a successful command observes that commit or a newer one. The history endpoint uses live cursor pagination. Event versions strictly increase within a workload and each page observes committed data at query time.

## Projection reconstruction

```mermaid
sequenceDiagram
    actor Operator
    participant CLI as platform-api rebuild-projection
    participant Aggregate as Workload aggregate
    participant DB as PostgreSQL
    Operator->>CLI: Rebuild the initialized local database
    CLI->>DB: Begin and lock events against writes and rebuilds
    CLI->>DB: Delete projection rows inside transaction
    loop Batches in stream and version order
        CLI->>DB: Read next batch of envelopes
        CLI->>Aggregate: Validate and apply each event
        CLI->>DB: Write final state for each completed stream
    end
    alt Every event was applied
        CLI->>DB: Commit replacement
        CLI-->>Operator: Rebuilt workload count
    else Read, decode or transition failed
        CLI->>DB: Roll back transaction
        CLI-->>Operator: Nonzero exit with safe diagnostics
    end
```

PostgreSQL readers keep a committed view throughout the rebuild. Writers wait on the event table and resume after the rebuild commits or rolls back. Rebuilds apply the same domain rules as commands and do not modify event history. [Replay trade-offs](adr/0008-synchronous-projections-and-replay.md)

## Process lifecycle and scope

The API validates configuration, connects its bounded pool, and applies embedded migrations before binding HTTP. Liveness responds directly. Readiness issues `SELECT 1` with a deadline that includes pool acquisition. During normal serving, shutdown drains HTTP requests and closes the pool within the configured deadline. Shutdown also interrupts startup, including a wait on migration locks. The worker runs its lifecycle without connecting to PostgreSQL.

Phase 3 plans a transactional outbox, durable worker claims, bounded retries, idempotent effects and reconciliation. Live Azure activity is a later, explicitly approved operation. [Roadmap](../ROADMAP.md)
