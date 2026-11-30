# Rust for C# and .NET developers

| Concept | In this workspace | C# comparison |
| --- | --- | --- |
| Workspace and crates | Cargo builds five packages with a single lockfile. Each crate exports selected types and functions through `pub`. | A solution with project references and explicitly public types. |
| Event enums and pattern matching | `Event` is a closed enum. Each variant carries its own typed fields. Matching across all variants makes the compiler flag incomplete dispatch when a variant is added. | A closed hierarchy of record types used with a pattern-matching `switch`, with exhaustiveness enforced by the compiler. |
| Traits and dependency injection | `EventStore`, `CommandTransaction` and `WorkloadProjection` express the application ports. `WorkloadCommands<Postgres>` and `WorkloadQueries<Postgres>` receive the concrete adapter at startup through generics. | Interfaces provided through constructor injection. This composition resolves the concrete implementation at compile time. |
| Repository responsibilities | The event port exposes a transaction-scoped write operation, including receipt claim and stream reload. The query port retrieves stored read state and ordered history. | Separate command and query repositories backed by the same database. A .NET command could hold a scoped unit of work and a query could use a separate read context. |
| `Result` and `Option` | `Option<Aggregate>` distinguishes an absent stream. `Result<T, CatalogError>` distinguishes expected failures such as stale version. `?` propagates the error for HTTP mapping. | Explicit result and optional types carry business errors like a typed ASP.NET Core result mapper. |
| Ownership and borrowing | `Slug::parse(String)` consumes the input, retaining the allocation on success. `Slug::as_str()` borrows that text. `load_stream` borrows a transaction mutably while SQLx queries run. | Think of a read-only span for the borrowed string and a scoped exclusive unit of work for the mutable transaction. Rust checks both lifetimes. |
| Aggregate immutability | `Aggregate::apply` borrows the previous state and returns a new aggregate. Reconstructing folds over the exact same transition function. | An immutable record with a pure `Apply` method. The service can test transitions without persistence or HTTP. |
| Async execution | Tokio polls Axum and SQLx futures. Port futures are `Send`, allowing Tokio to move them across scheduler threads. `Arc` shares app state and pool clones refer to the same connection pool. | Axum handlers resemble minimal APIs. Futures progress when polled, and borrowed values must remain valid across `.await`. |
| Serialization | The HTTP layer parses YAML and builds the JSON DTO. The SQLx adapter encodes versioned JSONB payloads and validates them on read. Domain enum variants carry `Slug` and `Environment`. | Explicit DTO/domain mapping and a discriminator stored separately from a `System.Text.Json` payload. The domain can evolve independently of wire conventions. |
| Transaction lifetimes | A pooled SQLx transaction owns its checked-out connection. `append_and_project` consumes the transaction, committing exactly once. An early return drops it and SQLx initiates rollback. | An `await using` transaction scope whose commit ends further access to the unit of work. Rust makes reuse after consuming commit a compile-time error. |

The application handler claims the receipt first so an accepted retry can return its original event even after newer versions exist. For new intent the handler folds the domain events, checks the expected version and passes the next state to the PostgreSQL adapter. The projection joins the event and receipt in the same commit. This gives immediate reads and makes write cost grow with a workload's event history. [HTTP command](../crates/platform-api/src/intent.rs) · [Application handler](../crates/platform-application/src/commands.rs) · [Domain events](../crates/platform-domain/src/intent.rs) · [PostgreSQL adapter](../crates/platform-infrastructure/src/postgres/events.rs)

## Background execution

| Rust in the worker | Corresponding .NET design |
| --- | --- |
| A Tokio interval drives the poll loop. A `JoinSet` owns at most the configured number of active tasks. | A `BackgroundService` with a `PeriodicTimer` and a bounded collection of tracked tasks. |
| `tokio::select!` waits on task futures and shutdown. The worker stops polling, allows a bounded drain, and aborts remaining tasks. | A hosted-service cancellation token stops the producer, followed by a bounded `Task.WhenAll` for work already started. In both cases the durable lease handles a process crash. |
| `ExecutionStore` and `ExecutionHandler` return `Send` futures. A task owns its `ClaimedJob` and a clone of the pooled adapter. `Send` permits moving a future across threads and `Sync` permits sharing references safely. | Interfaces express the store and handler contract. Task closures capture a scoped work item and thread-safe dependencies. Rust checks the allowed sharing and borrowing at compile time. |
| `JobState` and `Failure` enums encode transitions and bounded failure classes. `Result<DesiredSpec, Failure>` makes classification explicit. | A job state model with explicit transition functions and a discriminated result mapped to retryable or terminal outcomes. |
| SQLx transactions own a pool connection until commit or rollback. The claim commits before the handler runs. Finalization acquires a fresh transaction and verifies its lease. | A short database unit of work per claim and per acknowledgement, with a separate asynchronous operation between them. |
| `RetryPolicy` is deterministic arithmetic. SQL persists the attempt budget and due time. The job ID is a unique receipt key and the desired-state update checks stream version. | A retry delay strategy paired with a durable scheduler and database idempotency constraints. An in-memory retry library alone would lose this scheduling state across process restarts. |

Follow the worker's poll, heartbeat and shutdown paths, then read how the adapter verifies ownership after acquiring the job lock. The bounded lease provides the recovery boundary when task cancellation or process termination prevents acknowledgement. [Worker source](../crates/platform-worker/src/main.rs) · [Application execution contract](../crates/platform-application/src/execution.rs) · [Database adapter](../crates/platform-infrastructure/src/postgres/execution.rs)

## Authentication and offline infrastructure planning

| Rust in Phase 4 | Corresponding .NET design |
| --- | --- |
| Axum middleware verifies a bearer token, then inserts `Actor` into request extensions. Handlers extract it with `Extension<Actor>`. | An ASP.NET Core authentication handler creates a `ClaimsPrincipal` available to endpoints and authorization handlers. |
| `Validation` configures the signing algorithm, issuer, audience and lifetime. The verifier checks tenant, authorized client, scope or app roles and principal ID. | Configure `AddJwtBearer` with trusted keys and `TokenValidationParameters`, then validate API-specific claims before trusting the identity. |
| `Principal::allows` checks explicit permissions and resource owner membership. The workload command also checks the owner while holding the stream lock. | Use resource-based authorization with `IAuthorizationService` and recheck mutable write predicates inside the database transaction. A caller's selected owner field supplies input only. |
| `Targets` uses typed UUIDs and a closed region enum. `Cidr` parses a canonical private IPv4 range. Serde rejects unknown configuration fields. | Bind typed options with strict `System.Text.Json` handling and validate them on startup. |
| `Planner` serializes a versioned structure and stable parameter keys. SHA-256 hashes the exact UTF-8 bytes. `PlanError` maps typed failures into fixed HTTP envelopes. | Serialize a defined DTO deterministically, hash with `SHA256.HashData`, and map an explicit result type to API status. Ordinary pretty-printing changes the bytes. |
| `PlanningStore` and `PlanningTransaction` describe application-side storage operations. Consuming `commit(self)` ends the SQLx unit of work. | Store and unit-of-work interfaces back a short transaction. Check expiry and mark consumption together, then let the transaction scope close. |
| Bicep tooling runs outside the API. An Azure provider adapter would own Azure credential exchange, calls and reconciliation. | Use an explicit control-plane client behind an application interface. SQL transaction atomicity covers local evidence only. |

Start with [the Axum middleware](../crates/platform-api/src/auth.rs), then follow [artifact construction](../crates/platform-application/src/planning/artifact.rs) and the [approval transaction](../crates/platform-infrastructure/src/postgres/planning.rs). The [fixture tests](../crates/platform-api/tests/phase4_auth.rs) and [PostgreSQL concurrency tests](../crates/platform-api/tests/postgres/planning.rs) exercise each layer.

## Governance, evidence and money

| Rust in Phase 5 | Corresponding .NET design |
| --- | --- |
| `Outcome`, `Rule` and `ExceptionStatus` are closed enums. `Rule::exemptable` matches every variant, so a new rule does not compile until someone decides whether it can be waived. | A closed record hierarchy with a `switch` expression. C# reports a missing enum case as a warning at most. |
| `Amount(i64)` has a private field. Values come from `FromStr`, checked arithmetic or `from_micros`, and there is no conversion from `f64`. | A `readonly record struct` around `long` or `decimal` with a parsing factory. `decimal` is exact too, but its scale must be validated separately. |
| `split` computes shares in `i128`, then hands out the remaining units in a fixed order. The test asserts the parts and their sum, including `i64::MAX`. | `Int128` or `BigInteger` for intermediate values and an explicit remainder rule. `Math.Round` on each share would lose units. |
| `checked_add` returns `Result`, and `try_fold` stops at the first overflow. | `checked` arithmetic throws `OverflowException`. |
| `BTreeMap` iterates in key order. Digests and allocation depend on it. | `SortedDictionary` or an explicit `OrderBy`. `Dictionary` has no order contract. |
| `ExceptionLifecycle::permits(decision, now)` is a pure function. The service passes database time. | A domain method taking a `DateTimeOffset`. Reading `TimeProvider` inside it would use the application clock. |
| `#[serde(deny_unknown_fields)]` and string amounts define the import contract. An absent optional field is skipped when serializing, which keeps `azure-plan/v1` digests stable. | `JsonUnmappedMemberHandling.Disallow`, string properties for money and `JsonIgnoreCondition.WhenWritingNull`. |
| `PlanError` and `FinOpsFailure` are enums mapped once to HTTP codes or CLI text. | A result type with a closed error union and one mapper, instead of exceptions for expected outcomes. |
| `GovernanceTransaction` extends `PlanningTransaction`. A use case borrows `&mut tx` for every read and write, and `commit(self)` consumes it. | One `DbContext` transaction passed through the use case. The compiler does not prevent use after commit there. |
| `Evidence::seal` is the only constructor of a new record and derives the source class from `EvidenceKind`. | A factory with an internal constructor. A public setter would let callers choose the class. |
| `Caller<'a>` borrows the verified principal and adds the correlation ID. It is `Copy` and cannot outlive the request. | A scoped `ICurrentUser` service. Passing it explicitly keeps application methods testable without a container. |
| Parsers return `Node::Unresolved` instead of an error. Rules match on it explicitly, so an unknown value cannot fall through to compliant. | A discriminated result with an explicit unknown case. A nullable value often collapses unknown and missing. |

Read [the domain rules](../crates/platform-domain/src/governance.rs) and [money](../crates/platform-domain/src/finops.rs) first. Follow `Planning::approve` in [planning.rs](../crates/platform-application/src/planning.rs) into `Governor::clear` in [governance.rs](../crates/platform-application/src/governance.rs), and then the conditional update in the [PostgreSQL adapter](../crates/platform-infrastructure/src/postgres/planning.rs). The [transaction tests](../crates/platform-api/tests/postgres/governance.rs) show the race between a revocation and a consumption.

The advisory locks correspond to `sp_getapplock` with transaction ownership in SQL Server. Entity Framework's optimistic concurrency tokens protect a single row. Here several tables must agree, so a lock per workload orders the decisions.

## Observability and recovery

| Rust in Phase 6 | Corresponding .NET design |
| --- | --- |
| A `tracing` span is created by a macro and entered by a guard or by `.instrument(span)` on a future. `tracing-opentelemetry` turns it into an OpenTelemetry span. | `ActivitySource.StartActivity` creates an `Activity`, which the OpenTelemetry SDK exports directly. .NET has the API in the base library, and Rust composes it from crates. |
| `Span::current()` belongs to the task that is being polled. `.instrument` enters the span at each poll and leaves it at each suspension, so the span follows the future and not the thread. | `Activity.Current` flows through `AsyncLocal` automatically. In Rust a spawned task does not inherit the span, so the worker instruments each spawned attempt explicitly. |
| `tracing_subscriber::registry()` composes layers. The JSON layer and the trace layer have separate filters, so instrumenting more does not change the logs. | `ILogger` providers and OpenTelemetry are configured separately on the host builder, with category filters for each provider. |
| `TraceParent::parse` is a small strict parser, and `continue_in` sets the parent before the span is entered. | `ActivityContext.TryParse` and `DistributedContextPropagator`. ASP.NET Core reads the header and baggage by default, so ignoring baggage needs configuration. |
| `Origin` is an enum with the three possible relations of an attempt to its request. `attempt_span` matches all of them. | `ActivityLink` and an explicit parent passed to `StartActivity`. A closed record hierarchy would model the cases. |
| `Counter<u64>` and `Histogram<f64>` are cheap handles in an `Arc`. Label values have the type `&'static str`, so a request value does not compile as a label. | `Meter.CreateCounter` and `CreateHistogram`. Tags are `object`, so boundedness depends on review. |
| Observable gauges read the latest state sample in a callback. The sampler is one task that awaits each sample before the next. | `CreateObservableGauge` with a `BackgroundService` and `PeriodicTimer` that fill a cached value. |
| `RequestGuard` records in `Drop`, so a cancelled or panicking request is still counted once. | `try`/`finally` in middleware. Cancellation arrives as an exception there, and in Rust as the future being dropped without running more code. |
| The worker aborts or drains a `JoinSet`. `InFlight` decrements in `Drop` on every path. | `Task.WhenAny` with a `CancellationTokenSource` and `finally` blocks. |
| The batch processor has a bounded queue and drops when it is full. `Telemetry::shutdown` flushes on its own thread and gives up at a deadline. | `BatchExportProcessor` with `maxQueueSize` and `TracerProvider.Shutdown(timeout)`. |
| `PgPool::size` and `num_idle` are read when metrics are collected. | Npgsql publishes pool counters through its own `Meter`. |
| Failed exports never reach callers, because `Metrics` methods return `()`. | Instruments return `void` too. Exporter failures surface through the SDK event source. |
| Only the infrastructure crate depends on OpenTelemetry, which `check-boundaries.ps1` enforces. | Domain projects reference no OpenTelemetry package, enforced by an architecture test. |
| `RecoveryReport::parse` denies unknown fields and then checks facts against each other. | A strict `System.Text.Json` contract followed by a validator such as FluentValidation. |

Read [trace.rs](../crates/platform-infrastructure/src/telemetry/trace.rs) first, then `try_settle` and `settle` in [execution.rs](../crates/platform-infrastructure/src/postgres/execution.rs). The outer function learns the result only after the inner one committed, which is why the counter cannot run early. [metrics.rs](../crates/platform-infrastructure/src/telemetry/metrics.rs) shows the label rules, and [telemetry.rs](../crates/platform-infrastructure/src/telemetry.rs) the exporter lifecycle.

The trade-off against .NET is explicitness. Rust makes the span parent, the label type and the shutdown deadline visible in code, and costs more code to connect crates with independent release cycles.
