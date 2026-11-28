use std::{env, net::SocketAddr, str::FromStr, time::Duration};

use sqlx::{
    ConnectOptions,
    postgres::{PgConnectOptions, PgSslMode},
};
use thiserror::Error;
use tracing_subscriber::EnvFilter;
use url::Url;

#[derive(Debug, Error)]
#[error("configuration error in {key}: {requirement}")]
pub struct ConfigError {
    key: &'static str,
    requirement: &'static str,
}

type ReadEnv = dyn Fn(&'static str) -> Result<Option<String>, ConfigError>;

pub struct ApiConfig {
    pub listen_addr: SocketAddr,
    pub database: PgConnectOptions,
    pub max_connections: u32,
    pub acquire_timeout: Duration,
    pub readiness_timeout: Duration,
    pub shutdown_timeout: Duration,
}

impl ApiConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::load(&read_env)
    }

    fn load(read: &ReadEnv) -> Result<Self, ConfigError> {
        let key = "DATABASE_URL";
        let database = read(key)?
            .and_then(|value| database_options(&value))
            .ok_or(ConfigError {
                key,
                requirement: "provide a PostgreSQL URL with a host, user, database and supported TLS parameters",
            })
            ?;

        let key = "PGHOSTADDR";
        if read(key)?.is_some_and(|value| !value.is_empty()) {
            return Err(ConfigError {
                key,
                requirement: "unset this variable and put the database host in DATABASE_URL",
            });
        }

        let key = "API_LISTEN_ADDR";
        let listen_addr = read(key)?
            .unwrap_or_else(|| "127.0.0.1:8080".to_owned())
            .parse::<SocketAddr>()
            .ok()
            .filter(|address| address.port() != 0)
            .ok_or(ConfigError {
                key,
                requirement: "provide an IP socket address with a nonzero port",
            })?;

        Ok(Self {
            listen_addr,
            database,
            max_connections: number(read, "DATABASE_MAX_CONNECTIONS", 10, 1, 100)?,
            acquire_timeout: Duration::from_millis(number(
                read,
                "DATABASE_ACQUIRE_TIMEOUT_MS",
                3_000,
                100,
                60_000,
            )?),
            readiness_timeout: Duration::from_millis(number(
                read,
                "API_READINESS_TIMEOUT_MS",
                1_000,
                50,
                10_000,
            )?),
            shutdown_timeout: Duration::from_secs(number(
                read,
                "API_SHUTDOWN_TIMEOUT_SECS",
                10,
                1,
                60,
            )?),
        })
    }
}

fn database_options(value: &str) -> Option<PgConnectOptions> {
    let url = Url::parse(value).ok()?;
    if !matches!(url.scheme(), "postgres" | "postgresql")
        || !url.has_host()
        || url.username().is_empty()
        || url.path().trim_start_matches('/').is_empty()
        || url.fragment().is_some()
        || url.query_pairs().any(|(key, _)| {
            !matches!(
                key.as_ref(),
                "sslmode" | "sslrootcert" | "sslcert" | "sslkey"
            )
        })
    {
        return None;
    }

    let port = url.port().unwrap_or(5432);
    if port == 0 {
        return None;
    }
    let options = PgConnectOptions::from_url(&url).ok()?.port(port);
    if url.query_pairs().any(|(key, _)| key == "sslmode") {
        Some(options)
    } else {
        Some(options.ssl_mode(PgSslMode::VerifyFull))
    }
}

pub fn log_filter() -> Result<EnvFilter, ConfigError> {
    parse_log_filter(read_env("RUST_LOG")?)
}

fn parse_log_filter(value: Option<String>) -> Result<EnvFilter, ConfigError> {
    let filter = value.unwrap_or_else(|| "info".to_owned());
    EnvFilter::builder()
        .with_regex(false)
        .parse(filter.as_str())
        .map_err(|_| ConfigError {
            key: "RUST_LOG",
            requirement: "provide a valid tracing filter",
        })
}

fn read_env(key: &'static str) -> Result<Option<String>, ConfigError> {
    match env::var(key) {
        Ok(value) => Ok(Some(value)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(env::VarError::NotUnicode(_)) => Err(ConfigError {
            key,
            requirement: "provide a Unicode value",
        }),
    }
}

fn number<T>(
    read: &ReadEnv,
    key: &'static str,
    default: T,
    min: T,
    max: T,
) -> Result<T, ConfigError>
where
    T: FromStr + PartialOrd,
{
    match read(key)? {
        None => Ok(default),
        Some(value) => value
            .parse::<T>()
            .ok()
            .filter(|number| (min..=max).contains(number))
            .ok_or(ConfigError {
                key,
                requirement: "provide an integer within the documented range",
            }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "postgresql://fabric@127.0.0.1/fabric";

    #[test]
    fn loads_loopback_and_bounded_defaults() {
        let config =
            ApiConfig::load(&|key| Ok((key == "DATABASE_URL").then(|| URL.to_owned()))).unwrap();

        assert_eq!(config.listen_addr, "127.0.0.1:8080".parse().unwrap());
        assert_eq!(config.max_connections, 10);
        assert_eq!(config.database.get_port(), 5432);
        assert!(matches!(
            config.database.get_ssl_mode(),
            PgSslMode::VerifyFull
        ));
        assert_eq!(config.readiness_timeout, Duration::from_secs(1));
        assert_eq!(config.acquire_timeout, Duration::from_secs(3));
        assert_eq!(config.shutdown_timeout, Duration::from_secs(10));
    }

    #[test]
    fn rejects_missing_invalid_and_incomplete_settings() {
        let error = ApiConfig::load(&|_| Ok(None)).err().unwrap();
        assert_eq!(error.key, "DATABASE_URL");

        for (key, value) in [
            ("DATABASE_URL", "postgresql://fabric@127.0.0.1"),
            ("DATABASE_URL", "postgresql://127.0.0.1/fabric"),
            ("DATABASE_URL", "postgresql:///fabric"),
            (
                "DATABASE_URL",
                "postgresql://fabric@localhost/fabric?unexpected=private",
            ),
            (
                "DATABASE_URL",
                "postgresql://fabric@localhost/fabric?sslmode=insecure",
            ),
            ("DATABASE_URL", "not-a-url"),
            ("DATABASE_URL", "postgresql://fabric@localhost:0/fabric"),
            ("PGHOSTADDR", "127.0.0.2"),
            ("API_LISTEN_ADDR", "127.0.0.1:0"),
            ("DATABASE_MAX_CONNECTIONS", "0"),
            ("DATABASE_MAX_CONNECTIONS", "101"),
            ("API_READINESS_TIMEOUT_MS", "fast"),
            ("API_SHUTDOWN_TIMEOUT_SECS", "61"),
        ] {
            let error = ApiConfig::load(&move |candidate| {
                Ok(if candidate == key {
                    Some(value.to_owned())
                } else {
                    (candidate == "DATABASE_URL").then(|| URL.to_owned())
                })
            })
            .err()
            .unwrap();
            assert_eq!(error.key, key);
        }
    }

    #[test]
    fn configuration_errors_exclude_supplied_values() {
        let supplied_value = "unrecognized-log-directive";
        let error = parse_log_filter(Some(format!("{supplied_value}=invalid-level"))).unwrap_err();
        assert_eq!(error.key, "RUST_LOG");
        assert!(!error.to_string().contains(supplied_value));

        let supplied_value = "sample-sensitive-url";
        let error = ApiConfig::load(&move |_| Ok(Some(supplied_value.to_owned())))
            .err()
            .unwrap();
        assert!(!error.to_string().contains(supplied_value));
    }
}
