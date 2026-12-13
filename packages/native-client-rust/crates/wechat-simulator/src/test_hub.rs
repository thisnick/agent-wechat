//! Shared in-process simulator + hub test harness for E2E simulator tests.
use crate::{contract::Control, engine::Engine};
use serde_json::json;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use wechat_protocol::LoginStatus;
use wechat_store::Operation;

pub(crate) const SIM_TOKEN: &str = "synthetic-sim-token-01234567890123456789";
pub(crate) const HUB_TOKEN: &str = "synthetic-hub-token-01234567890123456789";

/// Completing sign-in derives keys for all 11 encrypted SQLCipher profile
/// databases, which can take 15-30s under concurrent debug-test load on
/// Windows NTFS. Match `scripts/smoke/simulator.mjs`'s 60s login deadline;
/// waiting returns as soon as the operation settles.
pub(crate) const LOGIN_TIMEOUT: Duration = Duration::from_secs(60);
pub(crate) const SETTLE_TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) struct TestHub {
    pub(crate) store: Arc<wechat_store::Store>,
    pub(crate) engine: Arc<Engine>,
    pub(crate) core: Arc<wechat_core::Core>,
    pub(crate) api: String,
    pub(crate) base: String,
    pub(crate) token: &'static str,
    pub(crate) client: reqwest::Client,
    tasks: Vec<tokio::task::JoinHandle<()>>,
    // Dropped last so SQLite/lease handles close before removing the temp tree on Windows.
    _scratch: wechat_platform::PrivateTempDir,
}

impl TestHub {
    pub(crate) async fn start(temp_prefix: &str, account: &str) -> Self {
        let scratch = wechat_platform::private_tempdir(temp_prefix).unwrap();
        let root = crate::workspace::prepare(&scratch.path().join("sim")).unwrap();
        let hub_dir = crate::workspace::hub_directory(&root).unwrap();
        let engine = Arc::new(Engine::open(&root.join("remote.sqlite")).unwrap());
        let (sim_router, _stopping) = crate::service::router(engine.clone(), SIM_TOKEN).unwrap();
        let sim_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sim_addr = sim_listener.local_addr().unwrap();
        let sim_task = tokio::spawn(async move {
            let _ = axum::serve(sim_listener, sim_router).await;
        });

        let store = Arc::new(wechat_store::Store::open(&hub_dir).unwrap());
        let upstream =
            Arc::new(crate::adapter::SimulatorUpstream::new(sim_addr, SIM_TOKEN.into()).unwrap());
        let core = wechat_core::Core::with_upstream(store.clone(), None, upstream).unwrap();
        core.configure_profile_format_key(&[9; 16]).unwrap();
        core.start_workers().unwrap();

        let hub_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let hub_addr = hub_listener.local_addr().unwrap();
        let hub_router = wechat_api::router(core.clone(), HUB_TOKEN);
        let hub_task = tokio::spawn(async move {
            let _ = axum::serve(hub_listener, hub_router).await;
        });

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let api = format!("http://{hub_addr}/v1");
        let hub = Self {
            store,
            engine,
            core,
            base: format!("{api}/accounts/{account}"),
            api,
            token: HUB_TOKEN,
            client,
            tasks: vec![sim_task, hub_task],
            _scratch: scratch,
        };

        let created = hub
            .client
            .post(format!("{}/accounts", hub.api))
            .bearer_auth(HUB_TOKEN)
            .json(&json!({"id": account}))
            .send()
            .await
            .unwrap();
        assert_eq!(created.status(), reqwest::StatusCode::CREATED);

        let login_op: Operation = hub
            .client
            .post(format!("{}/auth/login", hub.base))
            .bearer_auth(HUB_TOKEN)
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        settle_simulator_login(
            &hub.client,
            &hub.base,
            HUB_TOKEN,
            &hub.engine,
            account,
            &login_op.id,
            LOGIN_TIMEOUT,
        )
        .await;

        hub
    }

    pub(crate) fn profile_location_and_keys(
        &self,
        account: &str,
    ) -> (wechat_profile::ProfileLocation, wechat_profile::KeyFile) {
        let record = self.store.account(account).unwrap();
        let keys_path = self
            .store
            .keys_file(account)
            .unwrap()
            .expect("managed profile keys file");
        let keys = wechat_profile::KeyFile::load(keys_path).unwrap();
        let location = wechat_profile::ProfileLocation::new(
            record
                .profile_path
                .join("xwechat_files")
                .join(&keys.account_binding),
        )
        .unwrap();
        (location, keys)
    }
}

impl Drop for TestHub {
    fn drop(&mut self) {
        self.core.shutdown();
        for task in &self.tasks {
            task.abort();
        }
        let _ = self.store.close();
    }
}

async fn settle_simulator_login(
    client: &reqwest::Client,
    account_base: &str,
    token: &str,
    engine: &Arc<Engine>,
    account: &str,
    op_id: &str,
    timeout: Duration,
) -> Operation {
    let started = Instant::now();
    let deadline = started + timeout;
    let mut approved = false;
    let mut polls = 0usize;
    loop {
        polls += 1;
        let op: Operation = client
            .get(format!("{account_base}/account-operations/{op_id}"))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        match op.state.as_str() {
            "awaiting_scan" if !approved => {
                let engine = engine.clone();
                let account = account.to_owned();
                tokio::task::spawn_blocking(move || {
                    engine.control(Control::Login {
                        account,
                        status: LoginStatus::Approved,
                    })
                })
                .await
                .unwrap()
                .unwrap();
                approved = true;
            }
            "succeeded" => return op,
            "failed" | "expired" | "rejected" | "cancelled" | "needs_login" => {
                panic!(
                    "simulator login for {account} ({op_id}) ended in {:?} after {:?} ({polls} polls, approved={approved}): {op:?}",
                    op.state,
                    started.elapsed()
                );
            }
            _ => {}
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            panic!(
                "simulator login for {account} ({op_id}) did not settle within {:?} ({polls} polls, approved={approved}); last operation: {op:?}",
                started.elapsed(),
            );
        }
        // Poll faster until approval is sent, then ease off so repeated reads
        // of `control.sqlite` do not contend with profile creation on NTFS.
        let step = if approved {
            Duration::from_millis(100)
        } else {
            Duration::from_millis(50)
        };
        tokio::time::sleep(remaining.min(step)).await;
    }
}
