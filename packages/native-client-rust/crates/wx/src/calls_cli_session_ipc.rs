//! Steps of the session's IPC server: admitting a request, following events,
//! running one request and matching a `wait` filter.
use super::*;

type MediaWatch = watch::Receiver<Option<(String, MediaInspectionReport)>>;

/// Write one NDJSON line to an IPC peer, ignoring a closed peer.
async fn write_ipc_line<W: tokio::io::AsyncWrite + Unpin>(writer: &mut W, msg: &Value) {
    let _ = writer
        .write_all(format!("{}\n", serde_json::to_string(msg).unwrap_or_default()).as_bytes())
        .await;
}

/// Parse the request line and check its secret; on failure tell the peer why
/// and return `None`.
pub(super) async fn admit_request<W: tokio::io::AsyncWrite + Unpin>(
    line: &str,
    expected_secret: Option<&str>,
    writer: &mut W,
) -> Option<Value> {
    if line.len() > MAX_IPC_LINE_BYTES {
        let msg = ipc_err(None, "invalid_arguments", "IPC request exceeds size limit");
        write_ipc_line(writer, &msg).await;
        return None;
    }
    let req: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(err) => {
            let msg = ipc_err(None, "invalid_arguments", format!("invalid JSON: {err}"));
            write_ipc_line(writer, &msg).await;
            return None;
        }
    };
    if let Some(secret) = expected_secret {
        let provided = req.get("secret").and_then(Value::as_str).unwrap_or("");
        if provided.len() != secret.len()
            || provided
                .bytes()
                .zip(secret.bytes())
                .fold(0u8, |acc, (a, b)| acc | (a ^ b))
                != 0
        {
            let msg = ipc_err(None, "unauthorized", "invalid IPC secret");
            write_ipc_line(writer, &msg).await;
            return None;
        }
    }
    Some(req)
}

/// `events.follow`: stream buffered and new events until the peer leaves or
/// the session stops.
pub(super) async fn follow_events<R, W>(
    bus: &Arc<SharedEventBus>,
    req: &Value,
    writer: &mut W,
    peer_reader: &mut R,
) where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
{
    let _waiter = bus.enter_waiter();
    let after = req.get("after").and_then(Value::as_u64).unwrap_or(0);
    let mut rx = bus.subscribe();
    let mut last_sent = after;
    for ev in bus.events_after(after, EVENT_BUFFER_CAP) {
        if let Some(s) = ev["seq"].as_u64() {
            last_sent = last_sent.max(s);
        }
        let text = format!("{}\n", serde_json::to_string(&ev).unwrap_or_default());
        if writer.write_all(text.as_bytes()).await.is_err() {
            return;
        }
    }
    let _ = writer.flush().await;
    let mut eof_buf = [0u8; 64];
    loop {
        tokio::select! {
            read = peer_reader.read(&mut eof_buf) => {
                match read {
                    Ok(0) | Err(_) => return,
                    Ok(_) => {}
                }
            }
            ev = rx.recv() => match ev {
                Ok(ev) => {
                    let seq = ev["seq"].as_u64().unwrap_or(0);
                    if seq <= last_sent {
                        continue;
                    }
                    last_sent = seq;
                    let stopped = ev["type"].as_str() == Some("session.stopped");
                    let text = format!("{}\n", serde_json::to_string(&ev).unwrap_or_default());
                    if writer.write_all(text.as_bytes()).await.is_err() {
                        return;
                    }
                    let _ = writer.flush().await;
                    if stopped {
                        return;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    for ev in bus.events_after(last_sent, EVENT_BUFFER_CAP) {
                        let seq = ev["seq"].as_u64().unwrap_or(0);
                        if seq <= last_sent {
                            continue;
                        }
                        last_sent = seq;
                        let stopped = ev["type"].as_str() == Some("session.stopped");
                        let text = format!("{}\n", serde_json::to_string(&ev).unwrap_or_default());
                        if writer.write_all(text.as_bytes()).await.is_err() {
                            return;
                        }
                        let _ = writer.flush().await;
                        if stopped {
                            return;
                        }
                    }
                }
                Err(broadcast::error::RecvError::Closed) => return,
            }
        }
    }
}

/// Run one request; `None` when the peer left while a `wait` was running.
pub(super) async fn run_request<R: tokio::io::AsyncRead + Unpin>(
    req: Value,
    bus: &Arc<SharedEventBus>,
    cmd_tx: &mpsc::Sender<EngineCommand>,
    peer_reader: &mut R,
    stop_flushed_tx: &mut Option<oneshot::Sender<()>>,
) -> Option<Result<Value>> {
    let op = req.get("op").and_then(Value::as_str).unwrap_or("");
    let result = if op == "events" {
        let after = req.get("after").and_then(Value::as_u64).unwrap_or(0);
        let limit = req
            .get("limit")
            .and_then(Value::as_u64)
            .unwrap_or(200)
            .min(EVENT_BUFFER_CAP as u64) as usize;
        Ok(json!({
            "eventSeq": bus.current_seq(),
            "events": bus.events_after(after, limit),
        }))
    } else if op == "wait" {
        let mut eof_buf = [0u8; 64];
        let wait_fut = run_wait_request(bus, &req);
        tokio::pin!(wait_fut);
        loop {
            tokio::select! {
                res = &mut wait_fut => break res,
                read = peer_reader.read(&mut eof_buf) => {
                    match read {
                        Ok(0) | Err(_) => return None,
                        Ok(_) => {}
                    }
                }
            }
        }
    } else {
        let (tx, rx) = oneshot::channel();
        let flushed = if op == "stop" {
            let (ftx, frx) = oneshot::channel();
            *stop_flushed_tx = Some(ftx);
            Some(frx)
        } else {
            None
        };
        if cmd_tx
            .send(EngineCommand {
                request: req,
                reply: tx,
                flushed,
            })
            .await
            .is_err()
        {
            Err(anyhow!("call session stopped"))
        } else {
            rx.await
                .unwrap_or_else(|_| Err(anyhow!("call session stopped")))
        }
    };
    Some(result)
}

/// The progress of one `wait` request against its filter.
pub(super) struct WaitMatch<'a> {
    pub(super) args: &'a SessionWaitArgs,
    pub(super) wait_media_only: bool,
    pub(super) matched_event: Option<Value>,
    pub(super) last_seen: u64,
}

impl WaitMatch<'_> {
    /// Fast path: check already-buffered events after `args.after`.
    pub(super) fn scan_buffered(
        &mut self,
        bus: &Arc<SharedEventBus>,
        media_rx: &MediaWatch,
    ) -> Option<Result<Value>> {
        if !self.wait_media_only {
            for ev in bus.events_after(self.args.after, EVENT_BUFFER_CAP) {
                if let Some(seq) = ev["seq"].as_u64() {
                    self.last_seen = self.last_seen.max(seq);
                }
                if self.args.matches_event(&ev) {
                    if !self.args.has_media_predicate() {
                        return Some(Ok(json!({
                            "matched": true,
                            "eventSeq": ev["seq"],
                            "event": ev,
                        })));
                    }
                    self.matched_event = Some(ev);
                    if let Some(entry) = media_rx.borrow().clone() {
                        if matches_media_entry(self.args, &entry) {
                            return Some(Ok(json!({
                                "matched": true,
                                "eventSeq": bus.current_seq(),
                                "event": self.matched_event,
                                "media": entry.1,
                            })));
                        }
                    }
                    break;
                }
            }
        } else if let Some(entry) = media_rx.borrow().clone() {
            if matches_media_entry(self.args, &entry) {
                return Some(Ok(json!({
                    "matched": true,
                    "eventSeq": bus.current_seq(),
                    "media": entry.1,
                })));
            }
        }
        None
    }

    pub(super) fn timeout_error(&self, bus: &SharedEventBus) -> anyhow::Error {
        failure(
            3,
            "wait_timeout",
            &format!(
                "timed out after {}s waiting for matching call event (lastSeq={})",
                self.args.timeout,
                bus.current_seq()
            ),
        )
    }

    /// Apply one broadcast event, or re-scan the buffer after a lag; the
    /// answer when the wait is over.
    pub(super) fn on_broadcast(
        &mut self,
        ev: Result<Value, broadcast::error::RecvError>,
        bus: &Arc<SharedEventBus>,
        media_rx: &MediaWatch,
    ) -> Option<Result<Value>> {
        match ev {
            Ok(ev) => {
                let seq = ev["seq"].as_u64().unwrap_or(0);
                if seq <= self.last_seen {
                    return None;
                }
                self.last_seen = seq;
                let after_start = seq > self.args.after;
                self.observe(ev, seq, after_start, bus, media_rx)
            }
            Err(broadcast::error::RecvError::Lagged(_)) => {
                // Re-scan the ring buffer so lagged subscribers do not miss matching events.
                for ev in bus.events_after(self.last_seen, EVENT_BUFFER_CAP) {
                    let seq = ev["seq"].as_u64().unwrap_or(0);
                    if seq <= self.last_seen {
                        continue;
                    }
                    self.last_seen = seq;
                    if let Some(done) = self.observe(ev, seq, true, bus, media_rx) {
                        return Some(done);
                    }
                }
                None
            }
            Err(broadcast::error::RecvError::Closed) => {
                Some(Err(failure(3, "session_stopped", "call session closed")))
            }
        }
    }

    /// Check one new event. `after_start` is false for a live event at or
    /// before `args.after`, which may still end the wait as `session.stopped`.
    fn observe(
        &mut self,
        ev: Value,
        seq: u64,
        after_start: bool,
        bus: &Arc<SharedEventBus>,
        media_rx: &MediaWatch,
    ) -> Option<Result<Value>> {
        if ev["type"].as_str() == Some("session.stopped") {
            if !self.wait_media_only && after_start && self.args.matches_event(&ev) {
                return Some(Ok(json!({
                    "matched": true,
                    "eventSeq": seq,
                    "event": ev,
                })));
            }
            return Some(Err(failure(
                3,
                "session_stopped",
                "call session stopped before a matching event arrived",
            )));
        }
        if !self.wait_media_only
            && self.matched_event.is_none()
            && after_start
            && self.args.matches_event(&ev)
        {
            if !self.args.has_media_predicate() {
                return Some(Ok(json!({
                    "matched": true,
                    "eventSeq": seq,
                    "event": ev,
                })));
            }
            self.matched_event = Some(ev);
            if let Some(entry) = media_rx.borrow().clone() {
                if matches_media_entry(self.args, &entry) {
                    return Some(Ok(json!({
                        "matched": true,
                        "eventSeq": bus.current_seq(),
                        "event": self.matched_event,
                        "media": entry.1,
                    })));
                }
            }
        }
        None
    }
}

/// Stream NDJSON lines from a session IPC follower connection until EOF or
/// Ctrl-C, keeping one registered Ctrl-C listener for the whole loop.
pub(super) async fn follow_ipc_lines<R>(reader: R) -> Result<()>
where
    R: tokio::io::AsyncRead + Unpin,
{
    let ctrl_c = crate::ctrl_c::CtrlC::register()?;
    follow_ipc_lines_with(reader, ctrl_c, |line| {
        println!("{line}");
    })
    .await
}

async fn follow_ipc_lines_with<R>(
    reader: R,
    mut ctrl_c: crate::ctrl_c::CtrlC,
    mut emit: impl FnMut(&str),
) -> Result<()>
where
    R: tokio::io::AsyncRead + Unpin,
{
    if ctrl_c.check()? {
        return Ok(());
    }
    let mut lines = BufReader::new(reader).lines();
    loop {
        tokio::select! {
            biased;
            result = &mut ctrl_c => {
                result?;
                break Ok(());
            }
            line = lines.next_line() => {
                let Some(line) = line? else { break Ok(()); };
                emit(&line);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn follow_ipc_lines_sees_sigint_delivered_while_emitting_line() {
        let (mut writer, reader) = tokio::io::duplex(4096);
        writer.write_all(b"first\nsecond\n").await.unwrap();
        let (tx, _) = tokio::sync::broadcast::channel(4);
        let ctrl_c =
            crate::ctrl_c::CtrlC::from_future(crate::ctrl_c::simulated_sigint(tx.clone())).unwrap();

        let mut emitted = Vec::new();
        let tx_emit = tx.clone();
        follow_ipc_lines_with(reader, ctrl_c, |line| {
            emitted.push(line.to_owned());
            // Deliver SIGINT inside the loop body, outside select!.
            assert_eq!(tx_emit.receiver_count(), 1);
            assert_eq!(tx_emit.send(()).unwrap(), 1);
        })
        .await
        .unwrap();

        assert_eq!(emitted, vec!["first"]);
        drop(writer);
    }
}
