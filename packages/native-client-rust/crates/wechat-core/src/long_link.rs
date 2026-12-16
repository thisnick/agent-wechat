//! Sticker pieces sent on a connected native push session's long link.
//!
//! The official client routes `sendemoji` to the persistent long link while one
//! is connected and to the short link otherwise. The push session owns its
//! socket, so a send job hands each piece to that session and waits; the session
//! runs queued pieces between notification polls. A piece the session never
//! started is reported as not sent, so the caller may use the short link
//! instead. Once started, its outcome belongs to the long link, and a failure is
//! never retried on another transport.
use anyhow::Result;
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};
use wechat_error::codes;

/// How long a piece may wait for the session to start it.
const START_WAIT: Duration = Duration::from_secs(20);
/// How long a started piece may take before its outcome is unknown.
const REPLY_WAIT: Duration = Duration::from_secs(180);
/// How long a best-effort typing frame may wait for the session to start it.
const TYPING_START_WAIT: Duration = Duration::from_secs(2);
/// How long a started one-way typing frame may take to flush.
const TYPING_REPLY_WAIT: Duration = Duration::from_secs(5);
/// Maximum queued typing frames per account mailbox.
const MAX_TYPING_QUEUE: usize = 64;

/// One owned sticker piece queued for the long link.
pub(crate) struct LongLinkStickerChunk {
    pub(crate) id: String,
    pub(crate) recipient: String,
    pub(crate) client_id: String,
    pub(crate) source: Arc<[u8]>,
    pub(crate) offset: u32,
    pub(crate) probe: bool,
    pub(crate) quote: Option<wechat_protocol::media_send::MediaQuote>,
}
impl LongLinkStickerChunk {
    pub(crate) fn borrowed(&self) -> wechat_protocol::sticker_send::StickerSendChunk<'_> {
        wechat_protocol::sticker_send::StickerSendChunk {
            id: &self.id,
            recipient: &self.recipient,
            client_id: &self.client_id,
            source: &self.source,
            offset: self.offset,
            probe: self.probe,
        }
    }
}

struct Request {
    chunk: LongLinkStickerChunk,
    taken: Arc<AtomicBool>,
    reply: mpsc::SyncSender<Result<Vec<u8>>>,
}

/// Result of handing a piece to the push session.
pub(crate) enum LongLinkOutcome {
    /// The session submitted the piece; this is its result.
    Sent(Result<Vec<u8>>),
    /// The session never started the piece; nothing was submitted.
    NotSent,
}

/// One owned typing frame queued for the persistent long link.
pub(crate) struct LongLinkTypingFrame {
    pub(crate) status: wechat_protocol::typing::TypingStatus,
    pub(crate) receiver: String,
    pub(crate) ticket: Vec<u8>,
}

struct TypingRequest {
    frame: LongLinkTypingFrame,
    taken: Arc<AtomicBool>,
    reply: mpsc::SyncSender<Result<()>>,
}

/// Result of handing a one-way typing frame to the push session.
pub(crate) enum LongLinkTypingOutcome {
    /// The session submitted the frame; this is its transport result.
    Sent(Result<()>),
    /// The session never started the frame (disconnected or timed out waiting).
    NotSent,
}

/// Pieces waiting for one account's push session.
#[derive(Default)]
pub(crate) struct LongLinkMailbox {
    // Keep the submitting connection's limit even if another connection replaces it.
    pub(crate) sticker_chunk_size: wechat_protocol::sticker_send::StickerChunkSize,
    queue: Mutex<VecDeque<Request>>,
    typing_queue: Mutex<VecDeque<TypingRequest>>,
    closed: AtomicBool,
}
impl LongLinkMailbox {
    /// Run every queued piece with `send`. Only the owning push session calls
    /// this, on its own connection, between polls. A piece that failed after
    /// it was submitted may have left part of its packet on the stream, so
    /// that failure also ends the session, as for typing frames.
    pub(crate) fn run(
        &self,
        mut send: impl FnMut(&LongLinkStickerChunk) -> Result<Vec<u8>>,
    ) -> Result<()> {
        loop {
            // Marked taken under the queue lock, so a waiting caller can never
            // withdraw a piece that is about to be submitted.
            let request = {
                let Ok(mut queue) = self.queue.lock() else {
                    return Ok(());
                };
                let Some(request) = queue.pop_front() else {
                    return Ok(());
                };
                request.taken.store(true, Ordering::Release);
                request
            };
            let reply = send(&request.chunk);
            let disconnect = reply.as_ref().err().and_then(|error| {
                (!error.is::<wechat_protocol::NativeRequestNotSubmitted>())
                    .then(|| anyhow::anyhow!("Native longlink sticker request failed: {error}"))
            });
            let _ = request.reply.send(reply);
            if let Some(disconnect) = disconnect {
                return Err(disconnect);
            }
        }
    }
    /// Whether any piece or typing frame is waiting.
    #[cfg(test)]
    pub(crate) fn pending(&self) -> bool {
        self.queue.lock().is_ok_and(|queue| !queue.is_empty())
            || self
                .typing_queue
                .lock()
                .is_ok_and(|queue| !queue.is_empty())
    }
    /// Hand one piece to the session and wait for its result.
    pub(crate) fn submit(&self, chunk: LongLinkStickerChunk) -> LongLinkOutcome {
        self.submit_within(chunk, START_WAIT, REPLY_WAIT)
    }
    fn submit_within(
        &self,
        chunk: LongLinkStickerChunk,
        start_wait: Duration,
        reply_wait: Duration,
    ) -> LongLinkOutcome {
        let taken = Arc::new(AtomicBool::new(false));
        let (reply, receive) = mpsc::sync_channel(1);
        {
            let Ok(mut queue) = self.queue.lock() else {
                return LongLinkOutcome::NotSent;
            };
            if self.closed.load(Ordering::Acquire) {
                return LongLinkOutcome::NotSent;
            }
            queue.push_back(Request {
                chunk,
                taken: taken.clone(),
                reply,
            });
        }
        let started = Instant::now();
        loop {
            match receive.recv_timeout(Duration::from_millis(100)) {
                Ok(result) => return LongLinkOutcome::Sent(result),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            if !taken.load(Ordering::Acquire) && started.elapsed() >= start_wait {
                break;
            }
            if started.elapsed() >= start_wait + reply_wait {
                break;
            }
        }
        // Withdraw the piece unless the session has started it.
        let Ok(mut queue) = self.queue.lock() else {
            return LongLinkOutcome::Sent(Err(anyhow::anyhow!(
                codes::STICKER_LONGLINK_OUTCOME_UNKNOWN
            )));
        };
        if taken.load(Ordering::Acquire) {
            drop(queue);
            return match receive.try_recv() {
                Ok(result) => LongLinkOutcome::Sent(result),
                Err(_) => LongLinkOutcome::Sent(Err(anyhow::anyhow!(
                    codes::STICKER_LONGLINK_OUTCOME_UNKNOWN
                ))),
            };
        }
        queue.retain(|request| !Arc::ptr_eq(&request.taken, &taken));
        LongLinkOutcome::NotSent
    }
    /// Run every queued one-way typing frame with `send`. Only the owning push
    /// session calls this, on its own connection, between polls.
    ///
    /// Returns `Err` when a send fails after submission (so the caller drops
    /// and reconnects the potentially desynchronized MMTLS stream). Local
    /// pre-submission errors tagged with [`wechat_protocol::NativeRequestNotSubmitted`]
    /// are forwarded to the requester without tearing down the connection.
    pub(crate) fn run_typing(
        &self,
        mut send: impl FnMut(&LongLinkTypingFrame) -> Result<()>,
    ) -> Result<()> {
        loop {
            let request = {
                let Ok(mut queue) = self.typing_queue.lock() else {
                    return Ok(());
                };
                let Some(request) = queue.pop_front() else {
                    return Ok(());
                };
                request.taken.store(true, Ordering::Release);
                request
            };
            match send(&request.frame) {
                Ok(()) => {
                    let _ = request.reply.send(Ok(()));
                }
                Err(error) => {
                    let fatal = !error.is::<wechat_protocol::NativeRequestNotSubmitted>();
                    let disconnect = fatal
                        .then(|| anyhow::anyhow!("Native longlink typing write failed: {error}"));
                    let _ = request.reply.send(Err(error));
                    if let Some(disconnect) = disconnect {
                        return Err(disconnect);
                    }
                }
            }
        }
    }
    /// Hand one typing frame to the session and wait briefly for it to write.
    pub(crate) fn submit_typing(&self, frame: LongLinkTypingFrame) -> LongLinkTypingOutcome {
        self.submit_typing_within(frame, TYPING_START_WAIT, TYPING_REPLY_WAIT)
    }
    fn submit_typing_within(
        &self,
        frame: LongLinkTypingFrame,
        start_wait: Duration,
        reply_wait: Duration,
    ) -> LongLinkTypingOutcome {
        let taken = Arc::new(AtomicBool::new(false));
        let (reply, receive) = mpsc::sync_channel(1);
        {
            let Ok(mut queue) = self.typing_queue.lock() else {
                return LongLinkTypingOutcome::NotSent;
            };
            if self.closed.load(Ordering::Acquire) {
                return LongLinkTypingOutcome::NotSent;
            }
            if queue.len() >= MAX_TYPING_QUEUE {
                queue.pop_front();
            }
            queue.push_back(TypingRequest {
                frame,
                taken: taken.clone(),
                reply,
            });
        }
        let started = Instant::now();
        loop {
            match receive.recv_timeout(Duration::from_millis(50)) {
                Ok(result) => return LongLinkTypingOutcome::Sent(result),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            if !taken.load(Ordering::Acquire) && started.elapsed() >= start_wait {
                break;
            }
            if started.elapsed() >= start_wait + reply_wait {
                break;
            }
        }
        let Ok(mut queue) = self.typing_queue.lock() else {
            return LongLinkTypingOutcome::NotSent;
        };
        if taken.load(Ordering::Acquire) {
            drop(queue);
            return match receive.try_recv() {
                Ok(result) => LongLinkTypingOutcome::Sent(result),
                Err(_) => LongLinkTypingOutcome::NotSent,
            };
        }
        queue.retain(|request| !Arc::ptr_eq(&request.taken, &taken));
        LongLinkTypingOutcome::NotSent
    }
    /// Stop accepting pieces and release queued ones unsent.
    pub(crate) fn close(&self) {
        self.closed.store(true, Ordering::Release);
        if let Ok(mut queue) = self.queue.lock() {
            queue.clear();
        }
        if let Ok(mut queue) = self.typing_queue.lock() {
            queue.clear();
        }
    }
}

impl crate::Core {
    /// The connected push session's mailbox, when this account has one.
    pub(crate) fn long_link(&self, account: &str) -> Option<Arc<LongLinkMailbox>> {
        self.long_links.lock().ok()?.get(account).cloned()
    }
    /// Publish a push session's mailbox until the returned registration drops.
    pub(crate) fn open_long_link(
        self: &Arc<Self>,
        account: &str,
        connection: &dyn crate::upstream::PushConnection,
    ) -> Option<LongLinkRegistration> {
        if !connection.sends_sticker_chunks() {
            return None;
        }
        let sticker_chunk_size = connection.sticker_chunk_size();
        let mailbox = Arc::new(LongLinkMailbox {
            sticker_chunk_size,
            ..Default::default()
        });
        let mut links = self.long_links.lock().ok()?;
        if let Some(previous) = links.insert(account.to_owned(), mailbox.clone()) {
            previous.close();
        }
        Some(LongLinkRegistration {
            core: self.clone(),
            account: account.to_owned(),
            mailbox,
        })
    }
}

/// Removes a session's mailbox when the session ends, releasing waiting pieces
/// as not sent.
pub(crate) struct LongLinkRegistration {
    core: Arc<crate::Core>,
    account: String,
    pub(crate) mailbox: Arc<LongLinkMailbox>,
}
impl Drop for LongLinkRegistration {
    fn drop(&mut self) {
        if let Ok(mut links) = self.core.long_links.lock() {
            if links
                .get(&self.account)
                .is_some_and(|current| Arc::ptr_eq(current, &self.mailbox))
            {
                links.remove(&self.account);
            }
        }
        self.mailbox.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wechat_protocol::typing::TypingStatus;

    fn chunk(offset: u32) -> LongLinkStickerChunk {
        LongLinkStickerChunk {
            id: "0".repeat(32),
            recipient: "filehelper".into(),
            client_id: "client".into(),
            source: Arc::from(&b"GIF89a"[..]),
            offset,
            probe: offset == 0,
            quote: None,
        }
    }
    fn sent(outcome: LongLinkOutcome) -> Option<String> {
        match outcome {
            LongLinkOutcome::Sent(result) => Some(match result {
                Ok(reply) => String::from_utf8(reply).unwrap(),
                Err(error) => error.to_string(),
            }),
            LongLinkOutcome::NotSent => None,
        }
    }

    #[test]
    fn the_session_runs_queued_pieces_and_returns_their_replies() {
        let mailbox = Arc::new(LongLinkMailbox::default());
        let session = mailbox.clone();
        let worker = std::thread::spawn(move || {
            while !session.pending() {
                std::thread::sleep(Duration::from_millis(5));
            }
            session
                .run(|chunk| Ok(format!("ack {}", chunk.offset).into_bytes()))
                .unwrap();
        });
        let reply =
            mailbox.submit_within(chunk(8192), Duration::from_secs(5), Duration::from_secs(5));
        worker.join().unwrap();
        assert_eq!(sent(reply).as_deref(), Some("ack 8192"));
    }

    #[test]
    fn a_piece_the_session_never_started_is_withdrawn_as_not_sent() {
        let mailbox = LongLinkMailbox::default();
        let reply =
            mailbox.submit_within(chunk(0), Duration::from_millis(150), Duration::from_secs(5));
        assert!(sent(reply).is_none());
        assert!(!mailbox.pending(), "the withdrawn piece cannot run later");
        // A closed mailbox accepts nothing.
        mailbox.close();
        let reply = mailbox.submit_within(chunk(0), Duration::from_secs(5), Duration::from_secs(5));
        assert!(sent(reply).is_none());
    }

    #[test]
    fn closing_releases_waiting_pieces_unsent_but_a_started_piece_keeps_its_outcome() {
        let mailbox = Arc::new(LongLinkMailbox::default());
        let closer = mailbox.clone();
        let worker = std::thread::spawn(move || {
            while !closer.pending() {
                std::thread::sleep(Duration::from_millis(5));
            }
            closer.close();
        });
        let reply = mailbox.submit_within(chunk(0), Duration::from_secs(5), Duration::from_secs(5));
        worker.join().unwrap();
        assert!(sent(reply).is_none());

        // A started piece whose session fails reports that failure, never
        // "not sent", and the failure ends the session.
        let mailbox = Arc::new(LongLinkMailbox::default());
        let session = mailbox.clone();
        let worker = std::thread::spawn(move || {
            while !session.pending() {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(session
                .run(|_| Err(anyhow::anyhow!("Native longlink response timed out")))
                .is_err());
        });
        let reply = mailbox.submit_within(chunk(0), Duration::from_secs(5), Duration::from_secs(5));
        worker.join().unwrap();
        assert_eq!(
            sent(reply).as_deref(),
            Some("Native longlink response timed out")
        );

        // A piece refused before submission keeps the session.
        let session = mailbox.clone();
        let worker = std::thread::spawn(move || {
            while !session.pending() {
                std::thread::sleep(Duration::from_millis(5));
            }
            session
                .run(|_| {
                    Err(anyhow::anyhow!("credential generation changed")
                        .context(wechat_protocol::NativeRequestNotSubmitted))
                })
                .expect("a piece that was never submitted must keep the connection");
        });
        let reply = mailbox.submit_within(chunk(0), Duration::from_secs(5), Duration::from_secs(5));
        worker.join().unwrap();
        assert!(sent(reply).is_some());
    }

    #[test]
    fn typing_frames_deliver_when_drained_and_drop_when_closed() {
        let mailbox = Arc::new(LongLinkMailbox::default());
        let session = mailbox.clone();
        let worker = std::thread::spawn(move || {
            while !session.pending() {
                std::thread::sleep(Duration::from_millis(5));
            }
            session
                .run_typing(|frame| {
                    assert_eq!(frame.receiver, "wxid_peer_001");
                    assert_eq!(frame.status, TypingStatus::Typing);
                    assert_eq!(frame.ticket, vec![7, 8, 9]);
                    Ok(())
                })
                .unwrap();
        });
        let outcome = mailbox.submit_typing(LongLinkTypingFrame {
            status: TypingStatus::Typing,
            receiver: "wxid_peer_001".into(),
            ticket: vec![7, 8, 9],
        });
        worker.join().unwrap();
        assert!(matches!(outcome, LongLinkTypingOutcome::Sent(Ok(()))));

        // Pre-submission errors do not fail the session; post-submission write errors do.
        let session = mailbox.clone();
        let worker = std::thread::spawn(move || {
            while !session.pending() {
                std::thread::sleep(Duration::from_millis(5));
            }
            session
                .run_typing(|_| {
                    Err(anyhow::anyhow!("local invalid ticket")
                        .context(wechat_protocol::NativeRequestNotSubmitted))
                })
                .expect("pre-submission error must keep connection alive");
        });
        let pre_err = mailbox.submit_typing(LongLinkTypingFrame {
            status: TypingStatus::Typing,
            receiver: "wxid_peer_001".into(),
            ticket: vec![1],
        });
        worker.join().unwrap();
        assert!(matches!(pre_err, LongLinkTypingOutcome::Sent(Err(_))));

        let session = mailbox.clone();
        let worker = std::thread::spawn(move || {
            while !session.pending() {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(session
                .run_typing(|_| Err(anyhow::anyhow!("broken pipe")))
                .is_err());
        });
        let io_err = mailbox.submit_typing(LongLinkTypingFrame {
            status: TypingStatus::Typing,
            receiver: "wxid_peer_001".into(),
            ticket: vec![1],
        });
        worker.join().unwrap();
        assert!(matches!(io_err, LongLinkTypingOutcome::Sent(Err(_))));

        mailbox.close();
        let closed = mailbox.submit_typing(LongLinkTypingFrame {
            status: TypingStatus::StopTyping,
            receiver: "wxid_peer_001".into(),
            ticket: vec![7, 8, 9],
        });
        assert!(matches!(closed, LongLinkTypingOutcome::NotSent));
    }
}
