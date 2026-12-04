#[path = "contact_classification.rs"]
mod contact_classification;
#[path = "contact_privacy_state.rs"]
mod contact_privacy_state;
#[path = "contact_requests.rs"]
pub(crate) mod contact_requests;
pub use contact_requests::{ContactMutation, ContactRequestQuery, ContactUpdate};
pub use wechat_protocol::{ContactPrivacySettings, MAX_CONTACT_REMARK_BYTES};
#[path = "checkpoint.rs"]
mod checkpoint;
#[path = "contact_remarks.rs"]
mod contact_remarks;
#[path = "contact_sync.rs"]
mod contact_sync;
#[path = "forwards.rs"]
pub(crate) mod forwards;
pub use forwards::{
    MessageForwardItemOutcome, MessageForwardMode, MessageForwardRequest, MessageForwardResult,
};
#[path = "groups.rs"]
mod groups;
#[path = "incoming_groups.rs"]
mod incoming_groups;
#[path = "logout.rs"]
mod logout;
#[path = "metadata.rs"]
pub(crate) mod metadata;
#[path = "outgoing_recall.rs"]
mod outgoing_recall;
pub use wechat_protocol::GroupMutation;
#[path = "sync_projection.rs"]
mod sync_projection;
pub use metadata::MetadataAction;
#[path = "actions.rs"]
mod actions;
#[path = "big_xml.rs"]
pub(crate) mod big_xml;
#[path = "bootstrap.rs"]
mod bootstrap;
#[path = "identity.rs"]
mod identity;
#[path = "official_profile.rs"]
mod official_profile;
pub use official_profile::{OfficialProfileRequest, OfficialProfileSelection};
#[path = "native_account.rs"]
mod native_account;
#[path = "profile_network.rs"]
mod profile_network;
#[path = "push.rs"]
mod push;
#[path = "read_control.rs"]
mod read_control;
#[path = "read_sync.rs"]
mod read_sync;
#[path = "saved_login.rs"]
mod saved_login;
#[path = "session_auth.rs"]
mod session_auth;
pub(crate) use session_auth::{authentication_required, SessionFence};
#[path = "status_control.rs"]
mod status_control;
#[path = "system_control.rs"]
mod system_control;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tokio::sync::Mutex as AsyncMutex;
use wechat_protocol::{AccountState, DeviceProfile, LoginStatus, NativeOptions};
use wechat_store::{vault::Vault, Operation, SendIntent, Store};

// Limit how many commands the writer can apply without releasing the account lock.
const SYNC_REPLAY_CHUNK_SIZE: usize = 8;

fn contact_lookup_item(contact: &wechat_protocol::wire::ContactRecord) -> Value {
    let display_name = [contact.remark.as_deref(), contact.nickname.as_deref()]
        .into_iter()
        .flatten()
        .find(|name| !name.trim().is_empty())
        .unwrap_or(&contact.username);
    json!({
        "id": contact.username,
        "displayName": display_name,
        "alias": contact.alias,
        "profileProjection": "pending",
    })
}

pub(crate) fn authorization(state: &AccountState) -> Result<[u8; 32]> {
    // Cookies can change on ordinary RPCs. A renewed key, account, device or
    // routing generation requires a new authenticated persistent connection.
    Ok(Sha256::digest(serde_json::to_vec(&(
        state.uin,
        &state.own_username,
        &state.device,
        &state.session_key,
        &state.request_key,
        &state.response_key,
        &state.auto_auth_key,
        &state.long_host,
        &state.short_host,
    ))?)
    .into())
}

struct TickOutcome {
    push_connected: bool,
    heartbeat_interval: Option<u64>,
    retry_delay: Option<u64>,
}

fn poll_heartbeat_due(next_poll_heartbeat: Option<Instant>, now: Instant) -> bool {
    next_poll_heartbeat.is_none_or(|deadline| now >= deadline)
}

fn next_worker_tick_schedule(
    outcome: TickOutcome,
    next_poll_heartbeat: Option<Instant>,
    now: Instant,
) -> (u64, Option<Instant>) {
    if outcome.push_connected {
        return (outcome.retry_delay.map_or(5, |retry| retry.min(5)), None);
    }
    if let Some(interval) = outcome.heartbeat_interval {
        let next_deadline = now + Duration::from_secs(interval);
        let delay = outcome
            .retry_delay
            .map_or(interval, |retry| retry.min(interval));
        return (delay, Some(next_deadline));
    }
    let remaining = next_poll_heartbeat
        .map(|deadline| {
            deadline
                .saturating_duration_since(now)
                .as_secs()
                .clamp(1, 30)
        })
        .unwrap_or(5);
    let delay = outcome
        .retry_delay
        .map_or(remaining, |retry| retry.min(remaining));
    (delay, next_poll_heartbeat)
}

pub struct Core {
    pub store: Arc<Store>,
    pub(crate) shared: Arc<CoreShared>,
    pub(crate) snapshot_reader: Option<(String, Arc<wechat_profile::ProfileReader>)>,
    pub(crate) live_store: Option<Arc<Store>>,
}
impl std::ops::Deref for Core {
    type Target = CoreShared;
    fn deref(&self) -> &CoreShared {
        &self.shared
    }
}

#[derive(Default)]
struct AccountCalls {
    services: BTreeMap<String, Arc<crate::calls::service::CallService>>,
    configured_backend: Option<Arc<dyn crate::calls::service::CallBackend>>,
    closing: bool,
}

type OperationGates = BTreeMap<(String, String), Arc<AsyncMutex<()>>>;

#[doc(hidden)]
pub struct CoreShared {
    account_calls: Mutex<AccountCalls>,
    pub(crate) sticker_metadata: crate::sticker_metadata_cache::StickerMetadataCache,
    native_accounts: Mutex<BTreeMap<String, Option<wechat_protocol::NativeClient>>>,
    /// Mailboxes of connected native push sessions, for long-link sticker pieces.
    pub(crate) long_links: Mutex<BTreeMap<String, Arc<crate::long_link::LongLinkMailbox>>>,
    pub(crate) call_epochs: Mutex<BTreeMap<String, crate::calls::authority::Entry>>,
    pub(crate) upstream: Arc<dyn crate::upstream::Upstream>,
    pub ownership_generation: String,
    pub(crate) leases: Mutex<BTreeMap<String, Vec<wechat_store::Lease>>>,
    pub(crate) vault: Arc<Vault>,
    pub(crate) cursor_vault: Arc<Vault>,
    pub(crate) password_proofs: Mutex<BTreeMap<String, String>>,
    pub(crate) recall_sync_cache: Mutex<BTreeMap<String, crate::recall_evidence::RecallSyncCache>>,
    pub(crate) profile_readers:
        Mutex<BTreeMap<String, (std::time::Instant, wechat_profile::OwnedReaderCache)>>,
    #[cfg(test)]
    pub(crate) profile_snapshot_opens: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    pub(crate) projection_command_attempts: std::sync::atomic::AtomicUsize,
    pub(crate) profile_format_key: Mutex<Option<zeroize::Zeroizing<Vec<u8>>>>,
    pub(crate) bootstrap_leases: Mutex<std::collections::BTreeSet<String>>,
    pub(crate) startup_profiles_recovered: AtomicBool,
    pub(crate) media_storage_maintained: AtomicBool,
    pub(crate) gates: Mutex<BTreeMap<String, Arc<AsyncMutex<()>>>>,
    text_send_gates: Mutex<BTreeMap<String, Arc<AsyncMutex<()>>>>,
    operation_gates: Mutex<OperationGates>,
    pub(crate) media_gates: Mutex<BTreeMap<String, Arc<AsyncMutex<()>>>>,
    media_downloads: Mutex<BTreeMap<String, Arc<tokio::sync::Semaphore>>>,
    media_download_limit: Arc<tokio::sync::Semaphore>,
    pub(crate) sticker_preparation_limit: Arc<tokio::sync::Semaphore>,
    pub(crate) read_limit: Arc<tokio::sync::Semaphore>,
    pub(crate) cancels: Mutex<BTreeMap<String, Arc<AtomicBool>>>,
    pub(crate) workers: Mutex<std::collections::BTreeSet<String>>,
    pub(crate) push_health: Mutex<BTreeMap<String, Arc<AtomicBool>>>,
    /// Wakes an account loop before its next scheduled tick (up to 30 seconds away).
    pub(crate) account_wakers: Mutex<BTreeMap<String, Arc<tokio::sync::Notify>>>,
    pub(crate) official_profiles: AsyncMutex<()>,
    pub stopping: AtomicBool,
    pub(crate) read_pools: Mutex<BTreeMap<String, Arc<crate::read_view::ReadPool>>>,
    /// Attachments whose whole content was checked, so a byte range of them can
    /// be served without reading the rest; see `media_content_stream`.
    pub(crate) verified_content: Mutex<crate::media::VerifiedContent>,
    /// Bounded in-memory cache of proxied contact-card avatar images keyed by `(account, url)`.
    pub(crate) card_avatars: Mutex<crate::profile::CardAvatarCache>,
    pub(crate) message_downloads: Mutex<crate::downloads::DownloadRegistry>,
}
pub(crate) struct DownloadPermit {
    _account: tokio::sync::OwnedSemaphorePermit,
    _global: tokio::sync::OwnedSemaphorePermit,
}
/// Options for signing an account in. Every field is optional.
#[derive(Clone, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LoginRequest {
    /// How to sign in. The default is `auto`.
    #[serde(default)]
    pub strategy: LoginStrategy,
    /// How an expired QR code is replaced.
    #[serde(default)]
    pub qr_refresh: QrRefresh,
    /// Whether a QR code may be shown. When false, only a saved login can be used. The default is
    /// true.
    #[serde(default = "yes")]
    pub allow_qr: bool,
    /// True to skip the saved login and use a QR code, the same as strategy `qr`. The default is
    /// false.
    #[serde(default)]
    pub force_qr: bool,
    /// How long to wait for the sign-in to finish, from 10 to 900 seconds. The default is 300.
    #[serde(default = "deadline")]
    #[ts(type = "number")]
    pub timeout_seconds: u64,
    /// Name this computer gives WeChat while signing in, up to 100 characters. The default is
    /// `agent-wechat`.
    #[serde(default = "computer")]
    pub computer_name: String,
}
/// How to sign in.
#[derive(
    Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, ts_rs::TS, schemars::JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum LoginStrategy {
    /// Use the saved login if there is one, and fall back to a QR code if it is missing or
    /// rejected.
    #[default]
    Auto,
    /// Use only the saved login. If it cannot be used, the attempt ends as `needs_login` without
    /// showing a QR code.
    SavedDevice,
    /// Always sign in by scanning a QR code.
    Qr,
}
/// How an expired QR code is replaced.
#[derive(Clone, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QrRefresh {
    /// Whether an expired QR code that nobody scanned is replaced automatically. The default is
    /// `auto`.
    #[serde(default)]
    pub mode: QrRefreshMode,
    /// How many times to replace an expired QR code automatically, from 0 to 3. The default is 3.
    #[serde(default = "refreshes")]
    pub max_refreshes: u8,
}
/// Whether an expired QR code is replaced automatically.
#[derive(
    Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, ts_rs::TS, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum QrRefreshMode {
    /// Replace an expired, unscanned QR code with a new one, up to the refresh limit.
    #[default]
    Auto,
    /// Do not replace it. An expired QR code ends the attempt as `expired`.
    Manual,
}
fn refreshes() -> u8 {
    3
}
impl Default for QrRefresh {
    fn default() -> Self {
        Self {
            mode: QrRefreshMode::Auto,
            max_refreshes: refreshes(),
        }
    }
}
fn yes() -> bool {
    true
}
fn deadline() -> u64 {
    300
}
fn computer() -> String {
    "agent-wechat".into()
}
impl Default for LoginRequest {
    fn default() -> Self {
        Self {
            strategy: LoginStrategy::Auto,
            qr_refresh: QrRefresh::default(),
            allow_qr: true,
            force_qr: false,
            timeout_seconds: 300,
            computer_name: computer(),
        }
    }
}
#[derive(Serialize, Deserialize)]
struct SendPayload {
    thread_id: String,
    text: String,
    created_at: u32,
    client_id: u32,
    // Missing in existing encrypted text intents.
    #[serde(default)]
    share: Option<crate::ShareSendRequest>,
    #[serde(default)]
    quote: Option<crate::quote_send::ResolvedQuote>,
    #[serde(default)]
    mentions: Option<crate::mention_send::ResolvedMentions>,
    #[serde(default)]
    contact_card: Option<crate::contact_cards::ResolvedContactCardSend>,
}
#[derive(Default)]
struct SendOptions {
    share: Option<crate::ShareSendRequest>,
    quote: Option<crate::QuoteSendReference>,
    mentions: Option<crate::TextMentions>,
    contact_card: Option<crate::contact_cards::ResolvedContactCardSend>,
}
#[path = "recall_send_author.rs"]
mod recall_send_author;
struct SendReceipt {
    accepted: bool,
    correlated: bool,
    server_message_id: Option<String>,
}
#[derive(Serialize, Deserialize)]
struct IdentityBinding {
    relative: String,
    format_key: Vec<u8>,
}
impl Drop for IdentityBinding {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.format_key.zeroize();
    }
}
fn now() -> String {
    chrono::Utc::now().to_rfc3339()
}
fn auth_rejected(error: &anyhow::Error) -> bool {
    wechat_protocol::is_session_rejected(error)
}
fn saved_trust_rejected(error: &anyhow::Error) -> bool {
    use wechat_protocol::{Service, ServiceRejected};
    auth_rejected(error)
        || ServiceRejected::find(error)
            == Some(&ServiceRejected::new(Service::SavedDeviceLogin, -2017))
}
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .context("account worker stopped")?
}

impl Core {
    pub fn upstream_kind(&self) -> crate::upstream::UpstreamKind {
        self.upstream.kind()
    }
    pub fn new(store: Arc<Store>, storage_key: Option<&std::path::Path>) -> Result<Arc<Self>> {
        Self::with_upstream(
            store,
            storage_key,
            Arc::new(crate::upstream::NativeUpstream::new()?),
        )
    }
    /// Alternative upstreams still use the same account actors, vault and projection journals.
    pub fn with_upstream(
        store: Arc<Store>,
        storage_key: Option<&std::path::Path>,
        upstream: Arc<dyn crate::upstream::Upstream>,
    ) -> Result<Arc<Self>> {
        crate::upstream::validate_store(&store, upstream.kind())?;
        let default = store.root.join("storage-key");
        let path = storage_key.unwrap_or(&default);
        let vault = Vault::open(
            path,
            storage_key.is_none() && !store.protected_state_exists()?,
        )?;
        let leases = store.profile_leases()?;
        let cursor_vault = Vault::open(
            &store.root.join("cursor-key"),
            !store.pagination_views_exist()?,
        )?;
        let bootstrap_leases = store
            .accounts()?
            .into_iter()
            .filter(|a| {
                a.profile_path.join("xwechat_files").is_dir()
                    || a.profile_path.join("db_storage").is_dir()
            })
            .map(|a| a.id)
            .collect();
        let core = Arc::new(Self {
            store,
            snapshot_reader: None,
            live_store: None,
            shared: Arc::new(CoreShared {
                account_calls: Mutex::new(AccountCalls::default()),
                sticker_metadata: Default::default(),
                native_accounts: Mutex::new(BTreeMap::new()),
                long_links: Mutex::new(BTreeMap::new()),
                account_wakers: Mutex::new(BTreeMap::new()),
                call_epochs: Mutex::new(BTreeMap::new()),
                upstream,
                leases: Mutex::new(leases),
                vault: Arc::new(vault),
                cursor_vault: Arc::new(cursor_vault),
                password_proofs: Mutex::new(BTreeMap::new()),
                recall_sync_cache: Mutex::new(BTreeMap::new()),
                profile_readers: Mutex::new(BTreeMap::new()),
                #[cfg(test)]
                profile_snapshot_opens: std::sync::atomic::AtomicUsize::new(0),
                #[cfg(test)]
                projection_command_attempts: std::sync::atomic::AtomicUsize::new(0),
                profile_format_key: Mutex::new(Some(crate::format::global_mmkv_format_key())),
                bootstrap_leases: Mutex::new(bootstrap_leases),
                startup_profiles_recovered: AtomicBool::new(false),
                media_storage_maintained: AtomicBool::new(false),
                ownership_generation: uuid::Uuid::new_v4().to_string(),
                gates: Mutex::new(BTreeMap::new()),
                media_gates: Mutex::new(BTreeMap::new()),
                text_send_gates: Mutex::new(BTreeMap::new()),
                operation_gates: Mutex::new(BTreeMap::new()),
                media_downloads: Mutex::new(BTreeMap::new()),
                media_download_limit: Arc::new(tokio::sync::Semaphore::new(4)),
                sticker_preparation_limit: Arc::new(tokio::sync::Semaphore::new(2)),
                read_limit: Arc::new(tokio::sync::Semaphore::new(8)),
                cancels: Mutex::new(BTreeMap::new()),
                workers: Mutex::new(std::collections::BTreeSet::new()),
                push_health: Mutex::new(BTreeMap::new()),
                official_profiles: AsyncMutex::new(()),
                stopping: AtomicBool::new(false),
                read_pools: Mutex::new(BTreeMap::new()),
                verified_content: Mutex::new(Default::default()),
                card_avatars: Mutex::new(Default::default()),
                message_downloads: Mutex::new(Default::default()),
            }),
        });
        for account in core.store.accounts()? {
            if core.store.runtime(&account.id, "account-state")?.is_some() {
                core.state_unfenced(&account.id)?;
            }
            core.store.recover_uncertain_sends(&account.id)?;
            core.store.recover_media_jobs(&account.id)?;
            core.store.recover_message_recalls(&account.id)?;
            core.store.recover_group_mutations(&account.id)?;
            core.store.recover_contact_mutations(&account.id)?;
            core.store.recover_message_forwards(&account.id)?;
            core.recover_logout(&account.id)?;
            core.store.recover_interrupted_operations(&account.id)?;
            core.store.recover_call_sessions(&account.id)?;
            if let Some(call_id) = core.store.unresolved_call(&account.id)? {
                core.call_service(&account.id)?
                    .recover_unknown(&account.id, &call_id)?;
            }
            let _ = core.recover_metadata(&account.id)?;
            let _ = core.recover_saved_login(&account.id);
            let _ = core.recover_outgoing_recall_projections(&account.id);
            let _ = core.repair_group_mutations(&account.id);
            let _ = core.repair_contact_mutations(&account.id);
            let _ = core.repair_message_forwards(&account.id);
            let _ = core.refresh_incoming_groups(&account.id, false);
            let _ = core.refresh_big_xml(&account.id, false);
            let _ = core.settle_stale_streaming_voices(&account.id, chrono::Utc::now().timestamp());
        }
        Ok(core)
    }
    pub fn create_account(&self, id: &str) -> Result<wechat_store::Account> {
        self.create_account_with_alias(id, None)
    }
    pub fn create_account_with_alias(
        &self,
        id: &str,
        alias: Option<&str>,
    ) -> Result<wechat_store::Account> {
        let account = self.store.create_account_with_alias(id, alias)?;
        self.leases
            .lock()
            .map_err(|_| anyhow::anyhow!("profile ownership unavailable"))?
            .entry(account.id.clone())
            .or_default()
            .push(wechat_store::profile_lease(&account.profile_path)?);
        Ok(account)
    }
    /// Remove only an idle, signed-out registration. Local profile files remain.
    pub async fn remove_account(&self, account: &str) -> Result<()> {
        let gate = self.gate(account)?;
        let _guard = gate
            .try_lock()
            .map_err(|_| anyhow::anyhow!("operation_in_progress"))?;
        let text_send_gate = self.text_send_gate(account)?;
        let _text_send = text_send_gate
            .try_lock()
            .map_err(|_| anyhow::anyhow!("operation_in_progress"))?;
        let media_gate = self
            .media_gates
            .lock()
            .map_err(|_| anyhow::anyhow!("media manager unavailable"))?
            .entry(account.into())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone();
        let _media = media_gate
            .try_lock()
            .map_err(|_| anyhow::anyhow!("operation_in_progress"))?;
        let downloads = self
            .media_downloads
            .lock()
            .map_err(|_| anyhow::anyhow!("media manager unavailable"))?
            .get(account)
            .cloned();
        if downloads
            .as_ref()
            .is_some_and(|limit| limit.available_permits() != 2)
        {
            bail!("operation_in_progress");
        }
        if self
            .read_pools
            .lock()
            .map_err(|_| anyhow::anyhow!("read pool unavailable"))?
            .get(account)
            .is_some_and(|pool| pool.active())
        {
            bail!("operation_in_progress");
        }
        // Login/logout admission shares this lock, including before its worker owns
        // the account gate. Sidecar admission is serialized by the registry lock.
        let cancels = self
            .cancels
            .lock()
            .map_err(|_| anyhow::anyhow!("operation manager unavailable"))?;
        if cancels.contains_key(&format!("login-active:{account}"))
            || cancels.contains_key(&format!("logout-active:{account}"))
        {
            bail!("operation_in_progress");
        }
        self.profile_readers
            .lock()
            .map_err(|_| anyhow::anyhow!("profile reader unavailable"))?
            .remove(account);
        self.read_pools
            .lock()
            .map_err(|_| anyhow::anyhow!("read pool unavailable"))?
            .remove(account);
        self.store.remove_account(account)?;
        // Keep the existing gates: requests already waiting on one must never
        // acquire a new gate for the same identity. Removed IDs cannot be reused.
        self.leases
            .lock()
            .map_err(|_| anyhow::anyhow!("profile ownership unavailable"))?
            .remove(account);
        self.bootstrap_leases
            .lock()
            .map_err(|_| anyhow::anyhow!("profile ownership unavailable"))?
            .remove(account);
        self.password_proofs
            .lock()
            .map_err(|_| anyhow::anyhow!("profile ownership unavailable"))?
            .remove(account);
        self.recall_sync_cache
            .lock()
            .map_err(|_| anyhow::anyhow!("recall cache unavailable"))?
            .remove(account);
        if let Ok(mut cache) = self.card_avatars.lock() { cache.clear_account(account); }
        self.clear_message_downloads(account);
        Ok(())
    }
    pub(crate) fn owns_profile(&self, account: &str) -> Result<bool> {
        Ok(self
            .leases
            .lock()
            .map_err(|_| anyhow::anyhow!("profile ownership unavailable"))?
            .contains_key(account))
    }
    fn gate(&self, account: &str) -> Result<Arc<AsyncMutex<()>>> {
        self.store.account(account)?;
        let mut gates = self
            .gates
            .lock()
            .map_err(|_| anyhow::anyhow!("account manager unavailable"))?;
        Ok(gates
            .entry(account.into())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone())
    }
    fn text_send_gate(&self, account: &str) -> Result<Arc<AsyncMutex<()>>> {
        self.store.account(account)?;
        Ok(self
            .text_send_gates
            .lock()
            .map_err(|_| anyhow::anyhow!("text send manager unavailable"))?
            .entry(account.into())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone())
    }
    pub(crate) async fn lock_operation(
        &self,
        account: &str,
        kind: &str,
    ) -> Result<tokio::sync::OwnedMutexGuard<()>> {
        self.store.account(account)?;
        let gate = self
            .operation_gates
            .lock()
            .map_err(|_| anyhow::anyhow!("operation manager unavailable"))?
            .entry((account.to_owned(), kind.to_owned()))
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone();
        Ok(gate.lock_owned().await)
    }
    pub async fn lock_account(&self, account: &str) -> Result<tokio::sync::OwnedMutexGuard<()>> {
        Ok(self.gate(account)?.lock_owned().await)
    }
    /// Take this before the account lock and keep it across yields so only one
    /// task can advance the receive cursor and replay its commands.
    pub(super) async fn lock_sync_replay(
        &self,
        account: &str,
    ) -> Result<tokio::sync::OwnedMutexGuard<()>> {
        self.lock_operation(account, "sync_replay").await
    }
    pub(crate) async fn download_permit(&self, account: &str) -> Result<DownloadPermit> {
        self.store.account(account)?;
        let semaphore = self
            .media_downloads
            .lock()
            .map_err(|_| anyhow::anyhow!("media manager unavailable"))?
            .entry(account.into())
            .or_insert_with(|| Arc::new(tokio::sync::Semaphore::new(2)))
            .clone();
        let account = semaphore.acquire_owned().await?;
        let global = self.media_download_limit.clone().acquire_owned().await?;
        Ok(DownloadPermit {
            _account: account,
            _global: global,
        })
    }
    pub(crate) async fn lock_media_job(
        &self,
        account: &str,
    ) -> Result<tokio::sync::OwnedMutexGuard<()>> {
        self.store.account(account)?;
        let gate = self
            .media_gates
            .lock()
            .map_err(|_| anyhow::anyhow!("media manager unavailable"))?
            .entry(account.into())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone();
        Ok(gate.lock_owned().await)
    }
    fn state_unfenced(&self, account: &str) -> Result<AccountState> {
        let encrypted = self
            .store
            .runtime(account, "account-state")?
            .context("auth_required")?;
        let plain = self
            .vault
            .open_record(account, "account-state", &encrypted)?;
        let state: AccountState = serde_json::from_slice(&plain)
            .map_err(|_| anyhow::anyhow!("invalid protected account state"))?;
        self.upstream.validate_state(&state)?;
        Ok(state)
    }
    pub fn account_state(&self, account: &str) -> Result<AccountState> {
        if self.store.runtime(account, "logged-out")?.is_some() {
            bail!("auth_required");
        }
        let state = match self.native_account_snapshot(account)? {
            Some(state) => state,
            None => self.state_unfenced(account)?,
        };
        self.check_state_profile(account, &state)?;
        Ok(state)
    }
    pub(crate) fn save_state(&self, account: &str, state: &AccountState) -> Result<()> {
        self.persist_state(account, state, true)
    }
    fn persist_state(&self, account: &str, state: &AccountState, accepted: bool) -> Result<()> {
        self.upstream.validate_state(state)?;
        self.check_state_profile(account, state)?;
        if let Some(accepted) = accepted
            .then(|| self.persisted_native_state(account, state))
            .transpose()?
            .flatten()
        {
            self.bind_call_authorization(account, &accepted)?;
            let _ = self.project_saved_login(account, &accepted);
            return Ok(());
        }
        if let Ok(prior) = self.state_unfenced(account) {
            if prior.uin != state.uin || prior.own_username != state.own_username {
                bail!("account_identity_mismatch");
            }
        }

        if accepted {
            self.prepare_call_authorization(account, state)?;
        } else {
            self.fence_call_authority(account);
        }
        let sealed = self
            .vault
            .seal(account, "account-state", &serde_json::to_vec(state)?)?;
        if accepted {
            self.store.save_accepted_authorization(account, &sealed)?;

            self.bind_call_authorization(account, state)?;
            let _ = self.project_saved_login(account, state);
            Ok(())
        } else {
            self.store.save_active_authorization(account, &sealed)
        }
    }
    /// Test accounts that need a managed official profile accepting writes.
    #[cfg(test)]
    pub(crate) fn test_managed_profile(
        &self,
        account: &str,
        state: &wechat_protocol::AccountState,
    ) -> Result<()> {
        self.configure_profile_format_key(&[9; 16])?;
        self.install_login_state(account, state, None)?;
        self.ensure_managed_profile(account, state)?;
        Ok(())
    }
    #[cfg(test)]
    fn install_login_state(
        &self,
        account: &str,
        state: &AccountState,
        epoch: Option<&[u8]>,
    ) -> Result<()> {
        self.install_login_operation(account, state, epoch, None)
    }
    fn install_login_operation(
        &self,
        account: &str,
        state: &AccountState,
        epoch: Option<&[u8]>,
        operation: Option<&str>,
    ) -> Result<()> {
        self.upstream.validate_state(state)?;
        self.prepare_official_profile_keys(account, state)?;
        self.check_state_profile(account, state)?;
        if let Ok(prior) = self.state_unfenced(account) {
            if prior.uin != state.uin || prior.own_username != state.own_username {
                bail!("account_identity_mismatch");
            }
        }

        self.fence_call_authority(account);
        self.store.commit_login_authorization_for_operation(
            account,
            &self
                .vault
                .seal(account, "account-state", &serde_json::to_vec(state)?)?,
            epoch,
            &self.ownership_generation,
            operation,
        )?;

        self.accept_call_authorization(account, state)?;
        let _ = self.project_saved_login(account, state);
        Ok(())
    }
    pub fn restore_credentials(&self, account: &str, input: &[u8]) -> Result<()> {
        crate::upstream::require_native(self.upstream.kind())?;
        self.store.account(account)?;
        let state = match serde_json::from_slice::<AccountState>(input) {
            Ok(state) => state,
            Err(_) => AccountState::from_baseline_json(input)?,
        };
        self.persist_state(account, &state, false)?;

        self.fence_call_authority(account);
        self.store.clear_runtime(account, "validated-generation")?;
        self.store
            .put_runtime(account, "desired", b"disconnected")?;
        self.store.append_event(
            account,
            "account.updated",
            &json!({"accountId":account,"authentication":"saved_unvalidated"}),
        )?;
        Ok(())
    }
    pub fn restore_cursor(&self, account: &str, cursor: &[u8]) -> Result<()> {
        wechat_protocol::wire::decode_cursor(cursor)?;
        self.store.restore_received_cursor(
            account,
            &self.vault.seal(account, "received-cursor", cursor)?,
        )
    }
    fn cursor(&self, account: &str) -> Result<Vec<u8>> {
        match self.store.runtime(account, "received-cursor")? {
            Some(v) => Ok(self
                .vault
                .open_record(account, "received-cursor", &v)?
                .to_vec()),
            None => Ok(vec![]),
        }
    }
    pub fn account_status(&self, account: &str) -> Result<Value> {
        let record = self.store.account(account)?;
        let saved = self.account_state(account).is_ok();
        let auth = saved
            && self.native_account_lease(account).is_ok()
            && self
                .store
                .runtime(account, "validated-generation")?
                .as_deref()
                == Some(self.ownership_generation.as_bytes());
        let desired = self.store.runtime(account, "desired")?.unwrap_or_default();
        let auto_connect = self.store.runtime(account, "auto-connect")?.as_deref() != Some(b"0");
        let incoming = if auth && desired == b"connected" {
            if self.push_connected(account) {
                if self.upstream.kind() == crate::upstream::UpstreamKind::Simulator {
                    "simulator_push"
                } else {
                    "native_push"
                }
            } else {
                "heartbeat_polling"
            }
        } else {
            "disconnected"
        };
        Ok(
            json!({"id":record.id,"ownUsername":self.profile_username(account)?,"storageMode":record.storage_mode,"schemaCompatibility":record.schema_compatibility,"authenticated":auth,"connection":if auth&&desired==b"connected"{"online"}else if saved&&auto_connect&&desired==b"connected"{"reconnecting"}else{"disconnected"},"incomingTransport":incoming,"contactSyncReady":self.push_connected(account)&&(self.upstream.kind()==crate::upstream::UpstreamKind::Simulator||self.store.runtime(account,"contact-sync-ready")?.as_deref()==Some(self.ownership_generation.as_bytes())),"pendingProjectionBatches":self.store.pending_sync_count(account)?,"pendingCursorProjection":self.store.pending_cursor_projection(account)?,"pendingReadProjections":self.store.pending_reads(account)?,"pendingRecallProjections":self.store.pending_recall_projections(account)?,"pendingMessageRecalls":self.store.pending_message_recalls(account)?,"pendingSavedLoginProjection":self.store.runtime(account,"saved-login-projection-needed")?.is_some()||self.store.runtime(account,"saved-login-publication")?.is_some(),"profileRecoveryPending":self.store.runtime(account,"profile-recovery-pending")?.is_some(),"nativeRuntime":true,"alias":self.store.account_alias(account)?,"autoConnect":auto_connect}),
        )
    }
    pub fn disconnect(&self, account: &str) -> Result<()> {
        self.stop_native_account(account);
        self.fence_call_authority(account);
        self.store.clear_runtime(account, "validated-generation")?;
        if let Ok(map) = self.cancels.lock() {
            if let Some(cancel) = map.get(&format!("login-active:{account}")) {
                cancel.store(true, Ordering::SeqCst);
            }
        }
        self.store
            .put_runtime(account, "desired", b"disconnected")?;
        self.store.append_event(
            account,
            "account.updated",
            &json!({"accountId":account,"connection":"disconnected"}),
        )?;
        Ok(())
    }
    pub fn logout_local(&self, account: &str) -> Result<()> {
        self.sticker_metadata.invalidate_account(account);
        if let Ok(mut cache) = self.card_avatars.lock() { cache.clear_account(account); }
        self.clear_message_downloads(account);
        self.disconnect(account)?;
        let stamp = now();
        let mut op = Operation {
            id: uuid::Uuid::new_v4().to_string(),
            account_id: account.into(),
            kind: "logout".into(),
            state: "queued".into(),
            result: json!({"remoteOutcome":"not_attempted","localCommitted":true}),
            created_at: stamp.clone(),
            updated_at: stamp,
        };
        self.store
            .begin_logout(&op, uuid::Uuid::new_v4().as_bytes())?;
        op.state = "succeeded".into();
        self.store.finish_logout(&op)
    }
    pub fn cancel_operation(&self, account: &str, id: &str) -> Result<Operation> {
        let mut op = self.store.operation(account, id)?;
        if op.kind == "message_recall" {
            bail!("operation_cannot_cancel");
        }
        if op.kind == "contact_mutation" {
            return self.store.cancel_contact_mutation(account, id);
        }
        if op.kind == "group_mutation" {
            return self.store.cancel_group_mutation(account, id);
        }
        if op.kind == "message_forward" {
            return self.cancel_message_forward(account, id);
        }
        if let Some(cancel) = self
            .cancels
            .lock()
            .map_err(|_| anyhow::anyhow!("operation manager unavailable"))?
            .get(id)
        {
            cancel.store(true, Ordering::SeqCst);
        }
        if !matches!(
            op.state.as_str(),
            "succeeded" | "failed" | "cancelled" | "expired" | "rejected" | "needs_login"
        ) {
            if op.kind == "login" && op.state == "authenticating" {
                op.result["authenticationMayBeActive"] = json!(true);
            }
            op.state = "cancelled".into();
            op.updated_at = now();
            self.store.save_operation(&op)?;
            if op.kind == "login" {
                let _ = self.store.clear_runtime(account, &format!("qr:{id}"));
            }
        }
        Ok(op)
    }
    pub fn qr(&self, account: &str, id: &str) -> Result<Vec<u8>> {
        let op = self.store.operation(account, id)?;
        if !matches!(op.state.as_str(), "awaiting_scan" | "awaiting_approval") {
            bail!("login_challenge_unavailable");
        }
        let key = format!("qr:{id}");
        let encrypted = self
            .store
            .runtime(account, &key)?
            .context("login_challenge_unavailable")?;
        Ok(self.vault.open_record(account, &key, &encrypted)?.to_vec())
    }
    pub async fn login(
        self: &Arc<Self>,
        account: &str,
        request: LoginRequest,
    ) -> Result<Operation> {
        self.login_keyed(account, request, None).await
    }
    pub async fn login_keyed(
        self: &Arc<Self>,
        account: &str,
        mut request: LoginRequest,
        idempotency_key: Option<&str>,
    ) -> Result<Operation> {
        self.store.account(account)?;
        self.require_profile_identity(account)?;
        if request.force_qr {
            request.strategy = LoginStrategy::Qr;
        }
        if !(10..=900).contains(&request.timeout_seconds)
            || request.computer_name.is_empty()
            || request.computer_name.len() > 100
            || request.qr_refresh.max_refreshes > 3
            || (request.strategy == LoginStrategy::Qr && !request.allow_qr)
        {
            bail!("invalid login options");
        }
        let request_hash = format!("{:x}", Sha256::digest(serde_json::to_vec(&request)?));
        if let Some(key) = idempotency_key {
            if key.is_empty() || key.len() > 200 {
                bail!("invalid login idempotency key");
            }
            if let Some(existing) =
                self.store
                    .login_operation_by_key(account, key, &request_hash)?
            {
                return Ok(existing);
            }
        }
        let gate = self.gate(account)?;
        if gate.try_lock().is_err() {
            bail!("operation_in_progress");
        }
        let active_key = format!("login-active:{account}");
        let logout_epoch = self.store.runtime(account, "logout-epoch")?;
        let mut cancels = self
            .cancels
            .lock()
            .map_err(|_| anyhow::anyhow!("operation manager unavailable"))?;
        if cancels.contains_key(&format!("logout-active:{account}")) {
            bail!("operation_in_progress");
        }
        if cancels.contains_key(&active_key) {
            bail!("operation_in_progress");
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let timestamp = now();
        let op = Operation {
            id: uuid::Uuid::new_v4().to_string(),
            account_id: account.into(),
            kind: "login".into(),
            state: "starting".into(),
            result: json!({}),
            created_at: timestamp.clone(),
            updated_at: timestamp,
        };
        cancels.insert(active_key.clone(), cancel.clone());
        cancels.insert(op.id.clone(), cancel.clone());
        drop(cancels);
        let saved = if let Some(key) = idempotency_key {
            self.store.save_login_operation(&op, key, &request_hash)
        } else {
            self.store.save_operation(&op)
        };
        if let Err(error) = saved {
            if let Ok(mut map) = self.cancels.lock() {
                map.remove(&active_key);
                map.remove(&op.id);
            }
            return Err(error);
        }
        let core = self.clone();
        let worker_op = op.clone();
        tokio::spawn(async move {
            let _guard = gate.lock().await;
            let outcome = core
                .login_worker(worker_op.clone(), request, cancel, logout_epoch)
                .await;
            if let Err(error) = outcome {
                let _ = core.progress(&worker_op, "failed", login_failure_result(&error));
            }
            let _ = core
                .store
                .clear_runtime(&worker_op.account_id, &format!("qr:{}", worker_op.id));
            if let Ok(mut map) = core.cancels.lock() {
                map.remove(&active_key);
                map.remove(&worker_op.id);
            }
        });
        Ok(op)
    }
    fn progress(&self, op: &Operation, state: &str, result: Value) -> Result<()> {
        if self
            .store
            .operation(&op.account_id, &op.id)
            .is_ok_and(|current| current.state == "cancelled")
            && state != "cancelled"
        {
            return Ok(());
        }
        let mut next = op.clone();
        next.state = state.into();
        next.result = result;
        next.updated_at = now();
        self.store.save_operation(&next)
    }
    #[expect(clippy::too_many_lines)]
    async fn login_worker(
        self: &Arc<Self>,
        op: Operation,
        request: LoginRequest,
        cancel: Arc<AtomicBool>,
        logout_epoch: Option<Vec<u8>>,
    ) -> Result<()> {
        if cancel.load(Ordering::SeqCst) || self.stopping.load(Ordering::SeqCst) {
            self.progress(&op, "cancelled", json!({}))?;
            return Ok(());
        }
        let start = Instant::now();
        let account = op.account_id.clone();
        self.reset_native_account(&account);
        let previous = self.state_unfenced(&account).ok();
        if let Some(state) = &previous {
            self.check_state_profile(&account, state)?;
        }
        let fenced = self.store.runtime(&account, "logged-out")?.is_some();
        if let Some(saved) = previous
            .as_ref()
            .filter(|_| request.strategy == LoginStrategy::Auto && !fenced)
        {
            self.progress(&op, "resuming", json!({"method":"active"}))?;
            let mut state = saved.clone();
            let cursor = self.cursor(&account)?;
            let upstream = self.account_upstream(&account)?;
            let validated = blocking(move || {
                let client = upstream;
                match client.heartbeat(&mut state, &cursor) {
                    Ok(_) => Ok(state),
                    Err(error) if auth_rejected(&error) => {
                        client.renew_session(&state, "agent-wechat")
                    }
                    Err(e) => Err(e),
                }
            })
            .await;
            match validated {
                Ok(state) => {
                    if cancel.load(Ordering::SeqCst) {
                        self.progress(&op, "cancelled", json!({}))?;
                        return Ok(());
                    }
                    self.install_login_operation(
                        &account,
                        &state,
                        logout_epoch.as_deref(),
                        Some(&op.id),
                    )?;
                    let initialize = self.clone();
                    let profile_account = account.clone();
                    let profile_state = state.clone();
                    let profile = blocking(move || {
                        initialize.ensure_managed_profile(&profile_account, &profile_state)
                    })
                    .await?;
                    self.progress(
                        &op,
                        "succeeded",
                        json!({"method":"active_or_renewed","profile":profile}),
                    )?;
                    self.start_workers()?;
                    return Ok(());
                }
                Err(error) if !auth_rejected(&error) => return Err(error),
                Err(_) => {}
            }
        }
        let saved_source = if request.strategy == LoginStrategy::Qr {
            None
        } else {
            self.saved_device_source(&account, previous.as_ref())?
        };
        let saved_attempt = if let Some(official_profile::SavedDeviceSource::State(state)) =
            &saved_source
        {
            self.progress(&op, "resuming", json!({"method":"saved_device"}))?;
            let state = state.clone();
            let name = request.computer_name.clone();
            let upstream = self.upstream.clone();
            let login_account = account.clone();
            match blocking(move || upstream.start_saved_device_login(&login_account, &state, &name))
                .await
            {
                Ok(attempt) => Some(attempt),
                Err(error) if saved_trust_rejected(&error) => None,
                Err(error) => return Err(error),
            }
        } else if let Some(official_profile::SavedDeviceSource::Profile(saved)) = saved_source {
            self.progress(&op, "resuming", json!({"method":"official_saved_device"}))?;
            let mut device = DeviceProfile::generate("UnifiedPCLinux x86_64".into())?;
            device.device_id = saved.identity.request_device_id()?.to_vec();
            let name = request.computer_name.clone();
            let options = self.official_login_options(&account)?;
            let upstream = self.upstream.clone();
            match blocking(move || {
                upstream.start_profile_saved_device_login(
                    options,
                    &device,
                    &saved.identity.username,
                    &saved.auto_auth_key,
                    &saved.cookie,
                    &saved.key_info,
                    &name,
                )
            })
            .await
            {
                Ok(attempt) => Some(attempt),
                Err(error) if saved_trust_rejected(&error) => None,
                Err(error) => return Err(error),
            }
        } else {
            None
        };
        let mut attempt = if let Some(attempt) = saved_attempt {
            attempt
        } else {
            if !request.allow_qr || request.strategy == LoginStrategy::SavedDevice {
                self.progress(
                    &op,
                    "needs_login",
                    json!({"reason":"no_usable_saved_trust"}),
                )?;
                return Ok(());
            }
            let device = if let Some(raw) = self.store.runtime(&account, "device")? {
                serde_json::from_slice::<DeviceProfile>(
                    &self.vault.open_record(&account, "device", &raw)?,
                )?
            } else {
                let mut device = DeviceProfile::generate("UnifiedPCLinux x86_64".into())?;
                if let Some(binding) = self.identity_binding(&account)? {
                    let identity = self.read_bound_identity(&account, &binding)?;
                    device.device_id = identity.request_device_id()?.to_vec();
                    device.validate()?;
                }
                self.store.put_runtime(
                    &account,
                    "device",
                    &self
                        .vault
                        .seal(&account, "device", &serde_json::to_vec(&device)?)?,
                )?;
                device
            };
            if let Some(binding) = self.identity_binding(&account)? {
                let identity = self.read_bound_identity(&account, &binding)?;
                if identity.request_device_id()? != device.device_id {
                    bail!("account_device_mismatch");
                }
            }
            let name = request.computer_name.clone();
            let prefer_files = self.prefer_profile_login_files(&account, previous.is_some())?;
            let key_info = zeroize::Zeroizing::new(if prefer_files {
                self.official_login_key_info(&account)?
            } else {
                previous
                    .as_ref()
                    .map(|s| s.key_info.clone())
                    .unwrap_or_default()
            });
            let mut options = self.official_login_options(&account)?;
            if let Some(state) = previous.as_ref().filter(|_| !prefer_files) {
                options.long_host = state.long_host.clone();
                options.short_host = state.short_host.clone();
            }
            let upstream = self.upstream.clone();
            let login_account = account.clone();
            blocking(move || {
                upstream.start_qr_login(&login_account, options, device, &name, &key_info)
            })
            .await?
        };
        let mut generation = 1;
        let mut scanned = false;
        let mut poll_failures = 0u32;
        loop {
            if cancel.load(Ordering::SeqCst) || self.stopping.load(Ordering::SeqCst) {
                self.progress(&op, "cancelled", json!({}))?;
                return Ok(());
            }
            if start.elapsed() > Duration::from_secs(request.timeout_seconds) {
                self.progress(&op, "expired", json!({"reason":"attempt_deadline"}))?;
                return Ok(());
            }
            if !attempt.qr_png().is_empty() {
                let png = white_png(attempt.qr_png())?;
                let key = format!("qr:{}", op.id);
                self.store
                    .put_runtime(&account, &key, &self.vault.seal(&account, &key, &png)?)?;
            }
            self.progress(&op,if scanned||attempt.qr_png().is_empty(){"awaiting_approval"}else{"awaiting_scan"},json!({"qrGeneration":generation,"expiresAt":attempt.expires_at(),"qrAvailable":!attempt.qr_png().is_empty(),"lanChallenge":attempt.lan_login_state()}))?;
            let poll_cancel = cancel.clone();
            let poll_owner = Arc::downgrade(self);
            let poll_deadline = start + Duration::from_secs(request.timeout_seconds);
            let result = blocking(move || {
                // Return the issued challenge even on a failed read. Never lose
                // its cookie/notify state or create a replacement QR on timeout.
                let status = attempt.poll(
                    poll_deadline,
                    Box::new(move || {
                        poll_cancel.load(Ordering::SeqCst)
                            || poll_owner
                                .upgrade()
                                .is_none_or(|core| core.stopping.load(Ordering::SeqCst))
                    }),
                );
                Ok((attempt, status))
            })
            .await?;
            attempt = result.0;
            if cancel.load(Ordering::SeqCst) || self.stopping.load(Ordering::SeqCst) {
                self.progress(&op, "cancelled", json!({}))?;
                return Ok(());
            }
            if start.elapsed() > Duration::from_secs(request.timeout_seconds) {
                self.progress(&op, "expired", json!({"reason":"attempt_deadline"}))?;
                return Ok(());
            }
            let status = match result.1 {
                Ok(status) => {
                    poll_failures = 0;
                    status
                }
                Err(error) if wechat_protocol::is_retryable_login_poll_error(&error) => {
                    poll_failures = poll_failures.saturating_add(1);
                    self.progress(&op, if scanned || attempt.qr_png().is_empty() { "awaiting_approval" } else { "awaiting_scan" },
                        json!({"qrGeneration":generation,"expiresAt":attempt.expires_at(),"qrAvailable":!attempt.qr_png().is_empty(),"lanChallenge":attempt.lan_login_state(),"connection":"retrying","reason":"temporary_transport_failure","pollFailures":poll_failures}))?;
                    // Both the issued challenge expiry and the overall operation
                    // deadline still bound retries. Cancellation keeps its fence.
                    tokio::time::sleep(Duration::from_secs(u64::from(poll_failures.min(5)))).await;
                    continue;
                }
                Err(error) => {
                    if let Some(reason) = wechat_protocol::login_lan_error_reason(&error) {
                        self.progress(&op, "failed", json!({"code":"login_lan_challenge_failed","reason":reason,"retryable":false,"hint":"Your phone must be able to reach this computer over the local network. Start a new login after checking connectivity."}))?;
                        return Ok(());
                    }
                    let service_code = wechat_protocol::ServiceRejected::find(&error)
                        .filter(|failure| failure.service == wechat_protocol::Service::LoginPoll)
                        .map(|failure| failure.code);
                    self.progress(&op, "failed", json!({"code":"login_poll_failed","serviceCode":service_code,"retryable":false}))?;
                    return Ok(());
                }
            };
            match status {
                LoginStatus::Approved => {
                    self.progress(&op, "authenticating", json!({}))?;
                    let state = blocking(move || attempt.complete()).await?;
                    if cancel.load(Ordering::SeqCst) {
                        self.progress(
                            &op,
                            "cancelled",
                            json!({"authenticationAcceptedButNotInstalled":true}),
                        )?;
                        return Ok(());
                    }
                    self.install_login_operation(
                        &account,
                        &state,
                        logout_epoch.as_deref(),
                        Some(&op.id),
                    )?;
                    let initialize = self.clone();
                    let profile_account = account.clone();
                    let profile_state = state.clone();
                    let profile = blocking(move || {
                        initialize.ensure_managed_profile(&profile_account, &profile_state)
                    })
                    .await?;
                    self.progress(
                        &op,
                        "succeeded",
                        json!({"method":"approved_login","profile":profile}),
                    )?;
                    self.start_workers()?;
                    return Ok(());
                }
                LoginStatus::Scanned => scanned = true,
                LoginStatus::Expired
                    if !scanned
                        && !attempt.qr_png().is_empty()
                        && request.allow_qr
                        && request.qr_refresh.mode == QrRefreshMode::Auto
                        && generation <= request.qr_refresh.max_refreshes as u32 =>
                {
                    generation += 1;
                    attempt = blocking(move || attempt.refresh()).await?;
                }
                LoginStatus::Expired => {
                    self.progress(&op, "expired", json!({}))?;
                    return Ok(());
                }
                LoginStatus::Rejected | LoginStatus::Cancelled => {
                    self.progress(&op, "rejected", json!({}))?;
                    return Ok(());
                }
                _ => {}
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }
    pub async fn sync(self: &Arc<Self>, account: &str) -> Result<Value> {
        self.session_request(account, "sync", |fence| self.sync_session(account, fence))
            .await
    }
    async fn sync_session(self: &Arc<Self>, account: &str, fence: SessionFence) -> Result<Value> {
        let replay = self.lock_sync_replay(account).await?;
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let account = account.to_owned();
        blocking(move || {
            let mut permit = crate::account_network::AccountNetworkPermit {
                guard: Some(guard),
                runtime: tokio::runtime::Handle::current(),
            };
            let expected = core
                .store
                .runtime(&account, "account-state")?
                .context("auth_required")?;
            let desired = core.store.runtime(&account, "desired")?;
            let mut state = core.session_state(&account, &fence)?;
            let cursor = core.cursor(&account)?;
            let native = core.account_upstream(&account)?;
            let batch = permit.transfer(&core, &account, || native.sync(&mut state, &cursor))?;
            core.save_network_state(&account, &state, &expected, &fence, desired.as_deref())?;
            core.store.put_runtime(
                &account,
                "validated-generation",
                core.ownership_generation.as_bytes(),
            )?;

            core.bind_call_authorization(&account, &state)?;
            // A sync response can rotate credentials. Fence replay against the accepted state.
            let replay_fence = core.session_fence(&account)?;
            let result = core.commit_sync_batch_with_yield(
                &account,
                batch,
                "shortlink",
                "manual_or_fallback",
                Some(&mut || {
                    core.yield_sync_writer(&account, &mut permit, &replay_fence, desired.as_deref())
                }),
            )?;
            drop(replay);
            match core.refresh_big_xml_with_permit(
                &account,
                true,
                Some(&mut permit),
                Some(&replay_fence),
                desired.as_deref(),
            ) {
                Ok(_) => {}
                Err(error) if session_auth::authentication_required(&error) => {
                    return Err(error);
                }
                Err(_) => {}
            }
            let _ = core.settle_stale_streaming_voices(&account, chrono::Utc::now().timestamp());
            Ok(result)
        })
        .await
    }

    /// Rejoin the account lock queue and revalidate the session before writing again.
    pub(super) fn yield_sync_writer(
        &self,
        account: &str,
        permit: &mut crate::account_network::AccountNetworkPermit,
        fence: &SessionFence,
        desired: Option<&[u8]>,
    ) -> Result<()> {
        permit.transfer(self, account, || Ok(()))?;
        self.check_sync_replay_session(account, fence, desired)
    }

    /// Reject replay from a writer superseded by logout, disconnect or reauthentication.
    fn check_sync_replay_session(
        &self,
        account: &str,
        fence: &SessionFence,
        desired: Option<&[u8]>,
    ) -> Result<()> {
        anyhow::ensure!(
            !self.stopping.load(Ordering::SeqCst)
                && self.store.runtime(account, "desired")?.as_deref() == desired,
            "session_superseded"
        );
        self.session_state(account, fence)?;
        Ok(())
    }
    pub async fn lookup_contacts(
        self: &Arc<Self>,
        account: &str,
        ids: Vec<String>,
    ) -> Result<Value> {
        self.session_request(account, "contact_lookup", |fence| async move {
            let guard = self.lock_account(account).await?;
            let core = self.clone();
            let account = account.to_owned();
            blocking(move || {
                let mut permit = crate::account_network::AccountNetworkPermit {
                    guard: Some(guard),
                    runtime: tokio::runtime::Handle::current(),
                };
                let mut state = core.session_state(&account, &fence)?;
                let expected = core
                    .store
                    .runtime(&account, "account-state")?
                    .context("auth_required")?;
                let desired = core.store.runtime(&account, "desired")?;
                let contacts = permit.transfer(&core, &account, || {
                    core.native_request(&account, &mut state, async |request| {
                        request.lookup_contacts(&ids).await
                    })
                })?;
                core.save_network_state(&account, &state, &expected, &fence, desired.as_deref())?;
                let items: Vec<_> = contacts.contacts.iter().map(contact_lookup_item).collect();
                Ok(json!({"items": items, "results": contacts.results}))
            })
            .await
        })
        .await
    }
    pub async fn lookup_room(
        self: &Arc<Self>,
        account: &str,
        room: &str,
        version: u32,
    ) -> Result<Value> {
        self.session_request(account, "room_lookup", |fence| async move {
            let guard = self.lock_account(account).await?;
            let core = self.clone(); let account = account.to_owned(); let room = room.to_owned();
            blocking(move || {
                let mut permit = crate::account_network::AccountNetworkPermit { guard: Some(guard), runtime: tokio::runtime::Handle::current() };
                let mut state = core.session_state(&account, &fence)?;
                let expected = core.store.runtime(&account, "account-state")?.context("auth_required")?;
                let desired = core.store.runtime(&account, "desired")?;
                let roster = permit.transfer(&core, &account, || core.native_request(&account, &mut state, async |request| request.lookup_room(&room, version).await))?;
                core.save_network_state(&account, &state, &expected, &fence, desired.as_deref())?;
                Ok(json!({"id":roster.room_id,"version":roster.version,"items":roster.members.into_iter().map(|m|json!({"id":m.username,"nickname":m.nickname,"roomDisplayName":m.room_display_name})).collect::<Vec<_>>(),"profileProjection":"pending"}))
            }).await
        }).await
    }
    pub async fn send_text(
        self: &Arc<Self>,
        account: &str,
        key: &str,
        destination: &str,
        text: &str,
    ) -> Result<SendIntent> {
        self.queue_message_send(account, key, destination, text, SendOptions::default())
            .await
    }
    pub async fn send_mentioned_text(
        self: &Arc<Self>,
        account: &str,
        key: &str,
        destination: &str,
        text: &str,
        mentions: crate::TextMentions,
    ) -> Result<SendIntent> {
        mentions.validate()?;
        self.queue_message_send(
            account,
            key,
            destination,
            text,
            SendOptions {
                mentions: Some(mentions),
                ..Default::default()
            },
        )
        .await
    }
    pub async fn send_share(
        self: &Arc<Self>,
        account: &str,
        key: &str,
        request: crate::ShareSendRequest,
    ) -> Result<SendIntent> {
        request.validate()?;
        let state = self.account_state(account)?;
        request.xml(&state.own_username)?;
        let destination = request.destination().to_owned();
        self.queue_message_send(
            account,
            key,
            &destination,
            "",
            SendOptions {
                share: Some(request),
                ..Default::default()
            },
        )
        .await
    }
    /// Send a native WeChat contact card (`contactId`) to a chat.
    pub async fn send_contact_card(
        self: &Arc<Self>,
        account: &str,
        key: &str,
        request: crate::ContactCardSendRequest,
    ) -> Result<SendIntent> {
        request.validate()?;
        // Replay check before any upstream lookup or profile read so an already
        // queued/accepted send stays idempotent even if the contact or source
        // message later changes or is removed.
        if let Ok(prior) = self.store.send_by_key(account, key) {
            let sealed = self.store.send_payload(account, &prior.id)?;
            let old: SendPayload = serde_json::from_slice(&self.vault.open_record(
                account,
                "send-payload",
                &sealed,
            )?)?;
            if old.thread_id != request.destination()
                || !old.text.is_empty()
                || old.share.is_some()
                || old.quote.is_some()
                || old.mentions.is_some()
                || old.contact_card.as_ref().map(|c| &c.request) != Some(&request)
            {
                bail!("idempotency_conflict");
            }
            return Ok(prior);
        }
        if self.media_job_by_key(account, key).is_ok() {
            bail!("idempotency_conflict");
        }
        if self.account_status(account)?["authenticated"] != true {
            bail!("auth_required");
        }
        let resolved = self.resolve_contact_card(account, &request).await?;
        let destination = request.destination().to_owned();
        self.queue_message_send(
            account,
            key,
            &destination,
            "",
            SendOptions {
                contact_card: Some(resolved),
                ..Default::default()
            },
        )
        .await
    }
    async fn resolve_contact_card(
        self: &Arc<Self>,
        account: &str,
        request: &crate::ContactCardSendRequest,
    ) -> Result<crate::contact_cards::ResolvedContactCardSend> {
        let crate::ContactCardSendRequest::ContactCard { contact_id, .. } = request;
        let state = self.account_state(account)?;
        let target_username = if contact_id == "self" {
            state.own_username.clone()
        } else {
            contact_id.clone()
        };
        anyhow::ensure!(
            !target_username.is_empty()
                && !target_username.ends_with("@openim")
                && !target_username.ends_with("@kefu.openim")
                && !target_username.ends_with("@stranger"),
            "unsupported_contact_card_target"
        );

        let profile = self
            .session_request(account, "contact_card_lookup", |fence| {
                let core = self.clone();
                let account = account.to_owned();
                let target_username = target_username.clone();
                async move {
                    let guard = core.lock_account(&account).await?;
                    blocking(move || {
                        let mut permit = crate::account_network::AccountNetworkPermit {
                            guard: Some(guard),
                            runtime: tokio::runtime::Handle::current(),
                        };
                        let mut state = core.session_state(&account, &fence)?;
                        let expected = core
                            .store
                            .runtime(&account, "account-state")?
                            .context("auth_required")?;
                        let desired = core.store.runtime(&account, "desired")?;
                        let ids = vec![target_username.clone()];
                        let native = core.account_upstream(&account)?;
                        let raw = permit.transfer(&core, &account, || {
                            native.lookup_contacts_raw(&mut state, &ids)
                        })?;
                        core.save_network_state(
                            &account,
                            &state,
                            &expected,
                            &fence,
                            desired.as_deref(),
                        )?;
                        let lookup = wechat_protocol::wire::decode_contacts(&raw, &ids)?;
                        anyhow::ensure!(
                            lookup.results.iter().all(|code| *code == 0),
                            "contact_not_found"
                        );
                        let record = lookup
                            .contacts
                            .into_iter()
                            .find(|c| c.username == target_username)
                            .context("contact_not_found")?;
                        let mut profile =
                            wechat_protocol::contact_card::decode_contact_card_profile(
                                &record.raw,
                            )?;
                        if profile.nickname.is_empty() {
                            if let Ok(reader) = core.profile_reader_owned(&account) {
                                if let Ok(local) = reader.contact(&target_username) {
                                    if let Some(nick) = local
                                        .nickname
                                        .as_deref()
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty())
                                    {
                                        profile.nickname = nick.to_owned();
                                    }
                                }
                            }
                        }
                        Ok(profile)
                    })
                    .await
                }
            })
            .await?;

        let xml = wechat_protocol::contact_card::contact_card_xml(&profile)?;
        let summary = crate::contact_cards::session_summary_for_card(42, &xml);
        Ok(crate::contact_cards::ResolvedContactCardSend {
            request: request.clone(),
            msg_type: 42,
            xml,
            summary,
        })
    }
    pub async fn send_quoted_text(
        self: &Arc<Self>,
        account: &str,
        key: &str,
        destination: &str,
        text: &str,
        quote: crate::QuoteSendReference,
    ) -> Result<SendIntent> {
        self.send_quoted_text_with_mentions(account, key, destination, text, quote, None)
            .await
    }
    pub async fn send_quoted_text_with_mentions(
        self: &Arc<Self>,
        account: &str,
        key: &str,
        destination: &str,
        text: &str,
        quote: crate::QuoteSendReference,
        mentions: Option<crate::TextMentions>,
    ) -> Result<SendIntent> {
        quote.validate()?;
        if let Some(mentions) = &mentions {
            mentions.validate()?;
        }
        self.queue_message_send(
            account,
            key,
            destination,
            text,
            SendOptions {
                quote: Some(quote),
                mentions,
                ..Default::default()
            },
        )
        .await
    }
    async fn queue_message_send(
        self: &Arc<Self>,
        account: &str,
        key: &str,
        destination: &str,
        text: &str,
        options: SendOptions,
    ) -> Result<SendIntent> {
        let SendOptions {
            share,
            quote,
            mentions,
            contact_card,
        } = options;
        let gate = self.gate(account)?;
        let _guard = if quote.is_some() || mentions.is_some() || contact_card.is_some() {
            Some(gate.lock().await)
        } else {
            None
        };
        // A replay uses the sealed reference even if the profile row was later
        // removed or changed. It must never create a second submission.
        if quote.is_some() || mentions.is_some() || contact_card.is_some() {
            if let Ok(prior) = self.store.send_by_key(account, key) {
                let sealed = self.store.send_payload(account, &prior.id)?;
                let old: SendPayload = serde_json::from_slice(&self.vault.open_record(
                    account,
                    "send-payload",
                    &sealed,
                )?)?;
                if old.thread_id != destination
                    || old.text != text
                    || old.share.is_some()
                    || old.quote.as_ref().map(|q| &q.target) != quote.as_ref()
                    || old.mentions.as_ref().map(|m| &m.request) != mentions.as_ref()
                    || old.contact_card.as_ref().map(|c| &c.request)
                        != contact_card.as_ref().map(|c| &c.request)
                {
                    bail!("idempotency_conflict");
                }
                return Ok(prior);
            }
        }
        let state = self.account_state(account)?;
        if self.media_job_by_key(account, key).is_ok() {
            bail!("idempotency_conflict");
        }
        if self.account_status(account)?["authenticated"] != true {
            bail!("auth_required");
        }
        if (share.is_none() && contact_card.is_none() && text.is_empty())
            || text.len() > 64 * 1024
            || destination.is_empty()
            || destination.len() > 256
            || destination
                .chars()
                .any(|c| c.is_control() || c.is_whitespace())
        {
            bail!("invalid send request");
        }
        let client_id =
            wechat_protocol::wire::client_message_id(format!("{account}:{key}").as_bytes()).max(1);
        let resolved_mentions = mentions
            .as_ref()
            .map(|request| {
                self.resolve_mentions(
                    account,
                    destination,
                    text,
                    request.clone(),
                    &state.own_username,
                )
            })
            .transpose()?;
        let rendered_text = resolved_mentions.as_ref().map_or(text, |m| m.text.as_str());
        let payload = SendPayload {
            thread_id: destination.into(),
            text: text.into(),
            created_at: wechat_protocol::wire::unix_time()?,
            client_id,
            share,
            quote: quote
                .as_ref()
                .map(|q| {
                    self.resolve_quote(account, destination, rendered_text, q, &state.own_username)
                })
                .transpose()?,
            mentions: resolved_mentions,
            contact_card,
        };
        let hash = format!(
            "{:x}",
            Sha256::digest(match (&payload.share, &payload.contact_card) {
                (Some(share), _) => serde_json::to_vec(share)?,
                (_, Some(card)) => serde_json::to_vec(&card.request)?,
                (None, None) => match &quote {
                    Some(reference) => {
                        let mut input =
                            json!({"threadId":destination,"text":text,"quote":reference});
                        if let Some(mentions) = &mentions {
                            input["mentions"] = serde_json::to_value(mentions)?;
                        }
                        serde_json::to_vec(&input)?
                    }
                    None => match &mentions {
                        Some(request) => serde_json::to_vec(
                            &json!({"threadId":destination,"text":text,"mentions":request})
                        )?,
                        None => serde_json::to_vec(&json!({"threadId":destination,"text":text}))?,
                    },
                },
            })
        );
        let encrypted = self
            .vault
            .seal(account, "send-payload", &serde_json::to_vec(&payload)?)?;
        let (intent, created) = self.store.create_send(
            account,
            key,
            destination,
            &hash,
            &encrypted,
            &client_id.to_string(),
        )?;
        if created {
            let core = self.clone();
            let account = account.to_string();
            let id = intent.id.clone();
            tokio::spawn(async move {
                if core.perform_send(&account, &id).await.is_err() {
                    if let Ok(intent) = core.store.send(&account, &id) {
                        let state = if intent.state == "queued" {
                            "failed"
                        } else {
                            "needs_review"
                        };
                        let _ = core.store.update_send(
                            &account,
                            &id,
                            state,
                            None,
                            Some("worker_interrupted"),
                        );
                    }
                }
            });
        }
        Ok(intent)
    }
    #[expect(clippy::too_many_lines)]
    async fn perform_send(self: &Arc<Self>, account: &str, id: &str) -> Result<()> {
        let send_guard = self.text_send_gate(account)?.lock_owned().await;
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let account = account.to_string();
        let id = id.to_string();
        blocking(move || {
            let _send = send_guard;
            let mut permit = crate::account_network::AccountNetworkPermit {
                guard: Some(guard),
                runtime: tokio::runtime::Handle::current(),
            };
            let intent = core.store.send(&account, &id)?;
            if core.stopping.load(Ordering::SeqCst)
                || core.store.runtime(&account, "desired")?.as_deref() != Some(b"connected")
            {
                return Ok(());
            }
            if intent.state != "queued" {
                return Ok(());
            }
            let encrypted = core.store.send_payload(&account, &id)?;
            let plain = core
                .vault
                .open_record(&account, "send-payload", &encrypted)?;
            let payload: SendPayload = serde_json::from_slice(&plain)?;
            let mut state = core.account_state(&account)?;
            let native = core.account_upstream(&account)?;
            if let Some(mentions) = &payload.mentions {
                if let Err(error) = core.validate_mention_recipients(
                    &account,
                    &payload.thread_id,
                    &mentions.request,
                    &state.own_username,
                ) {
                    // Membership and roles may change while queued. Check them
                    // without replacing the frozen visible names or source.
                    let code = match error.to_string().as_str() {
                        "mention_all_forbidden" => "mention_all_forbidden",
                        "mention_all_permission_unavailable" => {
                            "mention_all_permission_unavailable"
                        }
                        "mention_member_unavailable" => "mention_member_unavailable",
                        _ => "mention_group_membership_unavailable",
                    };
                    if core.store.claim_send(&account, &id)? {
                        core.store
                            .update_send(&account, &id, "failed", None, Some(code))?;
                    }
                    return Ok(());
                }
            }
            if let Some(quote) = &payload.quote {
                if core
                    .quote_target(&account, &payload.thread_id, &quote.target)
                    .is_err()
                {
                    // Compete with cancellation/logout before recording a
                    // known pre-submission failure. No network call follows.
                    if core.store.claim_send(&account, &id)? {
                        core.store.update_send(
                            &account,
                            &id,
                            "failed",
                            None,
                            Some("quote_target_unavailable"),
                        )?;
                    }
                    return Ok(());
                }
            }
            let plain_text = payload.quote.is_none()
                && payload.share.is_none()
                && payload.mentions.is_none()
                && payload.contact_card.is_none()
                && native.kind() == crate::upstream::UpstreamKind::Native;
            let plain_authority = if plain_text {
                Some((
                    zeroize::Zeroizing::new(
                        core.store
                            .runtime(&account, "account-state")?
                            .context("auth_required")?,
                    ),
                    SessionFence {
                        authorization: authorization(&state)?,
                        logout_epoch: core.store.runtime(&account, "logout-epoch")?,
                    },
                ))
            } else {
                None
            };
            if !core.store.claim_send(&account, &id)? {
                return Ok(());
            }
            // Set by the pre-submission guard, which may run on another thread.
            let admission_revoked = Arc::new(AtomicBool::new(false));
            let result = if let Some(quote) = &payload.quote {
                native
                    .send_quote(
                        &mut state,
                        &payload.thread_id,
                        &payload.client_id.to_string(),
                        payload.created_at,
                        &quote.xml,
                        payload.mentions.as_ref().map(|m| m.source.as_str()),
                    )
                    .map(|result| SendReceipt {
                        accepted: result.status
                            == wechat_protocol::media_send::SendStatus::ServerAccepted,
                        correlated: result.client_id_matches == Some(true),
                        server_message_id: result.server_message_id,
                    })
            } else if let Some(card) = &payload.contact_card {
                native
                    .send_contact_card(
                        &mut state,
                        &payload.thread_id,
                        &card.xml,
                        card.msg_type,
                        payload.created_at,
                        payload.client_id,
                    )
                    .map(|result| SendReceipt {
                        accepted: result.accepted,
                        correlated: result.returned_destination_matches
                            && result.returned_client_id_matches,
                        server_message_id: result.server_message_id,
                    })
            } else if let Some(share) = &payload.share {
                let xml = share.xml(&state.own_username)?;
                native
                    .send_share(
                        &mut state,
                        &payload.thread_id,
                        &payload.client_id.to_string(),
                        payload.created_at,
                        &xml,
                    )
                    .map(|result| SendReceipt {
                        accepted: result.status
                            == wechat_protocol::media_send::SendStatus::ServerAccepted,
                        correlated: result.client_id_matches == Some(true),
                        server_message_id: result.server_message_id,
                    })
            } else if let Some(mentions) = &payload.mentions {
                native
                    .send_text_with_source(
                        &mut state,
                        &payload.thread_id,
                        &mentions.text,
                        payload.created_at,
                        payload.client_id,
                        &mentions.source,
                    )
                    .map(|result| SendReceipt {
                        accepted: result.accepted,
                        correlated: result.returned_destination_matches
                            && result.returned_client_id_matches,
                        server_message_id: result.server_message_id,
                    })
            } else if let Some((_, fence)) = &plain_authority {
                let (guard_core, guard_account, guard_fence, revoked) = (
                    core.clone(),
                    account.clone(),
                    fence.clone(),
                    admission_revoked.clone(),
                );
                permit.transfer(&core, &account, || {
                    let reply = native.send_text_guarded(
                        &mut state,
                        &payload.thread_id,
                        &payload.text,
                        payload.created_at,
                        payload.client_id,
                        Box::new(move || {
                            let (core, account, fence) =
                                (&guard_core, &guard_account, &guard_fence);
                            let check = crate::async_bridge::blocking_section(|| -> Result<()> {
                                let current = core
                                    .store
                                    .runtime(account, "account-state")?
                                    .context("auth_required")?;
                                core.session_state(account, fence)?;
                                anyhow::ensure!(
                                    !core.stopping.load(Ordering::Acquire)
                                        && core.store.runtime(account, "desired")?.as_deref()
                                            == Some(b"connected")
                                        && core.store.saved_login_authorization_current(
                                            account,
                                            &current,
                                            fence.logout_epoch.as_deref(),
                                        )?,
                                    "text_send_admission_revoked",
                                );
                                Ok(())
                            });
                            revoked.store(check.is_err(), Ordering::Release);
                            check
                        }),
                    );
                    Ok(reply.map(|result| SendReceipt {
                        accepted: result.accepted,
                        correlated: result.returned_destination_matches
                            && result.returned_client_id_matches,
                        server_message_id: result.server_message_id,
                    }))
                })?
            } else {
                native
                    .send_text(
                        &mut state,
                        &payload.thread_id,
                        &payload.text,
                        payload.created_at,
                        payload.client_id,
                    )
                    .map(|result| SendReceipt {
                        accepted: result.accepted,
                        correlated: result.returned_destination_matches
                            && result.returned_client_id_matches,
                        server_message_id: result.server_message_id,
                    })
            };
            // A logout may suppress credential installation during this RPC,
            // but cannot erase an authenticated, accepted send receipt.
            let authorization_saved = match &plain_authority {
                Some((expected, fence)) => {
                    !admission_revoked.load(Ordering::Acquire)
                        && core
                            .save_network_state(
                                &account,
                                &state,
                                expected,
                                fence,
                                Some(b"connected"),
                            )
                            .is_ok()
                }
                None => core.save_state(&account, &state).is_ok(),
            };
            if authorization_saved {
                core.store
                    .mark_validated_if_active(&account, &core.ownership_generation)?;
            }
            let updated = match result {
                Ok(result) if result.accepted && result.correlated => core.store.update_send(
                    &account,
                    &id,
                    "accepted",
                    result.server_message_id.as_deref(),
                    None,
                )?,
                Ok(result) if !result.accepted => core.store.update_send(
                    &account,
                    &id,
                    "failed",
                    None,
                    Some("service_rejected"),
                )?,
                Err(_) if admission_revoked.load(Ordering::Acquire) => core.store.update_send(
                    &account,
                    &id,
                    "failed",
                    None,
                    Some("send_admission_revoked"),
                )?,
                _ => core.store.update_send(
                    &account,
                    &id,
                    "needs_review",
                    None,
                    Some("submission_outcome_unknown"),
                )?,
            };
            if updated.state == "accepted" {
                let _ = core.project_message_send(&account, &id);
            }
            Ok(())
        })
        .await
    }
    fn project_message_send(&self, account: &str, id: &str) -> Result<()> {
        let intent = self.store.send(account, id)?;
        let server = intent
            .server_id
            .as_deref()
            .context("missing accepted message identity")?;
        if intent.state != "accepted" {
            bail!("invalid message projection receipt");
        }
        let sealed = self.store.send_payload(account, id)?;
        let payload: SendPayload =
            serde_json::from_slice(&self.vault.open_record(account, "send-payload", &sealed)?)?;
        let receipt = format!("send-projection:{id}");
        let source = if let Some(quote) = &payload.quote {
            self.project_accepted_media_source(
                account,
                &payload.thread_id,
                49,
                &crate::xml_writer::wrap_msg(&quote.xml),
                payload
                    .mentions
                    .as_ref()
                    .map_or(payload.text.as_str(), |m| m.text.as_str()),
                u64::from(payload.created_at),
                server,
                &receipt,
                payload.mentions.as_ref().map(|m| m.source.as_str()),
            )?
        } else if let Some(card) = &payload.contact_card {
            self.project_accepted_media(
                account,
                &payload.thread_id,
                card.msg_type,
                &card.xml,
                &card.summary,
                u64::from(payload.created_at),
                server,
                &receipt,
            )?
        } else if let Some(share) = &payload.share {
            let state = self.account_state(account)?;
            let content = crate::xml_writer::wrap_msg(&share.xml(&state.own_username)?);
            self.project_accepted_media(
                account,
                &payload.thread_id,
                49,
                &content,
                "[Link]",
                u64::from(payload.created_at),
                server,
                &receipt,
            )?
        } else if let Some(mentions) = &payload.mentions {
            self.project_accepted_text_source(
                account,
                &payload.thread_id,
                (&mentions.text, &mentions.source),
                u64::from(payload.created_at),
                server,
                &receipt,
            )?
        } else {
            self.project_accepted_text(
                account,
                &payload.thread_id,
                &payload.text,
                u64::from(payload.created_at),
                server,
                &receipt,
            )?
        };
        self.store
            .finish_text_projection(account, id, &crate::message_id(&source)?)
    }
    fn recover_text_projections(&self, account: &str) -> Result<usize> {
        let mut done = 0;
        for id in self.store.pending_text_projections(account)? {
            if self.project_message_send(account, &id).is_ok() {
                done += 1;
            }
        }
        Ok(done)
    }
    pub fn recover_projection(&self, account: &str) -> Result<Value> {
        self.prepare_projection_recovery(account)?;
        self.project_pending(account)
    }

    /// Serialize online recovery with sync and allow queued reads between chunks.
    pub async fn recover_projection_online(self: &Arc<Self>, account: &str) -> Result<Value> {
        let replay = self.lock_sync_replay(account).await?;
        let guard = self.lock_account(account).await?;
        let core = self.clone();
        let account = account.to_owned();
        blocking(move || {
            let _replay = replay;
            let mut permit = crate::account_network::AccountNetworkPermit {
                guard: Some(guard),
                runtime: tokio::runtime::Handle::current(),
            };
            let fence = core.session_fence(&account)?;
            let desired = core.store.runtime(&account, "desired")?;
            core.prepare_projection_recovery(&account)?;
            core.project_pending_with_yield(
                &account,
                false,
                Some(&mut || {
                    core.yield_sync_writer(&account, &mut permit, &fence, desired.as_deref())
                }),
            )
        })
        .await
    }

    /// Keep online and offline recovery in the same order.
    fn prepare_projection_recovery(&self, account: &str) -> Result<()> {
        self.repair_group_mutations(account)?;
        self.repair_contact_mutations(account)?;
        self.repair_message_forwards(account)?;
        self.refresh_incoming_groups(account, false)?;
        self.refresh_big_xml(account, false)?;
        self.settle_stale_streaming_voices(account, chrono::Utc::now().timestamp())?;
        if self.store.pending_sync(account)?.is_empty() {
            self.store.retry_blocked(account)?;
        }
        Ok(())
    }
    fn project_pending(&self, account: &str) -> Result<Value> {
        self.project_pending_with_yield(account, false, None)
    }

    /// Finish each command and its receipt within one chunk so recovery can skip it.
    pub(super) fn project_pending_with_yield(
        &self,
        account: &str,
        download_voice: bool,
        mut yield_writer: Option<&mut dyn FnMut() -> Result<()>>,
    ) -> Result<Value> {
        let mut projected = 0;
        let mut unsupported = 0;
        let state = self.account_state(account)?;
        self.project_contact_pending(account)?;
        self.reconcile_recall_markers(account)?;
        let sent = self.recover_text_projections(account)?;
        let pending = self.store.pending_sync(account)?;
        // Mask staged recalls before a queued reader can see their original content.
        if yield_writer.is_some() {
            self.mask_pending_sync_recalls(account, &pending, &state.own_username)?;
        }
        let mut commands_in_turn = 0;
        // Small batches share the budget. Commands with receipts cost nothing.
        let mut count_work = || -> Result<()> {
            if commands_in_turn == SYNC_REPLAY_CHUNK_SIZE {
                if let Some(yield_writer) = yield_writer.as_mut() {
                    yield_writer()?;
                }
                commands_in_turn = 0;
            }
            commands_in_turn += 1;
            Ok(())
        };
        for (batch_id, encrypted) in pending {
            let batch = self.load_sync_batch(account, &batch_id, &encrypted)?;
            let origin = self.sync_batch_origin(account, &batch_id)?;
            let mut complete = true;
            let mut blockers = Vec::new();
            let mut blocked_count = 0usize;
            for (index, command) in batch.commands.iter().enumerate() {
                let receipt = format!("projected:{batch_id}:{index}");
                if self.store.runtime(account, &receipt)?.is_some() {
                    continue;
                }
                count_work()?;
                let outcome = if download_voice {
                    self.apply_received_sync_command(account, command, &receipt, &origin)
                } else {
                    self.apply_sync_command(account, command, &receipt, &origin)
                };
                match outcome {
                    Ok(()) => projected += 1,
                    Err(error) => {
                        complete = false;
                        unsupported += 1;
                        blocked_count += 1;
                        if blockers.len() < 50 {
                            blockers.push(sync_projection::projection_blocker(&error).unwrap_or_else(|| {
                                // Only an identifier-shaped error code is
                                // reported; free text could carry account data.
                                let message = error.to_string();
                                let code = (!message.is_empty()
                                    && message.len() <= 64
                                    && message.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'))
                                .then_some(message);
                                json!({"commandId":command.id,"reason":"unsupported_or_unavailable_profile","errorCode":code})
                            }));
                        }
                    }
                }
            }
            if complete {
                self.store.finish_sync(account, &batch_id)?;
            } else {
                self.store.block_sync(account, &batch_id)?;
                self.store.append_event_once(account,&format!("blocked-v2:{batch_id}"),"projection.blocked",&json!({"batchId":batch_id,"reason":"unsupported_or_unavailable_profile","retryableAfterRepair":true,"commands":blockers,"blockedCommandCount":blocked_count,"truncated":blocked_count>50}))?;
            }
        }
        if self.store.pending_sync_count(account)? == 0 {
            let _ = self.publish_profile_checkpoint(account);
        }
        Ok(
            json!({"projectedCommands":projected,"projectedSends":sent,"pendingCommands":unsupported,"pendingBatches":self.store.pending_sync_count(account)?}),
        )
    }

    /// Open the original journal entry for both masking and replay.
    fn load_sync_batch(
        &self,
        account: &str,
        id: &str,
        encrypted: &[u8],
    ) -> Result<wechat_protocol::wire::SyncBatch> {
        let plain = self
            .vault
            .open_record(account, &format!("apply:{id}"), encrypted)?;
        Ok(serde_json::from_slice(&plain)?)
    }

    /// Mask recalls even when their commands are several batches beyond the first yield.
    fn mask_pending_sync_recalls(
        &self,
        account: &str,
        pending: &[(String, Vec<u8>)],
        own: &str,
    ) -> Result<()> {
        // Open the reader on demand and drop it before native replay writes or yields.
        let mut reader = None;
        for (id, encrypted) in pending {
            let batch = self.load_sync_batch(account, id, encrypted)?;
            let origin = self.sync_batch_origin(account, id)?;
            for (index, command) in batch.commands.iter().enumerate() {
                self.mask_sync_recall_before_yield(
                    account,
                    command,
                    &format!("projected:{id}:{index}"),
                    own,
                    &origin,
                    &mut reader,
                )?;
            }
        }
        Ok(())
    }

    /// Use the batch origin for both staged masks and replay events.
    fn sync_batch_origin(&self, account: &str, id: &str) -> Result<String> {
        Ok(self
            .store
            .runtime(account, &format!("apply-origin:{id}"))?
            .and_then(|value| String::from_utf8(value).ok())
            .unwrap_or_else(|| "catchup".into()))
    }
    pub fn enable_profile_writes(
        &self,
        account: &str,
        own_username: &str,
        mmkv_store: &std::path::Path,
        format_key: &[u8],
    ) -> Result<()> {
        if self.upstream.kind() == crate::upstream::UpstreamKind::Simulator {
            crate::upstream::validate_profile_path(&self.store.root, mmkv_store)?;
        }
        self.bind_profile_identity(account, mmkv_store, format_key)?;
        let state = self.account_state(account)?;
        if own_username != state.own_username {
            bail!("account_identity_mismatch");
        }
        let root = self.store.account(account)?.profile_path;
        let path = std::fs::canonicalize(mmkv_store)?;
        let relative = path
            .strip_prefix(&root)
            .context("identity source must be inside the selected official profile")?
            .to_str()
            .context("identity source path must be UTF-8")?;
        let binding = IdentityBinding {
            relative: relative.into(),
            format_key: format_key.to_vec(),
        };
        self.verify_profile_identity(account, &binding)?;
        self.store.put_runtime(
            account,
            "profile-write-binding",
            &self.vault.seal(
                account,
                "profile-write-binding",
                &serde_json::to_vec(&binding)?,
            )?,
        )?;
        self.store.retry_blocked(account)
    }
    fn verify_profile_identity(&self, account: &str, binding: &IdentityBinding) -> Result<()> {
        let identity = self.read_bound_identity(account, binding)?;
        if let Ok(state) = self.state_unfenced(account) {
            if identity.username != state.own_username || identity.uin != state.uin {
                bail!("account_identity_mismatch");
            }
            self.check_state_profile(account, &state)?;
        }
        Ok(())
    }
    pub(crate) fn write_options(
        &self,
        account: &str,
        intent: &str,
    ) -> Result<wechat_profile::WriteOptions> {
        let encrypted = self
            .store
            .runtime(account, "profile-write-binding")?
            .context("profile_writes_not_enabled")?;
        let binding: IdentityBinding = serde_json::from_slice(&self.vault.open_record(
            account,
            "profile-write-binding",
            &encrypted,
        )?)?;
        self.verify_profile_identity(account, &binding)?;
        Ok(wechat_profile::WriteOptions {
            exclusive_ownership_confirmed: true,
            allow_plaintext: false,
            durable_intent_id: intent.into(),
        })
    }
    #[cfg(test)]
    async fn mark_through(
        self: &Arc<Self>,
        account: &str,
        thread: &str,
        through: &str,
        expected: &str,
    ) -> Result<Value> {
        let core = self.clone();
        let account_owned = account.to_owned();
        let thread_owned = thread.to_owned();
        let through = through.to_owned();
        let ids = blocking(move || {
            let reader = core.profile_reader(&account_owned)?;
            let own = core
                .profile_username(&account_owned)?
                .context("profile_identity_unavailable")?;
            let target = crate::source_message_id(&through)?;
            let mut cursor = None;
            let mut found = false;
            let mut ids = Vec::new();
            let mut examined = 0;
            loop {
                let page = reader.messages(&wechat_profile::MessageQuery {
                    chat: Some(thread_owned.clone()),
                    own_username: Some(own.clone()),
                    limit: Some(200),
                    cursor,
                    ..Default::default()
                })?;
                for message in page.items {
                    examined += 1;
                    if examined > 100_000 {
                        bail!("read_boundary_capacity_exceeded");
                    }
                    if message.id == target {
                        found = true;
                    }
                    if found && message.outgoing == Some(false) {
                        ids.push(crate::message_id(&message.id)?);
                    }
                }
                let Some(next) = page.next_cursor else {
                    break;
                };
                cursor = Some(next);
            }
            if !found {
                bail!("invalid read boundary");
            }
            Ok(ids)
        })
        .await?;
        if ids.is_empty() {
            bail!("invalid empty read boundary");
        }
        self.mark_read_set(account, thread, ids, expected).await
    }
    async fn mark_read_set(
        self: &Arc<Self>,
        account: &str,
        thread: &str,
        ids: Vec<String>,
        expected: &str,
    ) -> Result<Value> {
        if ids.is_empty() || ids.len() > 100_000 || expected.len() > 128 {
            bail!("invalid read set");
        }
        let gate = self.gate(account)?;
        let _guard = gate.lock().await;
        let core = self.clone();
        let account = account.to_string();
        let thread = thread.to_string();
        let expected = expected.to_string();
        blocking(move||{
            let reader=core.profile_reader_owned(&account)?;let own=core.profile_username(&account)?.context("profile_identity_unavailable")?;
            let counter=core.store.read_version(&account,&thread)?;
            let intent=json!({"messageIds":ids,"expectedVersion":expected});
            if core.read_state_version(&account,&thread,reader.generation())?!=expected&&core.store.runtime(&account,&format!("read-pending:{thread}"))?.as_deref()!=Some(serde_json::to_vec(&intent)?.as_slice()){bail!("read_state_conflict");}
            let mut sources=std::collections::BTreeSet::new();
            for id in &ids {let source=crate::source_message_id(id)?;let msg=reader.message(&source,Some(&own))?;
                if msg.peer.as_deref()!=Some(thread.as_str())||msg.outgoing!=Some(false) {bail!("invalid read message identity");}sources.insert(source);
            }drop(reader);
            let durable=format!("read:{:x}",Sha256::digest(serde_json::to_vec(&intent)?));
            let options=core.write_options(&account,&durable)?;
            let next=core.store.begin_read(&account,&thread,&counter,&intent)?;
            let (location,keys)=core.profile_location_keys(&account)?;
            let sources=sources.into_iter().collect::<Vec<_>>();
            let mut removed=0usize;let mut before=None;let mut after=0i64;
            for chunk in sources.chunks(200) {
                let applied=wechat_profile::mark_read_messages(&location,&keys,&thread,chunk,&options)?;
                before.get_or_insert(applied.unread_count_before);after=applied.unread_count_after;removed+=applied.removed_unread_rows;
            }
            let projection=json!({"removedUnreadRows":removed,"unreadCountBefore":before,"unreadCountAfter":after,"exactIdsOnly":true});
            let reader=core.profile_reader_owned(&account)?;
            let version=format!("{:x}",Sha256::digest(serde_json::to_vec(&(reader.generation(),&thread,&next))?));
            core.store.finish_read_projection(&account,&thread,&next,&durable,&json!({"threadId":thread,"version":version,"messageIds":ids}))?;
            let next=version;
            Ok(json!({"threadId":thread,"version":next,"projection":projection,"phoneReceiptSent":false}))
        }).await
    }
    /// Starts independent serialized account workers. A reconnect does not open
    /// a QR challenge; operator login remains an explicit operation.
    pub fn start_workers(self: &Arc<Self>) -> Result<()> {
        if !self.startup_profiles_recovered.swap(true, Ordering::AcqRel) {
            if let Err(error) = self.recover_managed_profiles() {
                self.startup_profiles_recovered
                    .store(false, Ordering::Release);
                return Err(error);
            }
        }
        self.resume_media_jobs()?;
        self.spawn_media_storage_maintenance()?;
        for account in self.store.accounts()? {
            if !self
                .workers
                .lock()
                .map_err(|_| anyhow::anyhow!("worker manager unavailable"))?
                .insert(account.id.clone())
            {
                continue;
            }
            self.store.clear_runtime(&account.id, "history-caught-up")?;
            self.start_push_worker(&account.id)?;
            self.start_received_media_worker(&account.id);
            let core = self.clone();
            let waker = self.account_waker(&account.id);
            tokio::spawn(async move {
                let mut delay = 1;
                let mut next_poll_heartbeat: Option<Instant> = None;
                loop {
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(delay)) => {}
                        _ = waker.notified() => {}
                    }
                    if core.stopping.load(Ordering::SeqCst)
                        || core.store.account(&account.id).is_err()
                    {
                        break;
                    }
                    let desired = core.store.runtime(&account.id, "desired").ok().flatten();
                    let auto_disabled = core
                        .store
                        .runtime(&account.id, "auto-connect")
                        .ok()
                        .flatten()
                        .as_deref()
                        == Some(b"0")
                        && core
                            .store
                            .runtime(&account.id, "validated-generation")
                            .ok()
                            .flatten()
                            .as_deref()
                            != Some(core.ownership_generation.as_bytes());
                    if desired.as_deref() != Some(b"connected") || auto_disabled {
                        next_poll_heartbeat = None;
                        delay = 2;
                        continue;
                    }
                    let _ = core.recover_read_projections(&account.id).await;
                    let allow_poll_heartbeat =
                        poll_heartbeat_due(next_poll_heartbeat, Instant::now());
                    match core
                        .tick_with_poll_heartbeat(&account.id, allow_poll_heartbeat)
                        .await
                    {
                        Ok(outcome) => {
                            let (next_delay, next_deadline) = next_worker_tick_schedule(
                                outcome,
                                next_poll_heartbeat,
                                Instant::now(),
                            );
                            delay = next_delay;
                            next_poll_heartbeat = next_deadline;
                        }
                        Err(error) => {
                            let code = if authentication_required(&error) {
                                "auth_required"
                            } else {
                                "connection_unavailable"
                            };
                            let _ = core.store.append_event_once(
                                &account.id,
                                &format!("worker:{code}:{}", wechat_store::unix_seconds() / 60),
                                "account.connection",
                                &json!({"state":code}),
                            );
                            next_poll_heartbeat = None;
                            delay = (delay * 2).clamp(5, 60);
                        }
                    }
                }
            });
        }
        Ok(())
    }
    /// The account loop's wake signal. A wake while a tick runs is kept, so the
    /// next tick follows right after it.
    pub(crate) fn account_waker(&self, account: &str) -> Arc<tokio::sync::Notify> {
        self.account_wakers
            .lock()
            .map(|mut wakers| wakers.entry(account.to_owned()).or_default().clone())
            .unwrap_or_default()
    }
    /// Run the account's next tick now instead of at its scheduled interval.
    pub(crate) fn wake_account(&self, account: &str) {
        self.account_waker(account).notify_one();
    }
    #[cfg(test)]
    async fn tick(self: &Arc<Self>, account: &str) -> Result<u64> {
        let outcome = self.tick_with_poll_heartbeat(account, true).await?;
        Ok(outcome
            .heartbeat_interval
            .or(outcome.retry_delay)
            .unwrap_or(5))
    }
    async fn tick_with_poll_heartbeat(
        self: &Arc<Self>,
        account: &str,
        allow_poll_heartbeat: bool,
    ) -> Result<TickOutcome> {
        self.session_request(account, "polling", |fence| {
            self.tick_session(account, fence, allow_poll_heartbeat)
        })
        .await
    }
    async fn tick_session(
        self: &Arc<Self>,
        account: &str,
        fence: SessionFence,
        allow_poll_heartbeat: bool,
    ) -> Result<TickOutcome> {
        // The persistent push connection owns account heartbeats and incoming
        // sync while healthy. Recheck push_connected after acquiring the replay
        // lock and running local housekeeping so a tick that waited for initial
        // push catch-up never sends a stale polling heartbeat after push is up.
        // Holding `replay` across the bounded `GROUPS_PER_PASS` batch keeps
        // source-batch resumption serialized with live sync while FIFO mutex
        // ordering lets live sync run between passes and `permit.transfer`
        // keeps reads, sends and disconnect unblocked around every RPC.
        let (push_connected, retry_delay, heartbeat) = {
            let replay = self.lock_sync_replay(account).await?;
            let guard = self.lock_account(account).await?;
            let core = self.clone();
            let owned = account.to_owned();
            blocking(move || {
                let mut permit = crate::account_network::AccountNetworkPermit {
                    guard: Some(guard),
                    runtime: tokio::runtime::Handle::current(),
                };
                core.session_state(&owned, &fence)?;
                let _ = core.recover_text_projections(&owned)?;
                let _ = core.repair_message_forwards(&owned);
                if core.refresh_incoming_groups_with_permit(
                    &owned,
                    true,
                    Some(&mut permit),
                    Some(&fence),
                    Some(b"connected"),
                )? > 0
                {
                    core.project_pending_with_yield(
                        &owned,
                        false,
                        Some(&mut || {
                            core.yield_sync_writer(&owned, &mut permit, &fence, Some(b"connected"))
                        }),
                    )?;
                }
                core.refresh_contact_remarks(&owned, true)?;
                if core.store.pending_sync_count(&owned)? == 0 {
                    if core.push_connected(&owned) {
                        core.publish_profile_checkpoint(&owned)?;
                    } else {
                        let _ = core.publish_profile_checkpoint(&owned);
                    }
                }
                // BigXml expansion and heartbeat do not advance the replay journal; release the replay lock before I/O.
                drop(replay);
                if core.refresh_big_xml_with_permit(
                    &owned,
                    true,
                    Some(&mut permit),
                    Some(&fence),
                    Some(b"connected"),
                )? > 0
                    && core.store.pending_sync_count(&owned)? == 0
                {
                    if core.push_connected(&owned) {
                        core.publish_profile_checkpoint(&owned)?;
                    } else {
                        let _ = core.publish_profile_checkpoint(&owned);
                    }
                }
                let _ = core.settle_stale_streaming_voices(&owned, chrono::Utc::now().timestamp());
                let retry_delay = core.next_incoming_group_retry_delay(&owned, 30)?;
                if core.push_connected(&owned) {
                    return Ok((true, retry_delay, None));
                }
                if !allow_poll_heartbeat {
                    return Ok((false, retry_delay, None));
                }
                let expected = core
                    .store
                    .runtime(&owned, "account-state")?
                    .context("auth_required")?;
                let mut state = core.session_state(&owned, &fence)?;
                let cursor = core.cursor(&owned)?;
                let native = core.account_upstream(&owned)?;
                let beat =
                    permit.transfer(&core, &owned, || native.heartbeat(&mut state, &cursor))?;
                core.save_network_state(&owned, &state, &expected, &fence, Some(b"connected"))?;
                core.store.put_runtime(
                    &owned,
                    "validated-generation",
                    core.ownership_generation.as_bytes(),
                )?;

                core.bind_call_authorization(&owned, &state)?;
                Ok((false, retry_delay, Some(beat)))
            })
            .await?
        };
        if let Some(heartbeat) = heartbeat {
            if self.stopping.load(Ordering::SeqCst)
                || self.store.runtime(account, "desired")?.as_deref() != Some(b"connected")
            {
                return Ok(TickOutcome {
                    push_connected: false,
                    heartbeat_interval: None,
                    retry_delay,
                });
            }
            if !self.push_connected(account)
                && (heartbeat.selector & 7 != 0
                    || self.store.runtime(account, "history-caught-up")?.is_none())
            {
                for _ in 0..8 {
                    if self.stopping.load(Ordering::SeqCst)
                        || self.store.runtime(account, "desired")?.as_deref() != Some(b"connected")
                        || self.push_connected(account)
                    {
                        break;
                    }
                    let result = self.sync(account).await?;
                    if result["continuation"] != true {
                        break;
                    }
                }
            }
            self.drain_queued_sends(account).await?;
            return Ok(TickOutcome {
                push_connected: self.push_connected(account),
                heartbeat_interval: Some((heartbeat.next_interval as u64).clamp(5, 30)),
                retry_delay,
            });
        }
        self.drain_queued_sends(account).await?;
        Ok(TickOutcome {
            push_connected,
            heartbeat_interval: None,
            retry_delay,
        })
    }
    async fn drain_queued_sends(self: &Arc<Self>, account: &str) -> Result<()> {
        for id in self.store.queued_sends(account)? {
            if self.stopping.load(Ordering::SeqCst)
                || self.store.runtime(account, "desired")?.as_deref() != Some(b"connected")
            {
                break;
            }
            self.perform_send(account, &id).await?;
        }
        Ok(())
    }
    pub async fn shutdown_gracefully(self: &Arc<Self>) {
        // The task keeps running if the requesting HTTP connection disappears.
        let core = self.clone();
        if tokio::spawn(async move {
            let services = {
                let mut calls = core
                    .account_calls
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                calls.closing = true;
                calls.services.values().cloned().collect::<Vec<_>>()
            };
            let mut shutdowns = tokio::task::JoinSet::new();
            for service in services {
                shutdowns.spawn(async move { service.shutdown().await });
            }
            while shutdowns.join_next().await.is_some() {}
            core.stopping.store(true, Ordering::SeqCst);
            let clients = core.native_clients();
            core.shutdown();
            for client in clients {
                let _ = client.shutdown().await;
            }
        })
        .await
        .is_err()
        {
            self.shutdown();
        }
    }
    pub fn shutdown(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        self.stop_native_accounts();

        self.fence_all_call_authorities();
        if let Ok(cancels) = self.cancels.lock() {
            for cancel in cancels.values() {
                cancel.store(true, Ordering::SeqCst);
            }
        }
    }
}
fn login_failure_result(error: &anyhow::Error) -> Value {
    let message = error.to_string();
    let code = [
        "account_identity_mismatch",
        "account_database_password_mismatch",
        "account_device_mismatch",
        "profile_identity_unavailable",
        "profile_database_password_required",
        "profile_saved_key_info_unavailable",
        "profile_network_routing_unavailable",
        "profile_keys_unavailable",
        "profile_database_unavailable",
        "profile_changed_during_login",
        "profile_resource_limit",
        "profile_cipher_unavailable",
        "profile_io_failed",
        "profile_unavailable",
    ]
    .into_iter()
    .find(|code| message == *code)
    .unwrap_or_else(|| {
        if auth_rejected(error) {
            "auth_required"
        } else {
            "login_failed"
        }
    });
    let mut result = json!({"code":code,"retryable":false});
    // Name the step and code WeChat refused, so a report of a failed sign-in
    // shows which rejection ended it. Codes only; never the response body.
    if let Some(failure) = wechat_protocol::ServiceRejected::find(error) {
        result["service"] = json!(login_service_name(failure.service));
        result["serviceCode"] = json!(failure.code);
    }
    if let Some(
        wechat_profile::ProfileError::KeyMismatch(relative)
        | wechat_profile::ProfileError::KeyUnavailable(relative)
        | wechat_profile::ProfileError::DatabaseOpen(relative),
    ) = error.downcast_ref::<wechat_profile::ProfileError>()
    {
        // Relative profile inventory names are useful for repair. Never include
        // source HOME paths, SQL, parameters or credential material.
        if relative.len() <= 4096
            && std::path::Path::new(relative)
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
            && !relative.contains(['\\', '\0'])
        {
            result["database"] = json!(relative);
        }
    }
    result
}
/// Stable name for the sign-in step that returned a service code.
fn login_service_name(service: wechat_protocol::Service) -> &'static str {
    use wechat_protocol::Service;
    match service {
        Service::Heartbeat => "heartbeat",
        Service::AutomaticAuthentication => "automatic_authentication",
        Service::SavedDeviceLogin => "saved_device_login",
        Service::QrLogin => "qr_login",
        Service::LoginPoll => "login_poll",
        Service::AccountAuthentication => "account_authentication",
        Service::NativeEnvelope => "native_envelope",
        _ => "other",
    }
}
fn white_png(bytes: &[u8]) -> Result<Vec<u8>> {
    use image::{ImageFormat, ImageReader, Rgba, RgbaImage};
    let mut reader = ImageReader::with_format(std::io::Cursor::new(bytes), ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(1024);
    limits.max_image_height = Some(1024);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode()?.to_rgba8();
    let mut white = RgbaImage::from_pixel(
        image.width() + 16,
        image.height() + 16,
        Rgba([255, 255, 255, 255]),
    );
    image::imageops::overlay(&mut white, &image, 8, 8);
    let mut output = std::io::Cursor::new(Vec::new());
    white.write_to(&mut output, ImageFormat::Png)?;
    Ok(output.into_inner())
}

impl Core {
    /// Keep both the call controller and its native worker scoped to one account.
    pub fn call_service(
        self: &Arc<Self>,
        account: &str,
    ) -> Result<Arc<crate::calls::service::CallService>> {
        let mut calls = self
            .account_calls
            .lock()
            .map_err(|_| anyhow::anyhow!("call registry poisoned"))?;
        if let Some(service) = calls.services.get(account) {
            return Ok(service.clone());
        }
        anyhow::ensure!(
            !calls.closing && !self.stopping.load(Ordering::Acquire),
            "call registry closed"
        );
        let backend = calls.configured_backend.clone().unwrap_or_else(|| {
            Arc::new(crate::calls::native::NativeCallBackend::new(
                Arc::downgrade(self),
            ))
        });
        let service = Arc::new(crate::calls::service::CallService::new(backend));
        calls.services.insert(account.to_owned(), service.clone());
        Ok(service)
    }
    pub fn configure_calls(
        core: &Arc<Self>,
        backend: Arc<dyn crate::calls::service::CallBackend>,
    ) -> Result<()> {
        let mut calls = core
            .account_calls
            .lock()
            .map_err(|_| anyhow::anyhow!("call registry poisoned"))?;
        anyhow::ensure!(
            !calls.closing && calls.services.is_empty() && calls.configured_backend.is_none(),
            "call backend must be configured before starting the API"
        );
        calls.configured_backend = Some(backend);
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    #[test]
    fn contact_lookup_skips_blank_names() {
        for (remark, nickname, expected) in [
            (Some("My remark"), Some("Nickname"), "My remark"),
            (Some(""), Some("Nickname"), "Nickname"),
            (Some(" \t"), Some(""), "fixture-contact"),
            (None, None, "fixture-contact"),
        ] {
            let contact = wechat_protocol::wire::ContactRecord {
                username: "fixture-contact".into(),
                nickname: nickname.map(str::to_owned),
                remark: remark.map(str::to_owned),
                alias: None,
                large_avatar_url: None,
                small_avatar_url: None,
                raw: vec![],
            };
            assert_eq!(contact_lookup_item(&contact)["displayName"], expected);
        }
    }

    #[tokio::test]
    async fn plain_text_wait_releases_writer_and_preserves_the_submission_fence() {
        struct PausedSend {
            submitted_before_pause: bool,
            paused: tokio::sync::Notify,
            resume: Mutex<std::sync::mpsc::Receiver<()>>,
        }
        impl crate::upstream::Upstream for PausedSend {
            fn kind(&self) -> crate::upstream::UpstreamKind {
                crate::upstream::UpstreamKind::Native
            }
            fn send_text_guarded(
                &self,
                state: &mut AccountState,
                _: &str,
                _: &str,
                _: u32,
                _: u32,
                before_submit: crate::upstream::TextSendGuard,
            ) -> Result<wechat_protocol::wire::TextSendResult> {
                let mut before_submit = Some(before_submit);
                if self.submitted_before_pause {
                    before_submit.take().unwrap()()?;
                }
                self.paused.notify_one();
                self.resume
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(5))?;
                if let Some(before_submit) = before_submit {
                    before_submit()?;
                }
                state.cookie = vec![3];
                Ok(wechat_protocol::wire::TextSendResult {
                    accepted: true,
                    outer_code: 0,
                    item_code: Some(0),
                    server_message_id: Some("9001".into()),
                    returned_destination_matches: true,
                    returned_client_id_matches: true,
                })
            }
        }
        for submitted in [true, false] {
            let tmp = tempfile::tempdir().unwrap();
            let store = Arc::new(Store::open(&tmp.path().join("data")).unwrap());
            store.create_account("one").unwrap();
            let (release, resume) = std::sync::mpsc::channel();
            let host = Arc::new(PausedSend {
                submitted_before_pause: submitted,
                paused: tokio::sync::Notify::new(),
                resume: Mutex::new(resume),
            });
            let core = Core::with_upstream(store.clone(), None, host.clone()).unwrap();
            core.save_state("one", &state()).unwrap();
            store.put_runtime("one", "desired", b"connected").unwrap();
            store
                .mark_validated_if_active("one", &core.ownership_generation)
                .unwrap();
            let send = core
                .send_text("one", "lock-probe", "synthetic_peer", "test")
                .await
                .unwrap();
            tokio::time::timeout(Duration::from_secs(2), host.paused.notified())
                .await
                .unwrap();
            let writer = tokio::time::timeout(Duration::from_millis(500), core.lock_account("one"))
                .await
                .unwrap()
                .unwrap();
            if submitted {
                let mut current = core.account_state("one").unwrap();
                current.cookie = vec![2];
                core.save_state("one", &current).unwrap();
            } else {
                store
                    .put_runtime("one", "desired", b"disconnected")
                    .unwrap();
            }
            drop(writer);
            release.send(()).unwrap();
            let receipt = tokio::time::timeout(Duration::from_secs(3), async {
                loop {
                    let receipt = store.send("one", &send.id).unwrap();
                    if matches!(
                        receipt.state.as_str(),
                        "accepted" | "failed" | "needs_review"
                    ) {
                        break receipt;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            if submitted {
                assert_eq!(receipt.state, "accepted");
                assert_eq!(receipt.server_id.as_deref(), Some("9001"));
                assert_eq!(core.account_state("one").unwrap().cookie, [2]);
            } else {
                assert_eq!(receipt.state, "failed");
                assert_eq!(
                    receipt.error_code.as_deref(),
                    Some("send_admission_revoked")
                );
                assert!(receipt.server_id.is_none());
            }
        }
    }

    #[test]
    fn login_admission_preserves_the_failure_kind_without_disclosing_credential_material() {
        use wechat_profile::ProfileError;
        for (error, code, database) in [
            (
                ProfileError::KeyMismatch("contact/contact.db".into()),
                "account_database_password_mismatch",
                Some("contact/contact.db"),
            ),
            (
                ProfileError::DatabaseOpen("contact/contact.db".into()),
                "profile_database_unavailable",
                Some("contact/contact.db"),
            ),
            (
                ProfileError::SourceChanged,
                "profile_changed_during_login",
                None,
            ),
            (ProfileError::ResourceLimit, "profile_resource_limit", None),
            (
                ProfileError::SqlcipherUnavailable,
                "profile_cipher_unavailable",
                None,
            ),
            (
                ProfileError::Io(std::io::Error::other("private path and secret parameters")),
                "profile_io_failed",
                None,
            ),
        ] {
            let error = super::identity::password_admission_error(error);
            let result = login_failure_result(&error);
            assert_eq!(result["code"], code);
            assert_eq!(result["database"].as_str(), database);
            assert_eq!(result["retryable"], false);
            assert!(!result.to_string().contains("secret"));
            assert!(!result.to_string().contains("private path"));
        }
        for relative in ["/private/home/contact.db", "../other.db", "bad\\path.db"] {
            let error = super::identity::password_admission_error(ProfileError::KeyMismatch(
                relative.into(),
            ));
            assert!(login_failure_result(&error).get("database").is_none());
        }
    }
    pub(crate) fn state() -> AccountState {
        AccountState {
            schema: 1,
            device: DeviceProfile {
                device_id: [b"A".as_slice(), &[1u8; 15]].concat(),
                device_type: "UnifiedPCLinux x86_64".into(),
                client_version: -227271398,
            },
            uin: 1,
            own_username: "synthetic_self".into(),
            cookie: vec![],
            session_key: vec![1; 16],
            request_key: vec![2; 24],
            response_key: vec![3; 24],
            auto_auth_key: vec![],
            key_info: vec![],
            database_password: vec![],
            auth_snapshot: Default::default(),
            long_host: "long.weixin.qq.com".into(),
            short_host: "short.weixin.qq.com".into(),
        }
    }

    #[tokio::test]
    async fn call_credentials_keep_cookies_but_fence_replacement_logout_and_shutdown() {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        let calls = core.call_service("one").unwrap();
        assert!(
            !calls
                .current("one", "test")
                .await
                .unwrap()
                .capabilities
                .direct_audio
        );
        let first = state();
        core.restore_credentials("one", &serde_json::to_vec(&first).unwrap())
            .unwrap();
        store.put_runtime("one", "desired", b"connected").unwrap();
        store
            .put_runtime(
                "one",
                "validated-generation",
                core.ownership_generation.as_bytes(),
            )
            .unwrap();
        core.bind_call_authorization("one", &first).unwrap();
        assert!(core.cached_call_authority("one").is_none());
        core.accept_call_authorization("one", &first).unwrap();
        let old = core.call_authority("one").unwrap();
        assert!(
            calls
                .current("one", "test")
                .await
                .unwrap()
                .capabilities
                .direct_audio
        );
        store.create_account("two").unwrap();
        let mut second = first.clone();
        second.uin = 2;
        second.own_username = "synthetic_other".into();
        core.restore_credentials("two", &serde_json::to_vec(&second).unwrap())
            .unwrap();
        store.put_runtime("two", "desired", b"connected").unwrap();
        store
            .mark_validated_if_active("two", &core.ownership_generation)
            .unwrap();
        core.accept_call_authorization("two", &second).unwrap();
        assert!(
            calls
                .current("two", "test")
                .await
                .unwrap()
                .capabilities
                .direct_audio
        );
        let mut cookie = first.clone();
        cookie.cookie = vec![99];
        core.save_state("one", &cookie).unwrap();
        assert!(old.current());
        let mut policy = cookie.clone();
        policy.auth_snapshot.ax_auth = vec![8, 1];
        assert_eq!(
            authorization(&cookie).unwrap(),
            authorization(&policy).unwrap()
        );
        core.save_state("one", &policy).unwrap();
        assert!(
            !old.current(),
            "route-only updates must fence old call work"
        );
        let routed = core.call_authority("one").unwrap();
        assert!(core.lease_for_call_state("one", &cookie).is_err());
        assert!(
            routed.current(),
            "stale policy reads must not restore the old route"
        );
        cookie = policy;
        let mut changed = cookie.clone();
        changed.session_key = vec![7; 16];
        core.save_state("one", &changed).unwrap();
        assert!(!old.current());
        assert!(!routed.current());
        let replacement = core.call_authority("one").unwrap();
        assert!(core.lease_for_call_state("one", &first).is_err());
        assert!(
            replacement.current(),
            "stale reads must not rotate the accepted cache"
        );
        core.disconnect("one").unwrap();
        assert!(!replacement.current());
        assert!(
            !calls
                .current("one", "test")
                .await
                .unwrap()
                .capabilities
                .direct_audio
        );
        assert!(
            calls
                .current("two", "test")
                .await
                .unwrap()
                .capabilities
                .direct_audio
        );
        // A late response and even stale connection flags cannot reopen the
        // logout inhibit. Only a new accepted login may do that.
        store.put_runtime("one", "desired", b"connected").unwrap();
        store
            .put_runtime(
                "one",
                "validated-generation",
                core.ownership_generation.as_bytes(),
            )
            .unwrap();
        core.save_state("one", &changed).unwrap();
        assert!(core.cached_call_authority("one").is_none());
        core.accept_call_authorization("one", &changed).unwrap();
        let fresh = core.call_authority("one").unwrap();
        assert!(fresh.current());
        core.shutdown();
        assert!(!fresh.current());
        assert!(
            !calls
                .current("one", "test")
                .await
                .unwrap()
                .capabilities
                .direct_audio
        );
        assert!(
            !calls
                .current("two", "test")
                .await
                .unwrap()
                .capabilities
                .direct_audio
        );
    }
    #[test]
    fn only_authenticated_saved_trust_rejections_permit_qr_fallback() {
        use wechat_protocol::{Service, ServiceRejected};
        let rejected = |service, code| anyhow::Error::new(ServiceRejected::new(service, code));
        for code in [-13, -2017] {
            assert!(saved_trust_rejected(
                &rejected(Service::SavedDeviceLogin, code).context("login failed")
            ));
        }
        assert!(!saved_trust_rejected(&rejected(
            Service::SavedDeviceLogin,
            -20170
        )));
        assert!(!saved_trust_rejected(&rejected(Service::LoginPoll, -2017)));
        for message in [
            // Text alone never counts: only the typed rejection does.
            "Saved-device login returned -2017",
            "transport error -2017",
            "record authentication failed",
        ] {
            assert!(!saved_trust_rejected(&anyhow::anyhow!("{message}")));
        }
        assert!(!auth_rejected(&rejected(Service::SavedDeviceLogin, -2017)));
    }
    #[test]
    fn login_failures_report_the_refusing_step_and_code() {
        use wechat_protocol::{Service, ServiceRejected};
        // A saved-login refusal that does not permit QR fallback still names
        // its step and code, so a failed sign-in report shows the cause.
        let error = anyhow::Error::new(ServiceRejected::new(Service::SavedDeviceLogin, -100))
            .context("saved login failed");
        let result = login_failure_result(&error);
        assert_eq!(result["code"], "login_failed");
        assert_eq!(result["service"], "saved_device_login");
        assert_eq!(result["serviceCode"], -100);
        assert_eq!(result["retryable"], false);
        let error = anyhow::Error::new(ServiceRejected::new(
            Service::Heartbeat,
            ServiceRejected::SESSION_REJECTED,
        ));
        let result = login_failure_result(&error);
        assert_eq!(result["code"], "auth_required");
        assert_eq!(result["service"], "heartbeat");
        assert_eq!(result["serviceCode"], -13);
        let error = anyhow::Error::new(ServiceRejected::new(Service::CdnDownload, 7));
        assert_eq!(login_failure_result(&error)["service"], "other");
        // Text that only looks like a rejection carries no code.
        let result = login_failure_result(&anyhow::anyhow!("Saved-device login returned -100"));
        assert_eq!(result["code"], "login_failed");
        assert!(result.get("service").is_none());
        assert!(result.get("serviceCode").is_none());
    }
    #[tokio::test]
    async fn share_intents_are_encrypted_idempotent_and_never_requeued_after_uncertain_restart() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("data");
        let store = Arc::new(Store::open(&root).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        core.restore_credentials("one", &serde_json::to_vec(&state()).unwrap())
            .unwrap();
        // Keep workers offline while exercising the real durable admission path.
        store.put_runtime("one", "desired", b"connected").unwrap();
        store
            .mark_validated_if_active("one", &core.ownership_generation)
            .unwrap();
        core.install_login_state("one", &state(), None).unwrap();
        core.stopping.store(true, Ordering::SeqCst);
        let request = crate::ShareSendRequest::Share {
            thread_id: "peer".into(),
            title: "Private share title".into(),
            url: "https://example.invalid/private-article".into(),
            description: Some("Description".into()),
            thumbnail_url: None,
        };
        let first = core
            .send_share("one", "share-key", request.clone())
            .await
            .unwrap();
        let repeated = core
            .send_share("one", "share-key", request.clone())
            .await
            .unwrap();
        assert_eq!(first.id, repeated.id);
        assert_eq!(first.state, "queued");
        let sealed = store.send_payload("one", &first.id).unwrap();
        assert!(!sealed.windows(13).any(|v| v == b"Private share"));
        let payload: SendPayload = serde_json::from_slice(
            &core
                .vault
                .open_record("one", "send-payload", &sealed)
                .unwrap(),
        )
        .unwrap();
        assert!(payload.share.is_some());
        assert_eq!(payload.thread_id, "peer");
        let mut changed = serde_json::to_value(&request).unwrap();
        changed["title"] = "Changed title".into();
        assert!(core
            .send_share("one", "share-key", serde_json::from_value(changed).unwrap())
            .await
            .unwrap_err()
            .to_string()
            .contains("idempotency_conflict"));
        assert!(core
            .send_text("one", "share-key", "peer", "text instead")
            .await
            .unwrap_err()
            .to_string()
            .contains("idempotency_conflict"));
        core.perform_send("one", &first.id).await.unwrap();
        tokio::task::yield_now().await;
        assert_eq!(store.send("one", &first.id).unwrap().state, "queued");
        assert!(store.claim_send("one", &first.id).unwrap());
        tokio::time::timeout(Duration::from_secs(5), async {
            while Arc::strong_count(&core) > 1 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap();
        drop(core);
        drop(store);
        let store = Arc::new(Store::open_existing(&root).unwrap());
        let core = Core::new(store.clone(), None).unwrap();
        let recovered = store.send("one", &first.id).unwrap();
        assert_eq!(recovered.state, "needs_review");
        assert_eq!(
            recovered.error_code.as_deref(),
            Some("restart_after_submission")
        );
        assert!(store.queued_sends("one").unwrap().is_empty());
        assert!(!store.claim_send("one", &first.id).unwrap());
        // Legacy encrypted text payloads continue to decode without a kind field.
        let old: SendPayload = serde_json::from_value(
            json!({"thread_id":"peer","text":"old text","created_at":1,"client_id":2}),
        )
        .unwrap();
        assert!(old.share.is_none());
        core.logout_local("one").unwrap();
        assert!(core.send_share("one", "new-key", request).await.is_err());
    }

    #[tokio::test]
    #[expect(clippy::too_many_lines)]
    async fn contact_card_send_resolves_contacts_forwards_cards_and_proxies_avatar() {
        use wechat_protocol::protobuf as p;
        struct CardUpstream {
            sent: Mutex<Vec<(String, u32, String)>>,
            avatar_downloads: std::sync::atomic::AtomicUsize,
        }
        impl crate::upstream::Upstream for CardUpstream {
            fn kind(&self) -> crate::upstream::UpstreamKind {
                crate::upstream::UpstreamKind::Native
            }
            fn lookup_contacts_raw(&self, _: &mut AccountState, ids: &[String]) -> Result<Vec<u8>> {
                let sk = |s: &str| p::message(&[p::bytes(1, s.as_bytes())]).unwrap();
                let mut fields = vec![p::bytes(1, &p::uint(1, 0))];
                let mut slots = vec![];
                let mut results = vec![];
                for id in ids {
                    match id.as_str() {
                        "synthetic_self" => {
                            let mc = p::message(&[
                                p::bytes(1, &sk("synthetic_self")),
                                p::bytes(2, &sk("Self Display")),
                                p::uint(5, 1),
                                p::bytes(19, b"California"),
                                p::bytes(20, b"San Jose"),
                                p::bytes(30, b"self_alias"),
                                p::bytes(40, b"https://example.invalid/self.png"),
                            ])?;
                            slots.push(mc);
                            results.push(0u64);
                        }
                        "gh_example" => {
                            let mc = p::message(&[
                                p::bytes(1, &sk("gh_example")),
                                p::bytes(2, &sk("Example News")),
                                p::uint(24, 24),
                                p::bytes(25, b"Verified News Account"),
                                p::bytes(40, b"https://example.invalid/oa.png"),
                            ])?;
                            slots.push(mc);
                            results.push(0u64);
                        }
                        _ => {
                            slots.push(p::message(&[p::bytes(1, b"")])?);
                            results.push(1u64);
                        }
                    }
                }
                fields.push(p::uint(2, slots.len() as u64));
                for slot in slots {
                    fields.push(p::bytes(3, &slot));
                }
                for result in results {
                    fields.push(p::uint(4, result));
                }
                p::message(&fields)
            }
            fn send_contact_card(
                &self,
                _: &mut AccountState,
                destination: &str,
                content: &str,
                msg_type: u32,
                _: u32,
                _: u32,
            ) -> Result<wechat_protocol::wire::TextSendResult> {
                let mut sent = self.sent.lock().unwrap();
                sent.push((destination.to_owned(), msg_type, content.to_owned()));
                let sid = 90_000 + sent.len();
                Ok(wechat_protocol::wire::TextSendResult {
                    accepted: true,
                    outer_code: 0,
                    item_code: Some(0),
                    server_message_id: Some(sid.to_string()),
                    returned_destination_matches: true,
                    returned_client_id_matches: true,
                })
            }
            fn download_avatar(&self, _: &mut AccountState, _: &str) -> Result<Vec<u8>> {
                self.avatar_downloads.fetch_add(1, Ordering::SeqCst);
                Ok(b"\x89PNG\r\n\x1a\nfake-png-bytes".to_vec())
            }
        }

        let tmp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&tmp.path().join("data")).unwrap());
        let upstream = Arc::new(CardUpstream {
            sent: Mutex::new(vec![]),
            avatar_downloads: std::sync::atomic::AtomicUsize::new(0),
        });
        let core = Core::with_upstream(store.clone(), None, upstream.clone()).unwrap();
        core.create_account("one").unwrap();
        let mut accepted = state();
        accepted.database_password = vec![7; 32];
        accepted.key_info = vec![8; 32];
        accepted.auto_auth_key = p::message(&[
            p::bytes(1, &p::buffer(&[1; 16])),
            p::bytes(2, &p::buffer(&[2; 16])),
        ])
        .unwrap();
        core.test_managed_profile("one", &accepted).unwrap();
        store.put_runtime("one", "desired", b"connected").unwrap();
        store
            .mark_validated_if_active("one", &core.ownership_generation)
            .unwrap();

        // Unknown contact returns contact_not_found without queuing a send.
        let missing = crate::ContactCardSendRequest::ContactCard {
            thread_id: "peer".into(),
            contact_id: "wxid_missing".into(),
        };
        assert_eq!(
            core.send_contact_card("one", "missing-key", missing)
                .await
                .unwrap_err()
                .to_string(),
            "contact_not_found"
        );

        // Sending "self" resolves own_username, submits type 42 XML, and projects locally.
        let self_req = crate::ContactCardSendRequest::ContactCard {
            thread_id: "peer".into(),
            contact_id: "self".into(),
        };
        let first = core
            .send_contact_card("one", "card-self-key", self_req.clone())
            .await
            .unwrap();
        let replay = core
            .send_contact_card("one", "card-self-key", self_req.clone())
            .await
            .unwrap();
        assert_eq!(first.id, replay.id);
        let conflict = crate::ContactCardSendRequest::ContactCard {
            thread_id: "peer".into(),
            contact_id: "gh_example".into(),
        };
        assert!(core
            .send_contact_card("one", "card-self-key", conflict)
            .await
            .unwrap_err()
            .to_string()
            .contains("idempotency_conflict"));

        let receipt = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let r = store.send("one", &first.id).unwrap();
                if r.state == "accepted" && r.local_message_id.is_some() {
                    break r;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        {
            let sent = upstream.sent.lock().unwrap();
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0].0, "peer");
            assert_eq!(sent[0].1, 42);
            assert!(sent[0].2.contains("username=\"synthetic_self\""));
            assert!(sent[0].2.contains("nickname=\"Self Display\""));
        }

        // Single-message read marks self-card with isSelf and contactId, and proxies its avatar once.
        let msg_id = receipt.local_message_id.unwrap();
        let single = core.message("one", &msg_id).unwrap();
        assert_eq!(single["summary"]["kind"], "contact_card");
        assert_eq!(single["summary"]["isSelf"], true);
        assert_eq!(single["summary"]["contactId"], "synthetic_self");
        assert_eq!(single["summary"]["avatarAvailable"], true);
        assert!(single["summary"].get("recipientRef").is_none());

        let first_avatar = core.message_card_avatar("one", &msg_id).await.unwrap();
        let second_avatar = core.message_card_avatar("one", &msg_id).await.unwrap();
        assert_eq!(first_avatar.media_type, "image/png");
        assert_eq!(first_avatar.bytes, second_avatar.bytes);
        assert_eq!(upstream.avatar_downloads.load(Ordering::SeqCst), 1);

        // Project an incoming stranger personal card via sync_projection path and verify
        // single-message read mints recipientRef (always sealing scene 17 even if XML supplies
        // another scene) while thread list omits it, and forwarding works.
        let stranger_xml = "<msg username=\"v3_stranger_tok@stranger\" nickname=\"Lin Mei\" city=\"San Francisco\" province=\"California\" antispamticket=\"v4_ticket_tok@stranger\" scene=\"30\" smallheadimgurl=\"https://example.invalid/stranger.png\" />";
        let stranger_source = core
            .project_accepted_media(
                "one",
                "peer",
                42,
                stranger_xml,
                "[Contact card] Lin Mei",
                1_700_000_050,
                "91001",
                "test-stranger-card",
            )
            .unwrap();
        let stranger_id = crate::message_id(&stranger_source).unwrap();
        let detail = core.message("one", &stranger_id).unwrap();
        assert_eq!(detail["summary"]["kind"], "contact_card");
        assert_eq!(detail["summary"]["nickname"], "Lin Mei");
        assert!(detail["summary"].get("username").is_none());
        assert!(detail["summary"].get("contactId").is_none());
        let recipient_ref = detail["summary"]["recipientRef"].as_str().unwrap();
        assert_eq!(core.test_recipient_scene("one", recipient_ref).unwrap(), 17);

        let page = core.messages("one", "peer", Some(10), None).unwrap();
        let listed = page["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == stranger_id)
            .unwrap();
        assert!(listed["summary"].get("recipientRef").is_none());
    }

    #[tokio::test]
    #[expect(clippy::too_many_lines)]
    async fn forward_messages_executes_separate_and_combine_with_idempotency_and_guards() {
        use wechat_protocol::protobuf as p;

        struct ForwardUpstream {
            sent: Mutex<Vec<(String, u32, String)>>,
        }
        impl crate::upstream::Upstream for ForwardUpstream {
            fn kind(&self) -> crate::upstream::UpstreamKind {
                crate::upstream::UpstreamKind::Native
            }
            fn send_text(
                &self,
                _: &mut AccountState,
                destination: &str,
                content: &str,
                _: u32,
                _: u32,
            ) -> Result<wechat_protocol::wire::TextSendResult> {
                let mut sent = self.sent.lock().unwrap();
                sent.push((destination.to_owned(), 1, content.to_owned()));
                let sid = 95_000 + sent.len();
                Ok(wechat_protocol::wire::TextSendResult {
                    accepted: true,
                    outer_code: 0,
                    item_code: Some(0),
                    server_message_id: Some(sid.to_string()),
                    returned_destination_matches: true,
                    returned_client_id_matches: true,
                })
            }
            fn send_contact_card(
                &self,
                _: &mut AccountState,
                destination: &str,
                content: &str,
                msg_type: u32,
                _: u32,
                _: u32,
            ) -> Result<wechat_protocol::wire::TextSendResult> {
                let mut sent = self.sent.lock().unwrap();
                sent.push((destination.to_owned(), msg_type, content.to_owned()));
                let sid = 95_000 + sent.len();
                Ok(wechat_protocol::wire::TextSendResult {
                    accepted: true,
                    outer_code: 0,
                    item_code: Some(0),
                    server_message_id: Some(sid.to_string()),
                    returned_destination_matches: true,
                    returned_client_id_matches: true,
                })
            }
            fn send_location(
                &self,
                _: &mut AccountState,
                destination: &str,
                content: &str,
                _: u32,
                _: u32,
            ) -> Result<wechat_protocol::wire::TextSendResult> {
                let mut sent = self.sent.lock().unwrap();
                sent.push((destination.to_owned(), 48, content.to_owned()));
                let sid = 95_000 + sent.len();
                Ok(wechat_protocol::wire::TextSendResult {
                    accepted: true,
                    outer_code: 0,
                    item_code: Some(0),
                    server_message_id: Some(sid.to_string()),
                    returned_destination_matches: true,
                    returned_client_id_matches: true,
                })
            }
            fn send_app_msg(
                &self,
                _: &mut AccountState,
                params: &wechat_protocol::forward::AppMsgSendParams,
            ) -> Result<wechat_protocol::media_send::MediaSendResult> {
                let mut sent = self.sent.lock().unwrap();
                sent.push((
                    params.destination.clone(),
                    (params.subtype << 8) | 49,
                    params.content_xml.clone(),
                ));
                let sid = 95_000 + sent.len();
                Ok(wechat_protocol::media_send::MediaSendResult {
                    status: wechat_protocol::media_send::SendStatus::ServerAccepted,
                    service_code: 0,
                    server_message_id: Some(sid.to_string()),
                    client_id_matches: Some(true),
                })
            }
        }

        let tmp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&tmp.path().join("data")).unwrap());
        let upstream = Arc::new(ForwardUpstream {
            sent: Mutex::new(vec![]),
        });
        let core = Core::with_upstream(store.clone(), None, upstream.clone()).unwrap();
        core.create_account("one").unwrap();
        let mut accepted = state();
        accepted.database_password = vec![7; 32];
        accepted.key_info = vec![8; 32];
        accepted.auto_auth_key = p::message(&[
            p::bytes(1, &p::buffer(&[1; 16])),
            p::bytes(2, &p::buffer(&[2; 16])),
        ])
        .unwrap();
        core.test_managed_profile("one", &accepted).unwrap();
        store.put_runtime("one", "desired", b"connected").unwrap();
        store
            .mark_validated_if_active("one", &core.ownership_generation)
            .unwrap();

        let text_id = crate::message_id(
            &core
                .project_accepted_text(
                    "one",
                    "src_peer",
                    "Meet at station",
                    1_700_000_010,
                    "80001",
                    "fwd-seed-1",
                )
                .unwrap(),
        )
        .unwrap();
        let loc_xml = r#"<msg><location x="37.7749" y="-122.4194" scale="15" label="Market St" poiname="Station"/></msg>"#;
        let loc_id = crate::message_id(
            &core
                .project_accepted_media(
                    "one",
                    "src_peer",
                    48,
                    loc_xml,
                    "[Location] Station",
                    1_700_000_020,
                    "80002",
                    "fwd-seed-2",
                )
                .unwrap(),
        )
        .unwrap();
        let link_xml = r#"<msg><appmsg appid="" sdkver="0"><title>Docs</title><des>Guide</des><type>5</type><url>https://example.invalid/docs</url></appmsg></msg>"#;
        let link_id = crate::message_id(
            &core
                .project_accepted_media(
                    "one",
                    "src_peer",
                    49,
                    link_xml,
                    "[Link] Docs",
                    1_700_000_030,
                    "80003",
                    "fwd-seed-3",
                )
                .unwrap(),
        )
        .unwrap();
        let card_xml = r#"<msg username="v3_tok@stranger" nickname="Lin Mei" city="San Francisco" province="California" />"#;
        let card_id = crate::message_id(
            &core
                .project_accepted_media(
                    "one",
                    "src_peer",
                    42,
                    card_xml,
                    "[Contact card] Lin Mei",
                    1_700_000_040,
                    "80004",
                    "fwd-seed-4",
                )
                .unwrap(),
        )
        .unwrap();

        let sticker_xml = r#"<?xml version="1.0"?><msg><emoji md5="0123456789abcdef0123456789abcdef" type="2" len="2048" width="120" height="120" cdnurl="https://example.invalid/sticker.gif" aeskey="00112233445566778899aabbccddeeff"/><gameext type="0" content="0"/></msg>"#;
        let sticker_id = crate::message_id(
            &core
                .project_accepted_media(
                    "one",
                    "src_peer",
                    47,
                    sticker_xml,
                    "[Sticker]",
                    1_700_000_045,
                    "80005",
                    "fwd-seed-5",
                )
                .unwrap(),
        )
        .unwrap();
        let game_sticker_xml = r#"<msg><emoji md5="abcdef0123456789abcdef0123456789" type="2" len="2048"/><gameext type="1" content="2"/></msg>"#;
        let game_sticker_id = crate::message_id(
            &core
                .project_accepted_media(
                    "one",
                    "src_peer",
                    47,
                    game_sticker_xml,
                    "[Sticker]",
                    1_700_000_046,
                    "80006",
                    "fwd-seed-6",
                )
                .unwrap(),
        )
        .unwrap();

        let disabled_file_xml = r#"<msg><appmsg appid="" sdkver="0"><title>secret.pdf</title><type>6</type><disableforward>1</disableforward><appattach><totallen>42</totallen><fileext>pdf</fileext></appattach></appmsg></msg>"#;
        let disabled_file_id = crate::message_id(
            &core
                .project_accepted_media(
                    "one",
                    "src_peer",
                    49,
                    disabled_file_xml,
                    "[File] secret.pdf",
                    1_700_000_047,
                    "80007",
                    "fwd-seed-7",
                )
                .unwrap(),
        )
        .unwrap();

        // Separate mode enforces `<disableforward>` on app subtypes 6/8/57 too.
        assert_eq!(
            core.forward_messages(
                "one",
                "fwd-disabled-file",
                MessageForwardRequest {
                    destination: "dest_peer".into(),
                    message_ids: vec![disabled_file_id],
                    source_thread_id: Some("src_peer".into()),
                    mode: MessageForwardMode::Separate,
                    title: None,
                    note: None,
                },
            )
            .await
            .unwrap_err()
            .to_string(),
            "forward_disabled"
        );

        // Forwarding media/stickers one by one requires `media` scope (`allow_media = true`).
        assert_eq!(
            core.forward_messages_with_scope(
                "one",
                "fwd-no-media-scope",
                MessageForwardRequest {
                    destination: "dest_peer".into(),
                    message_ids: vec![sticker_id.clone()],
                    source_thread_id: Some("src_peer".into()),
                    mode: MessageForwardMode::Separate,
                    title: None,
                    note: None,
                },
                false,
            )
            .await
            .unwrap_err()
            .to_string(),
            "forbidden"
        );

        // Source-thread guard rejects mismatched thread.
        assert_eq!(
            core.forward_messages(
                "one",
                "fwd-mismatch",
                MessageForwardRequest {
                    destination: "dest_peer".into(),
                    message_ids: vec![text_id.clone()],
                    source_thread_id: Some("other_peer".into()),
                    mode: MessageForwardMode::Separate,
                    title: None,
                    note: None,
                },
            )
            .await
            .unwrap_err()
            .to_string(),
            "forward_source_thread_mismatch"
        );

        // Combine mode rejects contact cards cleanly.
        assert_eq!(
            core.forward_messages(
                "one",
                "fwd-bad-combine",
                MessageForwardRequest {
                    destination: "dest_peer".into(),
                    message_ids: vec![text_id.clone(), card_id.clone()],
                    source_thread_id: Some("src_peer".into()),
                    mode: MessageForwardMode::Combine,
                    title: None,
                    note: None,
                },
            )
            .await
            .unwrap_err()
            .to_string(),
            "unsupported_combine_message_type"
        );

        // Separate mode forwards text + location + link + contact card + note in order.
        let sep_req = MessageForwardRequest {
            destination: "dest_peer".into(),
            message_ids: vec![
                text_id.clone(),
                loc_id.clone(),
                link_id.clone(),
                card_id.clone(),
            ],
            source_thread_id: Some("src_peer".into()),
            mode: MessageForwardMode::Separate,
            title: None,
            note: Some("Take a look".into()),
        };
        let sep_op = core
            .forward_messages("one", "fwd-sep-key", sep_req.clone())
            .await
            .unwrap();
        let replay = core
            .forward_messages("one", "fwd-sep-key", sep_req)
            .await
            .unwrap();
        assert_eq!(sep_op.id, replay.id);
        assert_eq!(
            core.forward_messages(
                "one",
                "fwd-sep-key",
                MessageForwardRequest {
                    destination: "other_dest".into(),
                    message_ids: vec![text_id.clone()],
                    source_thread_id: None,
                    mode: MessageForwardMode::Separate,
                    title: None,
                    note: None,
                },
            )
            .await
            .unwrap_err()
            .to_string(),
            "idempotency_conflict"
        );

        let settled_sep = tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                let op = store.operation("one", &sep_op.id).unwrap();
                if matches!(
                    op.state.as_str(),
                    "succeeded" | "failed" | "needs_review" | "cancelled"
                ) {
                    break op;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(settled_sep.state, "succeeded", "sep op: {:?}", settled_sep);
        assert_eq!(settled_sep.result["remoteOutcome"], "accepted");
        assert_eq!(settled_sep.result["profileProjection"], "complete");
        assert_eq!(settled_sep.result["items"].as_array().unwrap().len(), 5);
        for item in settled_sep.result["items"].as_array().unwrap() {
            assert_eq!(item["state"], "accepted");
            assert!(item["serverId"].as_str().is_some());
            assert!(item["localMessageId"].as_str().is_some());
        }

        // Separate mode rejects game stickers (`<gameext type="1" .../>`).
        assert_eq!(
            core.forward_messages(
                "one",
                "fwd-bad-sep-game-sticker",
                MessageForwardRequest {
                    destination: "dest_peer".into(),
                    message_ids: vec![game_sticker_id.clone()],
                    source_thread_id: Some("src_peer".into()),
                    mode: MessageForwardMode::Separate,
                    title: None,
                    note: None,
                },
            )
            .await
            .unwrap_err()
            .to_string(),
            "unsupported_forward_message_type"
        );

        // Combine mode rejects game stickers (`<gameext type="1" .../>`).
        assert_eq!(
            core.forward_messages(
                "one",
                "fwd-bad-game-sticker",
                MessageForwardRequest {
                    destination: "dest_peer".into(),
                    message_ids: vec![text_id.clone(), game_sticker_id],
                    source_thread_id: Some("src_peer".into()),
                    mode: MessageForwardMode::Combine,
                    title: None,
                    note: None,
                },
            )
            .await
            .unwrap_err()
            .to_string(),
            "unsupported_forward_message_type"
        );

        // Combine mode sends one 49/19 record (including regular `<gameext type="0"/>` sticker) + trailing note,
        // and does not require `media` scope because it forwards metadata references without local downloads.
        let comb_op = core
            .forward_messages_with_scope(
                "one",
                "fwd-comb-key",
                MessageForwardRequest {
                    destination: "dest_peer".into(),
                    message_ids: vec![text_id, loc_id, link_id, sticker_id],
                    source_thread_id: Some("src_peer".into()),
                    mode: MessageForwardMode::Combine,
                    title: Some("Trip Notes".into()),
                    note: Some("Summary above".into()),
                },
                false,
            )
            .await
            .unwrap();
        let settled_comb = tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                let op = store.operation("one", &comb_op.id).unwrap();
                if matches!(
                    op.state.as_str(),
                    "succeeded" | "failed" | "needs_review" | "cancelled"
                ) {
                    break op;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            settled_comb.state, "succeeded",
            "comb op: {:?}",
            settled_comb
        );
        assert_eq!(settled_comb.result["items"].as_array().unwrap().len(), 2);
        assert_eq!(settled_comb.result["items"][0]["kind"], "combined_record");
        assert_eq!(settled_comb.result["items"][1]["kind"], "note");

        let sent = upstream.sent.lock().unwrap();
        assert_eq!(sent.len(), 7);
        assert_eq!(sent[0].1, 1);
        assert_eq!(sent[1].1, 48);
        assert_eq!(sent[2].1, (5 << 8) | 49);
        assert_eq!(sent[3].1, 42);
        assert_eq!(sent[4].1, 1);
        assert_eq!(sent[4].2, "Take a look");
        assert_eq!(sent[5].1, (19 << 8) | 49);
        assert!(sent[5].2.contains("<title>Trip Notes</title>"));
        assert!(sent[5].2.contains("&lt;datalist count=&quot;4&quot;&gt;"));
        assert!(store
            .runtime("one", &format!("forward-projection:{}:0", sep_op.id))
            .unwrap()
            .is_some());
        assert_eq!(sent[6].1, 1);
        assert_eq!(sent[6].2, "Summary above");
    }
    #[test]
    fn auth_fallback_requires_a_whole_rejection_from_a_known_protocol_boundary() {
        use wechat_protocol::{Service, ServiceRejected};
        let rejected = |service, code| anyhow::Error::new(ServiceRejected::new(service, code));
        for service in [
            Service::NativeEnvelope,
            Service::Heartbeat,
            Service::Contact,
            Service::AutomaticAuthentication,
        ] {
            assert!(auth_rejected(
                &rejected(service, -13).context("operation failed")
            ));
            for code in [-130, -1317, 13] {
                assert!(!auth_rejected(&rejected(service, code)));
            }
        }
        for service in [Service::CdnBootstrap, Service::Room, Service::LoginPoll] {
            assert!(!auth_rejected(&rejected(service, -13)));
        }
        for message in [
            // Text alone never counts: only the typed rejection does.
            "Heartbeat returned -13",
            "network failed -13",
            "checksum -13",
            "profile /private/-13",
            "auth_required",
        ] {
            assert!(!auth_rejected(&anyhow::anyhow!(message.to_owned())));
        }
    }
    #[test]
    fn protected_credentials_survive_restart_without_plaintext_or_token_coupling() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("data");
        let store = Arc::new(Store::open(&root).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        core.restore_credentials("one", &serde_json::to_vec(&state()).unwrap())
            .unwrap();
        let raw = store.runtime("one", "account-state").unwrap().unwrap();
        assert!(!raw.windows(14).any(|v| v == b"synthetic_self"));
        assert_eq!(core.account_state("one").unwrap().uin, 1);
        drop(core);
        drop(store);
        let store = Arc::new(Store::open_existing(&root).unwrap());
        let core = Core::new(store.clone(), None).unwrap();
        assert_eq!(core.account_state("one").unwrap().uin, 1);
        let key = root.join("storage-key");
        let saved = std::fs::read(&key).unwrap();
        std::fs::remove_file(&key).unwrap();
        drop(core);
        assert!(Core::new(store, None).is_err());
        assert!(!key.exists());
        assert_eq!(saved.len(), 32);
    }
    #[test]
    fn disabled_auto_connect_reports_disconnected_until_explicitly_validated() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("data");
        let store = Arc::new(Store::open(&root).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        core.restore_credentials("one", &serde_json::to_vec(&state()).unwrap())
            .unwrap();
        store.put_runtime("one", "desired", b"connected").unwrap();
        store.put_runtime("one", "auto-connect", b"0").unwrap();
        assert_eq!(
            core.account_status("one").unwrap()["connection"],
            "disconnected"
        );
        store
            .mark_validated_if_active("one", &core.ownership_generation)
            .unwrap();
        core.install_login_state("one", &state(), None).unwrap();
        assert_eq!(core.account_status("one").unwrap()["connection"], "online");
        drop(core);
        drop(store);
        let store = Arc::new(Store::open_existing(&root).unwrap());
        let core = Core::new(store.clone(), None).unwrap();
        let status = core.account_status("one").unwrap();
        assert_eq!(status["authenticated"], false);
        assert_eq!(status["connection"], "disconnected");
        store.put_runtime("one", "auto-connect", b"1").unwrap();
        assert_eq!(
            core.account_status("one").unwrap()["connection"],
            "reconnecting"
        );
    }
    #[test]
    fn logout_fences_active_credentials_and_identity_cannot_be_replaced() {
        let t = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&t.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store, None).unwrap();
        let mut state = state();
        core.restore_credentials("one", &serde_json::to_vec(&state).unwrap())
            .unwrap();
        core.logout_local("one").unwrap();
        assert!(core.account_state("one").is_err());
        assert!(core.state_unfenced("one").is_ok());
        state.uin = 2;
        assert!(core
            .restore_credentials("one", &serde_json::to_vec(&state).unwrap())
            .is_err());
    }
    #[tokio::test]
    async fn existing_profile_identity_precedes_login_and_survives_restart() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("data");
        let store = Arc::new(Store::open(&root).unwrap());
        let account = store.create_account("one").unwrap();
        let format_key = [9; 16];
        let pair = wechat_profile::create_mmkv_v4(&format_key, [3; 16], 4096).unwrap();
        let accepted = state();
        let pair = wechat_profile::stage_mmkv_values(
            pair.data(),
            pair.metadata(),
            &format_key,
            &[
                (
                    "mmkv_key_user_name".into(),
                    Some(
                        wechat_profile::mmkv_string_value(accepted.own_username.as_bytes())
                            .unwrap()
                            .to_vec(),
                    ),
                ),
                ("mmkv_key_latest_login_uin".into(), Some(vec![1])),
                (
                    "key_wechat_device_id".into(),
                    Some(
                        wechat_profile::mmkv_string_value(&accepted.device.device_id)
                            .unwrap()
                            .to_vec(),
                    ),
                ),
            ],
        )
        .unwrap();
        let mmkv = account.profile_path.join("identity");
        std::fs::write(&mmkv, pair.data()).unwrap();
        std::fs::write(mmkv.with_extension("crc"), pair.metadata()).unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        // No account state exists yet. A populated, unidentified profile must
        // fail at admission without issuing a network request or operation.
        assert!(core
            .login("one", LoginRequest::default())
            .await
            .unwrap_err()
            .to_string()
            .contains("profile_identity_unavailable"));
        core.bind_profile_identity("one", &mmkv, &format_key)
            .unwrap();
        let mut wrong = accepted.clone();
        wrong.uin = 2;
        assert!(core
            .install_login_state("one", &wrong, None)
            .unwrap_err()
            .to_string()
            .contains("account_identity_mismatch"));
        assert!(store.runtime("one", "account-state").unwrap().is_none());
        wrong = accepted.clone();
        wrong.own_username = "another_account".into();
        assert!(core.install_login_state("one", &wrong, None).is_err());
        wrong = accepted.clone();
        wrong.device.device_id[1] ^= 1;
        assert!(core
            .install_login_state("one", &wrong, None)
            .unwrap_err()
            .to_string()
            .contains("account_device_mismatch"));
        core.install_login_state("one", &accepted, None).unwrap();
        drop(core);
        drop(store);
        let store = Arc::new(Store::open_existing(&root).unwrap());
        let core = Core::new(store, None).unwrap();
        assert_eq!(core.account_state("one").unwrap().uin, 1);
        assert!(core.save_state("one", &wrong).is_err());
    }
    #[tokio::test]
    #[expect(clippy::too_many_lines)]
    async fn durable_batch_projects_before_event_and_exact_read_cas_preserves_other_state() {
        use wechat_protocol::{
            protobuf as p,
            wire::{SyncBatch, SyncCommand},
        };
        let t = tempfile::tempdir().unwrap();
        let profile = t
            .path()
            .join(wechat_profile::official_account_directory("synthetic_self", 1).unwrap());
        let (_, initial_keys, _) =
            wechat_profile::initialize_profile(&profile, b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
                .unwrap();
        let storage = profile.join("db_storage");
        let create = |relative: &str, sql: &str| {
            let db = rusqlite::Connection::open(storage.join(relative)).unwrap();
            db.execute_batch(
                "PRAGMA key='aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa';PRAGMA cipher_compatibility=4;",
            )
            .unwrap();
            db.execute_batch(sql).unwrap();
        };
        create("contact/contact.db","INSERT INTO name2id(username)VALUES('peer'),('synthetic_self');INSERT INTO contact(id,username,nick_name,remark,alias,local_type)VALUES(1,'peer','Peer','','',1),(2,'synthetic_self','Self','','',1);");
        create("session/session.db","INSERT INTO Name2Id VALUES('peer');INSERT INTO SessionTable VALUES('peer',1,0,0,0,0,0,'Before','Keep draft',7,100,100,99,0,1,0,'','',0);");
        create(
            "message/message_0.db",
            "INSERT INTO Name2Id VALUES('synthetic_self',1),('peer',1);",
        );
        let store = Arc::new(Store::open(&t.path().join("data")).unwrap());
        store.attach("one", &profile, true).unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        let mut plain = vec![0];
        let frame = |bytes: &[u8]| {
            assert!(bytes.len() < 128);
            [vec![bytes.len() as u8], bytes.to_vec()].concat()
        };
        for (key, value) in [
            ("mmkv_key_user_name", frame(b"synthetic_self")),
            ("mmkv_key_latest_login_uin", vec![1]),
            ("key_wechat_device_id", frame(&state().device.device_id)),
        ] {
            plain.extend(frame(key.as_bytes()));
            plain.extend(frame(&value));
        }
        let encrypted = openssl::symm::encrypt(
            openssl::symm::Cipher::aes_128_cfb128(),
            &[9; 16],
            Some(&[3; 16]),
            &plain,
        )
        .unwrap();
        let mut metadata = vec![0; 112];
        metadata[..4].copy_from_slice(&crc32fast::hash(&encrypted).to_le_bytes());
        metadata[4..8].copy_from_slice(&4u32.to_le_bytes());
        metadata[12..28].copy_from_slice(&[3; 16]);
        metadata[28..32].copy_from_slice(&(encrypted.len() as u32).to_le_bytes());
        let mmkv = profile.join("identity");
        std::fs::write(&mmkv, [vec![0; 4], encrypted].concat()).unwrap();
        std::fs::write(profile.join("identity.crc"), metadata).unwrap();
        core.bind_profile_identity("one", &mmkv, &[9; 16]).unwrap();
        core.restore_credentials("one", &serde_json::to_vec(&state()).unwrap())
            .unwrap();
        let keys = initial_keys;
        let keys_path = store.root.join("test-keys.json");
        keys.write_new(&keys_path).unwrap();
        store.set_keys_file("one", &keys_path).unwrap();
        let payload = p::message(&[
            p::uint(1, 1),
            p::bytes(2, &p::bytes(1, b"peer")),
            p::bytes(3, &p::bytes(1, b"synthetic_self")),
            p::uint(4, 1),
            p::bytes(5, &p::bytes(1, b"Synthetic committed text")),
            p::uint(6, 0),
            p::uint(7, 0),
            p::bytes(8, &p::buffer(&[])),
            p::uint(9, 101),
            p::bytes(10, b"<msgsource/>"),
            p::uint(12, u64::MAX - 5),
            p::uint(13, 12),
        ])
        .unwrap();
        let batch = SyncBatch {
            code: 0,
            flags: 0,
            cursor: p::uint(1, 0),
            commands: vec![SyncCommand { id: 5, payload }],
            continuation: false,
        };
        let raw = serde_json::to_vec(&batch).unwrap();
        store
            .stage_sync(
                "one",
                "synthetic-batch",
                &core
                    .vault
                    .seal("one", "apply:synthetic-batch", &raw)
                    .unwrap(),
                &core
                    .vault
                    .seal("one", "received-cursor", &batch.cursor)
                    .unwrap(),
            )
            .unwrap();
        assert_eq!(
            core.recover_projection("one").unwrap()["pendingCommands"],
            1
        );
        assert!(!store
            .events("one", 0, 100)
            .unwrap()
            .iter()
            .any(|e| e.kind == "message.committed"));
        assert!(core
            .enable_profile_writes("one", "wrong", &mmkv, &[9; 16])
            .is_err());
        assert!(core
            .enable_profile_writes("one", "synthetic_self", &mmkv, &[8; 16])
            .is_err());
        core.enable_profile_writes("one", "synthetic_self", &mmkv, &[9; 16])
            .unwrap();
        let mut verified = state();
        verified.database_password = b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_vec();
        core.save_state("one", &verified).unwrap();
        let mut wrong_password = verified.clone();
        wrong_password.database_password = vec![8; 32];
        assert!(core
            .save_state("one", &wrong_password)
            .unwrap_err()
            .to_string()
            .contains("account_database_password_mismatch"));
        assert_eq!(
            core.account_state("one").unwrap().database_password,
            verified.database_password
        );
        assert_eq!(
            core.recover_projection("one").unwrap()["projectedCommands"],
            1
        );
        assert!(store.pending_sync("one").unwrap().is_empty());
        let messages = core.messages("one", "peer", None, None).unwrap();
        let id = messages["items"][0]["id"].as_str().unwrap().to_string();
        assert_eq!(
            core.message("one", &id).unwrap()["serverId"],
            (u64::MAX - 5).to_string()
        );
        assert_eq!(
            store
                .events("one", 0, 100)
                .unwrap()
                .iter()
                .filter(|e| e.kind == "message.committed")
                .count(),
            1
        );
        let threads = core.threads("one", &Default::default()).unwrap();
        let version = threads["items"][0]["readStateVersion"].as_str().unwrap();
        assert!(core
            .mark_read_set("one", "peer", vec![id.clone()], "stale")
            .await
            .is_err());
        let read = core
            .mark_read_set("one", "peer", vec![id.clone()], version)
            .await
            .unwrap();
        assert_eq!(read["projection"]["removedUnreadRows"], 1);
        assert_eq!(
            core.threads("one", &Default::default()).unwrap()["items"][0]["unreadCount"],
            0
        );
        assert!(core
            .mark_read_set("one", "peer", vec![id], version)
            .await
            .is_err());
        assert_eq!(
            core.recover_projection("one").unwrap()["projectedCommands"],
            0
        );
        // Human mark-through follows frozen local order and leaves newer gaps.
        let mut later = Vec::new();
        for i in 2..=4u64 {
            let mut fields = p::decode(&batch.commands[0].payload).unwrap();
            for field in &mut fields {
                if field.number == 12 {
                    field.value = p::Value::Varint(1000 + i);
                }
                if field.number == 9 {
                    field.value = p::Value::Varint(101 + i);
                }
                if field.number == 13 {
                    field.value = p::Value::Varint(12 + i);
                }
            }
            let parts = fields
                .into_iter()
                .map(|field| match field.value {
                    p::Value::Varint(value) => p::uint(field.number, value),
                    p::Value::Bytes(value) => p::bytes(field.number, &value),
                    _ => panic!("unexpected synthetic field"),
                })
                .collect::<Vec<_>>();
            later.push(SyncCommand {
                id: 5,
                payload: p::message(&parts).unwrap(),
            });
        }
        let later = SyncBatch {
            commands: later,
            ..batch.clone()
        };
        store
            .stage_sync(
                "one",
                "later-messages",
                &core
                    .vault
                    .seal(
                        "one",
                        "apply:later-messages",
                        &serde_json::to_vec(&later).unwrap(),
                    )
                    .unwrap(),
                &core
                    .vault
                    .seal("one", "received-cursor", &later.cursor)
                    .unwrap(),
            )
            .unwrap();
        assert_eq!(
            core.recover_projection("one").unwrap()["projectedCommands"],
            3
        );
        let all = core.messages("one", "peer", None, None).unwrap();
        let ids = all["items"]
            .as_array()
            .unwrap()
            .iter()
            .take(3)
            .map(|m| m["id"].as_str().unwrap().to_string())
            .collect::<Vec<_>>();
        assert_eq!(all["items"][0]["serverId"], "1004");
        let current = core.threads("one", &Default::default()).unwrap();
        core.mark_read_set(
            "one",
            "peer",
            vec![ids[0].clone()],
            current["items"][0]["readStateVersion"].as_str().unwrap(),
        )
        .await
        .unwrap();
        let current = core.threads("one", &Default::default()).unwrap();
        let through = core
            .mark_through(
                "one",
                "peer",
                &ids[2],
                current["items"][0]["readStateVersion"].as_str().unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(through["projection"]["removedUnreadRows"], 1);
        assert_eq!(
            core.threads("one", &Default::default()).unwrap()["items"][0]["unreadCount"],
            1
        );
        // Crash after the official mutation but before sidecar completion. The
        // next owner replays the exact set and decrements no already-read rows.
        let current = core.threads("one", &Default::default()).unwrap();
        let intent = json!({"messageIds":[ids[1]],"expectedVersion":current["items"][0]["readStateVersion"]});
        store
            .begin_read(
                "one",
                "peer",
                &store.read_version("one", "peer").unwrap(),
                &intent,
            )
            .unwrap();
        let options = core
            .write_options("one", "synthetic-read-recovery")
            .unwrap();
        let (location, keys) = core.profile_location_keys("one").unwrap();
        wechat_profile::mark_read_messages(
            &location,
            &keys,
            "peer",
            &[crate::source_message_id(&ids[1]).unwrap()],
            &options,
        )
        .unwrap();
        drop(core);
        let core = Core::new(store.clone(), None).unwrap();
        assert_eq!(core.recover_read_projections("one").await.unwrap(), 1);
        assert!(store.pending_read_intents("one").unwrap().is_empty());
        assert_eq!(
            core.threads("one", &Default::default()).unwrap()["items"][0]["unreadCount"],
            0
        );
        // Logout closes the network session, not ownership of the local history.
        core.logout_local("one").unwrap();
        assert!(core.account_state("one").is_err());
        assert_eq!(
            core.messages("one", "peer", None, None).unwrap()["items"][0]["direction"],
            "incoming"
        );
        assert_eq!(
            core.profile_username("one").unwrap().as_deref(),
            Some("synthetic_self")
        );
        let latest = core.threads("one", &Default::default()).unwrap();
        let read = core
            .mark_through(
                "one",
                "peer",
                messages["items"][0]["id"].as_str().unwrap(),
                latest["items"][0]["readStateVersion"].as_str().unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(read["projection"]["removedUnreadRows"], 0);
        store.clear_runtime("one", "account-state").unwrap();
        assert_eq!(
            core.profile_username("one").unwrap().as_deref(),
            Some("synthetic_self")
        );
        assert_eq!(
            core.message("one", messages["items"][0]["id"].as_str().unwrap())
                .unwrap()["direction"],
            "incoming"
        );
    }
    #[tokio::test]
    #[expect(clippy::too_many_lines)]
    async fn all_mentions_require_current_owner_or_admin_and_recheck_before_submission() {
        use wechat_profile::{GroupProjection, NativeRosterPatch, RawFields, SqlValue};
        struct NoSend;
        impl crate::upstream::Upstream for NoSend {
            fn kind(&self) -> crate::upstream::UpstreamKind {
                crate::upstream::UpstreamKind::Native
            }
            fn send_text_with_source(
                &self,
                _: &mut AccountState,
                _: &str,
                _: &str,
                _: u32,
                _: u32,
                _: &str,
            ) -> Result<wechat_protocol::wire::TextSendResult> {
                panic!("permission rejection must not submit a message")
            }
        }
        let (_temp, mut core) = super::groups::tests::fixture();
        Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared)
            .unwrap()
            .upstream = Arc::new(NoSend);
        super::groups::tests::make_group(&core);
        core.stopping.store(true, Ordering::SeqCst);
        core.store
            .put_runtime("one", "desired", b"connected")
            .unwrap();
        core.store
            .mark_validated_if_active("one", &core.ownership_generation)
            .unwrap();
        let (location, keys) = core.profile_location_keys("one").unwrap();
        let options = core.write_options("one", "all-mention-roles").unwrap();
        let set_owner = |owner: &str| {
            wechat_profile::apply_group_patch(
                &location,
                &keys,
                &GroupProjection {
                    username: "synthetic@chatroom".into(),
                    fields: RawFields::from([("owner".into(), SqlValue::Text(owner.into()))]),
                    detail_fields: None,
                    members: vec![],
                    complete_roster: false,
                },
                &options,
            )
            .unwrap();
        };
        let set_admins = |ids: Vec<String>| {
            wechat_profile::apply_native_roster_patch(
                &location,
                &keys,
                &NativeRosterPatch {
                    username: "synthetic@chatroom".into(),
                    members: vec![],
                    complete_roster: false,
                    administrator_ids: Some(ids),
                },
                &options,
            )
            .unwrap();
        };
        let request = crate::TextMentions {
            all: true,
            user_ids: vec![],
            positions: vec![],
        };
        set_owner("");
        set_admins(vec![]);
        assert_eq!(
            core.group_info("one", "synthetic@chatroom").unwrap()["canMentionAll"],
            Value::Null
        );
        assert_eq!(
            core.send_mentioned_text(
                "one",
                "unknown",
                "synthetic@chatroom",
                "bot test",
                request.clone()
            )
            .await
            .unwrap_err()
            .to_string(),
            "mention_all_permission_unavailable"
        );
        assert!(core.store.send_by_key("one", "unknown").is_err());
        set_owner("peer");
        assert_eq!(
            core.group_info("one", "synthetic@chatroom").unwrap()["canMentionAll"],
            false
        );
        assert_eq!(
            core.send_mentioned_text(
                "one",
                "member",
                "synthetic@chatroom",
                "bot test",
                request.clone()
            )
            .await
            .unwrap_err()
            .to_string(),
            "mention_all_forbidden"
        );
        assert!(core.store.send_by_key("one", "member").is_err());
        set_owner("synthetic_self");
        let owner = core
            .send_mentioned_text(
                "one",
                "owner",
                "synthetic@chatroom",
                "bot test",
                request.clone(),
            )
            .await
            .unwrap();
        // Accepted outcomes remain retrievable after a role change; a replay
        // must not reinterpret them or cause another network submission.
        assert!(core.store.claim_send("one", &owner.id).unwrap());
        core.store
            .update_send("one", &owner.id, "accepted", Some("777"), None)
            .unwrap();
        set_owner("peer");
        set_admins(vec!["synthetic_self".into()]);
        let info = core.group_info("one", "synthetic@chatroom").unwrap();
        assert_eq!(info["administratorIds"], json!(["synthetic_self"]));
        assert_eq!(info["canMentionAll"], true);
        let queued = core
            .send_mentioned_text(
                "one",
                "admin",
                "synthetic@chatroom",
                "bot test",
                request.clone(),
            )
            .await
            .unwrap();
        set_admins(vec![]);
        assert_eq!(
            core.send_mentioned_text(
                "one",
                "owner",
                "synthetic@chatroom",
                "bot test",
                request.clone()
            )
            .await
            .unwrap()
            .id,
            owner.id
        );
        assert_eq!(
            core.send_mentioned_text("one", "admin", "synthetic@chatroom", "bot test", request)
                .await
                .unwrap()
                .id,
            queued.id
        );
        core.stopping.store(false, Ordering::SeqCst);
        core.perform_send("one", &queued.id).await.unwrap();
        let failed = core.store.send("one", &queued.id).unwrap();
        assert_eq!(failed.state, "failed");
        assert_eq!(failed.error_code.as_deref(), Some("mention_all_forbidden"));
        assert_eq!(core.store.send("one", &owner.id).unwrap().state, "accepted");
    }
    #[tokio::test]
    #[expect(clippy::too_many_lines)]
    async fn queued_mentions_keep_frozen_wire_material_when_current_names_exceed_text_limits() {
        use wechat_profile::{ContactProjection, GroupProjection, RawFields, SqlValue};
        type Captured = Arc<Mutex<Vec<(String, String)>>>;
        struct Capture(Captured);
        impl crate::upstream::Upstream for Capture {
            fn kind(&self) -> crate::upstream::UpstreamKind {
                crate::upstream::UpstreamKind::Native
            }
            fn send_text_with_source(
                &self,
                _: &mut AccountState,
                _: &str,
                text: &str,
                _: u32,
                _: u32,
                source: &str,
            ) -> Result<wechat_protocol::wire::TextSendResult> {
                self.0.lock().unwrap().push((text.into(), source.into()));
                Ok(wechat_protocol::wire::TextSendResult {
                    accepted: true,
                    outer_code: 0,
                    item_code: Some(0),
                    server_message_id: Some("9001".into()),
                    returned_destination_matches: true,
                    returned_client_id_matches: true,
                })
            }
            fn send_quote(
                &self,
                _: &mut AccountState,
                _: &str,
                _: &str,
                _: u32,
                xml: &str,
                source: Option<&str>,
            ) -> Result<wechat_protocol::media_send::MediaSendResult> {
                self.0
                    .lock()
                    .unwrap()
                    .push((xml.into(), source.unwrap().into()));
                Ok(wechat_protocol::media_send::MediaSendResult {
                    status: wechat_protocol::media_send::SendStatus::ServerAccepted,
                    service_code: 0,
                    server_message_id: Some("9002".into()),
                    client_id_matches: Some(true),
                })
            }
        }
        let (_temp, mut core) = super::groups::tests::fixture();
        let captured: Captured = Arc::new(Mutex::new(vec![]));
        Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared)
            .unwrap()
            .upstream = Arc::new(Capture(captured.clone()));
        super::groups::tests::make_group(&core);
        core.stopping.store(true, Ordering::SeqCst);
        core.store
            .put_runtime("one", "desired", b"connected")
            .unwrap();
        core.store
            .mark_validated_if_active("one", &core.ownership_generation)
            .unwrap();
        let (location, keys) = core.profile_location_keys("one").unwrap();
        let options = core.write_options("one", "frozen-name-fixture").unwrap();
        wechat_profile::apply_group_patch(
            &location,
            &keys,
            &GroupProjection {
                username: "synthetic@chatroom".into(),
                fields: RawFields::new(),
                detail_fields: None,
                members: vec!["synthetic_self".into(), "peer".into()],
                complete_roster: false,
            },
            &options,
        )
        .unwrap();
        let rename = |name: &str| {
            wechat_profile::apply_contact_patch(
                &location,
                &keys,
                &ContactProjection {
                    username: "peer".into(),
                    fields: RawFields::from([("nick_name".into(), SqlValue::Text(name.into()))]),
                },
                &options,
            )
            .unwrap()
        };
        rename("A");
        let mentions = crate::TextMentions {
            user_ids: vec!["peer".into()],
            all: false,
            positions: vec![],
        };
        let long_text = "x".repeat(65_531);
        let text_send = core
            .send_mentioned_text(
                "one",
                "frozen-long-text",
                "synthetic@chatroom",
                &long_text,
                mentions.clone(),
            )
            .await
            .unwrap();
        let original = core
            .project_accepted_text(
                "one",
                "synthetic@chatroom",
                "Original",
                42,
                "8999",
                "frozen-quote-source",
            )
            .unwrap();
        let quote_send = core
            .send_quoted_text_with_mentions(
                "one",
                "frozen-quote",
                "synthetic@chatroom",
                "Reply",
                crate::QuoteSendReference {
                    message_id: crate::message_id(&original).unwrap(),
                    server_id: "8999".into(),
                },
                Some(mentions.clone()),
            )
            .await
            .unwrap();
        tokio::task::yield_now().await;
        rename(&"Long shared name".repeat(40));
        assert!(core
            .resolve_mentions(
                "one",
                "synthetic@chatroom",
                &long_text,
                mentions.clone(),
                "synthetic_self"
            )
            .is_err());
        core.stopping.store(false, Ordering::SeqCst);
        core.perform_send("one", &text_send.id).await.unwrap();
        core.perform_send("one", &quote_send.id).await.unwrap();
        assert_eq!(
            core.store.send("one", &text_send.id).unwrap().state,
            "accepted"
        );
        assert_eq!(
            core.store.send("one", &quote_send.id).unwrap().state,
            "accepted"
        );
        let sent = captured.lock().unwrap();
        assert_eq!(sent.len(), 2);
        let text = &sent
            .iter()
            .find(|(text, _)| !text.starts_with("<appmsg "))
            .unwrap()
            .0;
        let quote = &sent
            .iter()
            .find(|(text, _)| text.starts_with("<appmsg "))
            .unwrap()
            .0;
        assert_eq!(text.len(), 65_536);
        assert!(text == &format!("@A\u{2005}{long_text}"));
        assert!(quote.contains("<title>@A\u{2005}Reply</title>"));
        assert!(sent
            .iter()
            .all(|(_, source)| source.contains("<atuserlist>peer</atuserlist>")));
        assert!(sent
            .iter()
            .all(|(text, source)| !text.contains("Long shared name")
                && !source.contains("Long shared name")));
    }
    #[tokio::test]
    #[expect(clippy::too_many_lines)]
    async fn mentioned_text_and_quotes_freeze_names_replay_and_project_official_source() {
        use wechat_profile::{ContactProjection, GroupProjection, RawFields, SqlValue};
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        core.configure_profile_format_key(&[9; 16]).unwrap();
        let mut accepted = state();
        accepted.database_password = vec![7; 32];
        accepted.key_info = vec![8; 32];
        accepted.auto_auth_key = wechat_protocol::protobuf::message(&[
            wechat_protocol::protobuf::bytes(1, &wechat_protocol::protobuf::buffer(&[1; 16])),
            wechat_protocol::protobuf::bytes(2, &wechat_protocol::protobuf::buffer(&[2; 16])),
        ])
        .unwrap();
        core.install_login_state("one", &accepted, None).unwrap();
        core.ensure_managed_profile("one", &accepted).unwrap();
        store.put_runtime("one", "desired", b"connected").unwrap();
        store
            .mark_validated_if_active("one", &core.ownership_generation)
            .unwrap();
        core.stopping.store(true, Ordering::SeqCst);
        let (location, keys) = core.profile_location_keys("one").unwrap();
        let options = core.write_options("one", "mention-roster").unwrap();
        let contact = |name: &str| ContactProjection {
            username: "member_a".into(),
            fields: RawFields::from([
                ("nick_name".into(), SqlValue::Text(name.into())),
                (
                    "remark".into(),
                    SqlValue::Text("Private remark must stay private".into()),
                ),
            ]),
        };
        wechat_profile::apply_contact_patch(&location, &keys, &contact("Member A"), &options)
            .unwrap();
        for username in ["synthetic_self", "room@chatroom"] {
            wechat_profile::apply_contact_patch(
                &location,
                &keys,
                &ContactProjection {
                    username: username.into(),
                    fields: RawFields::new(),
                },
                &options,
            )
            .unwrap();
        }
        wechat_profile::apply_group_patch(
            &location,
            &keys,
            &GroupProjection {
                username: "room@chatroom".into(),
                fields: RawFields::new(),
                detail_fields: None,
                members: vec!["synthetic_self".into(), "member_a".into()],
                complete_roster: false,
            },
            &options,
        )
        .unwrap();
        let request = crate::TextMentions {
            user_ids: vec!["member_a".into()],
            all: false,
            positions: vec![],
        };
        let first = core
            .send_mentioned_text(
                "one",
                "mention-key",
                "room@chatroom",
                "hello",
                request.clone(),
            )
            .await
            .unwrap();
        let sealed = store.send_payload("one", &first.id).unwrap();
        assert!(!sealed.windows(8).any(|w| w == b"Member A"));
        let payload: SendPayload = serde_json::from_slice(
            &core
                .vault
                .open_record("one", "send-payload", &sealed)
                .unwrap(),
        )
        .unwrap();
        let resolved = payload.mentions.unwrap();
        assert_eq!(resolved.text, "@Member A\u{2005}hello");
        assert!(!resolved.text.contains("Private"));
        assert_eq!(
            core.group_member("one", "room@chatroom", "member_a")
                .unwrap()["member"]["mentionName"],
            "Member A"
        );
        assert_eq!(
            core.group_members("one", "room@chatroom", &Default::default())
                .unwrap()["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["username"] == "member_a")
                .unwrap()["mentionName"],
            "Member A"
        );
        let inline_text = "😀 @old\u{2005} + @again\u{2005}!";
        let inline_request = crate::TextMentions {
            user_ids: vec!["member_a".into()],
            all: false,
            positions: vec![
                crate::TextMentionPosition {
                    start: 3,
                    end: 8,
                    index: 0,
                },
                crate::TextMentionPosition {
                    start: 11,
                    end: 18,
                    index: 0,
                },
            ],
        };
        let inline_send = core
            .send_mentioned_text(
                "one",
                "inline-key",
                "room@chatroom",
                inline_text,
                inline_request.clone(),
            )
            .await
            .unwrap();
        let inline_sealed = store.send_payload("one", &inline_send.id).unwrap();
        let inline_payload: SendPayload = serde_json::from_slice(
            &core
                .vault
                .open_record("one", "send-payload", &inline_sealed)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            inline_payload.mentions.unwrap().text,
            "😀 @Member A\u{2005} + @Member A\u{2005}!"
        );
        wechat_profile::apply_contact_patch(&location, &keys, &contact("Changed name"), &options)
            .unwrap();
        assert_eq!(
            core.send_mentioned_text(
                "one",
                "inline-key",
                "room@chatroom",
                inline_text,
                inline_request.clone()
            )
            .await
            .unwrap()
            .id,
            inline_send.id
        );
        assert_eq!(
            store.send_payload("one", &inline_send.id).unwrap(),
            inline_sealed
        );
        let mut changed_positions = inline_request;
        changed_positions.positions.pop();
        assert!(core
            .send_mentioned_text(
                "one",
                "inline-key",
                "room@chatroom",
                inline_text,
                changed_positions
            )
            .await
            .unwrap_err()
            .to_string()
            .contains("idempotency_conflict"));
        assert_eq!(
            core.send_mentioned_text(
                "one",
                "mention-key",
                "room@chatroom",
                "hello",
                request.clone()
            )
            .await
            .unwrap()
            .id,
            first.id
        );
        assert_eq!(store.send_payload("one", &first.id).unwrap(), sealed);
        assert!(core
            .send_mentioned_text(
                "one",
                "mention-key",
                "room@chatroom",
                "changed",
                request.clone()
            )
            .await
            .unwrap_err()
            .to_string()
            .contains("idempotency_conflict"));
        assert!(core
            .send_text("one", "mention-key", "room@chatroom", "hello")
            .await
            .is_err());
        assert!(core
            .send_mentioned_text("one", "dm", "peer", "hello", request)
            .await
            .unwrap_err()
            .to_string()
            .contains("mentions_require_group"));
        assert!(core
            .send_mentioned_text(
                "one",
                "absent",
                "room@chatroom",
                "hello",
                crate::TextMentions {
                    user_ids: vec!["not_a_member".into()],
                    all: false,
                    positions: vec![],
                }
            )
            .await
            .unwrap_err()
            .to_string()
            .contains("mention_member_unavailable"));
        assert!(store.claim_send("one", &first.id).unwrap());
        store
            .update_send("one", &first.id, "accepted", Some("456"), None)
            .unwrap();
        core.project_message_send("one", &first.id).unwrap();
        core.project_message_send("one", &first.id).unwrap();
        let row = core
            .profile_reader("one")
            .unwrap()
            .messages_by_server_id("room@chatroom", "456", Some("synthetic_self"))
            .unwrap()
            .pop()
            .unwrap();
        assert_eq!(row.content.text.as_deref(), Some(resolved.text.as_str()));
        assert_eq!(row.source.text.as_deref(), Some(resolved.source.as_str()));
        assert_eq!(
            crate::mentions(row.source.text.as_deref(), Some("member_a"))["self"],
            true
        );
        assert_eq!(
            store
                .events("one", 0, 200)
                .unwrap()
                .iter()
                .filter(|e| e.kind == "message.committed")
                .count(),
            1
        );

        let old_source = "<msgsource><atuserlist>old_member</atuserlist></msgsource>";
        let original = core
            .project_accepted_text_source(
                "one",
                "room@chatroom",
                ("Old reference", old_source),
                44,
                "780",
                "combined-original",
            )
            .unwrap();
        let target = crate::QuoteSendReference {
            message_id: crate::message_id(&original).unwrap(),
            server_id: "780".into(),
        };
        let mentions = crate::TextMentions {
            user_ids: vec!["member_a".into()],
            all: false,
            positions: vec![],
        };
        let combined = core
            .send_quoted_text_with_mentions(
                "one",
                "combined-key",
                "room@chatroom",
                "Quoted hello",
                target.clone(),
                Some(mentions.clone()),
            )
            .await
            .unwrap();
        let sealed = store.send_payload("one", &combined.id).unwrap();
        let payload: SendPayload = serde_json::from_slice(
            &core
                .vault
                .open_record("one", "send-payload", &sealed)
                .unwrap(),
        )
        .unwrap();
        let resolved = payload.mentions.as_ref().unwrap();
        assert_eq!(resolved.text, "@Changed name\u{2005}Quoted hello");
        let xml = &payload.quote.as_ref().unwrap().xml;
        assert!(xml.contains("<title>@Changed name\u{2005}Quoted hello</title>"));
        assert!(xml.contains("old_member"));
        assert!(!xml.contains("member_a"));
        assert!(resolved.source.contains("member_a") && !resolved.source.contains("old_member"));
        wechat_profile::apply_contact_patch(
            &location,
            &keys,
            &contact("Newer shared name"),
            &options,
        )
        .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while Arc::strong_count(&core) > 1 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap();
        drop(core);
        let restarted = Core::new(store.clone(), None).unwrap();
        restarted.configure_profile_format_key(&[9; 16]).unwrap();
        restarted.stopping.store(true, Ordering::SeqCst);
        assert_eq!(
            restarted
                .send_quoted_text_with_mentions(
                    "one",
                    "combined-key",
                    "room@chatroom",
                    "Quoted hello",
                    target.clone(),
                    Some(mentions.clone())
                )
                .await
                .unwrap()
                .id,
            combined.id
        );
        assert_eq!(store.send_payload("one", &combined.id).unwrap(), sealed);
        assert!(restarted
            .send_quoted_text(
                "one",
                "combined-key",
                "room@chatroom",
                "Quoted hello",
                target.clone()
            )
            .await
            .unwrap_err()
            .to_string()
            .contains("idempotency_conflict"));
        assert!(restarted
            .send_mentioned_text(
                "one",
                "combined-key",
                "room@chatroom",
                "Quoted hello",
                mentions.clone()
            )
            .await
            .unwrap_err()
            .to_string()
            .contains("idempotency_conflict"));
        assert!(store.claim_send("one", &combined.id).unwrap());
        store
            .update_send("one", &combined.id, "accepted", Some("781"), None)
            .unwrap();
        restarted.project_message_send("one", &combined.id).unwrap();
        restarted.project_message_send("one", &combined.id).unwrap();
        let row = restarted
            .profile_reader("one")
            .unwrap()
            .messages_by_server_id("room@chatroom", "781", Some("synthetic_self"))
            .unwrap()
            .pop()
            .unwrap();
        assert_eq!(row.message_type, 49);
        assert_eq!(row.source.text.as_deref(), Some(resolved.source.as_str()));
        let normalized = restarted
            .message("one", &crate::message_id(&row.id).unwrap())
            .unwrap();
        assert_eq!(normalized["body"], resolved.text);
        assert_eq!(normalized["quote"]["serverId"], "780");
        assert_eq!(
            normalized["mentions"]["userIds"],
            serde_json::json!(["member_a"])
        );
        // Replays above need no current authentication. A new admission below
        // requires this restarted owner to have accepted synthetic credentials.
        restarted
            .install_login_state("one", &accepted, None)
            .unwrap();
        store
            .mark_validated_if_active("one", &restarted.ownership_generation)
            .unwrap();
        let queued = restarted
            .send_quoted_text_with_mentions(
                "one",
                "combined-roster-change",
                "room@chatroom",
                "Roster changed",
                target.clone(),
                Some(mentions.clone()),
            )
            .await
            .unwrap();
        tokio::task::yield_now().await;
        wechat_profile::apply_native_roster_patch(
            &location,
            &keys,
            &wechat_profile::NativeRosterPatch {
                username: "room@chatroom".into(),
                members: vec![wechat_profile::NativeMemberPatch {
                    username: "synthetic_self".into(),
                    display: wechat_profile::NativeFieldPatch::Keep,
                    flags: wechat_profile::NativeFieldPatch::Keep,
                    opaque: wechat_profile::NativeFieldPatch::Keep,
                }],
                complete_roster: true,
                administrator_ids: None,
            },
            &options,
        )
        .unwrap();
        restarted.stopping.store(false, Ordering::SeqCst);
        restarted.perform_send("one", &queued.id).await.unwrap();
        restarted.stopping.store(true, Ordering::SeqCst);
        assert_eq!(
            store.send("one", &queued.id).unwrap().error_code.as_deref(),
            Some("mention_member_unavailable")
        );
        restarted.logout_local("one").unwrap();
        assert_eq!(
            restarted
                .send_quoted_text_with_mentions(
                    "one",
                    "combined-key",
                    "room@chatroom",
                    "Quoted hello",
                    target,
                    Some(mentions)
                )
                .await
                .unwrap()
                .id,
            combined.id
        );
    }
    #[tokio::test]
    #[expect(clippy::too_many_lines)]
    async fn quote_intents_bind_source_identity_and_reuse_sealed_material_for_replay_and_projection(
    ) {
        use wechat_protocol::protobuf as p;
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        core.configure_profile_format_key(&[9; 16]).unwrap();
        let mut accepted = state();
        accepted.database_password = vec![7; 32];
        accepted.key_info = vec![8; 32];
        accepted.auto_auth_key = p::message(&[
            p::bytes(1, &p::buffer(&[1; 16])),
            p::bytes(2, &p::buffer(&[2; 16])),
        ])
        .unwrap();
        core.install_login_state("one", &accepted, None).unwrap();
        core.ensure_managed_profile("one", &accepted).unwrap();
        store.put_runtime("one", "desired", b"connected").unwrap();
        store
            .mark_validated_if_active("one", &core.ownership_generation)
            .unwrap();
        // All jobs stay offline; only synthetic local profiles are used.
        core.stopping.store(true, Ordering::SeqCst);
        let original = core
            .project_accepted_text(
                "one",
                "peer",
                "Original <private> & text",
                42,
                "18446744073709551610",
                "original-fixture",
            )
            .unwrap();
        let target = crate::QuoteSendReference {
            message_id: crate::message_id(&original).unwrap(),
            server_id: "18446744073709551610".into(),
        };
        let first = core
            .send_quoted_text("one", "quote-key", "peer", "Reply & <text>", target.clone())
            .await
            .unwrap();
        let sealed = store.send_payload("one", &first.id).unwrap();
        assert!(!sealed.windows(b"Original".len()).any(|w| w == b"Original"));
        let payload: SendPayload = serde_json::from_slice(
            &core
                .vault
                .open_record("one", "send-payload", &sealed)
                .unwrap(),
        )
        .unwrap();
        let quote = payload.quote.as_ref().unwrap();
        assert_eq!(quote.target, target);
        assert!(quote.xml.contains("18446744073709551610"));
        assert!(quote.xml.contains("Original &lt;private&gt; &amp; text"));
        assert!(quote
            .xml
            .contains("<fromusr>synthetic_self</fromusr><chatusr>synthetic_self</chatusr>"));
        let group_source = core
            .project_accepted_text(
                "one",
                "room@chatroom",
                "synthetic_self:\nLiteral own prefix",
                43,
                "780",
                "own-group-quote-source",
            )
            .unwrap();
        let group_target = crate::QuoteSendReference {
            message_id: crate::message_id(&group_source).unwrap(),
            server_id: "780".into(),
        };
        let group_quote = core
            .resolve_quote(
                "one",
                "room@chatroom",
                "Reply",
                &group_target,
                "synthetic_self",
            )
            .unwrap();
        assert!(group_quote
            .xml
            .contains("<fromusr>synthetic_self</fromusr><chatusr>synthetic_self</chatusr>"));
        assert!(group_quote
            .xml
            .contains("synthetic_self:\nLiteral own prefix"));

        assert_eq!(
            core.send_quoted_text("one", "quote-key", "peer", "Reply & <text>", target.clone())
                .await
                .unwrap()
                .id,
            first.id
        );
        assert!(core
            .send_quoted_text("one", "quote-key", "peer", "Changed reply", target.clone())
            .await
            .unwrap_err()
            .to_string()
            .contains("idempotency_conflict"));
        assert!(core
            .send_text("one", "quote-key", "peer", "Reply & <text>")
            .await
            .unwrap_err()
            .to_string()
            .contains("idempotency_conflict"));
        assert!(core
            .send_quoted_text("one", "different-thread", "other", "Reply", target.clone())
            .await
            .unwrap_err()
            .to_string()
            .contains("quote_target_mismatch"));
        let mut wrong = target.clone();
        wrong.server_id = "1".into();
        assert!(core
            .send_quoted_text("one", "wrong-server", "peer", "Reply", wrong)
            .await
            .unwrap_err()
            .to_string()
            .contains("quote_target_mismatch"));
        assert!(store.claim_send("one", &first.id).unwrap());
        store
            .update_send("one", &first.id, "accepted", Some("456"), None)
            .unwrap();
        core.project_message_send("one", &first.id).unwrap();
        let projected = store
            .send("one", &first.id)
            .unwrap()
            .local_message_id
            .unwrap();
        let message = core.message("one", &projected).unwrap();
        assert_eq!(message["appMessageType"], 57);
        assert_eq!(message["body"], "Reply & <text>");
        assert_eq!(message["quote"]["serverId"], target.server_id);
        assert_eq!(message["quote"]["state"], "embedded");
        core.project_message_send("one", &first.id).unwrap();
        assert_eq!(
            store
                .send("one", &first.id)
                .unwrap()
                .local_message_id
                .as_deref(),
            Some(projected.as_str())
        );
        assert_eq!(core.recover_text_projections("one").unwrap(), 0);
        let recall_source = core
            .project_accepted_text(
                "one",
                "peer",
                "Later recalled",
                43,
                "789",
                "recall-quote-fixture",
            )
            .unwrap();
        let recall_target = crate::QuoteSendReference {
            message_id: crate::message_id(&recall_source).unwrap(),
            server_id: "789".into(),
        };
        let canceled = core
            .send_quoted_text(
                "one",
                "canceled-quote",
                "peer",
                "Cancel this",
                recall_target.clone(),
            )
            .await
            .unwrap();
        store.cancel_send("one", &canceled.id).unwrap();
        let recalled = core
            .send_quoted_text(
                "one",
                "recalled-quote",
                "peer",
                "Do not send after recall",
                recall_target.clone(),
            )
            .await
            .unwrap();
        store
            .record_recall(
                "one",
                "peer",
                "789",
                Some(&recall_target.message_id),
                Some(43),
                Some(44),
                "synthetic",
            )
            .unwrap();
        assert!(core
            .send_quoted_text("one", "new-recalled-quote", "peer", "Reply", recall_target)
            .await
            .unwrap_err()
            .to_string()
            .contains("message_recalled"));
        core.stopping.store(false, Ordering::SeqCst);
        core.perform_send("one", &canceled.id).await.unwrap();
        core.perform_send("one", &recalled.id).await.unwrap();
        core.stopping.store(true, Ordering::SeqCst);
        assert_eq!(store.send("one", &canceled.id).unwrap().state, "cancelled");
        assert_eq!(
            store
                .send("one", &recalled.id)
                .unwrap()
                .error_code
                .as_deref(),
            Some("quote_target_unavailable")
        );
        let second = core
            .send_quoted_text(
                "one",
                "deleted-target",
                "peer",
                "Another reply",
                target.clone(),
            )
            .await
            .unwrap();
        tokio::task::yield_now().await;
        let (location, _) = core.profile_location_keys("one").unwrap();
        let db =
            rusqlite::Connection::open(location.root().join("db_storage").join(&original.database))
                .unwrap();
        assert_eq!(
            unsafe {
                rusqlite::ffi::sqlite3_key(
                    db.handle(),
                    accepted.database_password.as_ptr().cast(),
                    32,
                )
            },
            0
        );
        db.execute_batch("PRAGMA cipher_compatibility=4;").unwrap();
        db.execute(
            &format!("DELETE FROM {} WHERE local_id=?1", original.table),
            [&original.local_id],
        )
        .unwrap();
        drop(db);
        // Repeating an intent does not resolve or replace its original snapshot.
        assert_eq!(
            core.send_quoted_text(
                "one",
                "deleted-target",
                "peer",
                "Another reply",
                target.clone()
            )
            .await
            .unwrap()
            .id,
            second.id
        );
        core.stopping.store(false, Ordering::SeqCst);
        core.perform_send("one", &second.id).await.unwrap();
        core.stopping.store(true, Ordering::SeqCst);
        let failed = store.send("one", &second.id).unwrap();
        assert_eq!(failed.state, "failed");
        assert_eq!(
            failed.error_code.as_deref(),
            Some("quote_target_unavailable")
        );
        core.logout_local("one").unwrap();
        assert_eq!(
            core.send_quoted_text("one", "quote-key", "peer", "Reply & <text>", target)
                .await
                .unwrap()
                .id,
            first.id
        );
        // Existing encrypted text/share payloads remain readable.
        let legacy: SendPayload = serde_json::from_value(
            json!({"thread_id":"peer","text":"old","created_at":1,"client_id":2}),
        )
        .unwrap();
        assert!(legacy.quote.is_none());
    }
    #[test]
    fn qr_is_opaque_white_with_a_quiet_border() {
        use image::{ImageFormat, Rgba, RgbaImage};
        let source = RgbaImage::from_pixel(2, 2, Rgba([0, 0, 0, 255]));
        let mut bytes = std::io::Cursor::new(vec![]);
        source.write_to(&mut bytes, ImageFormat::Png).unwrap();
        let decoded = image::load_from_memory(&white_png(bytes.get_ref()).unwrap())
            .unwrap()
            .to_rgba8();
        assert_eq!((decoded.width(), decoded.height()), (18, 18));
        assert_eq!(decoded.get_pixel(0, 0), &Rgba([255, 255, 255, 255]));
        assert_eq!(decoded.get_pixel(8, 8), &Rgba([0, 0, 0, 255]));
    }
    #[test]
    fn accepted_fresh_login_initializes_bound_encrypted_profile_and_reopens() {
        use wechat_protocol::protobuf as p;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("data");
        let store = Arc::new(Store::open(&root).unwrap());
        store.create_account("fresh").unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        core.configure_profile_format_key(&[9; 16]).unwrap();
        let mut accepted = state();
        accepted.database_password = vec![7; 32];
        accepted.key_info = vec![8; 32];
        accepted.auto_auth_key = p::message(&[
            p::bytes(1, &p::buffer(&[1; 16])),
            p::bytes(2, &p::buffer(&[2; 16])),
        ])
        .unwrap();
        core.install_login_state("fresh", &accepted, None).unwrap();
        let created = core.ensure_managed_profile("fresh", &accepted).unwrap();
        assert_eq!(created["state"], "created");
        assert_eq!(created["databases"], 9);
        assert!(store
            .runtime("fresh", "profile-bootstrap")
            .unwrap()
            .is_none());
        assert!(core.profile_reader("fresh").is_ok());
        assert_eq!(core.account_state("fresh").unwrap().uin, 1);
        assert_eq!(
            core.ensure_managed_profile("fresh", &accepted).unwrap()["state"],
            "existing"
        );
        drop(core);
        drop(store);
        let store = Arc::new(Store::open_existing(&root).unwrap());
        let core = Core::new(store, None).unwrap();
        assert!(core.profile_reader("fresh").is_ok());
        assert_eq!(core.account_state("fresh").unwrap().uin, 1);
    }
    #[test]
    fn cancelling_login_clears_qr_image_immediately() {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        let core = Core::new(store.clone(), None).unwrap();
        let timestamp = now();
        let op = Operation {
            id: "login-cancel".into(),
            account_id: "one".into(),
            kind: "login".into(),
            state: "awaiting_scan".into(),
            result: json!({}),
            created_at: timestamp.clone(),
            updated_at: timestamp,
        };
        store.save_operation(&op).unwrap();
        let key = format!("qr:{}", op.id);
        let sealed = core.vault.seal("one", &key, b"synthetic-png").unwrap();
        store.put_runtime("one", &key, &sealed).unwrap();
        assert_eq!(core.qr("one", &op.id).unwrap(), b"synthetic-png");

        let cancelled = core.cancel_operation("one", &op.id).unwrap();
        assert_eq!(cancelled.state, "cancelled");
        assert!(store.runtime("one", &key).unwrap().is_none());
        assert!(core.qr("one", &op.id).is_err());
    }
    #[test]
    fn worker_tick_schedule_covers_push_heartbeat_and_early_wake_branches() {
        let t0 = Instant::now();
        // No deadline yet allows an initial polling heartbeat.
        assert!(poll_heartbeat_due(None, t0));

        // Polling heartbeat arms the next deadline and honors shorter retry delays.
        let (delay, deadline) = next_worker_tick_schedule(
            TickOutcome {
                push_connected: false,
                heartbeat_interval: Some(30),
                retry_delay: None,
            },
            None,
            t0,
        );
        assert_eq!(delay, 30);
        assert_eq!(deadline, Some(t0 + Duration::from_secs(30)));
        assert!(!poll_heartbeat_due(deadline, t0 + Duration::from_secs(10)));
        assert!(poll_heartbeat_due(deadline, t0 + Duration::from_secs(30)));

        let (delay, deadline_with_retry) = next_worker_tick_schedule(
            TickOutcome {
                push_connected: false,
                heartbeat_interval: Some(30),
                retry_delay: Some(10),
            },
            None,
            t0,
        );
        assert_eq!(delay, 10);
        assert_eq!(deadline_with_retry, Some(t0 + Duration::from_secs(30)));

        // Early wake before the deadline keeps the deadline and sleeps the smaller
        // of remaining heartbeat time or retry delay (without overshooting deadline).
        let (delay, kept) = next_worker_tick_schedule(
            TickOutcome {
                push_connected: false,
                heartbeat_interval: None,
                retry_delay: None,
            },
            deadline,
            t0 + Duration::from_secs(12),
        );
        assert_eq!(delay, 18);
        assert_eq!(kept, deadline);

        let (delay, kept) = next_worker_tick_schedule(
            TickOutcome {
                push_connected: false,
                heartbeat_interval: None,
                retry_delay: Some(5),
            },
            deadline,
            t0 + Duration::from_secs(12),
        );
        assert_eq!(delay, 5);
        assert_eq!(kept, deadline);

        let (delay, kept) = next_worker_tick_schedule(
            TickOutcome {
                push_connected: false,
                heartbeat_interval: None,
                retry_delay: Some(25),
            },
            deadline,
            t0 + Duration::from_secs(20),
        );
        assert_eq!(delay, 10);
        assert_eq!(kept, deadline);

        // Sub-second remaining time clamps to 1s so the loop never busy-spins, and
        // once elapsed the next tick is allowed to send a polling heartbeat again.
        let (delay, kept) = next_worker_tick_schedule(
            TickOutcome {
                push_connected: false,
                heartbeat_interval: None,
                retry_delay: None,
            },
            deadline,
            t0 + Duration::from_millis(29_500),
        );
        assert_eq!(delay, 1);
        assert_eq!(kept, deadline);
        assert!(poll_heartbeat_due(
            kept,
            t0 + Duration::from_millis(29_500) + Duration::from_secs(delay)
        ));

        // Early wake with no armed deadline falls back to 5s.
        let (delay, kept) = next_worker_tick_schedule(
            TickOutcome {
                push_connected: false,
                heartbeat_interval: None,
                retry_delay: None,
            },
            None,
            t0,
        );
        assert_eq!(delay, 5);
        assert_eq!(kept, None);

        // Push-connected ticks clear any polling deadline and clamp retry delay to 5s.
        let (delay, cleared) = next_worker_tick_schedule(
            TickOutcome {
                push_connected: true,
                heartbeat_interval: None,
                retry_delay: None,
            },
            deadline,
            t0 + Duration::from_secs(5),
        );
        assert_eq!(delay, 5);
        assert_eq!(cleared, None);

        let (delay, cleared) = next_worker_tick_schedule(
            TickOutcome {
                push_connected: true,
                heartbeat_interval: None,
                retry_delay: Some(2),
            },
            deadline,
            t0 + Duration::from_secs(5),
        );
        assert_eq!(delay, 2);
        assert_eq!(cleared, None);

        let (delay, cleared) = next_worker_tick_schedule(
            TickOutcome {
                push_connected: true,
                heartbeat_interval: None,
                retry_delay: Some(10),
            },
            deadline,
            t0 + Duration::from_secs(5),
        );
        assert_eq!(delay, 5);
        assert_eq!(cleared, None);
    }
}
