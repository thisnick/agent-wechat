//! Relay-data adoption, media worker spawning/teardown, and `voipshutdown`
//! helpers for [`super::actor::LegacyActor`].

use super::actor::LegacyActor;
use crate::calls::native::*;
use wechat_protocol::calls::legacy::{
    decode_voip_shutdown_response, encode_voip_shutdown_request, is_legacy_room_closed,
    LegacyCallRoute, LegacyRelayData,
};

impl LegacyActor {
    pub(super) fn adopt_relay_data(&mut self, incoming: LegacyRelayData) {
        if self.trace {
            eprintln!(
                "[wechat-call-legacy] relay_data svr_addrs={} tcp_addrs={} enc_strategy={:?} key_len={:?} cap_len={:?}",
                incoming.voip_svr_addrs.len(),
                incoming.tcp_svr_addrs.len(),
                incoming.encrypt_strategy,
                incoming.encrypt_key.as_deref().map(Vec::len),
                incoming.cap_info.as_ref().map(Vec::len),
            );
        }
        match &mut self.relay_data {
            None => self.relay_data = Some(incoming),
            Some(existing) => {
                if !incoming.voip_svr_addrs.is_empty() {
                    existing.voip_svr_addrs = incoming.voip_svr_addrs;
                }
                if !incoming.punch_svr_addrs.is_empty() {
                    existing.punch_svr_addrs = incoming.punch_svr_addrs;
                }
                if !incoming.tcp_svr_addrs.is_empty() {
                    existing.tcp_svr_addrs = incoming.tcp_svr_addrs;
                }
                if incoming.encrypt_strategy.is_some_and(|v| v != 0) {
                    existing.encrypt_strategy = incoming.encrypt_strategy;
                }
                if incoming.encrypt_key.is_some() {
                    existing.encrypt_key = incoming.encrypt_key;
                }
                if incoming.client_head_signs.is_some() {
                    existing.client_head_signs = incoming.client_head_signs;
                }
                if incoming.cap_info.is_some() {
                    existing.cap_info = incoming.cap_info;
                }
            }
        }
    }

    pub(super) fn maybe_start_media(&mut self) -> Result<()> {
        if self.media.is_some() {
            return Ok(());
        }
        let Some(relay) = self.relay_data.clone() else {
            return Ok(());
        };
        if relay.voip_svr_addrs.is_empty() {
            return Ok(());
        }
        if matches!(relay.encrypt_strategy, Some(5 | 6))
            && relay.encrypt_key.as_deref().is_none_or(|k| k.len() != 32)
        {
            return Ok(());
        }
        let sink = self.sink.clone().context("Legacy media owner missing")?;
        let audio = self
            .audio
            .take()
            .context("Legacy audio receiver consumed")?;
        let worker = self.worker.clone();
        let runtime = self.transport.runtime.clone();
        let room_id = self.invite.room_id;
        let room_key = self.invite.room_key;
        let own_member = u16::try_from(self.room_member_id)?;
        let idle_timeout = self.inner.config.peer_idle_timeout;
        self.media = Some(
            thread::Builder::new()
                .name("wechat-legacy-media".into())
                .spawn(move || {
                    let result = crate::calls::native::legacy_media::run_legacy_voice_media(
                        &worker,
                        &sink,
                        &runtime,
                        room_id,
                        room_key,
                        own_member,
                        relay,
                        audio,
                        idle_timeout,
                    );
                    worker.media_stop.store(true, Ordering::Release);
                    result
                })?,
        );
        Ok(())
    }

    pub(super) fn send_shutdown(&mut self) -> Result<()> {
        let duration = self.joined_at.map_or(0, |start| {
            u32::try_from(start.elapsed().as_secs()).unwrap_or(u32::MAX)
        });
        let req = encode_voip_shutdown_request(
            &self.state,
            self.invite.room_id,
            self.invite.room_key,
            duration,
            unix_ms()?,
        )?;
        let raw =
            self.transport
                .call_legacy_rpc(&mut self.state, LegacyCallRoute::VoipShutDown, &req)?;
        let resp = decode_voip_shutdown_response(&raw)?;
        if self.trace {
            eprintln!("[wechat-call-legacy] voipshutdown ret={}", resp.ret);
        }
        ensure!(
            resp.ret == 0 || is_legacy_room_closed(resp.ret),
            "Legacy VoipShutDown rejected ({})",
            resp.ret
        );
        Ok(())
    }

    pub(super) fn register_member(&self) -> Result<()> {
        self.mailbox.publish_member(self.room_member_id)?;
        self.core
            .call_service(&self.worker.lease.authority().account_id)?
            .set_incoming_member(
                self.worker.lease.authority(),
                &self.worker.identity,
                u64::from(self.invite.room_id),
                self.invite.room_key,
                self.room_member_id,
            )?;
        Ok(())
    }

    pub(super) fn stop_media(&mut self) {
        self.worker.media_stop.store(true, Ordering::Release);
        if let Some(sink) = &self.sink {
            let _ = self.transport.runtime.block_on(sink.ending());
        }
        if let Some(handle) = self.media.take() {
            match handle.join() {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    if self.trace {
                        eprintln!("[wechat-call-legacy] media err: {error:#}");
                    }
                    let _ = record_media_failure(
                        &self.core,
                        &self.worker.lease.authority().account_id,
                        self.worker.identity.call_id(),
                        &self.worker,
                        &error,
                    );
                }
                Err(_) => {
                    let _ = self.core.store.put_runtime(
                        &self.worker.lease.authority().account_id,
                        &format!("call-media-error:{}", self.worker.identity.call_id()),
                        b"media_failed",
                    );
                }
            }
        }
    }
}

impl Drop for LegacyActor {
    fn drop(&mut self) {
        self.stop_media();
    }
}
