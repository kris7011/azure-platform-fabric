use std::future::Future;

use platform_domain::{Slug, Workload};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CatalogError {
    #[error("invalid workload name")]
    InvalidName,
    #[error("invalid workload owner")]
    InvalidOwner,
    #[error("workload already exists")]
    Conflict,
    #[error("workload not found")]
    NotFound,
    #[error("catalog storage failed")]
    Storage(#[source] Box<dyn std::error::Error + Send + Sync>),
}

pub trait WorkloadRepository: Send + Sync {
    fn insert(&self, workload: &Workload) -> impl Future<Output = Result<(), CatalogError>> + Send;

    fn find(
        &self,
        name: &Slug,
    ) -> impl Future<Output = Result<Option<Workload>, CatalogError>> + Send;
}

pub struct WorkloadCatalog<R> {
    repository: R,
}

impl<R: WorkloadRepository> WorkloadCatalog<R> {
    pub fn new(repository: R) -> Self {
        Self { repository }
    }

    pub async fn register(&self, name: String, owner: String) -> Result<Workload, CatalogError> {
        let workload = Workload {
            name: Slug::parse(name).map_err(|_| CatalogError::InvalidName)?,
            owner: Slug::parse(owner).map_err(|_| CatalogError::InvalidOwner)?,
        };
        self.repository.insert(&workload).await?;
        Ok(workload)
    }

    pub async fn get(&self, name: String) -> Result<Workload, CatalogError> {
        let name = Slug::parse(name).map_err(|_| CatalogError::InvalidName)?;
        self.repository
            .find(&name)
            .await?
            .ok_or(CatalogError::NotFound)
    }
}
