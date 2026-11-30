use std::time::Instant;

use sqlx::{ConnectOptions, PgPool, migrate::Migrator, postgres::PgPoolOptions};

use crate::{config::DatabaseConfig, telemetry::metrics::Metrics};

pub static MIGRATOR: Migrator = sqlx::migrate!("../../migrations");

mod events;
mod evidence;
mod execution;
mod execution_queries;
mod finops;
mod governance;
mod integrity;
mod operations;
mod planning;
pub use events::PostgresCommand;
pub use operations::{
    Operation, OperationOutcome, OperationTotal, ProjectionSweep, SWEEP_STREAMS, StateSample,
};

#[derive(Clone)]
pub struct Postgres {
    pool: PgPool,
    metrics: Metrics,
}

impl Postgres {
    pub fn new(pool: PgPool) -> Self {
        Self {
            pool,
            metrics: Metrics::disabled(),
        }
    }

    /// Instruments every operation that runs through the returned handle and its clones.
    pub fn with_metrics(self, metrics: &Metrics) -> Self {
        metrics.observe_pool(self.pool.clone());
        Self {
            metrics: metrics.clone(),
            ..self
        }
    }

    pub fn metrics(&self) -> &Metrics {
        &self.metrics
    }

    pub async fn connect(config: &DatabaseConfig) -> Result<Self, sqlx::Error> {
        let pool = PgPoolOptions::new()
            .max_connections(config.max_connections)
            .acquire_timeout(config.acquire_timeout)
            .connect_with(config.options.clone().disable_statement_logging())
            .await?;
        Ok(Self::new(pool))
    }

    pub async fn migrate(&self) -> Result<(), sqlx::migrate::MigrateError> {
        MIGRATOR.run(&self.pool).await
    }

    pub async fn ping(&self) -> Result<(), sqlx::Error> {
        let start = Instant::now();
        let result = sqlx::query("SELECT 1").execute(&self.pool).await;
        self.metrics.storage("ping", start, result.is_ok());
        result.map(|_| ())
    }

    pub async fn close(&self) {
        self.pool.close().await;
    }
}
