/// Longest free text value that a provider may see.
const MAX_LENGTH: usize = 200;
const REDACTED: &str = "[redacted]";
const SECRET_KEYS: [&str; 15] = [
    "password",
    "passwd",
    "pwd",
    "passphrase",
    "private_key",
    "private-key",
    "privatekey",
    "secret",
    "token",
    "apikey",
    "api_key",
    "api-key",
    "accountkey",
    "accesskey",
    "sig",
];

/// Replaces text that looks like a credential. It is a safeguard for free text and no proof that a
/// value is harmless, so documents leave out known sensitive fields instead of relying on it.
pub fn redact(value: &str) -> String {
    // Cutting first could leave the beginning of a credential that no pattern recognizes.
    scrub(value).chars().take(MAX_LENGTH).collect()
}

pub(super) fn scrub(value: &str) -> String {
    if value.contains("-----BEGIN") {
        return REDACTED.to_owned();
    }
    let mut output = String::with_capacity(value.len());
    let mut names_secret = false;
    let mut secret_follows = false;
    let mut position = 0;
    // Everything before this position belongs to the password of a URL.
    let mut password_end = 0;
    for piece in value.split_inclusive(is_boundary) {
        let start = position;
        position += piece.len();
        let word = piece.trim_end_matches(is_boundary);
        let separator = &piece[word.len()..];
        if start < password_end {
            if position >= password_end {
                output.push_str(REDACTED);
                output.push_str(separator);
                secret_follows = false;
            }
            continue;
        }
        if word.is_empty() {
            // Quotes and spaces may separate a name from its sign, as in JSON.
            secret_follows |= names_secret && separator.starts_with(['=', ':']);
            output.push_str(piece);
            continue;
        }
        let lower = word.to_ascii_lowercase();
        names_secret = SECRET_KEYS.iter().any(|key| lower.ends_with(key));
        let names_value = names_secret && separator.starts_with(['=', ':']);
        if names_value || lower == "bearer" || lower == "basic" {
            output.push_str(piece);
            secret_follows = true;
        } else if word.starts_with("//") && word.contains('@') {
            // A token can stand alone before the host.
            output.push_str("//");
            output.push_str(REDACTED);
            output.push_str(separator);
            secret_follows = false;
        } else if secret_follows || looks_secret(word) {
            output.push_str(REDACTED);
            output.push_str(separator);
            secret_follows = false;
        } else {
            output.push_str(piece);
        }
        if word.starts_with("//") && separator == ":" {
            password_end = position + password_length(&value[position..]);
        }
    }
    output
}

/// A URL separates a user name and a password with a colon and ends them with an at sign. The password
/// may contain every separator that this module knows, so it ends at the last at sign of the address.
fn password_length(rest: &str) -> usize {
    let end = rest
        .find(|character: char| character.is_whitespace() || "\"<>".contains(character))
        .unwrap_or(rest.len());
    rest[..end].rfind('@').map_or(0, |at| at + 1)
}

fn is_boundary(character: char) -> bool {
    character.is_whitespace()
        || "()[]{}<>".contains(character)
        || matches!(character, '=' | ':' | ',' | ';' | '"' | '\'' | '&' | '?')
}

fn looks_secret(word: &str) -> bool {
    let jwt = word.starts_with("eyJ") && word.matches('.').count() == 2;
    let cloud_key = word.len() == 20 && (word.starts_with("AKIA") || word.starts_with("ASIA"));
    let prefixed = [
        "ghp_",
        "gho_",
        "ghs_",
        "ghu_",
        "github_pat_",
        "glpat-",
        "sk-",
        "xoxb-",
        "xoxp-",
    ]
    .iter()
    .any(|prefix| word.starts_with(prefix) && word.len() > prefix.len() + 8);
    let opaque = word.len() >= 32
        && word
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"+/_-.~".contains(&byte))
        && word.bytes().any(|byte| byte.is_ascii_digit())
        && !is_uuid(word);
    jwt || cloud_key || prefixed || opaque
}

fn is_uuid(word: &str) -> bool {
    word.len() == 36 && uuid::Uuid::try_parse(word).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_credentials_and_keeps_ordinary_text() {
        let pem = "-----BEGIN PRIVATE KEY-----";
        for (input, expected) in [
            ("ledger-team", "ledger-team"),
            ("password=hunter2 next", "password=[redacted] next"),
            ("db_password: 'x y'", "db_password: '[redacted] y'"),
            (
                "Authorization: Bearer abc",
                "Authorization: Bearer [redacted]",
            ),
            ("eyJhbGciOiJSUzI1NiJ9.e30.c2ln", "[redacted]"),
            ("0123456789abcdef0123456789abcdef", "[redacted]"),
            (
                "ba12e504-803e-467f-841a-80f8aeff0c18",
                "ba12e504-803e-467f-841a-80f8aeff0c18",
            ),
            (pem, "[redacted]"),
        ] {
            assert_eq!(redact(input), expected, "{input}");
        }
        // The example key of the AWS documentation, which belongs to no account.
        assert_eq!(redact("AKIAIOSFODNN7EXAMPLE"), "[redacted]");
        assert_eq!(redact(&"æ ".repeat(500)).chars().count(), MAX_LENGTH);
    }

    #[test]
    fn finds_credentials_in_documents_addresses_and_connection_strings() {
        for (input, expected) in [
            (
                r#"{"password": "hunter2"}"#,
                r#"{"password": "[redacted]"}"#,
            ),
            ("token : abc", "token : [redacted]"),
            ("x-api-key: abc", "x-api-key: [redacted]"),
            ("(ghp_0123456789)", "([redacted])"),
            (
                "postgresql://fabric:hunter2@db:5432/fabric",
                "postgresql://fabric:[redacted]:5432/fabric",
            ),
            (
                "SharedAccessKeyName=root;SharedAccessKey=abc",
                "SharedAccessKeyName=root;SharedAccessKey=[redacted]",
            ),
            ("?sv=2024&sig=a%2Fb", "?sv=2024&sig=[redacted]"),
            // A password may contain separators, and a token may stand alone before the host.
            (
                "postgresql://fabric:a=b&c@db:5432/fabric",
                "postgresql://fabric:[redacted]:5432/fabric",
            ),
            (
                "postgresql://fabric:pa:ss@db/fabric",
                "postgresql://fabric:[redacted]",
            ),
            (
                "amqp://fabric:p/w?d#1@queue next",
                "amqp://fabric:[redacted] next",
            ),
            ("redis://:hunter2@cache:6379", "redis://:[redacted]:6379"),
            (
                "https://token:hunter2@host next words",
                "https://token:[redacted] next words",
            ),
            (
                "https://abcdefghijklmnop@dev.azure.com/org next",
                "https://[redacted] next",
            ),
            ("passphrase: hunter2", "passphrase: [redacted]"),
            ("private_key=abc", "private_key=[redacted]"),
            ("glpat-0123456789", "[redacted]"),
            // Ordinary addresses and prose stay readable.
            (
                "http://127.0.0.1:8080/portal",
                "http://127.0.0.1:8080/portal",
            ),
            ("the secret team: ledger", "the secret team: ledger"),
            // An at sign belongs to the address only within it.
            (
                "http://localhost:8080/portal ask team@example.com",
                "http://localhost:8080/portal ask team@example.com",
            ),
            (
                r#"{"url":"http://api:8080/x","mail":"team@example.com"}"#,
                r#"{"url":"http://api:8080/x","mail":"team@example.com"}"#,
            ),
            ("mailto:team@example.com", "mailto:team@example.com"),
        ] {
            assert_eq!(redact(input), expected, "{input}");
        }
        // A credential that crosses the limit must not leave its beginning behind.
        let crossing = format!("{} ghp_0123456789", "a ".repeat(MAX_LENGTH / 2 - 4));
        assert!(!redact(&crossing).contains("ghp_"), "{crossing}");
    }
}
