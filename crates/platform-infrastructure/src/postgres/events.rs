use std::time::Instant;

use platform_application::{
    CatalogEntry, CatalogError, CatalogQuery, CatalogReader, Claim, Command, CommandTransaction,
    EventPageRequest, EventRecord, EventStore, Intent, ProjectedWorkload, WorkloadProjection,
};
use platform_domain::{Aggregate, Event, EventKind, Slug, Workload};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection, Postgres as Pg, Transaction};
use tracing::{Instrument, info_span};
use uuid::Uuid;

use super::Postgres;
use crate::telemetry::{TRACE_TARGET, metrics::Metrics, trace::TraceParent};

#[derive(FromRow)]
pub(super) struct EventRow {
    event_id: Uuid,
    stream_id: String,
    stream_version: i64,
    event_type: String,
    event_schema_version: i16,
    timestamp_unix_ms: i64,
    command_id: Uuid,
    correlation_id: Uuid,
    payload: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RegistrationPayload {
    owner: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestPayload {
    owner: String,
    environment: String,
}

impl EventRow {
    /// The keyset cursor of this row.
    pub(super) fn position(&self) -> (String, i64) {
        (self.stream_id.clone(), self.stream_version)
    }

    pub(super) fn decode(self) -> Result<EventRecord, CatalogError> {
        let kind = EventKind::decode(&self.event_type, self.event_schema_version)
            .map_err(CatalogError::storage)?;
        let event = match kind {
            EventKind::Registered => {
                let RegistrationPayload { owner } =
                    serde_json::from_value(self.payload).map_err(CatalogError::storage)?;
                Event::Registered {
                    owner: Slug::parse(owner).map_err(CatalogError::storage)?,
                }
            }
            EventKind::ManifestSubmitted | EventKind::ManifestUpdated => {
                let ManifestPayload { owner, environment } =
                    serde_json::from_value(self.payload).map_err(CatalogError::storage)?;
                let owner = Slug::parse(owner).map_err(CatalogError::storage)?;
                let environment = environment.parse().map_err(CatalogError::storage)?;
                if kind == EventKind::ManifestSubmitted {
                    Event::ManifestSubmitted { owner, environment }
                } else {
                    Event::ManifestUpdated { owner, environment }
                }
            }
        };
        Ok(EventRecord {
            event_id: self.event_id,
            stream_id: Slug::parse(self.stream_id).map_err(CatalogError::storage)?,
            stream_version: self.stream_version,
            timestamp_unix_ms: self.timestamp_unix_ms,
            command_id: self.command_id,
            correlation_id: self.correlation_id,
            event,
        })
    }
}

fn request(command: &Command) -> Value {
    let (intent, manifest, expected_version) = match &command.intent {
        Intent::Register(workload) => {
            return json!({"request_version": 1, "intent": "register",
                          "name": workload.name.as_str(), "owner": workload.owner.as_str()});
        }
        Intent::Submit(manifest) => ("submit", manifest, 0),
        Intent::Update {
            manifest,
            expected_version,
        } => ("update", manifest, *expected_version),
    };
    json!({"request_version": 1, "intent": intent, "expected_version": expected_version,
           "name": manifest.workload.name.as_str(), "owner": manifest.workload.owner.as_str(),
           "environment": manifest.environment.as_str()})
}

async fn project(
    connection: &mut PgConnection,
    name: &Slug,
    state: &Aggregate,
) -> Result<(), CatalogError> {
    sqlx::query(
        "INSERT INTO workload_projection (name, owner, environment, stream_version) VALUES ($1, $2, $3, $4)
         ON CONFLICT (name) DO UPDATE SET owner = EXCLUDED.owner, environment = EXCLUDED.environment,
                                          stream_version = EXCLUDED.stream_version",
    )
    .bind(name.as_str())
    .bind(state.owner().as_str())
    .bind(state.environment().map(|environment| environment.as_str()))
    .bind(state.version())
    .execute(connection)
    .await
    .map_err(CatalogError::storage)?;
    Ok(())
}

pub struct PostgresCommand {
    tx: Transaction<'static, Pg>,
    metrics: Metrics,
}

pub(super) async fn lock_stream(
    connection: &mut PgConnection,
    name: &Slug,
) -> Result<(), sqlx::Error> {
    // A per-stream lock covers existing streams and first writes. Collisions only add contention.
    sqlx::query("SELECT pg_advisory_xact_lock(742081301, hashtext($1))")
        .bind(name.as_str())
        .execute(connection)
        .await?;
    Ok(())
}

impl EventStore for Postgres {
    type Transaction = PostgresCommand;

    async fn begin(&self) -> Result<Self::Transaction, CatalogError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL READ COMMITTED")
            .await
            .map_err(CatalogError::storage)?;
        sqlx::query("LOCK TABLE workload_events IN ROW EXCLUSIVE MODE")
            .execute(&mut *tx)
            .await
            .map_err(CatalogError::storage)?;
        Ok(PostgresCommand {
            tx,
            metrics: self.metrics.clone(),
        })
    }
}

impl CommandTransaction for PostgresCommand {
    async fn claim(&mut self, command: &Command) -> Result<Claim, CatalogError> {
        let event_id = Uuid::new_v4();
        let request = request(command);
        let command_id = command.identity.command_id;
        let inserted = sqlx::query(
            "INSERT INTO workload_command_receipts (command_id, request, event_id) VALUES ($1, $2, $3)
             ON CONFLICT (command_id) DO NOTHING",
        )
        .bind(command_id)
        .bind(&request)
        .bind(event_id)
        .execute(&mut *self.tx)
        .await
        .map_err(CatalogError::storage)?;
        if inserted.rows_affected() == 1 {
            return Ok(Claim::New(event_id));
        }

        let (same_request, stored_event_id): (bool, Uuid) = sqlx::query_as(
            "SELECT request = $2, event_id FROM workload_command_receipts WHERE command_id = $1",
        )
        .bind(command_id)
        .bind(&request)
        .fetch_one(&mut *self.tx)
        .await
        .map_err(CatalogError::storage)?;
        if !same_request {
            return Err(CatalogError::CommandIdConflict);
        }
        let row: EventRow = sqlx::query_as("SELECT * FROM workload_events WHERE event_id = $1")
            .bind(stored_event_id)
            .fetch_one(&mut *self.tx)
            .await
            .map_err(CatalogError::storage)?;
        Ok(Claim::Replay(row.decode()?))
    }

    async fn load_stream(&mut self, name: &Slug) -> Result<Vec<EventRecord>, CatalogError> {
        lock_stream(&mut self.tx, name)
            .await
            .map_err(CatalogError::storage)?;
        sqlx::query_as::<_, EventRow>(
            "SELECT * FROM workload_events WHERE stream_id = $1 ORDER BY stream_version",
        )
        .bind(name.as_str())
        .fetch_all(&mut *self.tx)
        .await
        .map_err(CatalogError::storage)?
        .into_iter()
        .map(EventRow::decode)
        .collect()
    }

    async fn append_and_project(
        self,
        command: &Command,
        event_id: Uuid,
        event: Event,
        state: &Aggregate,
    ) -> Result<EventRecord, CatalogError> {
        let start = Instant::now();
        let metrics = self.metrics.clone();
        let kind = event.kind().as_str();
        let result = self
            .append(command, event_id, event, state)
            .instrument(info_span!(target: TRACE_TARGET, "event.persist", event_type = kind))
            .await;
        metrics.storage("event_append", start, result.is_ok());
        if result.is_ok() {
            metrics.event_appended(kind);
        }
        result
    }
}

impl PostgresCommand {
    /// Returns only after the event, projection, outbox message and receipt committed together.
    async fn append(
        mut self,
        command: &Command,
        event_id: Uuid,
        event: Event,
        state: &Aggregate,
    ) -> Result<EventRecord, CatalogError> {
        let kind = event.kind();
        let name = command.stream_id();
        let payload = match event.environment() {
            None => json!({"owner": event.owner().as_str()}),
            Some(environment) => {
                json!({"owner": event.owner().as_str(), "environment": environment.as_str()})
            }
        };
        let (timestamp_unix_ms,): (i64,) = sqlx::query_as(
            "INSERT INTO workload_events (event_id, stream_id, stream_version, event_type, event_schema_version,
                                         command_id, correlation_id, payload)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING timestamp_unix_ms",
        )
        .bind(event_id)
        .bind(name.as_str())
        .bind(state.version())
        .bind(kind.as_str())
        .bind(EventKind::SCHEMA_VERSION)
        .bind(command.identity.command_id)
        .bind(command.identity.correlation_id)
        .bind(payload)
        .fetch_one(&mut *self.tx)
        .await
        .map_err(CatalogError::storage)?;
        project(&mut self.tx, name, state)
            .instrument(info_span!(target: TRACE_TARGET, "projection.update"))
            .await?;
        if event.environment().is_some() {
            self.enqueue(event_id)
                .instrument(
                    info_span!(target: TRACE_TARGET, "outbox.enqueue", otel.kind = "producer"),
                )
                .await?;
        }
        self.tx
            .commit()
            .instrument(info_span!(target: TRACE_TARGET, "transaction.commit"))
            .await
            .map_err(CatalogError::storage)?;
        Ok(EventRecord {
            event_id,
            stream_id: name.clone(),
            stream_version: state.version(),
            timestamp_unix_ms,
            command_id: command.identity.command_id,
            correlation_id: command.identity.correlation_id,
            event,
        })
    }

    /// Stores the producer span position, so a later attempt can continue this trace.
    async fn enqueue(&mut self, event_id: Uuid) -> Result<(), CatalogError> {
        sqlx::query(
            "INSERT INTO execution_outbox (source_event_id, message_type, schema_version, traceparent)
             VALUES ($1, $2, $3, $4)",
        )
        .bind(event_id)
        .bind(platform_application::execution::RECONCILE_WORKLOAD)
        .bind(platform_application::execution::HANDLER_VERSION)
        .bind(TraceParent::current().map(|parent| parent.to_header()))
        .execute(&mut *self.tx)
        .await
        .map_err(CatalogError::storage)?;
        Ok(())
    }
}

fn projected(
    name: Slug,
    owner: String,
    environment: Option<String>,
    stream_version: i64,
) -> Result<ProjectedWorkload, CatalogError> {
    Ok(ProjectedWorkload {
        workload: Workload {
            name,
            owner: Slug::parse(owner).map_err(CatalogError::storage)?,
        },
        environment: environment
            .map(|value| value.parse())
            .transpose()
            .map_err(CatalogError::storage)?,
        stream_version,
    })
}

#[derive(FromRow)]
struct CatalogRow {
    name: String,
    owner: String,
    environment: Option<String>,
    stream_version: i64,
    state: String,
    desired_version: Option<i64>,
}

impl CatalogReader for Postgres {
    async fn catalog(&self, query: CatalogQuery<'_>) -> Result<Vec<CatalogEntry>, CatalogError> {
        let rows = sqlx::query_as::<_, CatalogRow>(
            "SELECT w.name, w.owner, w.environment, w.stream_version,
                 COALESCE(j.state, CASE WHEN o.message_id IS NULL THEN 'no_execution' ELSE 'accepted' END) AS state,
                 d.stream_version AS desired_version
             FROM workload_projection w
             LEFT JOIN workload_events e ON e.stream_id = w.name AND e.stream_version = w.stream_version
             LEFT JOIN execution_outbox o ON o.source_event_id = e.event_id
             LEFT JOIN execution_jobs j ON j.job_id = o.message_id
             LEFT JOIN workload_desired_state d ON d.stream_id = w.name
             WHERE w.name > $1 AND ($2::text[] IS NULL OR w.owner = ANY($2))
               AND ($3::text IS NULL OR w.owner = $3) AND ($4::text IS NULL OR w.environment = $4)
             ORDER BY w.name LIMIT $5",
        )
        .bind(query.after.map_or("", Slug::as_str))
        .bind(query.teams)
        .bind(query.owner.map(Slug::as_str))
        .bind(query.environment.map(|environment| environment.as_str()))
        .bind(query.size.with_lookahead())
        .fetch_all(&self.pool)
        .await
        .map_err(CatalogError::storage)?;
        rows.into_iter()
            .map(|row| {
                let name = Slug::parse(row.name).map_err(CatalogError::storage)?;
                Ok(CatalogEntry {
                    projected: projected(name, row.owner, row.environment, row.stream_version)?,
                    execution_state: row.state,
                    desired_version: row.desired_version,
                })
            })
            .collect()
    }
}

impl WorkloadProjection for Postgres {
    async fn find(&self, name: &Slug) -> Result<Option<ProjectedWorkload>, CatalogError> {
        let row: Option<(String, Option<String>, i64)> = sqlx::query_as(
            "SELECT owner, environment, stream_version FROM workload_projection WHERE name = $1",
        )
        .bind(name.as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(CatalogError::storage)?;
        row.map(|(owner, environment, stream_version)| {
            projected(name.clone(), owner, environment, stream_version)
        })
        .transpose()
    }

    async fn event_history(
        &self,
        name: &Slug,
        page: EventPageRequest,
    ) -> Result<Vec<EventRecord>, CatalogError> {
        sqlx::query_as::<_, EventRow>(
            "SELECT * FROM workload_events WHERE stream_id = $1 AND stream_version > $2 ORDER BY stream_version LIMIT $3",
        )
        .bind(name.as_str())
        .bind(page.after_version())
        .bind(i64::from(page.limit()) + 1)
        .fetch_all(&self.pool)
        .await
        .map_err(CatalogError::storage)?
        .into_iter()
        .map(EventRow::decode)
        .collect()
    }
}

impl Postgres {
    pub async fn rebuild_projection(&self) -> Result<u64, CatalogError> {
        let mut tx = self.pool.begin().await.map_err(CatalogError::storage)?;
        // Serialize rebuilds and exclude appends for the entire replacement. Readers keep their MVCC view.
        sqlx::query("LOCK TABLE workload_events IN SHARE ROW EXCLUSIVE MODE")
            .execute(&mut *tx)
            .await
            .map_err(CatalogError::storage)?;
        sqlx::query("DELETE FROM workload_projection")
            .execute(&mut *tx)
            .await
            .map_err(CatalogError::storage)?;

        let mut current: Option<(Slug, Aggregate)> = None;
        let mut count = 0;
        loop {
            let (after_name, after_version) = current
                .as_ref()
                .map_or(("", 0), |(name, state)| (name.as_str(), state.version()));
            let rows = sqlx::query_as::<_, EventRow>(
                "SELECT * FROM workload_events WHERE (stream_id, stream_version) > ($1, $2)
                 ORDER BY stream_id, stream_version LIMIT 256",
            )
            .bind(after_name)
            .bind(after_version)
            .fetch_all(&mut *tx)
            .await
            .map_err(CatalogError::storage)?;
            if rows.is_empty() {
                break;
            }
            for row in rows {
                let record = row.decode()?;
                if let Some((name, state)) = &current
                    && *name != record.stream_id
                {
                    project(&mut tx, name, state).await?;
                    count += 1;
                    current = None;
                }
                let state = Aggregate::apply(
                    current.as_ref().map(|(_, state)| state),
                    record.stream_version,
                    &record.event,
                )
                .map_err(CatalogError::storage)?;
                current = Some((record.stream_id, state));
            }
        }
        if let Some((name, state)) = current {
            project(&mut tx, &name, &state).await?;
            count += 1;
        }
        tx.commit().await.map_err(CatalogError::storage)?;
        Ok(count)
    }
}
