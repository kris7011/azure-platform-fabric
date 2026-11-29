use std::sync::LazyLock;

use aws_lc_rs::{
    rand::SystemRandom,
    rsa::KeySize,
    signature::{KeyPair, RSA_PKCS1_SHA256, RSA_PKCS1_SHA384, RsaKeyPair},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode, get_current_timestamp};
use platform_api::AuthMode;
use serde_json::{Value, json};
use uuid::Uuid;

pub const TENANT: Uuid = Uuid::from_u128(0x10000000_0000_4000_8000_000000000000);
pub const AUDIENCE: Uuid = Uuid::from_u128(0x30000000_0000_4000_8000_000000000001);
pub const CLIENT: Uuid = Uuid::from_u128(0x30000000_0000_4000_8000_000000000002);
pub const AUTHOR: Uuid = Uuid::from_u128(0x31000000_0000_4000_8000_000000000001);
pub const READER: Uuid = Uuid::from_u128(0x31000000_0000_4000_8000_000000000002);
pub const APPROVER: Uuid = Uuid::from_u128(0x31000000_0000_4000_8000_000000000003);
pub const OPERATOR: Uuid = Uuid::from_u128(0x31000000_0000_4000_8000_000000000004);
pub const OTHER_TEAM: Uuid = Uuid::from_u128(0x31000000_0000_4000_8000_000000000005);
pub const EVALUATOR: Uuid = Uuid::from_u128(0x32000000_0000_4000_8000_000000000001);
pub const REQUESTER: Uuid = Uuid::from_u128(0x32000000_0000_4000_8000_000000000002);
pub const EXCEPTION_APPROVER: Uuid = Uuid::from_u128(0x32000000_0000_4000_8000_000000000003);
pub const SECOND_APPROVER: Uuid = Uuid::from_u128(0x32000000_0000_4000_8000_000000000004);
pub const OTHER_GOVERNOR: Uuid = Uuid::from_u128(0x32000000_0000_4000_8000_000000000005);
pub const AUDITOR: Uuid = Uuid::from_u128(0x32000000_0000_4000_8000_000000000006);
pub const COST_READER: Uuid = Uuid::from_u128(0x32000000_0000_4000_8000_000000000007);
pub const LEDGER_COSTS: Uuid = Uuid::from_u128(0x32000000_0000_4000_8000_000000000008);
pub const PAYMENTS_COSTS: Uuid = Uuid::from_u128(0x32000000_0000_4000_8000_000000000009);

static TRUSTED: LazyLock<RsaKeyPair> =
    LazyLock::new(|| RsaKeyPair::generate(KeySize::Rsa2048).unwrap());
static OTHER: LazyLock<RsaKeyPair> =
    LazyLock::new(|| RsaKeyPair::generate(KeySize::Rsa2048).unwrap());

pub fn auth_config() -> Value {
    let public = TRUSTED.public_key();
    let modulus = URL_SAFE_NO_PAD.encode(public.modulus().big_endian_without_leading_zero());
    let exponent = URL_SAFE_NO_PAD.encode(public.exponent().big_endian_without_leading_zero());
    json!({
        "tenant_id": TENANT, "audience": AUDIENCE, "allowed_clients": [CLIENT],
        "keys": [{"kid": "fixture", "kty": "RSA", "alg": "RS256", "n": modulus, "e": exponent}],
        "principals": [
            {"object_id": AUTHOR, "permissions": ["reader", "contributor", "planner", "approver"], "teams": ["ledger-team"]},
            {"object_id": READER, "permissions": ["reader"], "teams": ["ledger-team"]},
            {"object_id": APPROVER, "permissions": ["reader", "approver", "operator"], "teams": ["ledger-team"]},
            {"object_id": OPERATOR, "permissions": ["reader", "operator"], "teams": ["ledger-team"]},
            {"object_id": OTHER_TEAM, "permissions": ["reader", "contributor", "planner"], "teams": ["other-team"]},
            // Phase 5 principals are separate. The identities above receive no new permissions.
            {"object_id": EVALUATOR, "permissions": ["policy_evaluator", "governance_reader"], "teams": ["ledger-team"]},
            {"object_id": REQUESTER, "permissions": ["exception_requester", "exception_approver"], "teams": ["ledger-team"]},
            {"object_id": EXCEPTION_APPROVER, "permissions": ["exception_requester", "exception_approver"], "teams": ["ledger-team"]},
            {"object_id": SECOND_APPROVER, "permissions": ["exception_approver"], "teams": ["ledger-team"]},
            {"object_id": OTHER_GOVERNOR, "permissions": ["reader", "policy_evaluator", "governance_reader",
                "exception_requester", "exception_approver", "cost_reader"], "teams": ["other-team"]},
            {"object_id": AUDITOR, "permissions": ["auditor"], "teams": []},
            {"object_id": COST_READER, "permissions": ["cost_reader"], "teams": ["ledger-team"]},
            {"object_id": LEDGER_COSTS, "permissions": ["cost_reader"], "teams": ["demo-ledger-team"]},
            {"object_id": PAYMENTS_COSTS, "permissions": ["cost_reader"], "teams": ["demo-payments-team"]}
        ]
    })
}

pub fn mode() -> AuthMode {
    AuthMode::entra(&serde_json::to_vec(&auth_config()).unwrap()).unwrap()
}

pub fn claims(subject: Uuid) -> Value {
    let now = get_current_timestamp();
    json!({
        "ver": "2.0", "iss": format!("https://login.microsoftonline.com/{TENANT}/v2.0"),
        "sub": "opaque-test-subject", "aud": AUDIENCE, "azp": CLIENT, "tid": TENANT, "oid": subject,
        "nbf": now - 5, "exp": now + 300, "scp": "Fabric.Access"
    })
}

pub fn signature(claims: &Value, kid: &str, algorithm: Algorithm, trusted: bool) -> String {
    let mut header = Header::new(algorithm);
    header.kid = Some(kid.to_owned());
    if algorithm == Algorithm::HS256 {
        let key = EncodingKey::from_secret(b"synthetic-hmac-test-input").unwrap();
        return encode(&header, claims, &key).unwrap();
    }
    let pair = if trusted { &*TRUSTED } else { &*OTHER };
    let padding = match algorithm {
        Algorithm::RS256 => &RSA_PKCS1_SHA256,
        Algorithm::RS384 => &RSA_PKCS1_SHA384,
        _ => unreachable!("unsupported fixture algorithm"),
    };
    let input = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&header).unwrap()),
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims).unwrap())
    );
    let mut output = vec![0; pair.public_key().modulus_len()];
    pair.sign(padding, &SystemRandom::new(), input.as_bytes(), &mut output)
        .unwrap();
    format!("{input}.{}", URL_SAFE_NO_PAD.encode(output))
}

pub fn bearer(subject: Uuid) -> String {
    format!(
        "Bearer {}",
        signature(&claims(subject), "fixture", Algorithm::RS256, true)
    )
}
