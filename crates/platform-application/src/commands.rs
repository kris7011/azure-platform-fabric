use std::future::Future;

use platform_domain::{Aggregate, Event, EventError, Manifest, Slug, Workload};
use uuid::Uuid;

use crate::{CatalogError, workload_name};

#[derive(Clone, Copy)]
pub struct CommandIdentity {
    pub command_id: Uuid,
    pub correlation_id: Uuid,
}

pub enum Intent {
    Register(Workload),
    Submit(Manifest),
    Update {
        manifest: Manifest,
        expected_version: i64,
    },
}

pub struct Command {
    pub identity: CommandIdentity,
    pub intent: Intent,
}

impl Command {
    pub fn stream_id(&self) -> &Slug {
        match &self.intent {
            Intent::Register(workload) => &workload.name,
            Intent::Submit(manifest) | Intent::Update { manifest, .. } => &manifest.workload.name,
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct EventRecord {
    pub event_id: Uuid,
    pub stream_id: Slug,
    pub stream_version: i64,
    pub timestamp_unix_ms: i64,
    pub command_id: Uuid,
    pub correlation_id: Uuid,
    pub event: Event,
}

pub struct CommandOutcome {
    pub record: EventRecord,
    pub replayed: bool,
}

pub enum Claim {
    New(Uuid),
    Replay(EventRecord),
}

pub trait EventStore: Send + Sync {
    type Transaction: CommandTransaction;

    fn begin(&self) -> impl Future<Output = Result<Self::Transaction, CatalogError>> + Send;
}

/// A single transaction owns the receipt claim, stream lock, append and projection write.
pub trait CommandTransaction: Send + Sized {
    fn claim(
        &mut self,
        command: &Command,
    ) -> impl Future<Output = Result<Claim, CatalogError>> + Send;

    fn load_stream(
        &mut self,
        name: &Slug,
    ) -> impl Future<Output = Result<Vec<EventRecord>, CatalogError>> + Send;

    fn append_and_project(
        self,
        command: &Command,
        event_id: Uuid,
        event: Event,
        state: &Aggregate,
    ) -> impl Future<Output = Result<EventRecord, CatalogError>> + Send;
}

#[derive(Clone)]
pub struct WorkloadCommands<S> {
    store: S,
    permitted_owner: Option<Slug>,
}

impl<S: EventStore> WorkloadCommands<S> {
    pub fn new(store: S) -> Self {
        Self {
            store,
            permitted_owner: None,
        }
    }

    pub fn for_owner(&self, owner: Slug) -> Self
    where
        S: Clone,
    {
        Self {
            store: self.store.clone(),
            permitted_owner: Some(owner),
        }
    }

    pub async fn register(
        &self,
        name: String,
        owner: String,
        correlation_id: Uuid,
    ) -> Result<Workload, CatalogError> {
        let workload = Workload {
            name: workload_name(name)?,
            owner: Slug::parse(owner).map_err(|_| CatalogError::InvalidOwner)?,
        };
        self.execute(Command {
            identity: CommandIdentity {
                command_id: Uuid::new_v4(),
                correlation_id,
            },
            intent: Intent::Register(workload.clone()),
        })
        .await?;
        Ok(workload)
    }

    pub async fn submit(
        &self,
        manifest: Manifest,
        identity: CommandIdentity,
    ) -> Result<CommandOutcome, CatalogError> {
        self.execute(Command {
            identity,
            intent: Intent::Submit(manifest),
        })
        .await
    }

    pub async fn update(
        &self,
        name: String,
        manifest: Manifest,
        expected_version: i64,
        identity: CommandIdentity,
    ) -> Result<CommandOutcome, CatalogError> {
        if workload_name(name)? != manifest.workload.name {
            return Err(CatalogError::NameMismatch);
        }
        if expected_version < 1 {
            return Err(CatalogError::InvalidExpectedVersion);
        }
        self.execute(Command {
            identity,
            intent: Intent::Update {
                manifest,
                expected_version,
            },
        })
        .await
    }

    async fn execute(&self, command: Command) -> Result<CommandOutcome, CatalogError> {
        let permitted_owner = self.permitted_owner.as_ref();
        let requested_owner = match &command.intent {
            Intent::Register(workload) => &workload.owner,
            Intent::Submit(manifest) | Intent::Update { manifest, .. } => &manifest.workload.owner,
        };
        if permitted_owner.is_some_and(|owner| owner != requested_owner) {
            return Err(CatalogError::Forbidden);
        }
        let mut transaction = self.store.begin().await?;
        let claim = transaction.claim(&command).await?;
        let records = if permitted_owner.is_some() || matches!(claim, Claim::New(_)) {
            transaction.load_stream(command.stream_id()).await?
        } else {
            Vec::new()
        };
        if let (Some(owner), Some(last)) = (permitted_owner, records.last())
            && owner != last.event.owner()
        {
            return Err(CatalogError::Forbidden);
        }
        let event_id = match claim {
            Claim::Replay(record) => {
                return Ok(CommandOutcome {
                    record,
                    replayed: true,
                });
            }
            Claim::New(id) => id,
        };
        let prior = Aggregate::reconstruct(
            records
                .iter()
                .map(|record| (record.stream_version, &record.event)),
        )
        .map_err(CatalogError::storage)?;
        let event = decide(&command.intent, prior.as_ref())?;
        let version = prior
            .as_ref()
            .map_or(0, Aggregate::version)
            .checked_add(1)
            .ok_or_else(|| CatalogError::storage(EventError::NonSequentialVersion))?;
        let state =
            Aggregate::apply(prior.as_ref(), version, &event).map_err(CatalogError::storage)?;
        let record = transaction
            .append_and_project(&command, event_id, event, &state)
            .await?;
        Ok(CommandOutcome {
            record,
            replayed: false,
        })
    }
}

fn decide(intent: &Intent, prior: Option<&Aggregate>) -> Result<Event, CatalogError> {
    match intent {
        Intent::Register(workload) if prior.is_none() => Ok(Event::Registered {
            owner: workload.owner.clone(),
        }),
        Intent::Submit(manifest) if prior.is_none() => Ok(submitted(manifest)),
        Intent::Register(_) | Intent::Submit(_) => Err(CatalogError::Conflict),
        Intent::Update {
            manifest,
            expected_version,
        } => {
            let prior = prior.ok_or(CatalogError::NotFound)?;
            if prior.version() != *expected_version {
                return Err(CatalogError::StaleVersion);
            }
            Ok(if prior.environment().is_some() {
                Event::ManifestUpdated {
                    owner: manifest.workload.owner.clone(),
                    environment: manifest.environment,
                }
            } else {
                submitted(manifest)
            })
        }
    }
}

fn submitted(manifest: &Manifest) -> Event {
    Event::ManifestSubmitted {
        owner: manifest.workload.owner.clone(),
        environment: manifest.environment,
    }
}

#[cfg(test)]
mod tests {
    use platform_domain::{Environment, EventKind};

    use super::*;

    #[test]
    fn distinguishes_creation_attachment_and_replacement() {
        let workload = Workload {
            name: workload_name("example".into()).unwrap(),
            owner: workload_name("team".into()).unwrap(),
        };
        let manifest = Manifest {
            workload: workload.clone(),
            environment: Environment::Development,
        };
        let registered = decide(&Intent::Register(workload), None).unwrap();
        let legacy = Aggregate::apply(None, 1, &registered).unwrap();
        let submit = Intent::Submit(manifest.clone());
        assert_eq!(
            decide(&submit, None).unwrap().kind(),
            EventKind::ManifestSubmitted
        );
        assert!(matches!(
            decide(&submit, Some(&legacy)),
            Err(CatalogError::Conflict)
        ));
        let attach = Intent::Update {
            manifest: manifest.clone(),
            expected_version: 1,
        };
        assert!(matches!(decide(&attach, None), Err(CatalogError::NotFound)));
        let attached = decide(&attach, Some(&legacy)).unwrap();
        assert_eq!(attached.kind(), EventKind::ManifestSubmitted);
        let declared = Aggregate::apply(Some(&legacy), 2, &attached).unwrap();
        assert!(matches!(
            decide(&attach, Some(&declared)),
            Err(CatalogError::StaleVersion)
        ));
        let update = Intent::Update {
            manifest,
            expected_version: 2,
        };
        assert_eq!(
            decide(&update, Some(&declared)).unwrap().kind(),
            EventKind::ManifestUpdated
        );
    }
}
