use std::str::FromStr;

use thiserror::Error;

use crate::{Slug, Workload};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Environment {
    Development,
    Staging,
    Production,
}

impl Environment {
    pub const ALL: [Self; 3] = [Self::Development, Self::Staging, Self::Production];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Development => "development",
            Self::Staging => "staging",
            Self::Production => "production",
        }
    }
}

impl FromStr for Environment {
    type Err = InvalidEnvironment;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "development" => Ok(Self::Development),
            "staging" => Ok(Self::Staging),
            "production" => Ok(Self::Production),
            _ => Err(InvalidEnvironment),
        }
    }
}

#[derive(Debug, Error)]
#[error("environment must be development, staging or production")]
pub struct InvalidEnvironment;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Manifest {
    pub workload: Workload,
    pub environment: Environment,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EventKind {
    Registered,
    ManifestSubmitted,
    ManifestUpdated,
}

impl EventKind {
    pub const SCHEMA_VERSION: i16 = 1;

    pub fn decode(event_type: &str, schema_version: i16) -> Result<Self, EventError> {
        if schema_version != Self::SCHEMA_VERSION {
            return Err(EventError::UnknownSchemaVersion(schema_version));
        }
        match event_type {
            "WorkloadRegistered" => Ok(Self::Registered),
            "WorkloadManifestSubmitted" => Ok(Self::ManifestSubmitted),
            "WorkloadManifestUpdated" => Ok(Self::ManifestUpdated),
            _ => Err(EventError::UnknownType),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Registered => "WorkloadRegistered",
            Self::ManifestSubmitted => "WorkloadManifestSubmitted",
            Self::ManifestUpdated => "WorkloadManifestUpdated",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Event {
    Registered {
        owner: Slug,
    },
    ManifestSubmitted {
        owner: Slug,
        environment: Environment,
    },
    ManifestUpdated {
        owner: Slug,
        environment: Environment,
    },
}

impl Event {
    pub fn kind(&self) -> EventKind {
        match self {
            Self::Registered { .. } => EventKind::Registered,
            Self::ManifestSubmitted { .. } => EventKind::ManifestSubmitted,
            Self::ManifestUpdated { .. } => EventKind::ManifestUpdated,
        }
    }

    pub fn owner(&self) -> &Slug {
        match self {
            Self::Registered { owner }
            | Self::ManifestSubmitted { owner, .. }
            | Self::ManifestUpdated { owner, .. } => owner,
        }
    }

    pub fn environment(&self) -> Option<Environment> {
        match self {
            Self::Registered { .. } => None,
            Self::ManifestSubmitted { environment, .. }
            | Self::ManifestUpdated { environment, .. } => Some(*environment),
        }
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum EventError {
    #[error("unsupported event type")]
    UnknownType,
    #[error("unsupported event schema version {0}")]
    UnknownSchemaVersion(i16),
    #[error("event version does not follow the preceding stream version")]
    NonSequentialVersion,
    #[error("event cannot be applied to the current workload state")]
    InvalidTransition,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Aggregate {
    owner: Slug,
    environment: Option<Environment>,
    version: i64,
}

impl Aggregate {
    pub fn apply(prior: Option<&Self>, version: i64, event: &Event) -> Result<Self, EventError> {
        let previous_version = prior.map_or(0, Self::version);
        if previous_version.checked_add(1) != Some(version) {
            return Err(EventError::NonSequentialVersion);
        }
        let valid = match event {
            Event::Registered { .. } => prior.is_none(),
            Event::ManifestSubmitted { .. } => prior.and_then(Self::environment).is_none(),
            Event::ManifestUpdated { .. } => prior.and_then(Self::environment).is_some(),
        };
        if !valid {
            return Err(EventError::InvalidTransition);
        }
        Ok(Self {
            owner: event.owner().clone(),
            environment: event.environment(),
            version,
        })
    }

    pub fn reconstruct<'a>(
        events: impl IntoIterator<Item = (i64, &'a Event)>,
    ) -> Result<Option<Self>, EventError> {
        events
            .into_iter()
            .try_fold(None, |prior, (version, event)| {
                Self::apply(prior.as_ref(), version, event).map(Some)
            })
    }

    pub fn owner(&self) -> &Slug {
        &self.owner
    }

    pub fn environment(&self) -> Option<Environment> {
        self.environment
    }

    pub fn version(&self) -> i64 {
        self.version
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owner(value: &str) -> Slug {
        Slug::parse(value.to_owned()).unwrap()
    }

    #[test]
    fn reconstructs_registered_attached_and_updated_intent() {
        let registered = Event::Registered {
            owner: owner("team-a"),
        };
        let attached = Event::ManifestSubmitted {
            owner: owner("team-a"),
            environment: Environment::Development,
        };
        let updated = Event::ManifestUpdated {
            owner: owner("team-b"),
            environment: Environment::Staging,
        };
        let legacy = Aggregate::apply(None, 1, &registered).unwrap();
        assert_eq!(legacy.environment(), None);
        assert_eq!(Aggregate::apply(None, 1, &attached).unwrap().version(), 1);
        let state = Aggregate::reconstruct([(1, &registered), (2, &attached), (3, &updated)])
            .unwrap()
            .unwrap();
        assert_eq!(state.owner().as_str(), "team-b");
        assert_eq!(state.environment(), Some(Environment::Staging));
        assert_eq!(state.version(), 3);
        assert_eq!(Aggregate::reconstruct([]).unwrap(), None);
    }

    #[test]
    fn rejects_invalid_transitions_and_stream_gaps() {
        let registered = Event::Registered {
            owner: owner("team"),
        };
        let submitted = Event::ManifestSubmitted {
            owner: owner("team"),
            environment: Environment::Development,
        };
        let updated = Event::ManifestUpdated {
            owner: owner("team"),
            environment: Environment::Development,
        };
        let legacy = Aggregate::apply(None, 1, &registered).unwrap();
        let declared = Aggregate::apply(None, 1, &submitted).unwrap();
        assert_eq!(
            Aggregate::apply(None, 1, &updated),
            Err(EventError::InvalidTransition)
        );
        assert_eq!(
            Aggregate::apply(Some(&legacy), 2, &registered),
            Err(EventError::InvalidTransition)
        );
        assert_eq!(
            Aggregate::apply(Some(&legacy), 2, &updated),
            Err(EventError::InvalidTransition)
        );
        assert_eq!(
            Aggregate::apply(Some(&declared), 2, &submitted),
            Err(EventError::InvalidTransition)
        );
        assert_eq!(
            Aggregate::reconstruct([(1, &registered), (3, &submitted)]),
            Err(EventError::NonSequentialVersion)
        );
    }

    #[test]
    fn rejects_unknown_event_types_and_schema_versions() {
        assert_eq!(
            EventKind::decode("WorkloadRegistered", 1),
            Ok(EventKind::Registered)
        );
        assert_eq!(
            EventKind::decode("WorkloadRegistered", 2),
            Err(EventError::UnknownSchemaVersion(2))
        );
        assert_eq!(
            EventKind::decode("Unknown", 1),
            Err(EventError::UnknownType)
        );
    }
}
