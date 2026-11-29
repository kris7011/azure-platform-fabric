use std::str::FromStr;

use thiserror::Error;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Rule {
    ArtifactStructure,
    AllowedLocations,
    OwnerTag,
    EnvironmentTag,
    CostAllocationTag,
    StoragePublicNetwork,
    StorageAnonymousBlob,
    StorageSharedKey,
    StorageNetworkDefault,
    StorageSecureTransport,
    StoragePrivateEndpoint,
}

#[derive(Debug, Error, PartialEq, Eq)]
#[error("unknown policy rule")]
pub struct UnknownRule;

impl Rule {
    pub const ALL: [Self; 11] = [
        Self::ArtifactStructure,
        Self::AllowedLocations,
        Self::OwnerTag,
        Self::EnvironmentTag,
        Self::CostAllocationTag,
        Self::StoragePublicNetwork,
        Self::StorageAnonymousBlob,
        Self::StorageSharedKey,
        Self::StorageNetworkDefault,
        Self::StorageSecureTransport,
        Self::StoragePrivateEndpoint,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ArtifactStructure => "artifact-structure",
            Self::AllowedLocations => "allowed-locations",
            Self::OwnerTag => "require-owner-tag",
            Self::EnvironmentTag => "require-environment-tag",
            Self::CostAllocationTag => "require-cost-allocation-tag",
            Self::StoragePublicNetwork => "storage-public-network-access",
            Self::StorageAnonymousBlob => "storage-anonymous-blob-access",
            Self::StorageSharedKey => "storage-shared-key-access",
            Self::StorageNetworkDefault => "storage-network-default-deny",
            Self::StorageSecureTransport => "storage-secure-transport",
            Self::StoragePrivateEndpoint => "storage-private-endpoint",
        }
    }

    /// Rules that protect artifact integrity, ownership or cost attribution can never be waived.
    pub fn exemptable(self) -> bool {
        match self {
            Self::ArtifactStructure
            | Self::OwnerTag
            | Self::EnvironmentTag
            | Self::CostAllocationTag => false,
            Self::AllowedLocations
            | Self::StoragePublicNetwork
            | Self::StorageAnonymousBlob
            | Self::StorageSharedKey
            | Self::StorageNetworkDefault
            | Self::StorageSecureTransport
            | Self::StoragePrivateEndpoint => true,
        }
    }

    /// The protected rules always block, whatever effect a bundle configures for the others.
    pub fn always_denies(self) -> bool {
        !self.exemptable()
    }
}

impl FromStr for Rule {
    type Err = UnknownRule;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|rule| rule.as_str() == value)
            .ok_or(UnknownRule)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Effect {
    Deny,
    Audit,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Compliant,
    NonCompliant,
    Exempt,
    NotApplicable,
    Indeterminate,
}

impl Outcome {
    pub fn blocks(self, effect: Effect) -> bool {
        effect == Effect::Deny && matches!(self, Self::NonCompliant | Self::Indeterminate)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Review {
    Approved,
    Rejected,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExceptionStatus {
    Requested,
    Active,
    Rejected,
    Revoked,
    Expired,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Decision {
    Approve,
    Reject,
    Revoke,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ExceptionError {
    #[error("the exception has already been decided")]
    AlreadyDecided,
    #[error("the exception is not active")]
    NotActive,
    #[error("the exception has expired")]
    Expired,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExceptionLifecycle {
    pub expires_at_ms: i64,
    pub review: Option<Review>,
    pub revoked: bool,
}

impl ExceptionLifecycle {
    /// `now_ms` must come from the database so every replica shares one expiry clock.
    pub fn status(self, now_ms: i64) -> ExceptionStatus {
        match (self.review, self.revoked) {
            (Some(Review::Rejected), _) => ExceptionStatus::Rejected,
            (_, true) => ExceptionStatus::Revoked,
            _ if now_ms >= self.expires_at_ms => ExceptionStatus::Expired,
            (Some(Review::Approved), false) => ExceptionStatus::Active,
            (None, false) => ExceptionStatus::Requested,
        }
    }

    pub fn permits(self, decision: Decision, now_ms: i64) -> Result<(), ExceptionError> {
        match (decision, self.status(now_ms)) {
            (Decision::Approve | Decision::Reject, ExceptionStatus::Requested)
            | (Decision::Revoke, ExceptionStatus::Active) => Ok(()),
            (_, ExceptionStatus::Expired) => Err(ExceptionError::Expired),
            (Decision::Approve | Decision::Reject, _) => Err(ExceptionError::AlreadyDecided),
            (Decision::Revoke, _) => Err(ExceptionError::NotActive),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_identifiers_round_trip_and_protected_rules_stay_mandatory() {
        for rule in Rule::ALL {
            assert_eq!(rule.as_str().parse(), Ok(rule));
        }
        assert_eq!("*".parse::<Rule>(), Err(UnknownRule));
        for rule in [
            Rule::ArtifactStructure,
            Rule::OwnerTag,
            Rule::EnvironmentTag,
            Rule::CostAllocationTag,
        ] {
            assert!(!rule.exemptable() && rule.always_denies());
        }
    }

    #[test]
    fn denied_violations_and_unresolved_results_block() {
        for (outcome, blocks) in [
            (Outcome::Compliant, false),
            (Outcome::NonCompliant, true),
            (Outcome::Exempt, false),
            (Outcome::NotApplicable, false),
            (Outcome::Indeterminate, true),
        ] {
            assert_eq!(outcome.blocks(Effect::Deny), blocks);
            assert!(!outcome.blocks(Effect::Audit));
        }
    }

    #[test]
    fn exception_lifecycle_uses_exclusive_expiry_and_one_review() {
        let requested = ExceptionLifecycle {
            expires_at_ms: 100,
            review: None,
            revoked: false,
        };
        assert_eq!(requested.status(99), ExceptionStatus::Requested);
        assert_eq!(requested.status(100), ExceptionStatus::Expired);
        assert_eq!(requested.permits(Decision::Approve, 99), Ok(()));
        assert_eq!(
            requested.permits(Decision::Approve, 100),
            Err(ExceptionError::Expired)
        );
        assert_eq!(
            requested.permits(Decision::Revoke, 99),
            Err(ExceptionError::NotActive)
        );

        let active = ExceptionLifecycle {
            review: Some(Review::Approved),
            ..requested
        };
        assert_eq!(active.status(99), ExceptionStatus::Active);
        assert_eq!(
            active.permits(Decision::Reject, 99),
            Err(ExceptionError::AlreadyDecided)
        );
        assert_eq!(active.permits(Decision::Revoke, 99), Ok(()));

        let revoked = ExceptionLifecycle {
            revoked: true,
            ..active
        };
        assert_eq!(revoked.status(99), ExceptionStatus::Revoked);
        assert_eq!(
            revoked.permits(Decision::Revoke, 99),
            Err(ExceptionError::NotActive)
        );
        let rejected = ExceptionLifecycle {
            review: Some(Review::Rejected),
            ..requested
        };
        assert_eq!(rejected.status(1_000), ExceptionStatus::Rejected);
    }
}
