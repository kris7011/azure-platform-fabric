use std::{env, net::SocketAddr, str::FromStr, time::Duration};

use platform_application::execution::RetryPolicy;
use sqlx::{
    ConnectOptions,
    postgres::{PgConnectOptions, PgSslMode},
};
use thiserror::Error;
use tracing_subscriber::EnvFilter;
use url::Url;
use uuid::Uuid;

#[derive(Debug, Error)]
#[error("configuration error in {key}: {requirement}")]
pub struct ConfigError {
    key: &'static str,
    requirement: &'static str,
}

type ReadEnv = dyn Fn(&'static str) -> Result<Option<String>, ConfigError>;

pub struct ApiConfig {
    pub listen_addr: SocketAddr,
    pub database: DatabaseConfig,
    pub readiness_timeout: Duration,
    pub shutdown_timeout: Duration,
}

pub struct DatabaseConfig {
    pub options: PgConnectOptions,
    pub max_connections: u32,
    pub acquire_timeout: Duration,
}

impl ApiConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::load(&read_env)
    }

    fn load(read: &ReadEnv) -> Result<Self, ConfigError> {
        let database = DatabaseConfig::load(read)?;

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

impl DatabaseConfig {
    fn load(read: &ReadEnv) -> Result<Self, ConfigError> {
        let key = "DATABASE_URL";
        let options = read(key)?.and_then(|value| database_options(&value)).ok_or(ConfigError {
            key,
            requirement: "provide a PostgreSQL URL with a host, user, database and supported TLS parameters",
        })?;
        let key = "PGHOSTADDR";
        if read(key)?.is_some_and(|value| !value.is_empty()) {
            return Err(ConfigError {
                key,
                requirement: "unset this variable and put the database host in DATABASE_URL",
            });
        }
        Ok(Self {
            options,
            max_connections: number(read, "DATABASE_MAX_CONNECTIONS", 10, 1, 100)?,
            acquire_timeout: Duration::from_millis(number(
                read,
                "DATABASE_ACQUIRE_TIMEOUT_MS",
                3_000,
                100,
                60_000,
            )?),
        })
    }
}

pub struct WorkerConfig {
    pub database: DatabaseConfig,
    pub identity: Uuid,
    pub poll_interval: Duration,
    pub lease: Duration,
    pub retry: RetryPolicy,
    pub max_attempts: i16,
    pub concurrency: usize,
    pub shutdown_timeout: Duration,
}

impl WorkerConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::load(&read_env)
    }

    fn load(read: &ReadEnv) -> Result<Self, ConfigError> {
        let database = DatabaseConfig::load(read)?;
        let key = "WORKER_ID";
        let identity = match read(key)? {
            None => Uuid::new_v4(),
            Some(value) => Uuid::try_parse(&value)
                .ok()
                .filter(|id| value.len() == 36 && !id.is_nil())
                .ok_or(ConfigError {
                    key,
                    requirement: "provide a hyphenated non-nil UUID",
                })?,
        };
        let base = Duration::from_millis(number(read, "WORKER_RETRY_BASE_MS", 500, 25, 60_000)?);
        let cap =
            Duration::from_millis(number(read, "WORKER_RETRY_MAX_MS", 30_000, 25, 3_600_000)?);
        let retry = RetryPolicy::new(base, cap).ok_or(ConfigError {
            key: "WORKER_RETRY_MAX_MS",
            requirement: "use a limit at least as large as WORKER_RETRY_BASE_MS",
        })?;
        Ok(Self {
            database,
            identity,
            poll_interval: Duration::from_millis(number(read, "WORKER_POLL_MS", 250, 25, 10_000)?),
            lease: Duration::from_secs(number(read, "WORKER_LEASE_SECS", 20, 2, 300)?),
            retry,
            max_attempts: number(read, "WORKER_MAX_ATTEMPTS", 4, 1, 20)?,
            concurrency: number(read, "WORKER_CONCURRENCY", 2, 1, 16)?,
            shutdown_timeout: Duration::from_secs(number(read, "WORKER_SHUTDOWN_SECS", 8, 1, 60)?),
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
        assert_eq!(config.database.max_connections, 10);
        assert_eq!(config.database.options.get_port(), 5432);
        assert!(matches!(
            config.database.options.get_ssl_mode(),
            PgSslMode::VerifyFull
        ));
        assert_eq!(config.readiness_timeout, Duration::from_secs(1));
        assert_eq!(config.database.acquire_timeout, Duration::from_secs(3));
        assert_eq!(config.shutdown_timeout, Duration::from_secs(10));
    }

    #[test]
    fn validates_worker_identity_retry_and_lease_ranges() {
        let config =
            WorkerConfig::load(&|key| Ok((key == "DATABASE_URL").then(|| URL.to_owned()))).unwrap();
        assert_eq!((config.max_attempts, config.concurrency), (4, 2));
        assert_eq!(config.lease, Duration::from_secs(20));
        for (key, value) in [
            ("WORKER_ID", "private"),
            ("WORKER_LEASE_SECS", "1"),
            ("WORKER_CONCURRENCY", "0"),
            ("WORKER_RETRY_MAX_MS", "25"),
            ("WORKER_MAX_ATTEMPTS", "21"),
        ] {
            let result = WorkerConfig::load(&move |candidate| {
                Ok(match candidate {
                    "DATABASE_URL" => Some(URL.into()),
                    candidate if candidate == key => Some(value.into()),
                    _ => None,
                })
            });
            assert_eq!(result.err().unwrap().key, key);
        }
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
