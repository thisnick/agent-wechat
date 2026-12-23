//! Synthetic live call notifications for the actor fixtures.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use wechat_protocol::wire::{SyncBatch, SyncCommand};

impl Fixture {
    pub(super) fn batch(&self, cancel: bool, member: u32) -> SyncBatch {
        let now = chrono::Utc::now().timestamp() as u64;
        let inner = if cancel {
            p::message(&[
                p::uint(1, ROOM),
                p::uint(2, ROOM_KEY),
                p::uint(3, u64::from(member)),
                p::uint(4, 2),
            ])
            .unwrap()
        } else {
            p::message(&[
                p::uint(1, ROOM),
                p::uint(2, ROOM_KEY),
                p::uint(3, 0),
                p::uint(4, if self.host.video_mode { 1 } else { 2 }),
                p::bytes(5, b"peer-open"),
                p::bytes(6, b"self-open"),
                p::bytes(7, PEER.as_bytes()),
                p::bytes(8, OWN.as_bytes()),
                p::bytes(10, b"wechat"),
                p::bytes(11, b"voip-2p"),
            ])
            .unwrap()
        };
        let conference =
            p::message(&[p::uint(1, if cancel { 3 } else { 2 }), p::bytes(2, &inner)]).unwrap();
        let mut carrier = vec![p::bytes(if cancel { 2 } else { 6 }, &conference)];
        if !cancel {
            // An invitation can leave caller membership for the ACK and
            // retain additional carrier data outside the conference envelope.
            carrier.extend([p::bytes(8, b"opaque"), p::uint(9, 1), p::uint(10, 0)]);
        }
        let carrier = p::message(&carrier).unwrap();
        let child = if cancel { "cancel" } else { "invite" };
        let xml = format!(
            "<sysmsg type='ilinkvoip'><voipmt><{child}>{}</{child}></voipmt></sysmsg>",
            STANDARD.encode(carrier)
        );
        let payload = p::message(&[
            p::uint(1, 1),
            p::bytes(2, &p::bytes(1, b"synthetic-system")),
            p::bytes(3, &p::bytes(1, OWN.as_bytes())),
            p::uint(4, 10002),
            p::bytes(5, &p::bytes(1, xml.as_bytes())),
            p::uint(6, 0),
            p::uint(7, 0),
            p::bytes(8, &p::buffer(&[])),
            p::uint(9, now),
            p::uint(12, 100 + u64::from(cancel) * 10 + u64::from(member)),
        ])
        .unwrap();
        SyncBatch {
            code: 0,
            flags: 0,
            cursor: vec![u8::from(cancel), member as u8],
            commands: vec![SyncCommand { id: 5, payload }],
            continuation: false,
        }
    }
    pub(super) fn stage(&self, cancel: bool, member: u32) {
        self.core
            .commit_sync_batch("one", self.batch(cancel, member))
            .unwrap();
    }
    /// The notification `after_sync_staged` builds from `batch(cancel, member)`,
    /// for tests that hand it to the call service directly.
    pub(super) fn notification(&self, cancel: bool, member: u32) -> IncomingNotification {
        let batch = self.batch(cancel, member);
        let raw = batch.commands[0].payload.clone();
        let message = wechat_protocol::wire::decode_add_message(&raw, OWN).unwrap();
        let control = wechat_protocol::calls::system_message::decode_system_control(&message)
            .unwrap()
            .unwrap();
        let kind = if cancel { "cancel" } else { "invite" };
        IncomingNotification {
            lease: self.core.cached_call_authority("one").unwrap(),
            receipt_id: format!("synthetic-{kind}-{member}"),
            source_created_at: u64::from(message.created_at),
            received_at_unix_ms: unix_ms().unwrap(),
            own_username: OWN.into(),
            caller_username: PEER.into(),
            original_message: raw.into(),
            control: crate::calls::notifications::IncomingControl::ILink(Box::new(control)),
            core: Arc::downgrade(&self.core),
            header_from: message.from,
        }
    }
    pub(super) fn cancellation(&self, member: u32) -> Arc<IncomingNotification> {
        Arc::new(self.notification(true, member))
    }
}
