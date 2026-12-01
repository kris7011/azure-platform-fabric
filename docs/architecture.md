# Architecture

The seven-crate Rust workspace runs an HTTP API, an execution worker, an MCP server, and PostgreSQL. A React portal is served by the API. Workload streams are keyed by validated name. Commands reconstruct the aggregate from ordered events and commit each new event with its receipt and workload projection. New manifest events also create an outbox message in that transaction. Catalog and manifest queries read the projection, and execution queries read durable job and receipt state.

## Crate dependencies

```mermaid
flowchart LR
    API["platform-api<br/>Axum routes, YAML and CLI"] --> Infra["platform-infrastructure<br/>SQLx and runtime adapters"]
    API --> App["platform-application<br/>Command and query handlers and ports"]
    API --> Domain["platform-domain<br/>Validated values, aggregate and events"]
    Worker["platform-worker<br/>Tokio loop, handler dispatch and CLI"] --> Infra
    Worker --> App
    Infra --> App
    Infra --> Domain
    Infra --> Http["platform-http<br/>Bounded client for local services"]
    Mcp["platform-mcp<br/>Read-only tools"] --> Http
    Mcp --> Domain
    App --> Domain
```

`platform-mcp` cannot depend on the infrastructure or application crates, so it has no path to the database and reads through the API only. The application models command and correlation identifiers using `uuid`. The domain and application compile independently of Axum, Tokio, SQLx and Azure SDKs. The [boundary check](../scripts/check-boundaries.ps1) enforces direct workspace dependencies and an external dependency allowlist for the inner crates.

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
            Handler->>DB: Append event, update projection and enqueue manifest outbox message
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

The API validates configuration, connects its bounded pool, and applies embedded migrations before binding HTTP. Liveness responds directly. Readiness issues `SELECT 1` with a deadline that includes pool acquisition. During normal serving, shutdown drains HTTP requests and closes the pool within the configured deadline. Shutdown also interrupts startup, including a wait on migration locks. The worker validates the installed migration version and checksum, polls PostgreSQL and drains its in-flight tasks within a separate deadline.

## Outbox dispatch

```mermaid
sequenceDiagram
    participant Command as Manifest command
    participant DB as PostgreSQL
    participant Dispatcher as Worker dispatcher
    Command->>DB: Commit receipt, event, projection and outbox together
    Dispatcher->>DB: Lock a batch of pending messages and skip locked rows
    Dispatcher->>DB: Insert one job per message and mark dispatch in one statement
    DB-->>Dispatcher: Commit jobs and dispatch markers
    Note over DB,Dispatcher: A stopped dispatcher leaves either the pending message or its committed job
```

## Worker claim, execution and acknowledgement

```mermaid
sequenceDiagram
    participant Worker
    participant DB as PostgreSQL
    participant Handler as Local handler
    Worker->>DB: Lock eligible job and persist lease and attempt
    DB-->>Worker: Commit and return worker ID and generation
    Worker->>Handler: Compute typed desired state
    opt Handler is still running at heartbeat
        Worker->>DB: Renew the matching unexpired lease
    end
    Handler-->>Worker: Local result or classified failure
    Worker->>DB: Lock job and verify lease owner, generation and expiry
    alt Valid lease and successful result
        Worker->>DB: Commit monotonic desired state, receipt, attempt and acknowledgement
    else Valid lease and classified failure
        Worker->>DB: Commit failure and retry time or dead letter
    else Lease lost
        DB-->>Worker: Refuse the stale acknowledgement
    end
```

## Lease expiration and recovery

```mermaid
sequenceDiagram
    participant A as Interrupted worker
    participant DB as PostgreSQL
    participant B as Recovering worker
    A->>DB: Claim and commit generation N
    Note over A,DB: Worker stops before a durable acknowledgement
    B->>DB: Find and lock the expired claim
    B->>DB: End the attempt and persist retry time or dead letter
    B->>DB: Claim a due retry at generation N plus 1
    A->>DB: Late renewal or acknowledgement for generation N
    DB-->>A: No matching valid lease
```

## Retry and dead-letter lifecycle

```mermaid
stateDiagram-v2
    [*] --> Pending: Dispatch
    Pending --> Running: Claim and record attempt
    Running --> RetryScheduled: Transient failure or expiry with attempts left
    RetryScheduled --> Running: Eligible retry gets a new lease
    Running --> Succeeded: Receipt and acknowledgement commit
    Running --> DeadLettered: Permanent failure or exhausted attempts
    DeadLettered --> Pending: Explicit local requeue
```

The worker and local administrative CLI recover missing execution bookkeeping without rewriting history. Future external effects require a separate idempotency and reconciliation contract. [Execution and recovery details](durable-execution.md) · [Roadmap](../ROADMAP.md)

## Governance and FinOps

```mermaid
flowchart LR
    API["Governance and cost routes"] --> Planning["Planning and governance use cases"]
    CLI["Local administrative commands"] --> FinOps["Import, allocation and budget use cases"]
    Planning --> Evaluator["ARM reader and typed rules"]
    Planning --> Domain["Rules, exceptions, money and budgets"]
    FinOps --> Domain
    Planning --> TX["Planning transaction: stream lock, shared policy lock"]
    FinOps --> Lock["FinOps transaction lock"]
    TX --> DB[("PostgreSQL")]
    Lock --> DB
    TX --> Evidence["Evidence in the same transaction"]
    Lock --> Evidence
    Evidence --> DB
```

The domain owns rule identities, outcomes, the exception lifecycle, money, periods and budgets, and has no dependency besides `thiserror`. The application owns evaluation, the approval gate, evidence sealing, allocation and the control report, behind transaction ports. Infrastructure implements the ports and bundle activation with SQLx. The API adds authenticated routes and local commands. The worker is unchanged and checks the new schema version. Migrations `0005` and `0006` add tables, views and append-only triggers, and leave earlier tables unchanged. [Evaluation flow](local-governance.md) · [Exception lifecycle](policy-exceptions.md) · [Approval gate](governance-approvals.md) · [Evidence relationships](audit-evidence.md) · [Cost flow](finops.md) · [Budget evaluation](budgets.md)

## Observability and recovery

```mermaid
flowchart LR
    API["API middleware and handlers"] --> Metrics["Metrics and trace adapters"]
    Worker["Worker loop"] --> Metrics
    Store["SQLx adapters"] --> Metrics
    Metrics --> OTLP["Bounded OTLP exporters"]
    Sampler["API state sampler"] --> DB[("PostgreSQL")]
    Sampler --> Metrics
    Store --> DB
    Admin["Local commands"] --> Integrity["Integrity verification"]
    Integrity --> DB
    Tool["recovery.mjs"] --> DB
    Tool --> Admin
```

Telemetry is an infrastructure adapter. The domain and application have no telemetry dependency, and the boundary check refuses one outside the infrastructure crate. `Postgres` carries a `Metrics` handle, so counters sit next to the commit that decides them, and the default handle records nothing. The application owns the recovery report contract and the three recovery evidence kinds. Migration `0007` adds a nullable trace column to the outbox and the table of command totals. [Local observability](observability.md) · [Service objectives](slo.md) · [Recovery](recovery.md)

## Portal, assistance and MCP

```mermaid
flowchart LR
    Browser["React portal in the browser"] -- "Same origin" --> Guard["Origin and host check"]
    MCP["platform-mcp process"] -- "Bearer token of one identity" --> Guard
    Guard --> Auth["Authentication"]
    Auth --> Reads["Queries and commands"]
    Auth --> Assist["Assistance route"]
    Assist -- "Records the caller may read" --> Reads
    Assist --> Rules["Deterministic rules"]
    Assist -. "Optional, validated" .-> Model["Model server on the host"]
    Reads --> DB[("PostgreSQL")]
    Files["Built portal in memory"] --> Browser
```

The portal and the MCP server are clients of the HTTP API and contain no business rules. New reads have ports in the application layer and adapters next to the existing ones. Assistance is a pure application module: it owns facts, rules, the prompt and the validation of answers, and the infrastructure crate implements the one port that leaves the process. Writes still go through the command handler alone. No migration was needed. [Developer portal](developer-portal.md) · [Assistance](assistance.md) · [MCP server](mcp.md) · [Decisions 0023–0026](adr)

## Offline Azure planning

The API's authentication middleware inserts a verified actor into the request. The application owns team permissions, planning and approval decisions. The domain validates address ranges and naming rules. SQLx persists plans and approvals through a transaction port using the same stream lock as workload commands. The store reads immutable events and durable worker receipts. It leaves the projection and worker unchanged.

The operator configures the compiled workload template and environment targets at API startup. The API derives exact parameter bytes, stores their digest, and exposes revision-bound evidence through authenticated HTTP routes. Bicep runs through the separate validation script. Provider deployment remains a future adapter and authorization boundary. [Plan and approval flow](azure-planning.md) · [Authentication flow](azure-identity.md) · [Landing zone and networking diagrams](azure-landing-zones.md)
