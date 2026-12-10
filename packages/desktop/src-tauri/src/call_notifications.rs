//! Incoming direct and conference call OS notification lifecycle and cross-platform
//! background decline. State tracking lives in `call_alert_store.rs`.
#[path = "call_alert_store.rs"]
mod store;

pub(crate) use store::{AccountCallAudioDirective, CallAlertMode, CallAlertStore, CallAudioPolicy};

use crate::{
    notification_sound::CallAlertKind,
    notifications::{api, cached_thread_info, connected, is_window_focused, Target},
    Active, Desktop,
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{collections::VecDeque, sync::Arc, time::Duration};
use tauri::{Emitter, Manager};
use wechat_call_contracts::call_types::{
    CallCapabilities, CallConferenceInvitation, CallEvent, CallOffer, CallPendingOffer, CallState,
    CallType,
};

const NO_CAPABILITY_INITIAL_BACKOFF: Duration = Duration::from_secs(15);
const NO_CAPABILITY_MAX_BACKOFF: Duration = Duration::from_secs(60);
/// Cap caller-name lookup for incoming calls so OS banners and audio resolution
/// never stall behind a slow hub response.
const CALLER_NAME_LOOKUP_TIMEOUT: Duration = Duration::from_millis(250);

/// Payload delivered to the WebView when the user activates an incoming-call OS alert.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CallActionTarget {
    pub connection_id: String,
    pub server_id: String,
    pub account_id: String,
    pub peer_id: String,
    pub call_id: String,
    pub revision: u32,
    pub call_type: String,
    pub action: String,
}

pub(crate) fn should_post_call_alert(account_enabled: bool, window_focused: bool) -> bool {
    account_enabled && !window_focused
}

pub(crate) fn has_any_call_capability(caps: &CallCapabilities) -> bool {
    caps.direct_audio
        || caps.direct_video
        || caps.conference_create
        || caps.conference_join
        || caps.conference_invite
        || caps.conference_video
}

pub(crate) fn call_observer_reject_backoff(status: u16) -> Duration {
    match status {
        401 | 403 => Duration::from_secs(30),
        404 | 501 => Duration::from_secs(60),
        _ => Duration::from_secs(5),
    }
}

pub(crate) fn next_no_capability_backoff(current: Duration) -> Duration {
    current.saturating_mul(2).min(NO_CAPABILITY_MAX_BACKOFF)
}

#[derive(Default)]
pub(crate) struct ConferenceTracker {
    seen: VecDeque<String>,
}

impl ConferenceTracker {
    pub(crate) fn seed(&mut self, invitations: &[CallConferenceInvitation]) {
        for inv in invitations {
            let key = format!("{}:{}", inv.invitation_id, inv.revision);
            if !self.seen.iter().any(|item| item == &key) {
                self.seen.push_back(key);
                if self.seen.len() > 128 {
                    self.seen.pop_front();
                }
            }
        }
    }

    pub(crate) fn take_fresh<'a>(
        &mut self,
        invitations: &'a [CallConferenceInvitation],
    ) -> Vec<&'a CallConferenceInvitation> {
        let mut fresh = Vec::new();
        for inv in invitations {
            let key = format!("{}:{}", inv.invitation_id, inv.revision);
            if !self.seen.iter().any(|item| item == &key) {
                self.seen.push_back(key);
                if self.seen.len() > 128 {
                    self.seen.pop_front();
                }
                fresh.push(inv);
            }
        }
        fresh
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct IncomingCallSummary {
    call_id: String,
    revision: u32,
    call_type: CallType,
    caller_id: String,
}

impl From<&CallOffer> for IncomingCallSummary {
    fn from(offer: &CallOffer) -> Self {
        Self {
            call_id: offer.call_id.clone(),
            revision: offer.revision,
            call_type: offer.call_type,
            caller_id: offer.caller_id.clone(),
        }
    }
}

impl From<&CallPendingOffer> for IncomingCallSummary {
    fn from(offer: &CallPendingOffer) -> Self {
        Self {
            call_id: offer.call_id.clone(),
            revision: offer.revision,
            call_type: offer.call_type,
            caller_id: offer.caller_id.clone(),
        }
    }
}

struct CallObserverCtx<'a> {
    app: &'a tauri::AppHandle,
    active: &'a Arc<Active>,
    account: &'a str,
    server_id: &'a str,
}

struct ObserverReadyGuard {
    store: CallAlertStore,
    account: String,
}

impl Drop for ObserverReadyGuard {
    fn drop(&mut self) {
        self.store.set_observer_ready(&self.account, false);
    }
}

async fn fast_caller_name(active: &Active, account: &str, thread_id: &str) -> Option<String> {
    if thread_id.is_empty() {
        return None;
    }
    let url = api(active, &["v1", "accounts", account, "threads", thread_id]).ok()?;
    let thread = tokio::time::timeout(
        CALLER_NAME_LOOKUP_TIMEOUT,
        crate::notifications::get_json(active, url),
    )
    .await
    .ok()?
    .ok()?;
    thread["displayName"]
        .as_str()
        .map(|name| {
            name.split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .filter(|c| !c.is_control())
                .take(100)
                .collect::<String>()
        })
        .filter(|name| !name.is_empty())
}

async fn handle_direct_offer(
    offer: IncomingCallSummary,
    posted: &Option<String>,
    ctx: &CallObserverCtx<'_>,
) -> bool {
    if posted.as_deref() == Some(offer.call_id.as_str()) {
        return true;
    }
    let desktop = ctx.app.state::<Desktop>();
    let (enabled, sound_enabled) = {
        let inner = desktop.inner.lock().await;
        let same_active = inner
            .active
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(ctx.active, current));
        (
            same_active && inner.config.notifications_for(ctx.server_id, ctx.account),
            inner.config.notification_sound_enabled,
        )
    };
    if !should_post_call_alert(enabled, is_window_focused(ctx.app)) {
        desktop
            .notifications
            .call_alerts
            .mark_offer_handed_off(ctx.account, &offer.call_id);
        return false;
    }
    let caller = fast_caller_name(ctx.active, ctx.account, &offer.caller_id)
        .await
        .unwrap_or_else(|| {
            if offer.caller_id.is_empty() {
                crate::i18n::text("callCallerFallback")
            } else {
                offer.caller_id.clone()
            }
        });
    if is_window_focused(ctx.app) {
        desktop
            .notifications
            .call_alerts
            .mark_offer_handed_off(ctx.account, &offer.call_id);
        return false;
    }
    let body = match offer.call_type {
        CallType::Video => crate::i18n::text("callIncomingVideo"),
        CallType::Voice => crate::i18n::text("callIncomingVoice"),
    };
    let request_id = format!(
        "call|{}|{}|{}|{}",
        ctx.active.connection.id, ctx.account, offer.call_id, offer.revision
    );
    let target = CallActionTarget {
        connection_id: ctx.active.connection.id.clone(),
        server_id: ctx.server_id.to_owned(),
        account_id: ctx.account.to_owned(),
        peer_id: offer.caller_id.clone(),
        call_id: offer.call_id.clone(),
        revision: offer.revision,
        call_type: match offer.call_type {
            CallType::Video => "video".into(),
            CallType::Voice => "voice".into(),
        },
        action: "open".into(),
    };
    desktop
        .notifications
        .call_alerts
        .clear_other_direct_alerts(ctx.account, &offer.call_id);
    match crate::notification_sound::show_call(
        ctx.app,
        &request_id,
        &caller,
        &body,
        target,
        CallAlertKind::Direct,
        sound_enabled,
    )
    .await
    {
        Ok(posted_alert) => {
            let focused_now = is_window_focused(ctx.app);
            desktop.notifications.call_alerts.store_alert(
                ctx.account.to_owned(),
                offer.call_id,
                true,
                posted_alert,
                focused_now,
            )
        }
        Err(_) => {
            desktop
                .notifications
                .call_alerts
                .mark_offer_handed_off(ctx.account, &offer.call_id);
            false
        }
    }
}

async fn handle_conference_invitations(
    invitations: &[CallConferenceInvitation],
    conferences: &mut ConferenceTracker,
    ctx: &CallObserverCtx<'_>,
) {
    let desktop = ctx.app.state::<Desktop>();
    let active_ids: Vec<&str> = invitations
        .iter()
        .map(|inv| inv.invitation_id.as_str())
        .collect();
    desktop
        .notifications
        .call_alerts
        .clear_stale_conferences(ctx.account, &active_ids);

    for inv in conferences.take_fresh(invitations) {
        let (enabled, sound_enabled) = {
            let inner = desktop.inner.lock().await;
            let same_active = inner
                .active
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(ctx.active, current));
            (
                same_active && inner.config.notifications_for(ctx.server_id, ctx.account),
                inner.config.notification_sound_enabled,
            )
        };
        if !should_post_call_alert(enabled, is_window_focused(ctx.app)) {
            continue;
        }
        let (cached_group_name, group_muted) =
            cached_thread_info(ctx.active, ctx.account, &inv.group_id).await;
        if group_muted != Some(false) {
            continue;
        }
        let group_name =
            cached_group_name.unwrap_or_else(|| crate::i18n::text("callConferenceActive"));
        let caller_name = fast_caller_name(ctx.active, ctx.account, &inv.caller_id).await;
        if is_window_focused(ctx.app) {
            continue;
        }
        let body = match caller_name {
            Some(caller) => crate::i18n::text_with("callConferenceBody", &[("caller", &caller)]),
            None => crate::i18n::text("callConferenceBodyUnnamed"),
        };
        let request_id = format!(
            "conf|{}|{}|{}|{}",
            ctx.active.connection.id, ctx.account, inv.invitation_id, inv.revision
        );
        let target = CallActionTarget {
            connection_id: ctx.active.connection.id.clone(),
            server_id: ctx.server_id.to_owned(),
            account_id: ctx.account.to_owned(),
            peer_id: inv.group_id.clone(),
            call_id: inv.invitation_id.clone(),
            revision: inv.revision,
            call_type: "voice".into(),
            action: "open".into(),
        };
        if let Ok(posted_alert) = crate::notification_sound::show_call(
            ctx.app,
            &request_id,
            &group_name,
            &body,
            target,
            CallAlertKind::Conference,
            sound_enabled,
        )
        .await
        {
            let focused_now = is_window_focused(ctx.app);
            let _ = desktop.notifications.call_alerts.store_alert(
                ctx.account.to_owned(),
                inv.invitation_id.clone(),
                false,
                posted_alert,
                focused_now,
            );
        }
    }
}

/// Passive per-account `/calls/socket` observer for OS incoming-call and group-call
/// notifications. Strictly passive: NEVER sends `call.ready`.
pub(crate) async fn listen_calls(app: tauri::AppHandle, active: Arc<Active>, account: String) {
    use wechat_call_client::transport::{CallClientError, CallEndpoint, ControlClient};

    let Ok(base) = crate::config::endpoint(&active.connection.endpoint) else {
        return;
    };
    let Some(server_id) = active.connection.server_id.clone() else {
        return;
    };
    let endpoint = CallEndpoint {
        http: active.http.clone(),
        base,
        token: active.key.as_str().to_owned(),
        account: account.clone(),
    };

    let mut conferences = ConferenceTracker::default();
    let mut posted_offer_call_id: Option<String> = None;
    let mut no_cap_backoff = NO_CAPABILITY_INITIAL_BACKOFF;

    loop {
        let (mut control, hello) = match ControlClient::connect(&endpoint).await {
            Ok(pair) => pair,
            Err(error) => {
                let delay = error
                    .downcast_ref::<CallClientError>()
                    .and_then(|err| match err {
                        CallClientError::SocketRejected { status } => {
                            Some(call_observer_reject_backoff(*status))
                        }
                        _ => None,
                    })
                    .unwrap_or(Duration::from_secs(5));
                tokio::time::sleep(delay).await;
                continue;
            }
        };

        if !has_any_call_capability(&control.capabilities) {
            control.close().await;
            let delay = no_cap_backoff;
            no_cap_backoff = next_no_capability_backoff(no_cap_backoff);
            tokio::time::sleep(delay).await;
            continue;
        }
        no_cap_backoff = NO_CAPABILITY_INITIAL_BACKOFF;
        conferences.seed(&control.conference_invitations);

        let desktop = app.state::<Desktop>();
        let account_enabled = desktop
            .inner
            .lock()
            .await
            .config
            .account_notifications_enabled(&server_id, &account);
        for alert in desktop
            .notifications
            .call_alerts
            .set_account_notifications(&account, account_enabled)
        {
            alert.clear();
        }
        desktop
            .notifications
            .call_alerts
            .set_observer_ready(&account, true);
        let _observer_guard = ObserverReadyGuard {
            store: desktop.notifications.call_alerts.clone(),
            account: account.clone(),
        };

        let ctx = CallObserverCtx {
            app: &app,
            active: &active,
            account: &account,
            server_id: &server_id,
        };

        if let CallEvent::Hello {
            current_offer,
            current_pending_offer,
            ..
        } = &hello
        {
            if let Some(summary) = current_offer
                .as_ref()
                .map(IncomingCallSummary::from)
                .or_else(|| {
                    current_pending_offer
                        .as_ref()
                        .map(IncomingCallSummary::from)
                })
            {
                let call_id = summary.call_id.clone();
                if handle_direct_offer(summary, &posted_offer_call_id, &ctx).await {
                    posted_offer_call_id = Some(call_id);
                }
            }
        }

        run_call_event_loop(
            &mut control,
            &mut conferences,
            &mut posted_offer_call_id,
            &ctx,
        )
        .await;

        drop(_observer_guard);
        control.close().await;
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
}

async fn run_call_event_loop(
    control: &mut wechat_call_client::transport::ControlClient,
    conferences: &mut ConferenceTracker,
    posted_offer_call_id: &mut Option<String>,
    ctx: &CallObserverCtx<'_>,
) {
    loop {
        match control.next_event().await {
            Ok(event) => {
                control.update(&event);
                match &event {
                    CallEvent::Offered { offer } => {
                        let call_id = offer.call_id.clone();
                        if handle_direct_offer(
                            IncomingCallSummary::from(offer),
                            posted_offer_call_id,
                            ctx,
                        )
                        .await
                        {
                            *posted_offer_call_id = Some(call_id);
                        }
                    }
                    CallEvent::Pending {
                        offer: Some(pending),
                    } => {
                        let call_id = pending.call_id.clone();
                        if handle_direct_offer(
                            IncomingCallSummary::from(pending),
                            posted_offer_call_id,
                            ctx,
                        )
                        .await
                        {
                            *posted_offer_call_id = Some(call_id);
                        }
                    }
                    CallEvent::Pending { offer: None } => {
                        if control.offer.is_none() {
                            *posted_offer_call_id = None;
                            ctx.app
                                .state::<Desktop>()
                                .notifications
                                .call_alerts
                                .clear_direct_alerts(ctx.account);
                        }
                    }
                    CallEvent::Availability { availability } => {
                        if !availability.busy {
                            *posted_offer_call_id = None;
                            ctx.app
                                .state::<Desktop>()
                                .notifications
                                .call_alerts
                                .clear_direct_alerts(ctx.account);
                        }
                    }
                    CallEvent::State { call } => {
                        if posted_offer_call_id.as_deref() == Some(call.call_id.as_str()) {
                            *posted_offer_call_id = None;
                        }
                        let alerts = &ctx.app.state::<Desktop>().notifications.call_alerts;
                        if matches!(call.state, CallState::Ended | CallState::Uncertain) {
                            alerts.clear_direct_alert(ctx.account, &call.call_id);
                        } else {
                            *posted_offer_call_id = None;
                            alerts.clear_direct_alerts(ctx.account);
                        }
                    }
                    CallEvent::ConferenceInvitations { invitations } => {
                        handle_conference_invitations(invitations, conferences, ctx).await;
                    }
                    _ => {}
                }
            }
            Err(_) => {
                *posted_offer_call_id = None;
                ctx.app
                    .state::<Desktop>()
                    .notifications
                    .call_alerts
                    .clear_account_alerts(ctx.account);
                break;
            }
        }
    }
}

pub(crate) fn open_call_action(app: tauri::AppHandle, target: CallActionTarget) {
    tauri::async_runtime::spawn(async move {
        let desktop = app.state::<Desktop>();
        let active = desktop.inner.lock().await.active.clone();
        if active.is_some_and(|active| {
            active.connection.id != target.connection_id
                || active.connection.server_id.as_deref() != Some(target.server_id.as_str())
        }) {
            return;
        }
        desktop
            .notifications
            .call_alerts
            .clear_account_alerts(&target.account_id);
        *desktop.notifications.pending_call.lock().await = Some(target.clone());
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.unminimize();
            let _ = window.show();
            let _ = window.set_focus();
        }
        let _ = app.emit("desktop-call-action", target);
    });
}

/// Declines a direct incoming call in the background from a native notification
/// action (macOS, Windows, or Linux) without bringing the app forward.
///
/// If the call is still `Pending` (for example on a background signed-in account
/// whose UI controller paused `call.ready`), promotes only that single offer via
/// `CallReadyScope::Offer` before sending `call.reject`, and keeps the control
/// socket open until the daemon emits a terminal state so admission is never
/// revoked mid-RPC.
pub(crate) async fn decline_call(app: &tauri::AppHandle, target: &CallActionTarget) -> Result<()> {
    use wechat_call_client::transport::{CallEndpoint, ControlClient};
    use wechat_call_contracts::call_types::{CallCommand, CallReadyScope, CallState};

    let dummy_target = Target::for_call_decline(
        target.connection_id.clone(),
        target.server_id.clone(),
        target.account_id.clone(),
        target.peer_id.clone(),
    );
    let active = connected(app, &dummy_target).await?;
    let endpoint = CallEndpoint {
        http: active.http.clone(),
        base: crate::config::endpoint(&active.connection.endpoint)?,
        token: active.key.as_str().to_owned(),
        account: target.account_id.clone(),
    };
    let (mut control, hello) = ControlClient::connect(&endpoint).await?;
    let mut reject_revision = target.revision;
    if let CallEvent::Hello {
        current_offer,
        current_pending_offer,
        ..
    } = &hello
    {
        if let Some(offer) = current_offer
            .as_ref()
            .filter(|offer| offer.call_id == target.call_id)
        {
            reject_revision = offer.revision;
        } else if let Some(pending) = current_pending_offer
            .as_ref()
            .filter(|offer| offer.call_id == target.call_id)
        {
            let _ = control
                .command(CallCommand::Ready {
                    request_id: uuid::Uuid::new_v4().to_string(),
                    ready: true,
                    format: control.format,
                    scope: Some(CallReadyScope::Offer {
                        call_id: target.call_id.clone(),
                        expected_revision: pending.revision,
                    }),
                    video: None,
                })
                .await;
            if let Some(offer) = control
                .offer
                .as_ref()
                .filter(|offer| offer.call_id == target.call_id)
            {
                reject_revision = offer.revision;
            } else {
                let _ = tokio::time::timeout(Duration::from_secs(5), async {
                    while let Ok(event) = control.next_event().await {
                        control.update(&event);
                        match &event {
                            CallEvent::Offered { offer } if offer.call_id == target.call_id => {
                                reject_revision = offer.revision;
                                break;
                            }
                            CallEvent::Pending { offer: None } => break,
                            CallEvent::Availability { availability } if !availability.busy => break,
                            _ => {}
                        }
                    }
                })
                .await;
            }
        }
    }
    let result = control
        .command(CallCommand::Reject {
            request_id: uuid::Uuid::new_v4().to_string(),
            call_id: target.call_id.clone(),
            expected_revision: reject_revision,
        })
        .await;
    if result.is_ok() {
        let already_terminal = control.call.as_ref().is_some_and(|call| {
            call.call_id == target.call_id
                && matches!(call.state, CallState::Ended | CallState::Uncertain)
        }) || !control.availability.busy;
        if !already_terminal {
            let _ = tokio::time::timeout(Duration::from_secs(15), async {
                while let Ok(event) = control.next_event().await {
                    control.update(&event);
                    match &event {
                        CallEvent::State { call }
                            if call.call_id == target.call_id
                                && matches!(
                                    call.state,
                                    CallState::Ended | CallState::Uncertain
                                ) =>
                        {
                            break;
                        }
                        CallEvent::Availability { availability } if !availability.busy => {
                            break;
                        }
                        _ => {}
                    }
                }
            })
            .await;
        }
    }
    control.close().await;
    app.state::<Desktop>()
        .notifications
        .call_alerts
        .clear_direct_alerts(&target.account_id);
    result.map(|_| ())
}

#[cfg(test)]
#[path = "call_notifications_tests.rs"]
mod tests;
