use std::{
    collections::{HashMap, HashSet},
    env,
    fs::File,
    io::Read,
    sync::Arc,
};

use axum::{
    extract::{Request, State},
    http::header,
    middleware::Next,
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use platform_application::access::{Actor, Permission, Principal, PrincipalId};
use platform_domain::Slug;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    AppState,
    correlation::{CorrelationId, single_header},
    error::{ApiError, ErrorKind},
};

const MAX_BEARER_BYTES: usize = 16 * 1024;

#[derive(Clone)]
pub enum AuthMode {
    TrustedLocal,
    Entra(Arc<Entra>),
}

impl AuthMode {
    pub fn from_env() -> Result<Self, &'static str> {
        let mode =
            env::var("API_AUTH_MODE").map_err(|_| "Set API_AUTH_MODE to trusted-local or entra")?;
        match mode.as_str() {
            "trusted-local" if env::var_os("API_AUTH_CONFIG").is_none() => Ok(Self::TrustedLocal),
            "entra" => {
                let bytes = configured_file("API_AUTH_CONFIG", 128 * 1024)?;
                Self::entra(&bytes)
            }
            _ => Err("Invalid API authentication mode or configuration"),
        }
    }

    pub fn entra(config: &[u8]) -> Result<Self, &'static str> {
        Entra::new(config).map(|entra| Self::Entra(Arc::new(entra)))
    }

    fn authenticate(&self, request: &Request) -> Result<Actor, ()> {
        match self {
            Self::TrustedLocal => Ok(Actor::Local),
            Self::Entra(entra) => {
                let (scheme, raw) =
                    single_header(request.headers(), header::AUTHORIZATION.as_str())
                        .and_then(|value| value.split_once(' '))
                        .ok_or(())?;
                if !scheme.eq_ignore_ascii_case("Bearer") || raw.len() > MAX_BEARER_BYTES {
                    return Err(());
                }
                entra.verify(raw).map(Actor::Authenticated)
            }
        }
    }
}

pub(crate) fn configured_file(variable: &str, max_bytes: u64) -> Result<Vec<u8>, &'static str> {
    let path = env::var_os(variable).ok_or("Required API configuration file path is missing")?;
    let file = File::open(path).map_err(|_| "Unable to open API configuration file")?;
    let mut bytes = Vec::new();
    file.take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Unable to read API configuration file")?;
    if bytes.is_empty() || bytes.len() as u64 > max_bytes {
        return Err("API configuration file exceeds its allowed size or is empty");
    }
    Ok(bytes)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    tenant_id: Uuid,
    audience: Uuid,
    allowed_clients: Vec<Uuid>,
    keys: Vec<Key>,
    principals: Vec<Entitlement>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Key {
    kid: String,
    kty: String,
    alg: String,
    n: String,
    e: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entitlement {
    object_id: Uuid,
    permissions: Vec<Permission>,
    teams: Vec<String>,
}

#[derive(Deserialize)]
struct Claims {
    ver: String,
    tid: Uuid,
    oid: Uuid,
    aud: String,
    azp: Uuid,
    idtyp: Option<String>,
    scp: Option<String>,
    #[serde(default)]
    roles: Vec<String>,
}

pub struct Entra {
    tenant_id: Uuid,
    audience: String,
    allowed_clients: HashSet<Uuid>,
    validation: Validation,
    keys: HashMap<String, DecodingKey>,
    principals: HashMap<Uuid, Principal>,
}

impl Entra {
    fn new(bytes: &[u8]) -> Result<Self, &'static str> {
        const INVALID: &str = "Invalid Entra authentication configuration";
        let config: Config = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
        if config.tenant_id.is_nil()
            || config.audience.is_nil()
            || config.keys.is_empty()
            || config.keys.len() > 16
            || config.principals.is_empty()
            || config.allowed_clients.is_empty()
            || config.allowed_clients.iter().any(Uuid::is_nil)
        {
            return Err(INVALID);
        }
        let mut keys = HashMap::new();
        for key in config.keys {
            let modulus = URL_SAFE_NO_PAD.decode(&key.n).map_err(|_| INVALID)?;
            if key.kid.is_empty()
                || key.kid.len() > 128
                || !key.kid.bytes().all(|byte| byte.is_ascii_graphic())
                || key.kty != "RSA"
                || key.alg != "RS256"
                || key.e != "AQAB"
                || !matches!(modulus.len(), 256 | 384 | 512)
                || modulus[0] & 0x80 == 0
                || modulus[modulus.len() - 1] & 1 == 0
            {
                return Err(INVALID);
            }
            let parsed = DecodingKey::from_rsa_components(&key.n, &key.e).map_err(|_| INVALID)?;
            if keys.insert(key.kid, parsed).is_some() {
                return Err(INVALID);
            }
        }
        let mut principals = HashMap::new();
        for entitlement in config.principals {
            if entitlement.object_id.is_nil() || entitlement.permissions.is_empty() {
                return Err(INVALID);
            }
            let teams = entitlement
                .teams
                .into_iter()
                .map(Slug::parse)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| INVALID)?;
            let principal = Principal {
                id: PrincipalId {
                    tenant_id: config.tenant_id,
                    object_id: entitlement.object_id,
                },
                permissions: entitlement.permissions,
                teams,
                delegated: false,
            };
            if principals
                .insert(entitlement.object_id, principal)
                .is_some()
            {
                return Err(INVALID);
            }
        }

        let audience = config.audience.to_string();
        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_audience(&[&audience]);
        validation.set_issuer(&[format!(
            "https://login.microsoftonline.com/{}/v2.0",
            config.tenant_id
        )]);
        validation.set_required_spec_claims(&["iss", "aud", "exp", "nbf"]);
        validation.validate_nbf = true;
        validation.leeway = 0;
        validation.reject_tokens_expiring_in_less_than = 1;
        Ok(Self {
            tenant_id: config.tenant_id,
            audience,
            allowed_clients: config.allowed_clients.into_iter().collect(),
            keys,
            principals,
            validation,
        })
    }

    fn verify(&self, raw: &str) -> Result<Principal, ()> {
        let header = decode_header(raw).map_err(|_| ())?;
        if header.alg != Algorithm::RS256
            || header.jku.is_some()
            || header.jwk.is_some()
            || header.x5u.is_some()
            || header.x5c.is_some()
            || header.crit.is_some()
        {
            return Err(());
        }
        let key = self.keys.get(header.kid.as_deref().ok_or(())?).ok_or(())?;
        let Claims {
            ver,
            tid,
            oid,
            aud,
            azp,
            idtyp,
            scp,
            roles,
        } = decode::<Claims>(raw, key, &self.validation)
            .map_err(|_| ())?
            .claims;
        if ver != "2.0"
            || tid != self.tenant_id
            || aud != self.audience
            || !self.allowed_clients.contains(&azp)
        {
            return Err(());
        }
        let mut principal = self.principals.get(&oid).cloned().ok_or(())?;
        match (idtyp.as_deref(), scp) {
            (None | Some("user"), Some(scopes))
                if scopes
                    .split_ascii_whitespace()
                    .any(|s| s == "Fabric.Access") =>
            {
                principal.delegated = true;
            }
            (Some("app"), None) => {
                principal
                    .permissions
                    .retain(|permission| roles.iter().any(|role| role == permission.app_role()));
                if principal.permissions.is_empty() {
                    return Err(());
                }
            }
            _ => return Err(()),
        }
        Ok(principal)
    }
}

pub(super) async fn authenticate(
    State(mode): State<AuthMode>,
    mut request: Request,
    next: Next,
) -> Response {
    match mode.authenticate(&request) {
        Ok(actor) => {
            request.extensions_mut().insert(actor);
            next.run(request).await
        }
        Err(()) => request
            .extensions()
            .get::<CorrelationId>()
            .expect("correlation middleware")
            .error(ErrorKind::Unauthorized)
            .into_response(),
    }
}

pub(super) fn require(
    actor: &Actor,
    role: Permission,
    owner: Option<&Slug>,
    id: CorrelationId,
) -> Result<(), ApiError> {
    if actor.allows(role, owner) {
        Ok(())
    } else {
        Err(id.error(ErrorKind::Forbidden))
    }
}

pub(super) async fn require_reader(
    state: &AppState,
    actor: &Actor,
    name: &Slug,
    id: CorrelationId,
) -> Result<(), ApiError> {
    require(actor, Permission::Reader, None, id)?;
    if matches!(actor, Actor::Authenticated(_)) {
        let workload = state
            .queries
            .get(name.to_string())
            .await
            .map_err(|error| id.error(error.into()))?;
        require(actor, Permission::Reader, Some(&workload.owner), id)?;
    }
    Ok(())
}

pub(super) fn workload_name(value: String, id: CorrelationId) -> Result<Slug, ApiError> {
    Slug::parse(value).map_err(|_| id.error(ErrorKind::InvalidName))
}

pub(super) fn workload_writer(
    state: &AppState,
    actor: &Actor,
    owner: &Slug,
    id: CorrelationId,
) -> Result<
    platform_application::WorkloadCommands<platform_infrastructure::postgres::Postgres>,
    ApiError,
> {
    require(actor, Permission::Contributor, Some(owner), id)?;
    Ok(match actor {
        Actor::Local => state.commands.clone(),
        Actor::Authenticated(_) => state.commands.for_owner(owner.clone()),
    })
}
