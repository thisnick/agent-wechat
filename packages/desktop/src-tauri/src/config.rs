use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    path::Path,
};

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Connection {
    pub id: String,
    pub name: String,
    pub endpoint: String,
    pub local: bool,
    pub server_id: Option<String>,
    pub certificate: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NotificationAccount {
    pub server_id: String,
    pub account_id: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Config {
    pub schema_version: u32,
    pub installation_id: String,
    pub active: Option<String>,
    pub connections: Vec<Connection>,
    pub local_port: u16,
    pub network_port: u16,
    pub network_enabled: bool,
    #[serde(default = "enabled")]
    pub notifications_enabled: bool,
    #[serde(default)]
    pub notification_disabled_accounts: Vec<NotificationAccount>,
    #[serde(default = "enabled")]
    pub notification_sound_enabled: bool,
    /// When on, the desktop app POSTs live incoming messages to `webhook_url`.
    #[serde(default)]
    pub webhook_enabled: bool,
    /// HTTP(S) endpoint that receives JSON message posts while the app runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook_url: Option<String>,
    #[serde(default = "enabled")]
    pub automatic_updates: bool,
    #[serde(default)]
    pub update_prereleases: Option<bool>,
    /// UI language for tray and notification text; `None` until the UI reports one.
    #[serde(default)]
    pub language: Option<String>,
    /// Keep this device's hub running while the app uses another hub, so the
    /// command-line tool and other apps can reach it. When off, it runs only
    /// while "This device" is selected. Either way it stops when the app quits.
    #[serde(default)]
    pub keep_local_hub_running: bool,
}
fn enabled() -> bool {
    true
}
impl Default for Config {
    fn default() -> Self {
        Self {
            schema_version: 1,
            installation_id: uuid::Uuid::new_v4().to_string(),
            active: None,
            connections: Vec::new(),
            local_port: 6174,
            network_port: 6175,
            network_enabled: false,
            notifications_enabled: true,
            notification_disabled_accounts: Vec::new(),
            notification_sound_enabled: true,
            webhook_enabled: false,
            webhook_url: None,
            automatic_updates: true,
            update_prereleases: None,
            language: None,
            keep_local_hub_running: false,
        }
    }
}
impl Config {
    pub fn account_notifications_enabled(&self, server: &str, account: &str) -> bool {
        !self
            .notification_disabled_accounts
            .iter()
            .any(|item| item.server_id == server && item.account_id == account)
    }
    pub fn notifications_for(&self, server: &str, account: &str) -> bool {
        self.notifications_enabled && self.account_notifications_enabled(server, account)
    }
    /// Whether live messages should be POSTed to the configured webhook URL.
    pub fn webhook_active(&self) -> bool {
        self.webhook_enabled
            && self
                .webhook_url
                .as_ref()
                .is_some_and(|url| !url.trim().is_empty())
    }
    pub fn set_account_notifications(
        &mut self,
        server: &str,
        account: &str,
        enabled: bool,
    ) -> Result<()> {
        self.notification_disabled_accounts
            .retain(|item| item.server_id != server || item.account_id != account);
        if !enabled {
            self.notification_disabled_accounts
                .push(NotificationAccount {
                    server_id: server.into(),
                    account_id: account.into(),
                });
        }
        self.validate()
    }
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let file = wechat_platform::OpenOptions::new().read(true).open(path)?;
        if !file.metadata()?.is_file() || !wechat_platform::private_file(&file)? {
            bail!("Desktop settings must be private to this user");
        }
        let mut bytes = Vec::new();
        file.take(128 * 1024 + 1).read_to_end(&mut bytes)?;
        if bytes.len() > 128 * 1024 {
            bail!("Desktop settings are too large");
        }
        let config: Self = serde_json::from_slice(&bytes).map_err(|_| {
            anyhow::anyhow!("Cannot read desktop settings; existing data was preserved")
        })?;
        if config.schema_version != 1 {
            bail!("This desktop settings version needs a newer application");
        }
        config.validate()?;
        Ok(config)
    }
    pub fn validate(&self) -> Result<()> {
        let mut accounts = std::collections::HashSet::new();
        if self.notification_disabled_accounts.len() > 1024 {
            bail!("Too many account notification preferences");
        }
        for item in &self.notification_disabled_accounts {
            if item.server_id.is_empty()
                || item.server_id.len() > 256
                || item.server_id.chars().any(char::is_control)
                || item.account_id.is_empty()
                || item.account_id.len() > 128
                || !item
                    .account_id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
                || !accounts.insert((&item.server_id, &item.account_id))
            {
                bail!("Invalid account notification preference");
            }
        }
        uuid::Uuid::parse_str(&self.installation_id).context("Invalid installation identity")?;
        if self.local_port < 1024
            || self.network_port < 1024
            || self.local_port == self.network_port
        {
            bail!("Choose different local and network ports between 1024 and 65535");
        }
        if self.connections.len() > 32 {
            bail!("Too many saved hubs");
        }
        let mut ids = std::collections::HashSet::new();
        for connection in &self.connections {
            if !ids.insert(&connection.id) || connection.id.is_empty() || connection.id.len() > 64 {
                bail!("Invalid saved hub identity");
            }
            endpoint(&connection.endpoint)?;
            if connection.name.is_empty() || connection.name.len() > 128 {
                bail!("Enter a hub name of at most 128 bytes");
            }
            if connection
                .certificate
                .as_ref()
                .is_some_and(|value| value.len() > 64 * 1024)
            {
                bail!("Certificate is too large");
            }
        }
        if let Some(language) = &self.language {
            if crate::i18n::supported(language).is_none() {
                bail!("Unsupported display language");
            }
        }
        match &self.webhook_url {
            Some(url) if !url.trim().is_empty() => {
                webhook_endpoint(url)?;
            }
            Some(_) => bail!("Enter a webhook address"),
            None if self.webhook_enabled => {
                bail!("Enter a webhook address before turning webhooks on")
            }
            None => {}
        }
        Ok(())
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        private_write(path, &serde_json::to_vec_pretty(self)?)
    }
}
pub fn private_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("Missing settings folder")?;
    if parent.exists() {
        if !wechat_platform::owned_path(parent)? || !parent.is_dir() {
            bail!("Desktop settings folder must belong to this user");
        }
        wechat_platform::protect_path(parent, true)?;
    }
    wechat_platform::private_dir(parent)?;
    if path.exists() && !wechat_platform::private_path(path)? {
        bail!("Existing file must be private to this user");
    }
    let mut file = wechat_platform::private_tempfile_in(parent, ".agent-wechat-")?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    wechat_platform::sync_dir(parent)?;
    Ok(())
}
pub fn endpoint(value: &str) -> Result<reqwest::Url> {
    let url = reqwest::Url::parse(value).context("Enter a valid hub address")?;
    let loopback = url.host_str().is_some_and(|host| {
        host == "localhost"
            || host
                .trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
        || !(url.scheme() == "https" || url.scheme() == "http" && loopback)
    {
        bail!("Use an HTTPS hub address, or HTTP on localhost, without a path or credentials");
    }
    Ok(url)
}
/// Accepts an HTTP or HTTPS webhook endpoint, including path and query.
pub fn webhook_endpoint(value: &str) -> Result<reqwest::Url> {
    if value.len() > 2048 || value.chars().any(char::is_control) {
        bail!("Enter a webhook address of at most 2048 characters");
    }
    let url = reqwest::Url::parse(value).context("Enter a valid webhook address")?;
    if url.host_str().is_none() || !(url.scheme() == "http" || url.scheme() == "https") {
        bail!("Use an HTTP or HTTPS webhook address");
    }
    if url.fragment().is_some() {
        bail!("Webhook address must not include a fragment");
    }
    Ok(url)
}
pub fn token(value: &str) -> Result<()> {
    if !(32..=1024).contains(&value.len()) || !value.bytes().all(|byte| byte.is_ascii_graphic()) {
        bail!("Enter a valid access key");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_contain_references_and_survive_reload() {
        let directory = wechat_platform::private_tempdir("desktop-settings-").unwrap();
        let path = directory.path().join("desktop.json");
        let config = Config::load(&path).unwrap();
        config.save(&path).unwrap();
        assert_eq!(
            Config::load(&path).unwrap().installation_id,
            config.installation_id
        );
        assert!(wechat_platform::private_path(&path).unwrap());
        assert!(!std::fs::read_to_string(&path).unwrap().contains("token"));
    }
    #[test]
    fn endpoints_require_verified_transport_without_embedded_keys() {
        for input in [
            "http://192.168.1.2:6175",
            "https://user:key@example.com",
            "https://example.com/v1",
            "https://example.com?key=x",
        ] {
            assert!(endpoint(input).is_err());
        }
        for input in [
            "http://127.0.0.1:6174",
            "http://[::1]:6174",
            "https://example.com",
        ] {
            assert!(endpoint(input).is_ok());
        }
    }
    #[test]
    fn invalid_settings_never_overwrite_existing_bytes() {
        let directory = wechat_platform::private_tempdir("desktop-settings-").unwrap();
        let path = directory.path().join("desktop.json");
        let mut config = Config::default();
        config.save(&path).unwrap();
        let before = std::fs::read(&path).unwrap();
        config.network_port = config.local_port;
        assert!(config.save(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }
    #[test]
    fn notification_sound_defaults_on_and_saved_choice_survives_reload() {
        let mut value = serde_json::to_value(Config::default()).unwrap();
        value
            .as_object_mut()
            .unwrap()
            .remove("notificationSoundEnabled");
        let mut config: Config = serde_json::from_value(value).unwrap();
        assert!(config.notification_sound_enabled);
        let directory = wechat_platform::private_tempdir("desktop-sound-").unwrap();
        let path = directory.path().join("desktop.json");
        config.notification_sound_enabled = false;
        config.save(&path).unwrap();
        assert!(!Config::load(&path).unwrap().notification_sound_enabled);
    }
    #[test]
    fn local_hub_runs_only_when_selected_unless_kept_and_the_choice_survives_reload() {
        let mut value = serde_json::to_value(Config::default()).unwrap();
        value.as_object_mut().unwrap().remove("keepLocalHubRunning");
        let mut config: Config = serde_json::from_value(value).unwrap();
        assert!(!config.keep_local_hub_running);
        let directory = wechat_platform::private_tempdir("desktop-keep-hub-").unwrap();
        let path = directory.path().join("desktop.json");
        config.keep_local_hub_running = true;
        config.save(&path).unwrap();
        assert!(Config::load(&path).unwrap().keep_local_hub_running);
    }
    #[test]
    fn account_notification_overrides_are_local_scoped_and_survive_reload() {
        let mut legacy = serde_json::to_value(Config::default()).unwrap();
        legacy
            .as_object_mut()
            .unwrap()
            .remove("notificationDisabledAccounts");
        let mut config: Config = serde_json::from_value(legacy).unwrap();
        assert!(config.notifications_for("hub-a", "account-a"));
        config
            .set_account_notifications("hub-a", "account-a", false)
            .unwrap();
        assert!(!config.notifications_for("hub-a", "account-a"));
        assert!(config.notifications_for("hub-a", "account-b"));
        assert!(config.notifications_for("hub-b", "account-a"));
        let directory = wechat_platform::private_tempdir("desktop-notifications-").unwrap();
        let path = directory.path().join("desktop.json");
        config.save(&path).unwrap();
        let mut config = Config::load(&path).unwrap();
        assert!(!config.notifications_for("hub-a", "account-a"));
        config.notifications_enabled = false;
        config
            .set_account_notifications("hub-a", "account-a", true)
            .unwrap();
        assert!(config.account_notifications_enabled("hub-a", "account-a"));
        assert!(!config.notifications_for("hub-a", "account-a"));
        config.notifications_enabled = true;
        assert!(config.notifications_for("hub-a", "account-a"));
        assert!(config.notification_disabled_accounts.is_empty());
    }
    #[test]
    fn webhook_settings_require_http_url_and_survive_reload() {
        assert!(webhook_endpoint("https://hooks.example/wechat?token=abc").is_ok());
        assert!(webhook_endpoint("http://127.0.0.1:9000/hook").is_ok());
        assert!(webhook_endpoint("ftp://example.com/hook").is_err());
        assert!(webhook_endpoint("https://example.com/hook#frag").is_err());
        let mut config = Config::default();
        assert!(!config.webhook_active());
        config.webhook_enabled = true;
        assert!(config.validate().is_err());
        config.webhook_url = Some("https://hooks.example/wechat".into());
        config.validate().unwrap();
        assert!(config.webhook_active());
        let directory = wechat_platform::private_tempdir("desktop-webhook-").unwrap();
        let path = directory.path().join("desktop.json");
        config.save(&path).unwrap();
        let loaded = Config::load(&path).unwrap();
        assert!(loaded.webhook_enabled);
        assert_eq!(
            loaded.webhook_url.as_deref(),
            Some("https://hooks.example/wechat")
        );
    }
}
