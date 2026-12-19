use super::*;
use std::sync::mpsc;

// Park an already submitted LiveSync before admitting the local hangup.
// This fixes the order of events without relying on a scheduler delay.
pub(super) struct PendingRoster {
    polled: oneshot::Sender<()>,
    status: mpsc::Receiver<u64>,
}

impl PendingRoster {
    pub(super) fn reply(self) -> Result<Vec<u8>> {
        let _ = self.polled.send(());
        let status = self.status.recv_timeout(Duration::from_secs(5))?;
        Ok(dial_sync_reply(3, status))
    }
}

pub(super) enum End {
    Local,
    Peer(u64),
    Both(u64),
}

impl End {
    pub(super) async fn finish(self, f: &DialFixture, owner: &str, call_id: String, revision: u32) {
        let pending = if let Self::Peer(code) | Self::Both(code) = self {
            let (polled, ready) = oneshot::channel();
            let (send, status) = mpsc::channel();
            *f.host.pending_roster.lock().unwrap() = Some(PendingRoster { polled, status });
            tokio::time::timeout(Duration::from_secs(5), ready)
                .await
                .unwrap()
                .unwrap();
            Some((send, code))
        } else {
            None
        };
        if !matches!(self, Self::Peer(_)) {
            f.service
                .command(
                    owner,
                    CallCommand::Hangup {
                        request_id: "hangup-preconnect".into(),
                        call_id,
                        expected_revision: revision,
                    },
                )
                .await
                .unwrap();
        }
        if let Some((send, code)) = pending {
            send.send(code).unwrap();
        }
    }
}

#[tokio::test]
async fn caller_reports_success_only_for_peer_departure() {
    connected_dial(End::Peer(4), 0).await;
    connected_dial(End::Peer(5), 1).await;
}

#[tokio::test]
async fn simultaneous_hangup_reports_success() {
    connected_dial(End::Both(4), 0).await;
    connected_dial(End::Both(5), 1).await;
}
