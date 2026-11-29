use platform_domain::Slug;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    Reader,
    Contributor,
    Planner,
    Approver,
    Operator,
}

impl Permission {
    pub fn app_role(self) -> &'static str {
        match self {
            Self::Reader => "Fabric.Workloads.Read",
            Self::Contributor => "Fabric.Workloads.Write",
            Self::Planner => "Fabric.Infrastructure.Plan",
            Self::Approver => "Fabric.Infrastructure.Approve",
            Self::Operator => "Fabric.Platform.Operate",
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
            Self::Local => matches!(
                permission,
                Permission::Reader | Permission::Contributor | Permission::Operator
            ),
            Self::Authenticated(principal) => principal.allows(permission, owner),
        }
    }
}
