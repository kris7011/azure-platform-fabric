pub mod access;
pub mod assistance;
mod commands;
pub mod compliance;
pub mod evidence;
pub mod execution;
pub mod finops;
pub mod governance;
pub mod planning;
mod queries;
pub mod recovery;

use platform_domain::Slug;
use thiserror::Error;

pub use commands::{
    Claim, Command, CommandIdentity, CommandOutcome, CommandTransaction, EventRecord, EventStore,
    Intent, WorkloadCommands,
};
pub use queries::{
    CatalogEntry, CatalogQuery, CatalogReader, EventPage, EventPageRequest, ProjectedWorkload,
    WorkloadProjection, WorkloadQueries,
};

#[derive(Debug, Error)]
pub enum CatalogError {
    #[error("invalid workload name")]
    InvalidName,
    #[error("invalid workload owner")]
    InvalidOwner,
    #[error("access denied")]
    Forbidden,
    #[error("manifest name does not match the target workload")]
    NameMismatch,
    #[error("workload already exists")]
    Conflict,
    #[error("workload not found")]
    NotFound,
    #[error("workload has no manifest")]
    ManifestNotFound,
    #[error("expected stream version must be positive")]
    InvalidExpectedVersion,
    #[error("stream version does not match the expected version")]
    StaleVersion,
    #[error("command ID is already bound to a different command")]
    CommandIdConflict,
    #[error("invalid history cursor or page size")]
    InvalidPage,
    #[error("catalog storage failed")]
    Storage(#[source] Box<dyn std::error::Error + Send + Sync>),
}

impl CatalogError {
    pub fn storage(error: impl std::error::Error + Send + Sync + 'static) -> Self {
        Self::Storage(Box::new(error))
    }
}

fn workload_name(value: String) -> Result<Slug, CatalogError> {
    Slug::parse(value).map_err(|_| CatalogError::InvalidName)
}
