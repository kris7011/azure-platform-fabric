use std::{env, net::SocketAddr, path::PathBuf, str::FromStr, time::Duration};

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

/// Where telemetry goes. Nothing is exported unless an operator asks for it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TelemetryMode {
    Disabled,
    Otlp { endpoint: String },
}

#[derive(Clone, Debug)]
pub struct TelemetryConfig {
    pub mode: TelemetryMode,
    pub sample_ratio: f64,
    pub export_timeout: Duration,
    pub queue_size: usize,
    pub metric_interval: Duration,
    pub state_interval: Duration,
}

impl TelemetryConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        let sdk_configured =
            env::vars_os().any(|(key, _)| key.to_string_lossy().starts_with("OTEL_"));
        Self::load(&read_env)?.without_sdk_settings(sdk_configured)
    }

    /// SDK variables could redirect an export or add headers and attributes past this validation.
    fn without_sdk_settings(self, sdk_configured: bool) -> Result<Self, ConfigError> {
        if sdk_configured && self.mode != TelemetryMode::Disabled {
            return Err(ConfigError {
                key: "TELEMETRY_MODE",
                requirement: "unset every OTEL_ variable and use the TELEMETRY_ settings",
            });
        }
        Ok(self)
    }

    fn load(read: &ReadEnv) -> Result<Self, ConfigError> {
        let mode = match read("TELEMETRY_MODE")?.as_deref() {
            None | Some("disabled") => TelemetryMode::Disabled,
            Some("otlp") => {
                let key = "TELEMETRY_OTLP_ENDPOINT";
                let endpoint = read(key)?.unwrap_or_else(|| "http://127.0.0.1:4317".to_owned());
                if !local_endpoint(&endpoint) {
                    return Err(ConfigError {
                        key,
                        requirement: "provide http://host:port with a loopback or private address, localhost or a single-label service name",
                    });
                }
                TelemetryMode::Otlp { endpoint }
            }
            Some(_) => {
                return Err(ConfigError {
                    key: "TELEMETRY_MODE",
                    requirement: "use disabled or otlp",
                });
            }
        };
        let key = "TELEMETRY_SAMPLE_RATIO";
        let sample_ratio = read(key)?
            .unwrap_or_else(|| "1".to_owned())
            .parse::<f64>()
            .ok()
            .filter(|ratio| (0.0..=1.0).contains(ratio))
            .ok_or(ConfigError {
                key,
                requirement: "provide a number from 0 to 1",
            })?;
        Ok(Self {
            mode,
            sample_ratio,
            export_timeout: Duration::from_millis(number(
                read,
                "TELEMETRY_EXPORT_TIMEOUT_MS",
                2_000,
                100,
                10_000,
            )?),
            queue_size: number(read, "TELEMETRY_QUEUE_SIZE", 2_048, 64, 8_192)?,
            metric_interval: Duration::from_millis(number(
                read,
                "TELEMETRY_METRIC_INTERVAL_MS",
                5_000,
                500,
                60_000,
            )?),
            state_interval: Duration::from_millis(number(
                read,
                "TELEMETRY_STATE_INTERVAL_MS",
                5_000,
                500,
                60_000,
            )?),
        })
    }
}

/// Telemetry is unauthenticated plaintext, so it may only reach this host or a private network.
fn local_endpoint(value: &str) -> bool {
    let Ok(url) = Url::parse(value) else {
        return false;
    };
    platform_http::is_local(&url) && url.port().is_some()
}

/// A model server that the operator runs. It is never contacted unless the mode asks for it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelConfig {
    pub endpoint: String,
    pub model: String,
    pub timeout: Duration,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AssistanceMode {
    Disabled,
    /// Deterministic explanations without a model.
    Rules,
    Model(ModelConfig),
}

/// Settings of the portal and of advisory features. None of them grants access to anything.
#[derive(Clone, Debug)]
pub struct ExperienceConfig {
    pub assistance: AssistanceMode,
    pub portal_dir: Option<PathBuf>,
    pub grafana_url: Option<String>,
}

impl ExperienceConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::load(&read_env)
    }

    fn load(read: &ReadEnv) -> Result<Self, ConfigError> {
        let assistance = match read("ASSISTANCE_MODE")?.as_deref() {
            Some("disabled") => AssistanceMode::Disabled,
            None | Some("rules") => AssistanceMode::Rules,
            Some("model") => AssistanceMode::Model(ModelConfig::load(read)?),
            Some(_) => {
                return Err(ConfigError {
                    key: "ASSISTANCE_MODE",
                    requirement: "use disabled, rules or model",
                });
            }
        };
        let key = "PORTAL_GRAFANA_URL";
        let grafana_url = read(key)?.filter(|url| !url.is_empty());
        if grafana_url
            .as_deref()
            .is_some_and(|url| !local_endpoint(url))
        {
            return Err(ConfigError {
                key,
                requirement: "provide http://host:port with a loopback or private address, localhost or a single-label service name",
            });
        }
        Ok(Self {
            assistance,
            portal_dir: read("PORTAL_DIR")?
                .filter(|path| !path.is_empty())
                .map(PathBuf::from),
            grafana_url: grafana_url.map(|url| url.trim_end_matches('/').to_owned()),
        })
    }
}

impl ModelConfig {
    fn load(read: &ReadEnv) -> Result<Self, ConfigError> {
        let key = "ASSISTANCE_MODEL_ENDPOINT";
        let endpoint = read(key)?
            .filter(|endpoint| local_endpoint(endpoint))
            .ok_or(ConfigError {
                key,
                requirement: "provide http://host:port with a loopback or private address, localhost or a single-label service name",
            })?;
        let key = "ASSISTANCE_MODEL_NAME";
        let model = read(key)?
            .filter(|name| {
                (1..=100).contains(&name.len())
                    && name.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric()
                            || matches!(byte, b'.' | b'_' | b'-' | b':' | b'/')
                    })
            })
            .ok_or(ConfigError {
                key,
                requirement: "provide a model name of 1 to 100 letters, digits or . _ - : /",
            })?;
        let timeout = number(read, "ASSISTANCE_MODEL_TIMEOUT_MS", 10_000, 200, 60_000)?;
        Ok(Self {
            endpoint,
            model,
            timeout: Duration::from_millis(timeout),
        })
    }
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

    fn telemetry(values: &[(&'static str, &'static str)]) -> Result<TelemetryConfig, ConfigError> {
        let values = values.to_vec();
        TelemetryConfig::load(&move |key| {
            let found = values.iter().find(|(name, _)| *name == key);
            Ok(found.map(|(_, value)| (*value).to_owned()))
        })
    }

    #[test]
    fn telemetry_is_disabled_and_bounded_by_default() {
        let config = telemetry(&[]).unwrap();
        assert_eq!(config.mode, TelemetryMode::Disabled);
        assert_eq!(config.queue_size, 2_048);
        assert_eq!(config.export_timeout, Duration::from_secs(2));
        // An endpoint alone does not enable an export.
        let config = telemetry(&[("TELEMETRY_OTLP_ENDPOINT", "http://127.0.0.1:4317")]).unwrap();
        assert_eq!(config.mode, TelemetryMode::Disabled);
        for (key, value) in [
            ("TELEMETRY_MODE", "on"),
            ("TELEMETRY_MODE", ""),
            ("TELEMETRY_SAMPLE_RATIO", "1.01"),
            ("TELEMETRY_SAMPLE_RATIO", "-0.1"),
            ("TELEMETRY_SAMPLE_RATIO", "NaN"),
            ("TELEMETRY_EXPORT_TIMEOUT_MS", "0"),
            ("TELEMETRY_QUEUE_SIZE", "8193"),
            ("TELEMETRY_METRIC_INTERVAL_MS", "10"),
            ("TELEMETRY_STATE_INTERVAL_MS", "60001"),
        ] {
            assert_eq!(telemetry(&[(key, value)]).unwrap_err().key, key);
        }
    }

    fn experience(
        values: &[(&'static str, &'static str)],
    ) -> Result<ExperienceConfig, ConfigError> {
        let values = values.to_vec();
        ExperienceConfig::load(&move |key| {
            let found = values.iter().find(|(name, _)| *name == key);
            Ok(found.map(|(_, value)| (*value).to_owned()))
        })
    }

    #[test]
    fn no_model_is_contacted_unless_the_operator_asks_for_it() {
        let config = experience(&[]).unwrap();
        assert_eq!(config.assistance, AssistanceMode::Rules);
        assert!(config.portal_dir.is_none() && config.grafana_url.is_none());
        // A model endpoint alone changes nothing.
        let model = [
            ("ASSISTANCE_MODEL_ENDPOINT", "http://127.0.0.1:11434"),
            ("ASSISTANCE_MODEL_NAME", "example:7b"),
        ];
        assert_eq!(
            experience(&model).unwrap().assistance,
            AssistanceMode::Rules
        );
        let enabled = [model[0], model[1], ("ASSISTANCE_MODE", "model")];
        let AssistanceMode::Model(config) = experience(&enabled).unwrap().assistance else {
            panic!("the model mode was not selected");
        };
        assert_eq!(config.timeout, Duration::from_secs(10));
        for (key, value) in [
            ("ASSISTANCE_MODE", "gpt"),
            ("ASSISTANCE_MODEL_ENDPOINT", "http://example.com:80"),
            ("ASSISTANCE_MODEL_ENDPOINT", "https://127.0.0.1:443"),
            ("ASSISTANCE_MODEL_NAME", ""),
            ("ASSISTANCE_MODEL_NAME", "name with spaces"),
            ("ASSISTANCE_MODEL_TIMEOUT_MS", "0"),
            ("PORTAL_GRAFANA_URL", "http://grafana.example.com:3000"),
            ("PORTAL_GRAFANA_URL", "javascript:alert(1)"),
        ] {
            let mut values: Vec<_> = enabled
                .into_iter()
                .filter(|(name, _)| *name != key)
                .collect();
            values.push((key, value));
            assert_eq!(experience(&values).unwrap_err().key, key, "{value}");
        }
    }

    #[test]
    fn enabled_telemetry_refuses_sdk_variables() {
        let disabled = telemetry(&[]).unwrap();
        assert!(disabled.without_sdk_settings(true).is_ok());
        let enabled = || telemetry(&[("TELEMETRY_MODE", "otlp")]).unwrap();
        assert!(enabled().without_sdk_settings(false).is_ok());
        let error = enabled().without_sdk_settings(true).unwrap_err();
        assert_eq!(error.key, "TELEMETRY_MODE");
    }

    #[test]
    fn telemetry_endpoints_stay_on_the_host_or_a_private_network() {
        let endpoint = |value| {
            telemetry(&[
                ("TELEMETRY_MODE", "otlp"),
                ("TELEMETRY_OTLP_ENDPOINT", value),
            ])
        };
        for value in [
            "http://127.0.0.1:4317",
            "http://localhost:4317",
            "http://otel-collector:4317",
            "http://10.1.2.3:4317/",
            "http://192.168.0.2:4317",
            "http://[::1]:4317",
            "http://[fd00::1]:4317",
        ] {
            assert!(endpoint(value).is_ok(), "{value}");
        }
        for value in [
            "https://otel-collector:4317",
            "http://telemetry.example.com:4317",
            "http://collector.internal:4317",
            "http://8.8.8.8:4317",
            "http://169.254.169.254:4317",
            "http://0.0.0.0:4317",
            "http://[2001:db8::1]:4317",
            "http://otel-collector",
            "http://user:secret@otel-collector:4317",
            "http://otel-collector:4317/v1/traces",
            "http://otel-collector:4317?token=secret",
            "otel-collector:4317",
            "",
        ] {
            let error = endpoint(value).unwrap_err();
            assert_eq!(error.key, "TELEMETRY_OTLP_ENDPOINT", "{value}");
            assert!(!error.to_string().contains("secret"));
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
