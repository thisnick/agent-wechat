//! End-to-end tests for `wx daemon start`, `restart`, `stop`, `install` and `uninstall`.
use serde_json::Value;
use std::{
    net::{Ipv4Addr, TcpListener},
    path::{Path, PathBuf},
    process::{Command, Output},
};

fn free_port() -> u16 {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

struct DaemonEnv {
    home: PathBuf,
    config_home: PathBuf,
    runtime_dir: PathBuf,
    data_dir: PathBuf,
    listen: String,
    started: bool,
}

impl DaemonEnv {
    fn new(root: &Path) -> Self {
        let home = root.join("home");
        let config_home = home.join(".config");
        let runtime_dir = root.join("runtime");
        let data_dir = root.join("data");
        std::fs::create_dir_all(&config_home).unwrap();
        std::fs::create_dir_all(&runtime_dir).unwrap();
        Self {
            home,
            config_home,
            runtime_dir,
            data_dir,
            listen: format!("127.0.0.1:{}", free_port()),
            started: false,
        }
    }

    fn cmd(&self, args: &[&str]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_wx"));
        command
            .arg("--json")
            .arg("--data-dir")
            .arg(&self.data_dir)
            .arg("--listen")
            .arg(&self.listen)
            .args(args)
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", &self.config_home)
            .env("XDG_DATA_HOME", self.home.join(".local/share"))
            .env("XDG_RUNTIME_DIR", &self.runtime_dir)
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .env_remove("AGENT_WECHAT_TOKEN")
            .env_remove("AGENT_WECHAT_TOKEN_FILE")
            .env_remove("AGENT_WECHAT_SERVER_CONFIG")
            .env_remove("AGENT_WECHAT_DATA_DIR")
            .env_remove("AGENT_WECHAT_COMPUTER_NAME")
            .env_remove("AGENT_WECHAT_CONFIG")
            .env_remove("AGENT_WECHAT_URL")
            .env_remove("AGENT_WECHAT_SERVER");
        command.output().unwrap()
    }

    fn run_json(&self, args: &[&str]) -> Value {
        let out = self.cmd(args);
        assert!(
            out.status.success(),
            "wx {:?} failed ({}): stdout={} stderr={}",
            args,
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }
}

impl Drop for DaemonEnv {
    fn drop(&mut self) {
        if self.started {
            let _ = self.cmd(&["daemon", "stop"]);
        }
    }
}

#[test]
fn daemon_restart_install_refusal_and_uninstall_preserve_ownership_and_data() {
    let root = wechat_platform::private_tempdir("wx-daemon-lifecycle-").unwrap();
    let mut env = DaemonEnv::new(root.path());

    #[cfg(target_os = "linux")]
    {
        let preview = env.run_json(&["daemon", "install", "--dry-run"]);
        assert_eq!(preview["dryRun"], true);
        assert_eq!(preview["unitName"], "agent-wechat-native.service");
        let unit = preview["unit"].as_str().unwrap();
        assert!(unit.contains("ExecStart="));
        assert!(unit.contains("ReadWritePaths="));
        assert!(unit.contains("ProtectHome=read-only"));
    }

    let first = env.run_json(&["daemon", "start"]);
    env.started = true;
    let pid1 = first["pid"].as_u64().unwrap();
    let server_id = first["serverId"].as_str().unwrap().to_owned();

    // Installing while `wx daemon start` owns the data folder must refuse.
    #[cfg(target_os = "linux")]
    {
        let refused = env.cmd(&["daemon", "install", "--yes"]);
        assert!(!refused.status.success());
        let combined = format!(
            "{}{}",
            String::from_utf8_lossy(&refused.stdout),
            String::from_utf8_lossy(&refused.stderr)
        );
        assert!(
            combined.contains("wx daemon stop"),
            "expected stop guidance in: {combined}"
        );
    }

    // Even if a stopped unit file exists for this data folder, `wx daemon restart`
    // must restart the live `process.json`-owned daemon rather than failing.
    #[cfg(target_os = "linux")]
    let unit_file = {
        let preview = env.run_json(&["daemon", "install", "--dry-run"]);
        let unit_path = PathBuf::from(preview["unitPath"].as_str().unwrap());
        std::fs::create_dir_all(unit_path.parent().unwrap()).unwrap();
        std::fs::write(&unit_path, preview["unit"].as_str().unwrap()).unwrap();
        unit_path
    };

    let restarted = env.run_json(&["daemon", "restart"]);
    let pid2 = restarted["pid"].as_u64().unwrap();
    assert_ne!(pid1, pid2, "restart must launch a new daemon process");
    assert_eq!(restarted["serverId"].as_str().unwrap(), server_id);
    assert_eq!(restarted["state"], "ready");

    let stopped = env.run_json(&["daemon", "stop"]);
    env.started = false;
    assert_eq!(stopped["state"], "stopped");
    assert_eq!(stopped["logout"], false);

    // Uninstall removes the stopped unit file while preserving registry data,
    // and is idempotent when already absent.
    #[cfg(target_os = "linux")]
    {
        assert!(unit_file.is_file());
        let removed = env.run_json(&["daemon", "uninstall"]);
        assert_eq!(removed["state"], "uninstalled");
        assert_eq!(removed["dataPreserved"], true);
        assert!(!unit_file.exists());
        assert!(env.data_dir.join("registry.sqlite").is_file());

        let again = env.run_json(&["daemon", "uninstall"]);
        assert_eq!(again["state"], "not_installed");
        assert_eq!(again["dataPreserved"], true);
    }
}

#[test]
fn config_show_reports_computer_name_and_empty_env_falls_back() {
    let root = wechat_platform::private_tempdir("wx-config-show-").unwrap();
    let env = DaemonEnv::new(root.path());
    let default = env.run_json(&["config", "show"]);
    assert_eq!(default["computerName"], "agent-wechat");

    let cfg_path = env.config_home.join("agent-wechat/server/config.toml");
    std::fs::create_dir_all(cfg_path.parent().unwrap()).unwrap();
    std::fs::write(
        &cfg_path,
        "schemaVersion = 1\ncomputerName = \"Home Box\"\n",
    )
    .unwrap();

    let from_toml = env.run_json(&["config", "show"]);
    assert_eq!(from_toml["computerName"], "Home Box");

    let run_with_computer_env = |value: &str| {
        Command::new(env!("CARGO_BIN_EXE_wx"))
            .arg("--json")
            .arg("--data-dir")
            .arg(&env.data_dir)
            .arg("--listen")
            .arg(&env.listen)
            .args(["config", "show"])
            .env("HOME", &env.home)
            .env("XDG_CONFIG_HOME", &env.config_home)
            .env("XDG_DATA_HOME", env.home.join(".local/share"))
            .env("XDG_RUNTIME_DIR", &env.runtime_dir)
            .env("AGENT_WECHAT_COMPUTER_NAME", value)
            .env_remove("AGENT_WECHAT_SERVER_CONFIG")
            .env_remove("AGENT_WECHAT_DATA_DIR")
            .output()
            .unwrap()
    };

    // Empty env var is treated as unset and falls back to server/config.toml.
    let empty_env = run_with_computer_env("");
    assert!(empty_env.status.success());
    let empty_json: Value = serde_json::from_slice(&empty_env.stdout).unwrap();
    assert_eq!(empty_json["computerName"], "Home Box");

    // Non-empty env var overrides server/config.toml and is trimmed.
    let override_env = run_with_computer_env("  Env Box  ");
    assert!(override_env.status.success());
    let override_json: Value = serde_json::from_slice(&override_env.stdout).unwrap();
    assert_eq!(override_json["computerName"], "Env Box");

    // Whitespace-only env var fails configuration validation with exit code 2.
    let invalid_env = run_with_computer_env("   ");
    assert_eq!(invalid_env.status.code(), Some(2));
}
