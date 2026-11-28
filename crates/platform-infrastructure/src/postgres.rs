use platform_application::{CatalogError, WorkloadRepository};
use platform_domain::{Slug, Workload};
use sqlx::{ConnectOptions, PgPool, migrate::Migrator, postgres::PgPoolOptions};

use crate::config::ApiConfig;

pub static MIGRATOR: Migrator = sqlx::migrate!("../../migrations");

#[derive(Clone)]
pub struct Postgres {
    pool: PgPool,
}

impl Postgres {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn connect(config: &ApiConfig) -> Result<Self, sqlx::Error> {
        let pool = PgPoolOptions::new()
            .max_connections(config.max_connections)
            .acquire_timeout(config.acquire_timeout)
            .connect_with(config.database.clone().disable_statement_logging())
            .await?;
        Ok(Self::new(pool))
    }

    pub async fn migrate(&self) -> Result<(), sqlx::migrate::MigrateError> {
        MIGRATOR.run(&self.pool).await
    }

    pub async fn ping(&self) -> Result<(), sqlx::Error> {
        sqlx::query("SELECT 1").execute(&self.pool).await?;
        Ok(())
    }

    pub async fn close(&self) {
        self.pool.close().await;
    }
}

fn storage_error(error: impl std::error::Error + Send + Sync + 'static) -> CatalogError {
    CatalogError::Storage(Box::new(error))
}

impl WorkloadRepository for Postgres {
    async fn insert(&self, workload: &Workload) -> Result<(), CatalogError> {
        let outcome = sqlx::query(
            "INSERT INTO workloads (name, owner) VALUES ($1, $2) ON CONFLICT (name) DO NOTHING",
        )
        .bind(workload.name.as_str())
        .bind(workload.owner.as_str())
        .execute(&self.pool)
        .await
        .map_err(storage_error)?;

        if outcome.rows_affected() == 0 {
            return Err(CatalogError::Conflict);
        }
        Ok(())
    }

    async fn find(&self, name: &Slug) -> Result<Option<Workload>, CatalogError> {
        let row: Option<(String,)> = sqlx::query_as("SELECT owner FROM workloads WHERE name = $1")
            .bind(name.as_str())
            .fetch_optional(&self.pool)
            .await
            .map_err(storage_error)?;

        row.map(|(owner,)| {
            Ok(Workload {
                name: name.clone(),
                owner: Slug::parse(owner).map_err(storage_error)?,
            })
        })
        .transpose()
    }
}
