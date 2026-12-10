//! Synchronized store for active incoming-call OS notifications and host-side
//! foreground/background ringtone arbitration.
use crate::notification_sound::{ActiveCallAlert, CallAlertAudio, PostedCallNotification};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

/// Host-side audio mode for incoming call offers on one account.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CallAlertMode {
    /// WebView owns the incoming ringtone (window focused, notifications off, or OS handed off).
    #[default]
    App,
    /// Window is unfocused and the host is posting an OS call alert for `call_id`; hold WebAudio.
    Pending,
    /// OS notification owns background ringtone audio for `call_id`.
    Os,
    /// Window is unfocused and notification sound is off (or OS disabled alerts); stay silent.
    Silent,
}

/// Resolved per-account directive pushed to the WebView via `DesktopCallPacket::OsCallAlert`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct AccountCallAudioDirective {
    pub call_id: Option<String>,
    pub mode: CallAlertMode,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct AlertKey {
    account_id: String,
    alert_id: String,
}

fn direct_alert_id(call_id: &str) -> String {
    format!("direct:{call_id}")
}

fn conference_alert_id(invitation_id: &str) -> String {
    format!("conf:{invitation_id}")
}

struct PostedCallAlert {
    id: u64,
    alert: ActiveCallAlert,
    call_id: String,
    is_direct: bool,
    sounding: bool,
    os_silenced: bool,
    sound_timer: Option<tauri::async_runtime::JoinHandle<()>>,
}

impl PostedCallAlert {
    fn clear(self) {
        if let Some(timer) = self.sound_timer {
            timer.abort();
        }
        self.alert.clear();
    }
}

/// Immutable snapshot broadcast over `watch` whenever host focus, sound settings,
/// or active OS call alerts change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CallAudioPolicy {
    pub window_focused: bool,
    pub notification_sound_enabled: bool,
    directives: HashMap<String, AccountCallAudioDirective>,
}

impl Default for CallAudioPolicy {
    fn default() -> Self {
        Self {
            window_focused: true,
            notification_sound_enabled: true,
            directives: HashMap::new(),
        }
    }
}

impl CallAudioPolicy {
    pub(crate) fn directive_for(&self, account_id: &str) -> AccountCallAudioDirective {
        if self.window_focused {
            return AccountCallAudioDirective {
                call_id: None,
                mode: CallAlertMode::App,
            };
        }
        if !self.notification_sound_enabled {
            return AccountCallAudioDirective {
                call_id: None,
                mode: CallAlertMode::Silent,
            };
        }
        self.directives
            .get(account_id)
            .cloned()
            .unwrap_or(AccountCallAudioDirective {
                call_id: None,
                mode: CallAlertMode::App,
            })
    }
}

struct CallAlertInner {
    window_focused: bool,
    notifications_enabled: bool,
    notification_sound_enabled: bool,
    /// Accounts whose passive `/calls/socket` observer is currently connected.
    observers: HashSet<String>,
    /// Accounts whose per-account desktop notification preference is disabled.
    disabled_accounts: HashSet<String>,
    /// Offers currently awaiting `listen_calls` OS posting (eliminates T=0 ms double-ring race).
    pending_offers: HashMap<String, String>,
    /// Most recent offer per account that `listen_calls` explicitly handed off to WebAudio.
    handed_off_offers: HashMap<String, String>,
    alerts: HashMap<AlertKey, PostedCallAlert>,
}

/// Synchronized tracker for active OS incoming-call notifications and host-side
/// foreground/background ringtone arbitration.
#[derive(Clone)]
pub(crate) struct CallAlertStore {
    next_id: Arc<AtomicU64>,
    cancel: CancellationToken,
    inner: Arc<Mutex<CallAlertInner>>,
    policy_tx: watch::Sender<CallAudioPolicy>,
}

impl CallAlertStore {
    pub(crate) fn new(
        cancel: CancellationToken,
        notifications_enabled: bool,
        notification_sound_enabled: bool,
    ) -> Self {
        let initial = CallAudioPolicy {
            window_focused: true,
            notification_sound_enabled,
            directives: HashMap::new(),
        };
        let (policy_tx, _) = watch::channel(initial);
        Self {
            next_id: Arc::new(AtomicU64::new(0)),
            cancel,
            inner: Arc::new(Mutex::new(CallAlertInner {
                window_focused: true,
                notifications_enabled,
                notification_sound_enabled,
                observers: HashSet::new(),
                disabled_accounts: HashSet::new(),
                pending_offers: HashMap::new(),
                handed_off_offers: HashMap::new(),
                alerts: HashMap::new(),
            })),
            policy_tx,
        }
    }

    pub(crate) fn subscribe(&self) -> watch::Receiver<CallAudioPolicy> {
        self.policy_tx.subscribe()
    }

    #[cfg(test)]
    pub(crate) fn directive_for(&self, account_id: &str) -> AccountCallAudioDirective {
        self.policy_tx.borrow().directive_for(account_id)
    }

    /// Updates main-window focus synchronously and returns any active OS alerts to
    /// dismiss when focus is gained (clearing happens outside the lock).
    pub(crate) fn set_window_focused(&self, focused: bool) -> Vec<ActiveCallAlertToClear> {
        let mut guard = self.inner.lock().expect("call alert store poisoned");
        guard.window_focused = focused;
        let to_clear = if focused {
            guard.pending_offers.clear();
            let drained: Vec<(AlertKey, PostedCallAlert)> = guard.alerts.drain().collect();
            let mut to_clear = Vec::with_capacity(drained.len());
            for (key, entry) in drained {
                if entry.is_direct {
                    guard
                        .handed_off_offers
                        .insert(key.account_id, entry.call_id.clone());
                }
                to_clear.push(ActiveCallAlertToClear(entry));
            }
            to_clear
        } else {
            Vec::new()
        };
        publish_policy(&guard, &self.policy_tx);
        to_clear
    }

    /// Updates desktop notification/sound toggles synchronously and returns any active
    /// sounding alerts that must be silenced immediately.
    pub(crate) fn set_sound_settings(
        &self,
        notifications_enabled: bool,
        notification_sound_enabled: bool,
    ) -> Vec<ActiveCallAlertToClear> {
        let mut guard = self.inner.lock().expect("call alert store poisoned");
        guard.notifications_enabled = notifications_enabled;
        guard.notification_sound_enabled = notification_sound_enabled;
        let mut to_clear = Vec::new();
        if !notifications_enabled || !notification_sound_enabled {
            guard.pending_offers.clear();
            let keys: Vec<AlertKey> = guard
                .alerts
                .iter()
                .filter(|(_, entry)| !notifications_enabled || entry.sounding)
                .map(|(key, _)| key.clone())
                .collect();
            for key in keys {
                if let Some(entry) = guard.alerts.remove(&key) {
                    to_clear.push(ActiveCallAlertToClear(entry));
                }
            }
        }
        publish_policy(&guard, &self.policy_tx);
        to_clear
    }

    /// Records whether the passive `listen_calls` socket is connected for `account_id`.
    pub(crate) fn set_observer_ready(&self, account_id: &str, ready: bool) {
        let mut guard = self.inner.lock().expect("call alert store poisoned");
        if ready {
            guard.observers.insert(account_id.to_owned());
        } else {
            guard.observers.remove(account_id);
            guard.pending_offers.remove(account_id);
        }
        publish_policy(&guard, &self.policy_tx);
    }

    /// Updates per-account notification eligibility without conflating it with observer
    /// connectivity, returning any active alerts for that account when disabled.
    pub(crate) fn set_account_notifications(
        &self,
        account_id: &str,
        enabled: bool,
    ) -> Vec<ActiveCallAlertToClear> {
        let mut guard = self.inner.lock().expect("call alert store poisoned");
        let mut to_clear = Vec::new();
        if enabled {
            guard.disabled_accounts.remove(account_id);
        } else {
            guard.disabled_accounts.insert(account_id.to_owned());
            guard.pending_offers.remove(account_id);
            let keys: Vec<AlertKey> = guard
                .alerts
                .keys()
                .filter(|key| key.account_id == account_id)
                .cloned()
                .collect();
            for key in keys {
                if let Some(entry) = guard.alerts.remove(&key) {
                    to_clear.push(ActiveCallAlertToClear(entry));
                }
            }
        }
        publish_policy(&guard, &self.policy_tx);
        to_clear
    }

    /// Called synchronously by `AccountActor` right BEFORE forwarding `CallEvent::Offered`
    /// to the WebView so unfocused incoming offers enter `Pending` instead of racing
    /// with WebAudio at T=0 ms.
    pub(crate) fn prepare_incoming_offer(
        &self,
        account_id: &str,
        call_id: &str,
    ) -> AccountCallAudioDirective {
        let mut guard = self.inner.lock().expect("call alert store poisoned");
        if guard.window_focused {
            return AccountCallAudioDirective {
                call_id: None,
                mode: CallAlertMode::App,
            };
        }
        if !guard.notification_sound_enabled {
            return AccountCallAudioDirective {
                call_id: None,
                mode: CallAlertMode::Silent,
            };
        }
        let key = AlertKey {
            account_id: account_id.to_owned(),
            alert_id: direct_alert_id(call_id),
        };
        if let Some(existing) = guard.alerts.get(&key) {
            if existing.os_silenced {
                return AccountCallAudioDirective {
                    call_id: Some(call_id.to_owned()),
                    mode: CallAlertMode::Silent,
                };
            }
            if existing.sounding {
                return AccountCallAudioDirective {
                    call_id: Some(call_id.to_owned()),
                    mode: CallAlertMode::Os,
                };
            }
            return AccountCallAudioDirective {
                call_id: None,
                mode: CallAlertMode::App,
            };
        }
        if guard
            .handed_off_offers
            .get(account_id)
            .is_some_and(|id| id == call_id)
        {
            return AccountCallAudioDirective {
                call_id: None,
                mode: CallAlertMode::App,
            };
        }
        if guard.notifications_enabled
            && !guard.disabled_accounts.contains(account_id)
            && guard.observers.contains(account_id)
        {
            guard
                .pending_offers
                .insert(account_id.to_owned(), call_id.to_owned());
            publish_policy(&guard, &self.policy_tx);
            return AccountCallAudioDirective {
                call_id: Some(call_id.to_owned()),
                mode: CallAlertMode::Pending,
            };
        }
        AccountCallAudioDirective {
            call_id: None,
            mode: CallAlertMode::App,
        }
    }

    /// Releases a `Pending` hold if the passive observer stalled or failed to resolve.
    pub(crate) fn clear_pending_offer(&self, account_id: &str, call_id: &str) {
        let mut guard = self.inner.lock().expect("call alert store poisoned");
        if guard
            .pending_offers
            .get(account_id)
            .is_some_and(|pending| pending == call_id)
        {
            guard.pending_offers.remove(account_id);
            publish_policy(&guard, &self.policy_tx);
        }
    }

    /// Explicitly resolves a direct offer to in-app WebAudio (for example when per-account
    /// notifications are disabled, posting failed, or the Linux daemon lacks `"sound"`).
    pub(crate) fn mark_offer_handed_off(&self, account_id: &str, call_id: &str) {
        let mut guard = self.inner.lock().expect("call alert store poisoned");
        if guard
            .pending_offers
            .get(account_id)
            .is_some_and(|pending| pending == call_id)
        {
            guard.pending_offers.remove(account_id);
        }
        guard
            .handed_off_offers
            .insert(account_id.to_owned(), call_id.to_owned());
        publish_policy(&guard, &self.policy_tx);
    }

    /// Stores a posted direct or conference OS alert if the window is still unfocused
    /// and desktop/account settings still permit it; otherwise clears it immediately.
    ///
    /// Callers must sample `focused_before_lock` outside this method so no Tauri main-thread
    /// window query ever runs while `self.inner` is locked.
    pub(crate) fn store_alert(
        &self,
        account_id: String,
        call_id: String,
        is_direct: bool,
        posted: PostedCallNotification,
        focused_before_lock: bool,
    ) -> bool {
        let alert_id = if is_direct {
            direct_alert_id(&call_id)
        } else {
            conference_alert_id(&call_id)
        };
        let replaced = {
            let mut guard = self.inner.lock().expect("call alert store poisoned");
            if is_direct
                && guard
                    .pending_offers
                    .get(&account_id)
                    .is_some_and(|pending| pending == &call_id)
            {
                guard.pending_offers.remove(&account_id);
            }
            let sounding_disallowed = !guard.notification_sound_enabled
                && matches!(
                    posted.audio,
                    CallAlertAudio::OsOwned | CallAlertAudio::OsOneShot(_)
                );
            if focused_before_lock
                || guard.window_focused
                || !guard.notifications_enabled
                || guard.disabled_accounts.contains(&account_id)
                || sounding_disallowed
            {
                publish_policy(&guard, &self.policy_tx);
                drop(guard);
                posted.alert.clear();
                return false;
            }
            let id = self.next_id.fetch_add(1, Ordering::AcqRel) + 1;
            let key = AlertKey {
                account_id: account_id.clone(),
                alert_id,
            };
            let (sounding, os_silenced, sound_timer) = match posted.audio {
                CallAlertAudio::OsOwned => (true, false, None),
                CallAlertAudio::OsOneShot(duration) => {
                    let timer = if is_direct {
                        Some(self.spawn_oneshot_handoff_timer(
                            key.clone(),
                            id,
                            account_id.clone(),
                            call_id.clone(),
                            duration,
                        ))
                    } else {
                        None
                    };
                    (true, false, timer)
                }
                CallAlertAudio::Silent => (false, true, None),
                CallAlertAudio::HandOffToApp => {
                    if is_direct {
                        guard
                            .handed_off_offers
                            .insert(account_id.clone(), call_id.clone());
                    }
                    (false, false, None)
                }
            };
            let replaced = guard.alerts.insert(
                key,
                PostedCallAlert {
                    id,
                    alert: posted.alert,
                    call_id,
                    is_direct,
                    sounding,
                    os_silenced,
                    sound_timer,
                },
            );
            publish_policy(&guard, &self.policy_tx);
            replaced
        };
        if let Some(old) = replaced {
            old.clear();
        }
        true
    }

    fn spawn_oneshot_handoff_timer(
        &self,
        key: AlertKey,
        entry_id: u64,
        account_id: String,
        call_id: String,
        duration: Duration,
    ) -> tauri::async_runtime::JoinHandle<()> {
        let inner = self.inner.clone();
        let tx = self.policy_tx.clone();
        let cancel = self.cancel.clone();
        tauri::async_runtime::spawn(async move {
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = tokio::time::sleep(duration) => {}
            }
            let mut guard = inner.lock().expect("call alert store poisoned");
            if let Some(entry) = guard.alerts.get_mut(&key) {
                if entry.id == entry_id && entry.sounding {
                    entry.sounding = false;
                    entry.sound_timer = None;
                    guard.handed_off_offers.insert(account_id, call_id);
                    publish_policy(&guard, &tx);
                }
            }
        })
    }

    /// Clears direct incoming-call alerts for `account_id` belonging to earlier calls,
    /// preserving any `Pending` hold for `keep_call_id` while its OS alert is posting.
    pub(crate) fn clear_other_direct_alerts(&self, account_id: &str, keep_call_id: &str) {
        let removed: Vec<PostedCallAlert> = {
            let mut guard = self.inner.lock().expect("call alert store poisoned");
            let keys: Vec<AlertKey> = guard
                .alerts
                .iter()
                .filter(|(key, entry)| {
                    key.account_id == account_id && entry.is_direct && entry.call_id != keep_call_id
                })
                .map(|(key, _)| key.clone())
                .collect();
            let removed: Vec<_> = keys
                .into_iter()
                .filter_map(|key| guard.alerts.remove(&key))
                .collect();
            if !removed.is_empty() {
                publish_policy(&guard, &self.policy_tx);
            }
            removed
        };
        for entry in removed {
            entry.clear();
        }
    }

    /// Clears a single direct incoming-call alert (and its pending/handed-off state)
    /// without disturbing active conference invites or newer direct offers.
    pub(crate) fn clear_direct_alert(&self, account_id: &str, call_id: &str) {
        let removed = {
            let mut guard = self.inner.lock().expect("call alert store poisoned");
            let mut changed = false;
            if guard
                .pending_offers
                .get(account_id)
                .is_some_and(|pending| pending == call_id)
            {
                guard.pending_offers.remove(account_id);
                changed = true;
            }
            if guard
                .handed_off_offers
                .get(account_id)
                .is_some_and(|handed| handed == call_id)
            {
                guard.handed_off_offers.remove(account_id);
            }
            let key = AlertKey {
                account_id: account_id.to_owned(),
                alert_id: direct_alert_id(call_id),
            };
            let removed = guard.alerts.remove(&key);
            if removed.is_some() || changed {
                publish_policy(&guard, &self.policy_tx);
            }
            removed
        };
        if let Some(entry) = removed {
            entry.clear();
        }
    }

    /// Clears direct incoming-call alerts for one account (leaving conference invites intact).
    pub(crate) fn clear_direct_alerts(&self, account_id: &str) {
        let removed: Vec<PostedCallAlert> = {
            let mut guard = self.inner.lock().expect("call alert store poisoned");
            guard.pending_offers.remove(account_id);
            guard.handed_off_offers.remove(account_id);
            let keys: Vec<AlertKey> = guard
                .alerts
                .iter()
                .filter(|(key, entry)| key.account_id == account_id && entry.is_direct)
                .map(|(key, _)| key.clone())
                .collect();
            let removed = keys
                .into_iter()
                .filter_map(|key| guard.alerts.remove(&key))
                .collect();
            publish_policy(&guard, &self.policy_tx);
            removed
        };
        for entry in removed {
            entry.clear();
        }
    }

    /// Clears conference alerts whose invitation ID is no longer active.
    pub(crate) fn clear_stale_conferences(&self, account_id: &str, active_ids: &[&str]) {
        let removed: Vec<PostedCallAlert> = {
            let mut guard = self.inner.lock().expect("call alert store poisoned");
            let keys: Vec<AlertKey> = guard
                .alerts
                .iter()
                .filter(|(key, entry)| {
                    key.account_id == account_id
                        && !entry.is_direct
                        && !active_ids.iter().any(|id| *id == entry.call_id)
                })
                .map(|(key, _)| key.clone())
                .collect();
            let removed: Vec<_> = keys
                .into_iter()
                .filter_map(|key| guard.alerts.remove(&key))
                .collect();
            if !removed.is_empty() {
                publish_policy(&guard, &self.policy_tx);
            }
            removed
        };
        for entry in removed {
            entry.clear();
        }
    }

    /// Clears all direct and conference call alerts for one account.
    pub(crate) fn clear_account_alerts(&self, account_id: &str) {
        let removed: Vec<PostedCallAlert> = {
            let mut guard = self.inner.lock().expect("call alert store poisoned");
            guard.pending_offers.remove(account_id);
            guard.handed_off_offers.remove(account_id);
            let keys: Vec<AlertKey> = guard
                .alerts
                .keys()
                .filter(|key| key.account_id == account_id)
                .cloned()
                .collect();
            let removed = keys
                .into_iter()
                .filter_map(|key| guard.alerts.remove(&key))
                .collect();
            publish_policy(&guard, &self.policy_tx);
            removed
        };
        for entry in removed {
            entry.clear();
        }
    }

    /// Drains every active call alert across all accounts so the caller can dismiss
    /// them off the GUI main thread without changing `window_focused`.
    pub(crate) fn take_all_alerts(&self) -> Vec<ActiveCallAlertToClear> {
        let mut guard = self.inner.lock().expect("call alert store poisoned");
        guard.pending_offers.clear();
        guard.handed_off_offers.clear();
        let drained = guard
            .alerts
            .drain()
            .map(|(_, entry)| ActiveCallAlertToClear(entry))
            .collect();
        publish_policy(&guard, &self.policy_tx);
        drained
    }

    /// Clears every active call alert across all accounts.
    pub(crate) fn clear_all_alerts(&self) {
        for entry in self.take_all_alerts() {
            entry.clear();
        }
    }

    #[cfg(test)]
    pub(crate) fn store_test_os_alert(&self, account_id: &str, call_id: &str) {
        let _ = self.set_window_focused(false);
        assert!(self.store_alert(
            account_id.to_owned(),
            call_id.to_owned(),
            true,
            PostedCallNotification {
                alert: ActiveCallAlert::dummy_for_test(),
                audio: CallAlertAudio::OsOwned,
            },
            false,
        ));
    }

    #[cfg(test)]
    pub(crate) fn alert_count(&self, account_id: &str) -> usize {
        self.inner
            .lock()
            .expect("call alert store poisoned")
            .alerts
            .keys()
            .filter(|key| key.account_id == account_id)
            .count()
    }
}

/// Wrapper returned by synchronous store transitions so OS dismissal runs outside locks.
pub(crate) struct ActiveCallAlertToClear(PostedCallAlert);

impl ActiveCallAlertToClear {
    pub(crate) fn clear(self) {
        self.0.clear();
    }
}

fn publish_policy(inner: &CallAlertInner, tx: &watch::Sender<CallAudioPolicy>) {
    let mut best_alert: HashMap<String, (u64, AccountCallAudioDirective)> = HashMap::new();
    for (key, entry) in &inner.alerts {
        if !entry.is_direct {
            continue;
        }
        let directive = if entry.os_silenced {
            AccountCallAudioDirective {
                call_id: Some(entry.call_id.clone()),
                mode: CallAlertMode::Silent,
            }
        } else if entry.sounding {
            AccountCallAudioDirective {
                call_id: Some(entry.call_id.clone()),
                mode: CallAlertMode::Os,
            }
        } else {
            continue;
        };
        let replace = best_alert
            .get(&key.account_id)
            .is_none_or(|(best_id, _)| entry.id > *best_id);
        if replace {
            best_alert.insert(key.account_id.clone(), (entry.id, directive));
        }
    }
    let mut directives: HashMap<String, AccountCallAudioDirective> = best_alert
        .into_iter()
        .map(|(account_id, (_, directive))| (account_id, directive))
        .collect();
    // An active Pending hold for a newly arrived offer always overrides a stale older alert.
    for (account_id, call_id) in &inner.pending_offers {
        directives.insert(
            account_id.clone(),
            AccountCallAudioDirective {
                call_id: Some(call_id.clone()),
                mode: CallAlertMode::Pending,
            },
        );
    }
    let next = CallAudioPolicy {
        window_focused: inner.window_focused,
        notification_sound_enabled: inner.notification_sound_enabled,
        directives,
    };
    let _ = tx.send_if_modified(|current| {
        if *current == next {
            false
        } else {
            *current = next;
            true
        }
    });
}
