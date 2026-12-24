//! Daemon-wide WeChat device name (`computerName`) configuration and validation.

use crate::Core;
use anyhow::Result;
use wechat_error::codes;

impl Core {
    /// Default device name reported to WeChat during login and session renewal.
    pub const DEFAULT_COMPUTER_NAME: &str = "agent-wechat";

    /// Check and normalize a daemon computer name without a core: trimmed,
    /// non-empty, at most 100 UTF-8 bytes and free of control characters.
    pub fn check_computer_name(name: &str) -> Result<String> {
        let trimmed = name.trim();
        anyhow::ensure!(
            !trimmed.is_empty() && trimmed.len() <= 100 && !trimmed.chars().any(char::is_control),
            codes::INVALID_COMPUTER_NAME
        );
        Ok(trimmed.to_owned())
    }

    /// Set the device name reported to WeChat for every login and session
    /// renewal on this daemon. Call it before the account workers start.
    pub fn configure_computer_name(&self, name: &str) -> Result<()> {
        let checked = Self::check_computer_name(name)?;
        *self
            .computer_name
            .lock()
            .map_err(|_| anyhow::anyhow!("computer name configuration unavailable"))? = checked;
        Ok(())
    }

    /// The configured device name reported to WeChat for this daemon.
    pub(crate) fn computer_name(&self) -> String {
        self.computer_name
            .lock()
            .map(|name| name.clone())
            .unwrap_or_else(|_| Self::DEFAULT_COMPUTER_NAME.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        upstream::{LoginChallenge, Upstream, UpstreamKind},
        LoginRequest, LoginStrategy, Store,
    };
    use anyhow::Result;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use wechat_error::ErrorCode;
    use wechat_protocol::{AccountState, DeviceProfile, Heartbeat, LoginStatus, NativeOptions};
    use wechat_store::Operation;

    const STALE_SESSION_KEY: u8 = 2;
    const RENEWED_SESSION_KEY: u8 = 77;
    // A guard against a hang, not a timing check.
    const WAIT_DEADLINE: Duration = Duration::from_secs(20);

    #[derive(Default)]
    struct RecordedNames {
        qr_logins: Mutex<Vec<String>>,
        saved_logins: Mutex<Vec<String>>,
        renewals: Mutex<Vec<String>>,
        reject_heartbeat: std::sync::atomic::AtomicBool,
        reached_upstream: tokio::sync::Notify,
    }

    struct StubChallenge;

    impl LoginChallenge for StubChallenge {
        fn qr_png(&self) -> &[u8] {
            &[]
        }
        fn expires_at(&self) -> u32 {
            u32::MAX
        }
        fn poll(
            &mut self,
            _deadline: Instant,
            _cancelled: Box<dyn Fn() -> bool + Send + Sync>,
        ) -> Result<LoginStatus> {
            Ok(LoginStatus::Cancelled)
        }
        fn complete(&mut self) -> Result<AccountState> {
            anyhow::bail!("unused")
        }
        fn refresh(&self) -> Result<Box<dyn LoginChallenge>> {
            anyhow::bail!("unused")
        }
    }

    impl Upstream for RecordedNames {
        fn kind(&self) -> UpstreamKind {
            UpstreamKind::Native
        }
        fn start_qr_login(
            &self,
            _account: &str,
            _options: NativeOptions,
            _device: DeviceProfile,
            computer_name: &str,
            _key_info: &[u8],
        ) -> Result<Box<dyn LoginChallenge>> {
            self.qr_logins
                .lock()
                .unwrap()
                .push(computer_name.to_owned());
            self.reached_upstream.notify_one();
            Ok(Box::new(StubChallenge))
        }
        fn start_saved_device_login(
            &self,
            _account: &str,
            _state: &AccountState,
            computer_name: &str,
        ) -> Result<Box<dyn LoginChallenge>> {
            self.saved_logins
                .lock()
                .unwrap()
                .push(computer_name.to_owned());
            self.reached_upstream.notify_one();
            Ok(Box::new(StubChallenge))
        }
        fn heartbeat(&self, state: &mut AccountState, _cursor: &[u8]) -> Result<Heartbeat> {
            let stale = state.session_key.as_slice() == [STALE_SESSION_KEY; 16];
            if stale {
                self.reached_upstream.notify_one();
            }
            if self
                .reject_heartbeat
                .load(std::sync::atomic::Ordering::SeqCst)
                && stale
            {
                return Err(wechat_protocol::ServiceRejected::new(
                    wechat_protocol::Service::Heartbeat,
                    -13,
                )
                .into());
            }
            Ok(Heartbeat {
                next_interval: 60,
                selector: 0,
            })
        }
        fn renew_session(&self, state: &AccountState, computer_name: &str) -> Result<AccountState> {
            let mut renewals = self.renewals.lock().unwrap();
            let call = u8::try_from(renewals.len()).unwrap();
            renewals.push(computer_name.to_owned());
            let mut next = state.clone();
            next.session_key
                .fill(RENEWED_SESSION_KEY.wrapping_add(call));
            Ok(next)
        }
    }

    fn saved_state() -> AccountState {
        AccountState {
            schema: 1,
            device: DeviceProfile::generate("UnifiedPCLinux x86_64".into()).unwrap(),
            uin: 42,
            own_username: "wxid_computer_name_test".into(),
            cookie: vec![1; 15],
            session_key: vec![STALE_SESSION_KEY; 16],
            request_key: vec![3; 24],
            response_key: vec![4; 24],
            auto_auth_key: wechat_protocol::protobuf::message(&[
                wechat_protocol::protobuf::bytes(1, &wechat_protocol::protobuf::buffer(&[5; 32])),
                wechat_protocol::protobuf::bytes(2, &wechat_protocol::protobuf::buffer(&[6; 16])),
            ])
            .unwrap(),
            key_info: vec![7; 8],
            database_password: vec![],
            auth_snapshot: Default::default(),
            long_host: "long.weixin.qq.com".into(),
            short_host: "short.weixin.qq.com".into(),
        }
    }

    async fn wait_terminal(
        core: &Core,
        upstream: &RecordedNames,
        account: &str,
        id: &str,
    ) -> Operation {
        // Wait until the spawned login task enters its upstream call (while
        // holding the account gate), then take the gate so the task has
        // persisted its terminal state and released its active registration.
        tokio::time::timeout(WAIT_DEADLINE, upstream.reached_upstream.notified())
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "login operation did not reach upstream: {:?}",
                    core.store.operation(account, id)
                )
            });
        let gate = core.gate(account).unwrap();
        let guard = tokio::time::timeout(WAIT_DEADLINE, gate.lock())
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "login operation did not release account gate: {:?}",
                    core.store.operation(account, id)
                )
            });
        drop(guard);
        let op = core.store.operation(account, id).unwrap();
        assert!(
            matches!(
                op.state.as_str(),
                "succeeded" | "failed" | "cancelled" | "expired" | "rejected" | "needs_login"
            ),
            "expected terminal login operation, got {} ({})",
            op.state,
            op.result
        );
        op
    }

    #[test]
    fn validates_trims_and_rejects_invalid_computer_names() {
        assert_eq!(
            Core::check_computer_name("  Home Server  ").unwrap(),
            "Home Server"
        );
        // 100 UTF-8 bytes is allowed (33 3-byte CJK chars + 1 ASCII char = 100 bytes).
        let exact_100 = format!("{}a", "机".repeat(33));
        assert_eq!(exact_100.len(), 100);
        assert_eq!(Core::check_computer_name(&exact_100).unwrap(), exact_100);

        let too_long_utf8 = format!("{}ab", "机".repeat(33));
        assert_eq!(too_long_utf8.len(), 101);
        for bad in [
            "",
            "   ",
            "\t\n",
            "bad\0name",
            "bad\nname",
            "bad\rname",
            "bad\tname",
            "bad\x1bname",
            &"a".repeat(101),
            &too_long_utf8,
        ] {
            let err = Core::check_computer_name(bad).unwrap_err();
            assert_eq!(
                ErrorCode::of(&err),
                Some(codes::INVALID_COMPUTER_NAME),
                "expected invalid_computer_name for {bad:?}"
            );
        }
    }

    #[tokio::test]
    async fn daemon_computer_name_governs_logins_and_renewals_and_ignores_request_override() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&dir.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let upstream = Arc::new(RecordedNames::default());
        let core = Core::with_upstream(store, None, upstream.clone()).unwrap();
        assert_eq!(core.computer_name(), "agent-wechat");
        core.configure_computer_name("  Office Linux Box  ")
            .unwrap();
        assert_eq!(core.computer_name(), "Office Linux Box");

        // QR login ignores deprecated LoginRequest.computer_name and uses daemon config.
        let op = core
            .login(
                "one",
                LoginRequest {
                    strategy: LoginStrategy::Qr,
                    computer_name: Some("stale-client-name".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let done = wait_terminal(&core, &upstream, "one", &op.id).await;
        assert_eq!(done.state, "rejected");
        assert_eq!(
            upstream.qr_logins.lock().unwrap().as_slice(),
            ["Office Linux Box"]
        );

        // Saved-device login also uses the daemon's configured computer name.
        core.save_state("one", &saved_state()).unwrap();
        let op = core
            .login(
                "one",
                LoginRequest {
                    strategy: LoginStrategy::SavedDevice,
                    allow_qr: false,
                    computer_name: Some("agent-wechat".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let done = wait_terminal(&core, &upstream, "one", &op.id).await;
        assert_eq!(done.state, "rejected");
        assert_eq!(
            upstream.saved_logins.lock().unwrap().as_slice(),
            ["Office Linux Box"]
        );

        // Active-session resume renewal on heartbeat -13 uses the daemon's configured name.
        upstream
            .reject_heartbeat
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let op = core
            .login(
                "one",
                LoginRequest {
                    strategy: LoginStrategy::Auto,
                    computer_name: Some("ignored".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let done = wait_terminal(&core, &upstream, "one", &op.id).await;
        assert_eq!(done.state, "succeeded");
        assert_eq!(done.result["method"], "active_or_renewed");
        assert_eq!(core.account_status("one").unwrap()["authenticated"], true);
        assert_eq!(
            core.account_state("one").unwrap().session_key,
            [RENEWED_SESSION_KEY; 16]
        );
        assert_eq!(
            upstream.renewals.lock().unwrap().as_slice(),
            ["Office Linux Box"]
        );

        core.shutdown();
        core.wake_account("one");
        drop(
            tokio::time::timeout(WAIT_DEADLINE, core.lock_account("one"))
                .await
                .expect("account lock did not drain on shutdown")
                .unwrap(),
        );
    }
}
