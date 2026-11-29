use thiserror::Error;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JobState {
    Pending,
    Running,
    RetryScheduled,
    Succeeded,
    DeadLettered,
}

impl JobState {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(Self::Pending),
            "running" => Some(Self::Running),
            "retry_scheduled" => Some(Self::RetryScheduled),
            "succeeded" => Some(Self::Succeeded),
            "dead_lettered" => Some(Self::DeadLettered),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::RetryScheduled => "retry_scheduled",
            Self::Succeeded => "succeeded",
            Self::DeadLettered => "dead_lettered",
        }
    }

    pub fn claim(self) -> Result<Self, InvalidTransition> {
        match self {
            Self::Pending | Self::RetryScheduled => Ok(Self::Running),
            _ => Err(InvalidTransition),
        }
    }

    pub fn complete(self) -> Result<Self, InvalidTransition> {
        if self == Self::Running {
            Ok(Self::Succeeded)
        } else {
            Err(InvalidTransition)
        }
    }

    pub fn fail(
        self,
        failure: Failure,
        attempts_remaining: bool,
    ) -> Result<Self, InvalidTransition> {
        if self != Self::Running {
            return Err(InvalidTransition);
        }
        Ok(if attempts_remaining && failure.is_transient() {
            Self::RetryScheduled
        } else {
            Self::DeadLettered
        })
    }

    pub fn requeue(self) -> Result<Self, InvalidTransition> {
        if self == Self::DeadLettered {
            Ok(Self::Pending)
        } else {
            Err(InvalidTransition)
        }
    }
}

#[derive(Debug, Error)]
#[error("invalid execution job transition")]
pub struct InvalidTransition;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    TransientStorage,
    LeaseExpired,
    UnsupportedHandler,
    InvalidIntent,
    PermanentHandler,
}

impl Failure {
    pub fn is_transient(self) -> bool {
        matches!(self, Self::TransientStorage | Self::LeaseExpired)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::TransientStorage => "transient_storage",
            Self::LeaseExpired => "lease_expired",
            Self::UnsupportedHandler => "unsupported_handler",
            Self::InvalidIntent => "invalid_intent",
            Self::PermanentHandler => "permanent_handler",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_claim_completion_and_requeue_transitions() {
        use JobState::*;
        assert_eq!(Pending.claim().unwrap(), Running);
        assert_eq!(RetryScheduled.claim().unwrap(), Running);
        assert_eq!(Running.complete().unwrap(), Succeeded);
        assert_eq!(DeadLettered.requeue().unwrap(), Pending);
        for state in [Succeeded, DeadLettered, Running] {
            assert!(state.claim().is_err());
        }
        assert!(Pending.complete().is_err());
        assert!(Succeeded.requeue().is_err());
        assert!(RetryScheduled.fail(Failure::LeaseExpired, true).is_err());
    }

    #[test]
    fn only_transient_failures_with_remaining_budget_retry() {
        assert_eq!(
            JobState::Running
                .fail(Failure::TransientStorage, true)
                .unwrap(),
            JobState::RetryScheduled
        );
        assert_eq!(
            JobState::Running
                .fail(Failure::LeaseExpired, false)
                .unwrap(),
            JobState::DeadLettered
        );
        assert_eq!(
            JobState::Running
                .fail(Failure::UnsupportedHandler, true)
                .unwrap(),
            JobState::DeadLettered
        );
    }
}
