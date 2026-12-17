//! Configuration loading and validation for the Dalkie daemon and CLI.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

const CONFIG_ENV_VAR: &str = "DALKIE_CONFIG";
const DEFAULT_MAX_PROCESSED_EVENTS: usize = 4_096;
const DEFAULT_STALE_REQUEST_TTL_SECS: u64 = 300;

/// Errors raised when locating, reading, parsing, or validating Dalkie configuration.
#[derive(Debug, Error)]
pub enum ConfigError {
    /// Could not read the configuration file from disk.
    #[error("failed to read config file `{path}`: {source}")]
    ReadFailed {
        path: PathBuf,
        #[source]
        source: io::Error,
    },

    /// Configuration file contained invalid TOML or unknown keys.
    #[error("failed to parse config file `{path}`: {source}")]
    ParseFailed {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },

    /// A required configuration value failed validation.
    #[error("invalid configuration: {0}")]
    Invalid(String),
}

/// Matrix client configuration section (secrets are supplied via environment variables).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MatrixConfig {
    /// Matrix homeserver base URL (for example `https://matrix.example.com`).
    #[serde(default)]
    pub homeserver_url: Option<String>,
    /// Matrix user ID used by this daemon account (for example `@dalkie:example.com`).
    #[serde(default)]
    pub user_id: Option<String>,
    /// Optional human-readable device name displayed during Matrix verification.
    #[serde(default)]
    pub device_name: Option<String>,
    /// Matrix user IDs allowed to send remote prompts to this machine's sessions.
    #[serde(default)]
    pub allowed_users: Vec<String>,
    /// Directory where `matrix-sdk` persists its E2EE crypto and state store.
    #[serde(default)]
    pub crypto_store_path: Option<PathBuf>,
}

/// Runtime configuration for the local Dalkie daemon and CLI commands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Unique identifier for this machine (used for Matrix Space naming and session isolation).
    pub machine_id: String,
    /// Unix domain socket path for local IPC between hooks/CLI and the daemon.
    #[serde(default = "default_socket_path")]
    pub socket_path: PathBuf,
    /// File path for the daemon's local persistent session store.
    #[serde(default = "default_store_path")]
    pub store_path: PathBuf,
    /// Maximum number of processed Matrix event IDs retained for deduplication.
    #[serde(default = "default_max_processed_events")]
    pub max_processed_events: usize,
    /// Maximum age (in seconds) for inbound remote requests before they are rejected as stale.
    #[serde(default = "default_stale_request_ttl_secs")]
    pub stale_request_ttl_secs: u64,
    /// Matrix homeserver and allowlist settings.
    #[serde(default)]
    pub matrix: MatrixConfig,
}

impl Config {
    /// Loads configuration from an explicit path, `DALKIE_CONFIG`, or the default config path.
    ///
    /// When no explicit path is provided and the default file does not exist, falls back to
    /// [`Config::default_for_host`].
    pub fn load(explicit_path: Option<&Path>) -> Result<Self, ConfigError> {
        if let Some(path) = explicit_path {
            return Self::from_file(path);
        }
        if let Some(env_path) = env::var_os(CONFIG_ENV_VAR).filter(|v| !v.is_empty()) {
            return Self::from_file(Path::new(&env_path));
        }
        let default_path = default_config_path();
        if default_path.exists() {
            return Self::from_file(&default_path);
        }
        let fallback = Self::default_for_host();
        fallback.validate()?;
        Ok(fallback)
    }

    /// Reads, parses, and validates a TOML configuration file from disk.
    pub fn from_file(path: &Path) -> Result<Self, ConfigError> {
        let raw = fs::read_to_string(path).map_err(|source| ConfigError::ReadFailed {
            path: path.to_path_buf(),
            source,
        })?;
        let mut config: Self = toml::from_str(&raw).map_err(|source| ConfigError::ParseFailed {
            path: path.to_path_buf(),
            source,
        })?;
        config.machine_id = config.machine_id.trim().to_owned();
        config.validate()?;
        Ok(config)
    }

    /// Creates a minimal local configuration derived from the host environment.
    pub fn default_for_host() -> Self {
        Self {
            machine_id: detect_machine_id(),
            socket_path: default_socket_path(),
            store_path: default_store_path(),
            max_processed_events: DEFAULT_MAX_PROCESSED_EVENTS,
            stale_request_ttl_secs: DEFAULT_STALE_REQUEST_TTL_SECS,
            matrix: MatrixConfig::default(),
        }
    }

    /// Validates all required configuration invariants.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.machine_id.trim().is_empty() {
            return Err(ConfigError::Invalid("machine_id must not be empty".into()));
        }
        if !self.socket_path.is_absolute() {
            return Err(ConfigError::Invalid(
                "socket_path must be an absolute path (`~` is not expanded)".into(),
            ));
        }
        if !self.store_path.is_absolute() {
            return Err(ConfigError::Invalid(
                "store_path must be an absolute path (`~` is not expanded)".into(),
            ));
        }
        if self.max_processed_events == 0 {
            return Err(ConfigError::Invalid(
                "max_processed_events must be greater than 0".into(),
            ));
        }
        if self.stale_request_ttl_secs == 0 {
            return Err(ConfigError::Invalid(
                "stale_request_ttl_secs must be greater than 0".into(),
            ));
        }
        if let Some(url) = &self.matrix.homeserver_url
            && !(url.starts_with("https://") || url.starts_with("http://"))
        {
            return Err(ConfigError::Invalid(
                "matrix.homeserver_url must start with http:// or https://".into(),
            ));
        }
        if let Some(user_id) = &self.matrix.user_id
            && (!user_id.starts_with('@') || !user_id.contains(':'))
        {
            return Err(ConfigError::Invalid(format!(
                "matrix.user_id `{user_id}` must be a Matrix user ID (@user:server)"
            )));
        }
        for user in &self.matrix.allowed_users {
            if !user.starts_with('@') || !user.contains(':') {
                return Err(ConfigError::Invalid(format!(
                    "matrix.allowed_users entry `{user}` must be a Matrix user ID (@user:server)"
                )));
            }
        }
        Ok(())
    }

    /// Resolves the `matrix-sdk` crypto store directory path.
    pub fn resolved_crypto_store_path(&self) -> PathBuf {
        self.matrix
            .crypto_store_path
            .clone()
            .unwrap_or_else(|| default_state_dir().join("matrix-crypto"))
    }
}

/// Returns the default configuration file path (`$XDG_CONFIG_HOME/dalkie/config.toml`).
pub fn default_config_path() -> PathBuf {
    if let Some(xdg) = env_absolute_path("XDG_CONFIG_HOME") {
        return xdg.join("dalkie").join("config.toml");
    }
    home_dir()
        .join(".config")
        .join("dalkie")
        .join("config.toml")
}

/// Returns the default Unix domain socket path for local IPC.
pub fn default_socket_path() -> PathBuf {
    if let Some(runtime) = env_absolute_path("XDG_RUNTIME_DIR") {
        return runtime.join("dalkie.sock");
    }
    default_state_dir().join("dalkie.sock")
}

/// Returns the default session store file path.
pub fn default_store_path() -> PathBuf {
    default_state_dir().join("state.json")
}

fn default_state_dir() -> PathBuf {
    if let Some(xdg) = env_absolute_path("XDG_STATE_HOME") {
        return xdg.join("dalkie");
    }
    home_dir().join(".local").join("state").join("dalkie")
}

fn env_absolute_path(var: &str) -> Option<PathBuf> {
    env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

fn home_dir() -> PathBuf {
    env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

fn detect_machine_id() -> String {
    for key in ["DALKIE_MACHINE_ID", "HOSTNAME", "HOST"] {
        if let Ok(value) = env::var(key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
        }
    }
    "local-machine".to_owned()
}

fn default_max_processed_events() -> usize {
    DEFAULT_MAX_PROCESSED_EVENTS
}

fn default_stale_request_ttl_secs() -> u64 {
    DEFAULT_STALE_REQUEST_TTL_SECS
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn parses_valid_toml_config() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        fs::write(
            &path,
            r#"
machine_id = "macbook-pro"
socket_path = "/tmp/dalkie.sock"
store_path = "/tmp/dalkie-state.json"
max_processed_events = 512
stale_request_ttl_secs = 120

[matrix]
homeserver_url = "https://matrix.example.com"
user_id = "@dalkie:example.com"
allowed_users = ["@wonjae:example.com"]
"#,
        )
        .expect("write config");

        let config = Config::from_file(&path).expect("valid config");
        assert_eq!(config.machine_id, "macbook-pro");
        assert_eq!(config.max_processed_events, 512);
        assert_eq!(config.stale_request_ttl_secs, 120);
        assert_eq!(config.matrix.allowed_users, vec!["@wonjae:example.com"]);
    }

    #[test]
    fn rejects_unknown_keys_and_invalid_values() {
        let dir = tempdir().expect("tempdir");

        let unknown_path = dir.path().join("unknown.toml");
        fs::write(&unknown_path, "machine_id = \"pc\"\nextra_key = true\n")
            .expect("write unknown config");
        assert!(matches!(
            Config::from_file(&unknown_path),
            Err(ConfigError::ParseFailed { .. })
        ));

        let bad_user_path = dir.path().join("bad_user.toml");
        fs::write(
            &bad_user_path,
            "machine_id = \"pc\"\n[matrix]\nallowed_users = [\"wonjae\"]\n",
        )
        .expect("write bad user config");
        assert!(matches!(
            Config::from_file(&bad_user_path),
            Err(ConfigError::Invalid(_))
        ));

        let invalid_utf8_path = dir.path().join("invalid_utf8.toml");
        fs::write(&invalid_utf8_path, [0xff, 0xfe, 0x00]).expect("write invalid utf8");
        assert!(matches!(
            Config::from_file(&invalid_utf8_path),
            Err(ConfigError::ReadFailed { .. })
        ));

        let relative_socket_path = dir.path().join("relative.toml");
        fs::write(
            &relative_socket_path,
            "machine_id = \"pc\"\nsocket_path = \"~/dalkie.sock\"\n",
        )
        .expect("write relative socket config");
        assert!(matches!(
            Config::from_file(&relative_socket_path),
            Err(ConfigError::Invalid(_))
        ));
    }
}
