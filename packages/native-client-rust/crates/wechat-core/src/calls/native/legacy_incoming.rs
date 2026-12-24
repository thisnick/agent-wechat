//! Source-bound callee actor for incoming legacy VoIP (`<voipinvitemsg>`) voice calls.
//!
//! Shares the broker's `Worker`, `Mailbox`, `FencedTransport` and WS v4 event
//! contract with iLink incoming calls while executing the legacy MMTLS CGI
//! lifecycle (`voipack` 305 -> `voipsync` 174 -> `voipanswer` 172 ->
//! `voipheartbeat` 178 / `voipshutdown` 173).

mod actor;
mod media_lifecycle;
#[cfg(test)]
mod tests;

use super::incoming::{reply_prepared, Command, Mailbox, PreparationReply};
use super::*;
use crate::calls::notifications::{IncomingPreparation, IncomingRequest};
use std::sync::OnceLock;
use wechat_protocol::calls::legacy::LegacyVoiceInvite;

pub(super) fn legacy_trace_enabled() -> bool {
    static TRACE: OnceLock<bool> = OnceLock::new();
    *TRACE.get_or_init(|| std::env::var("WX_CALL_AUDIO_TRACE").as_deref() == Ok("1"))
}

pub(super) async fn prepare(
    inner: Arc<Inner>,
    request: IncomingRequest,
    invite: LegacyVoiceInvite,
) -> std::result::Result<IncomingPreparation, CallServiceError> {
    if !invite.is_voice()
        || !invite.is_live_invite()
        || !incoming::supported(
            &inner,
            &request.authority,
            &request.notification.caller_username,
        )
        || !request.guard.is_current()
        || !request.notification.lease.current()
        || request.notification.lease.authority() != &request.authority
        || Instant::now() >= request.expires
    {
        return Ok(IncomingPreparation::Ignored);
    }
    let Some(core) = inner.core.upgrade() else {
        return Ok(IncomingPreparation::Ignored);
    };
    if !request
        .notification
        .core
        .upgrade()
        .is_some_and(|source| Arc::ptr_eq(&source, &core))
    {
        return Ok(IncomingPreparation::Ignored);
    }
    let (mailbox, commands) = Mailbox::new(u64::from(invite.room_id), invite.room_key, 0);
    let (audio, receive_audio) = mpsc::sync_channel(32);
    let (video, _receive_video) = mpsc::sync_channel(1);
    let (video_keyframe_requests, _keyframe_rx) = mpsc::sync_channel(1);
    let worker = build_worker(
        &request,
        mailbox.clone(),
        audio,
        video,
        video_keyframe_requests,
    );
    {
        let mut active = inner
            .active
            .lock()
            .map_err(|_| service_error(CallErrorCode::Closed))?;
        if active.as_ref().is_some_and(|old| !old.reusable()) {
            return Ok(IncomingPreparation::Ignored);
        }
        *active = Some(worker.clone());
    }
    if !request.registration.mark_registered() {
        worker.finish(BackendOutcome::Ended);
        return Ok(IncomingPreparation::Ignored);
    }
    let (send, receive) = oneshot::channel();
    let prepared = Arc::new(Mutex::new(Some(send)));
    let runtime = tokio::runtime::Handle::current();
    let actor_inner = inner.clone();
    let actor_worker = worker.clone();
    let spawned = thread::Builder::new()
        .name("wechat-legacy-call".into())
        .spawn(move || {
            run_worker_thread(
                actor_inner,
                actor_worker,
                request,
                invite,
                mailbox,
                commands,
                receive_audio,
                prepared,
                runtime,
            );
        });
    if spawned.is_err() {
        worker.finish(BackendOutcome::Ended);
        return Ok(IncomingPreparation::Ignored);
    }
    receive.await.unwrap_or(Ok(IncomingPreparation::Uncertain))
}

fn build_worker(
    request: &IncomingRequest,
    mailbox: Arc<Mailbox>,
    audio: SyncSender<QueuedAudio>,
    video: SyncSender<QueuedVideo>,
    video_keyframe_requests: SyncSender<u32>,
) -> Arc<Worker> {
    Arc::new(Worker {
        identity: request.identity.clone(),
        peer_id: request.notification.caller_username.clone(),
        call_type: CallType::Voice,
        lease: request.notification.lease.clone(),
        account_lease: std::sync::OnceLock::new(),
        stop: AtomicBool::new(false),
        media_stop: AtomicBool::new(false),
        locally_closed: AtomicBool::new(false),
        generation: AtomicU32::new(1),
        video_generation: AtomicU32::new(1),
        muted: AtomicBool::new(false),
        camera_enabled: AtomicBool::new(false),
        initial_camera_off_pending: AtomicBool::new(false),
        initial_camera_off_deadlines: Mutex::new(None),
        duration_deadline: Mutex::new(None),
        rx_video_packets_seen: Arc::new(AtomicBool::new(false)),
        peer_camera_on: AtomicBool::new(false),
        video_watch: Mutex::default(),
        rx_video_keyframe_seen: Arc::new(AtomicBool::new(false)),
        joined_commands_ready: AtomicBool::new(false),
        submission: SendAdmission::default(),
        metrics: MediaMetrics::default(),
        mutations_submitted: AtomicBool::new(false),
        incoming: Some(mailbox),
        conference: None,
        conference_start: None,
        conference_commands: Mutex::new(std::collections::VecDeque::new()),
        direct_commands: Mutex::new(std::collections::VecDeque::new()),
        audio,
        video,
        video_keyframe_requests,
        done: Mutex::new(None),
        notify: Notify::new(),
    })
}

#[allow(clippy::too_many_arguments)]
fn run_worker_thread(
    inner: Arc<Inner>,
    worker: Arc<Worker>,
    request: IncomingRequest,
    invite: LegacyVoiceInvite,
    mailbox: Arc<Mailbox>,
    commands: Receiver<Command>,
    audio: Receiver<QueuedAudio>,
    prepared: PreparationReply,
    runtime: tokio::runtime::Handle,
) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        actor::LegacyActor::new(
            inner.clone(),
            worker.clone(),
            request,
            invite,
            mailbox,
            commands,
            audio,
            prepared.clone(),
            runtime,
        )?
        .run()
    }))
    .unwrap_or_else(|_| Err(anyhow::anyhow!("Legacy incoming call worker panicked")));
    if legacy_trace_enabled() {
        eprintln!(
            "[wechat-call-legacy] worker done ok={} err={:?}",
            result.is_ok(),
            result.as_ref().err().map(|e| format!("{e:#}"))
        );
    }
    worker.media_stop.store(true, Ordering::Release);
    let no_mutation = !worker.mutations_submitted.load(Ordering::Acquire);
    let core = inner.core.upgrade();
    let mut confirmed = result.is_ok();
    if let Some(core) = &core {
        let retained = if no_mutation {
            core.store.close_call_locally(
                &worker.lease.authority().account_id,
                worker.identity.call_id(),
                wechat_store::CallLocalEndReason::NoRemoteMutation,
            )
        } else {
            core.store.finish_call(
                &worker.lease.authority().account_id,
                worker.identity.call_id(),
                confirmed,
            )
        };
        if retained.is_err() {
            confirmed = false;
        }
    }
    let terminal = confirmed || no_mutation;
    worker.finish(if terminal {
        BackendOutcome::Ended
    } else {
        BackendOutcome::Uncertain
    });
    let service = core.and_then(|c| c.call_service(&worker.lease.authority().account_id).ok());
    if let Some(service) = service {
        if confirmed {
            let _ = service.verified_incoming_terminal(worker.lease.authority(), &worker.identity);
        } else if !terminal {
            let _ = service.incoming_uncertain(worker.lease.authority(), &worker.identity);
        }
    }
    let initial = if confirmed {
        IncomingPreparation::Ended
    } else if terminal {
        IncomingPreparation::Ignored
    } else {
        IncomingPreparation::Uncertain
    };
    reply_prepared(&prepared, initial);
}
