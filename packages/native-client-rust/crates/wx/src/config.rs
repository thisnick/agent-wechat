//! Server settings are independent of HTTP-client selections and profile contents.
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    net::SocketAddr,
    path::{Path, PathBuf},
};

#[derive(Default, Clone)]
pub struct Overrides {
    pub server_config: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    pub token_file: Option<PathBuf>,
    pub listen: Option<SocketAddr>,
    pub network_listen: Option<SocketAddr>,
    pub tls_cert_file: Option<PathBuf>,
    pub tls_key_file: Option<PathBuf>,
}

/// Captured once by the executable; pure resolution avoids process-global test state.
#[derive(Default, Clone)]
pub struct Environment {
    pub home: Option<PathBuf>,
    pub config_home: Option<PathBuf>,
    pub data_home: Option<PathBuf>,
    pub server_config: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    pub computer_name: Option<std::ffi::OsString>,
}

impl Environment {
    pub fn capture() -> Self {
        fn value(name: &str) -> Option<PathBuf> {
            std::env::var_os(name)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
        }
        Self {
            home: value("HOME").or_else(|| value("USERPROFILE")),
            config_home: value("XDG_CONFIG_HOME").or_else(|| {
                if cfg!(windows) {
                    value("APPDATA")
                } else {
                    None
                }
            }),
            data_home: value("XDG_DATA_HOME").or_else(|| {
                if cfg!(windows) {
                    value("LOCALAPPDATA")
                } else {
                    None
                }
            }),
            server_config: value("AGENT_WECHAT_SERVER_CONFIG"),
            data_dir: value("AGENT_WECHAT_DATA_DIR"),
            computer_name: std::env::var_os("AGENT_WECHAT_COMPUTER_NAME").filter(|s| !s.is_empty()),
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FileConfig {
    schema_version: Option<u32>,
    data_dir: Option<PathBuf>,
    token_file: Option<PathBuf>,
    listen: Option<SocketAddr>,
    network_listen: Option<SocketAddr>,
    tls_cert_file: Option<PathBuf>,
    tls_key_file: Option<PathBuf>,
    storage_key_file: Option<PathBuf>,
    profile_format_key_file: Option<PathBuf>,
    session_renewal_seconds: Option<u64>,
    computer_name: Option<String>,
    allow_unsafe_protocol: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerConfig {
    pub schema_version: u32,
    pub config_file: PathBuf,
    pub config_present: bool,
    pub data_dir: PathBuf,
    pub token_file: PathBuf,
    pub token_explicit: bool,
    pub storage_key_file: Option<PathBuf>,
    pub profile_format_key_file: Option<PathBuf>,
    pub listen: SocketAddr,
    pub network_listen: Option<SocketAddr>,
    pub tls_cert_file: Option<PathBuf>,
    pub tls_key_file: Option<PathBuf>,
    /// Seconds between scheduled session renewals; `0` turns them off and `None`
    /// keeps the backend's default.
    pub session_renewal_seconds: Option<u64>,
    /// Device name reported to WeChat for every login and session renewal.
    pub computer_name: String,
    /// Enable the opt-in `/unsafe/*` routes (file-only, off by default).
    pub allow_unsafe_protocol: bool,
}

impl ServerConfig {
    /// Construct a fallback config used by diagnostics when `server/config.toml` cannot be loaded.
    pub fn fallback(
        config_file: PathBuf,
        config_present: bool,
        data_dir: PathBuf,
        token_file: PathBuf,
        token_explicit: bool,
        listen: SocketAddr,
    ) -> Self {
        Self {
            schema_version: 1,
            config_present,
            config_file,
            data_dir,
            token_file,
            token_explicit,
            storage_key_file: None,
            profile_format_key_file: None,
            listen,
            network_listen: None,
            tls_cert_file: None,
            tls_key_file: None,
            session_renewal_seconds: None,
            computer_name: wechat_core::Core::DEFAULT_COMPUTER_NAME.to_owned(),
            allow_unsafe_protocol: false,
        }
    }
}

fn absolute(path: &Path, base: &Path) -> Result<PathBuf> {
    if path.as_os_str().is_empty() || path.starts_with("~") {
        bail!("invalid path; expand the home directory explicitly");
    }
    Ok(if path.is_absolute() {
        path.to_owned()
    } else {
        base.join(path)
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DataDirSource {
    Flag,
    Env,
    ServerConfig,
    XdgDataHome,
    Default,
}

impl DataDirSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::Flag => "--data-dir",
            Self::Env => "AGENT_WECHAT_DATA_DIR",
            Self::ServerConfig => "server config",
            Self::XdgDataHome => "XDG_DATA_HOME",
            Self::Default => "default",
        }
    }
}

pub fn default_config_file(env: &Environment) -> Option<PathBuf> {
    let home = env.home.as_ref().filter(|p| p.is_absolute());
    let config_root = env
        .config_home
        .as_ref()
        .filter(|p| p.is_absolute())
        .cloned()
        .or_else(|| home.map(|p| p.join(".config")));
    config_root.map(|root| root.join("agent-wechat/server/config.toml"))
}

pub fn default_data_dir(env: &Environment) -> Option<(PathBuf, DataDirSource)> {
    if let Some(data_home) = env.data_home.as_ref().filter(|p| p.is_absolute()) {
        return Some((data_home.join("agent-wechat"), DataDirSource::XdgDataHome));
    }
    env.home.as_ref().filter(|p| p.is_absolute()).map(|home| {
        (
            home.join(".local/share/agent-wechat"),
            DataDirSource::Default,
        )
    })
}

pub fn resolve(flags: &Overrides, env: &Environment, cwd: &Path) -> Result<ServerConfig> {
    resolve_with_source(flags, env, cwd).map(|(config, _)| config)
}

pub fn resolve_with_source(
    flags: &Overrides,
    env: &Environment,
    cwd: &Path,
) -> Result<(ServerConfig, DataDirSource)> {
    if !cwd.is_absolute() {
        bail!("working directory must be absolute");
    }
    let explicit = flags.server_config.as_ref().or(env.server_config.as_ref());
    let config_file = match explicit {
        Some(p) => absolute(p, cwd)?,
        None => default_config_file(env).context("HOME or absolute XDG_CONFIG_HOME is required")?,
    };
    let (file, present) = match std::fs::File::open(&config_file) {
        Ok(input) => {
            let mut text = String::new();
            input
                .take(64 * 1024 + 1)
                .read_to_string(&mut text)
                .context("cannot read server configuration")?;
            // TOML errors can quote secret-bearing source lines; do not include them.
            if text.len() > 64 * 1024 {
                bail!("server configuration is too large");
            }
            let file: FileConfig = toml::from_str(&text)
                .map_err(|_| anyhow::anyhow!("invalid server configuration"))?;
            if file.schema_version != Some(1) {
                bail!("unsupported server configuration schemaVersion");
            }
            (file, true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && explicit.is_none() => {
            (FileConfig::default(), false)
        }
        Err(e) => return Err(e).context("cannot read selected server configuration"),
    };
    let base = config_file
        .parent()
        .context("configuration path has no parent")?;
    let (data_dir, source) = if let Some(p) = flags.data_dir.as_ref() {
        (absolute(p, cwd)?, DataDirSource::Flag)
    } else if let Some(p) = env.data_dir.as_ref() {
        (absolute(p, cwd)?, DataDirSource::Env)
    } else if let Some(p) = &file.data_dir {
        (absolute(p, base)?, DataDirSource::ServerConfig)
    } else {
        default_data_dir(env).context("HOME or absolute XDG_DATA_HOME is required")?
    };
    let token_explicit = flags.token_file.is_some() || file.token_file.is_some();
    let token_file = match (&flags.token_file, &file.token_file) {
        (Some(p), _) => absolute(p, cwd)?,
        (_, Some(p)) => absolute(p, base)?,
        _ => data_dir.join("api-token"),
    };
    let storage_key_file = file
        .storage_key_file
        .as_ref()
        .map(|p| absolute(p, base))
        .transpose()?;
    let profile_format_key_file = file
        .profile_format_key_file
        .as_ref()
        .map(|p| absolute(p, base))
        .transpose()?;
    let listen = flags
        .listen
        .or(file.listen)
        .unwrap_or_else(|| "127.0.0.1:6174".parse().unwrap());
    if !listen.ip().is_loopback() {
        bail!("--listen must be loopback; use --network-listen with TLS for network access");
    }
    let network_listen = flags.network_listen.or(file.network_listen);
    let tls_cert_file = flags
        .tls_cert_file
        .as_ref()
        .map(|p| absolute(p, cwd))
        .or_else(|| file.tls_cert_file.as_ref().map(|p| absolute(p, base)))
        .transpose()?;
    let tls_key_file = flags
        .tls_key_file
        .as_ref()
        .map(|p| absolute(p, cwd))
        .or_else(|| file.tls_key_file.as_ref().map(|p| absolute(p, base)))
        .transpose()?;
    if network_listen.is_some() != (tls_cert_file.is_some() && tls_key_file.is_some())
        || tls_cert_file.is_some() != tls_key_file.is_some()
    {
        bail!("network access requires networkListen, tlsCertFile and tlsKeyFile together");
    }
    if network_listen.is_some_and(|address| address.port() == 0 || address.port() == listen.port())
    {
        bail!("network listener requires a separate, nonzero port");
    }
    let file_computer_name = file
        .computer_name
        .as_deref()
        .map(wechat_core::Core::check_computer_name)
        .transpose()
        .context("invalid computerName in server configuration")?;
    let env_computer_name = match &env.computer_name {
        Some(raw) => {
            let text = raw
                .to_str()
                .context("AGENT_WECHAT_COMPUTER_NAME must be valid UTF-8")?;
            Some(
                wechat_core::Core::check_computer_name(text)
                    .context("invalid AGENT_WECHAT_COMPUTER_NAME")?,
            )
        }
        None => None,
    };
    let computer_name = env_computer_name
        .or(file_computer_name)
        .unwrap_or_else(|| wechat_core::Core::DEFAULT_COMPUTER_NAME.to_owned());
    Ok((
        ServerConfig {
            schema_version: 1,
            config_file,
            config_present: present,
            data_dir,
            token_file,
            token_explicit,
            storage_key_file,
            profile_format_key_file,
            listen,
            network_listen,
            tls_cert_file,
            tls_key_file,
            session_renewal_seconds: file.session_renewal_seconds,
            computer_name,
            allow_unsafe_protocol: file.allow_unsafe_protocol.unwrap_or(false),
        },
        source,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_are_pure_and_separate_config_from_data() {
        let t = tempfile::tempdir().unwrap();
        let env = Environment {
            home: Some(t.path().to_owned()),
            ..Default::default()
        };
        let c = resolve(&Overrides::default(), &env, t.path()).unwrap();
        assert_eq!(
            c.config_file,
            t.path().join(".config/agent-wechat/server/config.toml")
        );
        assert_eq!(c.data_dir, t.path().join(".local/share/agent-wechat"));
        assert!(!c.data_dir.exists());
    }
    #[test]
    fn flags_env_file_and_relative_paths_have_defined_precedence() {
        let t = tempfile::tempdir().unwrap();
        let config = t.path().join("server.toml");
        std::fs::write(
            &config,
            "schemaVersion=1\ndataDir='file-data'\ntokenFile='secret'\n",
        )
        .unwrap();
        let env = Environment {
            server_config: Some(config),
            data_dir: Some(t.path().join("env-data")),
            ..Default::default()
        };
        let c = resolve(&Overrides::default(), &env, t.path()).unwrap();
        assert_eq!(c.data_dir, t.path().join("env-data"));
        assert_eq!(c.token_file, t.path().join("secret"));
        let flags = Overrides {
            data_dir: Some(t.path().join("flag-data")),
            ..Default::default()
        };
        assert_eq!(
            resolve(&flags, &env, t.path()).unwrap().data_dir,
            t.path().join("flag-data")
        );
    }
    #[test]
    fn session_renewal_seconds_comes_from_the_file() {
        let t = tempfile::tempdir().unwrap();
        let config = t.path().join("server.toml");
        let env = Environment {
            home: Some(t.path().to_owned()),
            server_config: Some(config.clone()),
            ..Default::default()
        };
        std::fs::write(&config, "schemaVersion=1\n").unwrap();
        let unset = resolve(&Overrides::default(), &env, t.path()).unwrap();
        assert_eq!(unset.session_renewal_seconds, None);
        std::fs::write(&config, "schemaVersion=1\nsessionRenewalSeconds=0\n").unwrap();
        let off = resolve(&Overrides::default(), &env, t.path()).unwrap();
        assert_eq!(off.session_renewal_seconds, Some(0));
        std::fs::write(&config, "schemaVersion=1\nsessionRenewalSeconds=-1\n").unwrap();
        assert!(resolve(&Overrides::default(), &env, t.path()).is_err());
    }
    #[test]
    fn computer_name_follows_env_then_file_then_default_and_validates() {
        let t = tempfile::tempdir().unwrap();
        let config = t.path().join("server.toml");
        let base_env = Environment {
            home: Some(t.path().to_owned()),
            server_config: Some(config.clone()),
            ..Default::default()
        };
        std::fs::write(&config, "schemaVersion=1\n").unwrap();
        assert_eq!(
            resolve(&Overrides::default(), &base_env, t.path())
                .unwrap()
                .computer_name,
            "agent-wechat"
        );
        std::fs::write(&config, "schemaVersion=1\ncomputerName='  Home Box  '\n").unwrap();
        assert_eq!(
            resolve(&Overrides::default(), &base_env, t.path())
                .unwrap()
                .computer_name,
            "Home Box"
        );
        let env_override = Environment {
            computer_name: Some("  Work Linux  ".into()),
            ..base_env.clone()
        };
        assert_eq!(
            resolve(&Overrides::default(), &env_override, t.path())
                .unwrap()
                .computer_name,
            "Work Linux"
        );
        for bad in ["", "   ", "bad\nname", &"a".repeat(101)] {
            std::fs::write(&config, format!("schemaVersion=1\ncomputerName={bad:?}\n")).unwrap();
            assert!(resolve(&Overrides::default(), &base_env, t.path()).is_err());
        }
        std::fs::write(&config, "schemaVersion=1\n").unwrap();
        for bad in ["   ", "bad\0name", &"a".repeat(101)] {
            let bad_env = Environment {
                computer_name: Some(bad.into()),
                ..base_env.clone()
            };
            assert!(resolve(&Overrides::default(), &bad_env, t.path()).is_err());
        }
    }
    #[test]
    fn explicit_missing_unknown_and_newer_configs_fail_before_mutation() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("server.toml");
        let flags = Overrides {
            server_config: Some(p.clone()),
            ..Default::default()
        };
        assert!(resolve(&flags, &Environment::default(), t.path()).is_err());
        for text in [
            "schemaVersion=2",
            "schemaVersion=1\nunknown='secret'",
            "bad = [",
        ] {
            std::fs::write(&p, text).unwrap();
            assert!(resolve(&flags, &Environment::default(), t.path()).is_err());
        }
        assert_eq!(std::fs::read_dir(t.path()).unwrap().count(), 1);
    }
    #[test]
    fn network_listener_requires_complete_tls_and_separate_port() {
        let temporary = tempfile::tempdir().unwrap();
        let environment = Environment {
            home: Some(temporary.path().to_owned()),
            ..Default::default()
        };
        let mut flags = Overrides {
            network_listen: Some("0.0.0.0:7443".parse().unwrap()),
            ..Default::default()
        };
        assert!(resolve(&flags, &environment, temporary.path()).is_err());
        flags.tls_cert_file = Some("certificate.pem".into());
        assert!(resolve(&flags, &environment, temporary.path()).is_err());
        flags.tls_key_file = Some("private-key.pem".into());
        let resolved = resolve(&flags, &environment, temporary.path()).unwrap();
        assert_eq!(resolved.listen, "127.0.0.1:6174".parse().unwrap());
        assert_eq!(
            resolved.tls_cert_file.unwrap(),
            temporary.path().join("certificate.pem")
        );
        flags.network_listen = Some("0.0.0.0:6174".parse().unwrap());
        assert!(resolve(&flags, &environment, temporary.path()).is_err());
    }
    #[test]
    fn relative_xdg_is_ignored_and_remote_listener_rejected() {
        let t = tempfile::tempdir().unwrap();
        let env = Environment {
            home: Some(t.path().into()),
            config_home: Some("relative".into()),
            ..Default::default()
        };
        assert!(resolve(&Overrides::default(), &env, t.path())
            .unwrap()
            .config_file
            .starts_with(t.path()));
        assert!(resolve(
            &Overrides {
                listen: Some("0.0.0.0:6174".parse().unwrap()),
                ..Default::default()
            },
            &env,
            t.path()
        )
        .is_err());
    }
    #[test]
    fn allow_unsafe_protocol_defaults_false_and_reads_from_server_config_only() {
        let t = tempfile::tempdir().unwrap();
        let env = Environment {
            home: Some(t.path().to_owned()),
            ..Default::default()
        };
        assert!(
            !resolve(&Overrides::default(), &env, t.path())
                .unwrap()
                .allow_unsafe_protocol
        );

        let cfg_path = t.path().join("server.toml");
        std::fs::write(&cfg_path, "schemaVersion = 1\nallowUnsafeProtocol = true\n").unwrap();
        let resolved = resolve(
            &Overrides {
                server_config: Some(cfg_path),
                ..Default::default()
            },
            &env,
            t.path(),
        )
        .unwrap();
        assert!(resolved.allow_unsafe_protocol);
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientConfig {
    pub schema_version: u32,
    pub endpoint: String,
    pub token_file: PathBuf,
    pub account: Option<String>,
}
