use std::future::Future;

use platform_domain::{Environment, Manifest, Slug, Workload};

use crate::{CatalogError, EventRecord, execution::queries::PageSize, workload_name};

pub struct ProjectedWorkload {
    pub workload: Workload,
    pub environment: Option<Environment>,
    pub stream_version: i64,
}

#[derive(Clone, Copy)]
pub struct EventPageRequest {
    after_version: i64,
    limit: u16,
}

impl EventPageRequest {
    pub fn new(after_version: i64, limit: u16) -> Result<Self, CatalogError> {
        if after_version < 0 || !(1..=50).contains(&limit) {
            return Err(CatalogError::InvalidPage);
        }
        Ok(Self {
            after_version,
            limit,
        })
    }

    pub fn after_version(self) -> i64 {
        self.after_version
    }

    pub fn limit(self) -> u16 {
        self.limit
    }
}

pub struct EventPage {
    pub events: Vec<EventRecord>,
    pub next_after_version: Option<i64>,
}

/// One bounded catalog page in name order. `teams` limits rows to their current owner and `None` is
/// reserved for the trusted local caller.
pub struct CatalogQuery<'a> {
    pub teams: Option<&'a [String]>,
    pub owner: Option<&'a Slug>,
    pub environment: Option<Environment>,
    pub after: Option<&'a Slug>,
    pub size: PageSize,
}

/// The read model of one workload with the state of its latest intent.
pub struct CatalogEntry {
    pub projected: ProjectedWorkload,
    pub execution_state: String,
    pub desired_version: Option<i64>,
}

pub trait CatalogReader: Send + Sync {
    /// Returns one row more than the page size when another page exists.
    fn catalog(
        &self,
        query: CatalogQuery<'_>,
    ) -> impl Future<Output = Result<Vec<CatalogEntry>, CatalogError>> + Send;
}

pub trait WorkloadProjection: Send + Sync {
    fn find(
        &self,
        name: &Slug,
    ) -> impl Future<Output = Result<Option<ProjectedWorkload>, CatalogError>> + Send;

    fn event_history(
        &self,
        name: &Slug,
        page: EventPageRequest,
    ) -> impl Future<Output = Result<Vec<EventRecord>, CatalogError>> + Send;
}

pub struct WorkloadQueries<P> {
    projection: P,
}

impl<P: WorkloadProjection> WorkloadQueries<P> {
    pub fn new(projection: P) -> Self {
        Self { projection }
    }

    pub async fn get(&self, name: String) -> Result<Workload, CatalogError> {
        Ok(self.find(&workload_name(name)?).await?.workload)
    }

    pub async fn manifest(&self, name: String) -> Result<(Manifest, i64), CatalogError> {
        let projected = self.find(&workload_name(name)?).await?;
        let environment = projected
            .environment
            .ok_or(CatalogError::ManifestNotFound)?;
        Ok((
            Manifest {
                workload: projected.workload,
                environment,
            },
            projected.stream_version,
        ))
    }

    pub async fn history(
        &self,
        name: String,
        page: EventPageRequest,
    ) -> Result<EventPage, CatalogError> {
        let name = workload_name(name)?;
        self.find(&name).await?;
        let mut events = self.projection.event_history(&name, page).await?;
        let limit = usize::from(page.limit());
        let next_after_version = (events.len() > limit).then(|| events[limit - 1].stream_version);
        events.truncate(limit);
        Ok(EventPage {
            events,
            next_after_version,
        })
    }

    async fn find(&self, name: &Slug) -> Result<ProjectedWorkload, CatalogError> {
        self.projection
            .find(name)
            .await?
            .ok_or(CatalogError::NotFound)
    }
}
