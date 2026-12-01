use platform_domain::Slug;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, Hash, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    Reader,
    Contributor,
    Planner,
    Approver,
    Operator,
    PolicyEvaluator,
    GovernanceReader,
    ExceptionRequester,
    ExceptionApprover,
    CostReader,
    /// Global: reads every team's evidence, costs and control reports.
    Auditor,
}

impl Permission {
    /// Permissions of the unauthenticated caller in trusted-local mode.
    pub const LOCAL: [Self; 3] = [Self::Reader, Self::Contributor, Self::Operator];

    pub fn app_role(self) -> &'static str {
        match self {
            Self::Reader => "Fabric.Workloads.Read",
            Self::Contributor => "Fabric.Workloads.Write",
            Self::Planner => "Fabric.Infrastructure.Plan",
            Self::Approver => "Fabric.Infrastructure.Approve",
            Self::Operator => "Fabric.Platform.Operate",
            Self::PolicyEvaluator => "Fabric.Governance.Evaluate",
            Self::GovernanceReader => "Fabric.Governance.Read",
            Self::ExceptionRequester => "Fabric.Exceptions.Request",
            Self::ExceptionApprover => "Fabric.Exceptions.Approve",
            Self::CostReader => "Fabric.Costs.Read",
            Self::Auditor => "Fabric.Platform.Audit",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PrincipalId {
    pub tenant_id: Uuid,
    pub object_id: Uuid,
}

#[derive(Clone)]
pub struct Principal {
    pub id: PrincipalId,
    pub permissions: Vec<Permission>,
    pub teams: Vec<Slug>,
    pub delegated: bool,
}

impl Principal {
    pub fn allows(&self, permission: Permission, owner: Option<&Slug>) -> bool {
        self.permissions.contains(&permission) && owner.is_none_or(|team| self.teams.contains(team))
    }
}

#[derive(Clone)]
pub enum Actor {
    Local,
    Authenticated(Principal),
}

impl Actor {
    pub fn allows(&self, permission: Permission, owner: Option<&Slug>) -> bool {
        match self {
            Self::Local => Permission::LOCAL.contains(&permission),
            Self::Authenticated(principal) => principal.allows(permission, owner),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn governance_permissions_are_explicit_and_never_local() {
        let team = Slug::parse("team-a".into()).unwrap();
        let other = Slug::parse("team-b".into()).unwrap();
        for permission in [
            Permission::PolicyEvaluator,
            Permission::GovernanceReader,
            Permission::ExceptionRequester,
            Permission::ExceptionApprover,
            Permission::CostReader,
            Permission::Auditor,
        ] {
            assert!(!Actor::Local.allows(permission, None));
            let mut principal = Principal {
                id: PrincipalId {
                    tenant_id: Uuid::nil(),
                    object_id: Uuid::nil(),
                },
                permissions: vec![
                    Permission::Reader,
                    Permission::Contributor,
                    Permission::Planner,
                    Permission::Approver,
                    Permission::Operator,
                ],
                teams: vec![team.clone()],
                delegated: true,
            };
            assert!(!principal.allows(permission, Some(&team)));
            principal.permissions = vec![permission];
            assert!(principal.allows(permission, Some(&team)));
            assert!(!principal.allows(permission, Some(&other)));
        }
    }
}
