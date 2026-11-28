# Architecture

Phase 1 is a modular Rust application with an HTTP process, a local PostgreSQL database, and an optional worker process that exercises configuration, logging, and shutdown. Workload registrations are ordinary rows. Each record contains a name and an owning team slug.

## Crate dependencies

Arrows point toward Cargo dependencies. The API binary is the composition root. It supplies the PostgreSQL adapter to the application use cases, whose port is expressed in domain types. The dependency boundary script checks direct workspace edges and external dependencies of the two inner crates in CI.

```mermaid
flowchart LR
    API["platform-api<br/>Axum routes and composition"]
    Worker["platform-worker<br/>Process lifecycle"]
    Infra["platform-infrastructure<br/>SQLx and runtime adapters"]
    App["platform-application<br/>Use cases and repository port"]
    Domain["platform-domain<br/>Workload and slug invariants"]
    API --> Infra
    API --> App
    API --> Domain
    Worker --> Infra
    Infra --> App
    Infra --> Domain
    App --> Domain
```

## Workload registration

```mermaid
sequenceDiagram
    actor Client
    participant API as Axum API
    participant Catalog as WorkloadCatalog
    participant Store as PostgreSQL adapter
    participant DB as PostgreSQL
    Client->>API: POST /v1/workloads
    API->>API: Establish correlation ID and parse JSON
    API->>Catalog: register(name, owner)
    Catalog->>Catalog: Validate slugs
    Catalog->>Store: Insert validated workload
    Store->>DB: Parameterized INSERT ON CONFLICT DO NOTHING
    alt Name inserted
        DB-->>Store: One row affected
        Store-->>Catalog: Success
        Catalog-->>API: Workload
        API-->>Client: 201 and Location
    else Name already present
        DB-->>Store: Zero rows affected
        Store-->>Catalog: Conflict
        Catalog-->>API: CatalogError::Conflict
        API-->>Client: 409 with correlation ID
    end
```

The primary key decides concurrent registrations for the same name. The API reports conflicts consistently and leaves the existing owner intact. A retry of a successful request therefore returns `409`. A client that lost the first response can retrieve the stored record and compare it with its intended payload. This schema preserves current state only.

## Process lifecycle

At startup the API validates settings, connects its bounded pool, and runs the versioned SQLx migrations before opening the HTTP socket. Liveness responds directly. Readiness runs `SELECT 1` inside a total timeout that includes waiting for a connection. This reports database availability. It assumes the startup migration completed successfully and does not inspect the schema on each probe.

SIGINT or SIGTERM on Unix and Ctrl+C or Ctrl+Break on Windows cancel startup if it is in progress. During normal serving these signals stop the HTTP process from accepting connections and give in-flight requests and pool close a shared deadline. A deadline expiry produces a failure exit status. The worker has no database connection or jobs in Phase 1.

## Target design for later phases

The roadmap moves from versioned intent to durable local execution, then to approved cloud operations. Approval binds the target, reviewed plan, and immutable input digest before an apply can run. Any real Azure interaction needs explicit approval.

```mermaid
flowchart LR
    Manifest["Versioned YAML manifest"] --> Commands["Validate and record intent"]
    Portal["React portal"] --> Commands
    Commands --> Events[("PostgreSQL events and outbox")]
    Events --> Projection["Read model and audit view"]
    Events --> Worker["Durable local worker"]
    Worker --> Compile["Offline Bicep compilation"]
    Compile --> PlanApproval{"Explicit approval for live what-if"}
    PlanApproval --> Plan["Federated ARM what-if"]
    Plan --> ApplyApproval{"Explicit approval for apply"}
    ApplyApproval --> Cloud["Federated Azure execution"]
    Cloud --> Evidence["Deployment, policy and cost evidence"]
    Worker --> Telemetry["OpenTelemetry"]
    Cloud --> Telemetry
```

See the [decision records](adr/) and [roadmap](../ROADMAP.md) for the trade-offs and exit criteria.
