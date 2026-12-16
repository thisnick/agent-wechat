//! Persistent notifications share the account owner, not a saved credential copy.
use super::*;
use crate::{errors::AccountInterrupted, push, wire};

/// Persistent asynchronous account notification connection backed by a
/// pluggable [`crate::transport::ProtocolTransport`].
///
/// Requests and notification waits enforce the same account admission,
/// credential-generation, and handoff barriers as ordinary account operations.
/// Reconnect after a credential renewal supersedes the connection's generation.
/// Methods take `&mut self` and run inline on the connection stream; do not
/// cancel an in-flight `heartbeat`, `sync`, or `send_sticker_chunk_raw` call
/// after submission (close and reconnect if dropped).
pub struct AsyncPushConnection {
    client: NativeClient,
    connection: push::AsyncConnection,
    clock: Arc<dyn crate::transport::Clock>,
    credential_generation: u64,
}

impl NativeClient {
    /// Open an authenticated asynchronous notification connection using this
    /// client's [`crate::transport::ProtocolTransport`].
    ///
    /// Creating the connection does not start a background task or loop; call
    /// [`AsyncPushConnection::poll`] to wait for incoming notifications.
    pub async fn open_push_connection(&self) -> Result<AsyncPushConnection> {
        let transport = self.transport.clone();
        let owner = self.owned_account()?;
        let (exchange, state) = owner
            .begin()
            .map_err(|error| error.context(NativeRequestNotSubmitted))?;
        let credential_generation = exchange.credential_generation;
        exchange
            .check()
            .map_err(|error| error.context(NativeRequestNotSubmitted))?;
        let connection = push::AsyncConnection::open(
            &state,
            self.options.timeout,
            self.options.receive_budget,
            &*transport.streams,
            transport.clock.clone(),
        )
        .await?;
        // No business operation has been submitted by opening a socket.
        if let Err(error) = exchange.check() {
            let _ = connection.close().await;
            return Err(error.context(NativeRequestNotSubmitted));
        }
        Ok(AsyncPushConnection {
            client: self.clone(),
            connection,
            clock: transport.clock,
            credential_generation,
        })
    }
}

impl AsyncPushConnection {
    /// Send a long-link heartbeat (CGI 518 / command 238) and associate the
    /// authenticated account with this persistent connection.
    pub async fn heartbeat(&mut self, cursor: &[u8]) -> Result<wire::Heartbeat> {
        let (exchange, mut state) = begin_push_request(&self.client, self.credential_generation)?;
        let result = self
            .connection
            .heartbeat_guarded(&mut state, cursor, || {
                exchange
                    .check()
                    .map_err(|error| error.context(NativeRequestNotSubmitted))
            })
            .await;
        finish_push_exchange(exchange, &state, result)
    }

    /// Send a one-way typing or voice-recording indicator frame (`cmdId = 636`)
    /// on this long link without awaiting a reply.
    pub async fn send_typing(
        &mut self,
        status: crate::typing::TypingStatus,
        receiver: &str,
        ticket: &[u8],
    ) -> Result<u32> {
        let (exchange, state) = begin_push_request(&self.client, self.credential_generation)?;
        let seq = self
            .clock
            .unix_time_secs()
            .map_err(|error| error.context(NativeRequestNotSubmitted))?;
        let payload = crate::typing::encode_typing_send(&state, seq, status, receiver, ticket)
            .map_err(|error| error.context(NativeRequestNotSubmitted))?;
        let result = self
            .connection
            .send_one_way_guarded(crate::typing::SEND_COMMAND, &payload, || {
                exchange
                    .check()
                    .map_err(|error| error.context(NativeRequestNotSubmitted))
            })
            .await;
        finish_push_exchange(exchange, &state, result)
    }

    /// Submit one journaled sticker probe or byte continuation on this long
    /// link, returning raw bytes for durable retention before validating.
    pub async fn send_sticker_chunk_raw(
        &mut self,
        chunk: &crate::sticker_send::StickerSendChunk<'_>,
    ) -> Result<Vec<u8>> {
        self.send_sticker_chunk_raw_with_size(
            chunk,
            crate::sticker_send::StickerChunkSize::Standard,
        )
        .await
    }

    /// Submit one journaled sticker probe or byte continuation on this long
    /// link, encoded with `size`. Retain the raw reply before validating it
    /// with the same size's `decode_acknowledgement`.
    pub async fn send_sticker_chunk_raw_with_size(
        &mut self,
        chunk: &crate::sticker_send::StickerSendChunk<'_>,
        size: crate::sticker_send::StickerChunkSize,
    ) -> Result<Vec<u8>> {
        self.send_sticker_chunk_with_quote_raw(chunk, size, None)
            .await
    }

    /// Submit one journaled sticker probe or byte continuation on this long
    /// link, encoded with `size` and optionally carrying a compact reply
    /// reference. Retain the raw reply before validating it with the same
    /// size's `decode_acknowledgement`.
    pub async fn send_sticker_chunk_with_quote_raw(
        &mut self,
        chunk: &crate::sticker_send::StickerSendChunk<'_>,
        size: crate::sticker_send::StickerChunkSize,
        quote: Option<crate::media_send::MediaQuote>,
    ) -> Result<Vec<u8>> {
        let (exchange, mut state) = begin_push_request(&self.client, self.credential_generation)?;
        let result = self
            .connection
            .sticker_chunk_guarded(&mut state, chunk, size, quote, || {
                exchange
                    .check()
                    .map_err(|error| error.context(NativeRequestNotSubmitted))
            })
            .await;
        finish_push_exchange(exchange, &state, result)
    }

    /// Fetch one NewSync page over this long-link connection (CGI 138 / command 121).
    pub async fn sync(&mut self, cursor: &[u8], scene: u32) -> Result<wire::SyncBatch> {
        let (exchange, mut state) = begin_push_request(&self.client, self.credential_generation)?;
        let result = self
            .connection
            .sync_guarded(&mut state, cursor, scene, || {
                exchange
                    .check()
                    .map_err(|error| error.context(NativeRequestNotSubmitted))
            })
            .await;
        finish_push_exchange(exchange, &state, result)
    }

    /// Wait up to `timeout` (at most 300s) for the next push notification while
    /// observing account shutdown and credential renewals promptly.
    pub async fn poll(&mut self, timeout: Duration) -> Result<Option<push::Notification>> {
        ensure!(
            !timeout.is_zero() && timeout <= Duration::from_secs(300),
            "Invalid account notification timeout"
        );
        let (exchange, state) = begin_push_request(&self.client, self.credential_generation)?;
        let owner = self.client.owned_account()?.clone();
        let timeout_ms = u64::try_from(timeout.as_millis())
            .unwrap_or(u64::MAX)
            .max(1);
        let deadline_ms = self.clock.monotonic_ms().saturating_add(timeout_ms);
        let mut waited = false;
        let result = loop {
            if let Err(error) = exchange.check() {
                if !waited {
                    break Err(error.context(NativeRequestNotSubmitted));
                }
                let message = "Account notification session superseded";
                let err = match AccountInterrupted::find(&error) {
                    Some(reason) => reason.because(message),
                    None => anyhow::anyhow!(message),
                };
                break Err(err);
            }
            let now = self.clock.monotonic_ms();
            if now >= deadline_ms {
                break Ok(None);
            }
            let slice = Duration::from_millis(deadline_ms - now).min(Duration::from_secs(1));
            waited = true;
            let step = tokio::select! {
                biased;
                () = owner.stopped() => {
                    let message = "Account notification session superseded";
                    let reason = exchange
                        .check()
                        .err()
                        .and_then(|e| AccountInterrupted::find(&e))
                        .unwrap_or(AccountInterrupted::Stopped);
                    break Err(reason.because(message));
                }
                res = self.connection.poll(slice) => res,
            };
            let notification = match step {
                Ok(n) => n,
                Err(error) => break Err(error),
            };
            if let Err(error) = exchange.check() {
                let message = "Account notification session superseded";
                let err = match AccountInterrupted::find(&error) {
                    Some(reason) => reason.because(message),
                    None => anyhow::anyhow!(message),
                };
                break Err(err);
            }
            if notification.is_some() {
                break Ok(notification);
            }
        };
        finish_push_exchange(exchange, &state, result)
    }

    /// Best-effort graceful close of the underlying stream.
    pub async fn close(self) -> Result<()> {
        self.connection.close().await
    }
}

fn finish_push_exchange<T>(
    exchange: Exchange,
    state: &AccountState,
    result: Result<T>,
) -> Result<T> {
    let accepted = exchange.accept_cookie(state);
    match result {
        Ok(value) => {
            accepted?;
            Ok(value)
        }
        Err(error) => match accepted {
            Ok(()) => Err(error),
            Err(account_error) => Err(error.context(account_error)),
        },
    }
}

fn begin_push_request(client: &NativeClient, connected: u64) -> Result<(Exchange, AccountState)> {
    let (exchange, state) = client
        .owned_account()?
        .begin()
        .map_err(|error| error.context(NativeRequestNotSubmitted))?;
    if exchange.credential_generation != connected {
        return Err(AccountInterrupted::CredentialsSuperseded
            .because("Account notification credentials superseded"));
    }
    Ok((exchange, state))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn renewal_with_identical_keys_invalidates_an_existing_notification_transport() {
        let client = super::super::tests::client();
        let (first, _) = begin_push_request(&client, 0).unwrap();
        drop(first);
        let (renewal, same_credentials) = client.owned_account().unwrap().begin().unwrap();
        renewal.accept_credentials(same_credentials).unwrap();
        drop(renewal);
        let error = begin_push_request(&client, 0).err().unwrap();
        assert_eq!(
            AccountInterrupted::find(&error),
            Some(AccountInterrupted::CredentialsSuperseded)
        );
        assert_eq!(
            error.to_string(),
            "Account notification credentials superseded"
        );
        let (current, _) = begin_push_request(&client, 1).unwrap();
        drop(current);
        client.stop().unwrap();
        let error = begin_push_request(&client, 1).err().unwrap();
        assert!(error.is::<NativeRequestNotSubmitted>());
        assert_eq!(
            AccountInterrupted::find(&error),
            Some(AccountInterrupted::Stopped)
        );
        assert_eq!(client.account_status().unwrap().in_flight, 0);
    }

    fn renew(client: &NativeClient) {
        let (renewal, same_credentials) = client.owned_account().unwrap().begin().unwrap();
        renewal.accept_credentials(same_credentials).unwrap();
    }

    #[test]
    fn transfer_before_a_request_reports_transferred() {
        let client = super::super::tests::client();
        client.stop().unwrap();
        client.owned_account().unwrap().lock().unwrap().lifecycle = AccountLifecycle::Transferred;
        let error = begin_push_request(&client, 0).err().unwrap();
        assert_eq!(
            AccountInterrupted::find(&error),
            Some(AccountInterrupted::Transferred)
        );
    }

    #[tokio::test]
    async fn async_push_poll_interrupted_after_wait_omits_not_submitted_and_closes() {
        use crate::transport::{AsyncByteStream, Clock, ReadOutcome, TransportFuture};
        use std::sync::atomic::{AtomicU64, AtomicUsize};

        struct StepClock(AtomicU64);
        impl Clock for StepClock {
            fn monotonic_ms(&self) -> u64 {
                self.0.load(Ordering::Acquire)
            }
            fn unix_time_ms(&self) -> Result<u64> {
                Ok(1_700_000_000_000 + self.monotonic_ms())
            }
        }

        struct SliceInterruptStream {
            calls: AtomicUsize,
            clock: Arc<StepClock>,
            on_timeout: Mutex<Option<Box<dyn FnOnce() + Send>>>,
            closed: Arc<AtomicBool>,
        }
        impl AsyncByteStream for SliceInterruptStream {
            fn read<'a>(
                &'a mut self,
                _buf: &'a mut [u8],
                _timeout: Duration,
            ) -> TransportFuture<'a, Result<ReadOutcome>> {
                let n = self.calls.fetch_add(1, Ordering::AcqRel);
                if n == 0 {
                    self.clock.0.fetch_add(1_000, Ordering::AcqRel);
                    if let Some(cb) = self.on_timeout.lock().unwrap().take() {
                        cb();
                    }
                }
                Box::pin(async { Ok(ReadOutcome::TimedOut) })
            }
            fn write_all<'a>(
                &'a mut self,
                _buf: &'a [u8],
                _timeout: Duration,
            ) -> TransportFuture<'a, Result<()>> {
                Box::pin(async { Ok(()) })
            }
            fn close<'a>(&'a mut self) -> TransportFuture<'a, Result<()>> {
                self.closed.store(true, Ordering::Release);
                Box::pin(async { Ok(()) })
            }
        }

        for (interrupt_with_stop, expected_reason) in [
            (false, AccountInterrupted::CredentialsSuperseded),
            (true, AccountInterrupted::Stopped),
        ] {
            let client = super::super::tests::client();
            let clock = Arc::new(StepClock(AtomicU64::new(100)));
            let closed = Arc::new(AtomicBool::new(false));
            let handle = client.clone();
            let stream = SliceInterruptStream {
                calls: AtomicUsize::new(0),
                clock: clock.clone(),
                on_timeout: Mutex::new(Some(Box::new(move || {
                    if interrupt_with_stop {
                        handle.stop().unwrap();
                    } else {
                        renew(&handle);
                    }
                }))),
                closed: closed.clone(),
            };
            let session = crate::mmtls::tests::async_session_for_test(
                Box::new(stream),
                clock.clone(),
                vec![1; 16],
                vec![2; 12],
            );
            let mut push_conn = AsyncPushConnection {
                client: client.clone(),
                connection: push::AsyncConnection::from_session_for_test(session, clock.clone()),
                clock,
                credential_generation: 0,
            };
            let err = push_conn.poll(Duration::from_secs(5)).await.unwrap_err();
            assert_eq!(AccountInterrupted::find(&err), Some(expected_reason));
            assert!(!err.is::<NativeRequestNotSubmitted>());
            assert!(format!("{err:#}").contains("Account notification session superseded"));
            assert_eq!(client.account_status().unwrap().in_flight, 0);
            push_conn.close().await.unwrap();
            assert!(closed.load(Ordering::Acquire));
        }
    }

    /// A poll that nothing interrupts returns the notification it received,
    /// or `None` once its timeout has passed.
    #[tokio::test]
    async fn async_push_poll_returns_its_notification_or_times_out() {
        use crate::transport::{AsyncByteStream, Clock, ReadOutcome, TransportFuture};
        use std::sync::atomic::AtomicU64;

        struct StepClock(AtomicU64);
        impl Clock for StepClock {
            fn monotonic_ms(&self) -> u64 {
                self.0.load(Ordering::Acquire)
            }
            fn unix_time_ms(&self) -> Result<u64> {
                Ok(1_700_000_000_000 + self.monotonic_ms())
            }
        }

        /// Delivers `record` once, then lets each read wait out its timeout.
        struct OneRecordStream {
            record: Option<Vec<u8>>,
            clock: Arc<StepClock>,
        }
        impl AsyncByteStream for OneRecordStream {
            fn read<'a>(
                &'a mut self,
                buf: &'a mut [u8],
                timeout: Duration,
            ) -> TransportFuture<'a, Result<ReadOutcome>> {
                let outcome = match self.record.take() {
                    Some(record) => {
                        buf[..record.len()].copy_from_slice(&record);
                        ReadOutcome::Bytes(record.len())
                    }
                    None => {
                        self.clock
                            .0
                            .fetch_add(timeout.as_millis() as u64, Ordering::AcqRel);
                        ReadOutcome::TimedOut
                    }
                };
                Box::pin(async move { Ok(outcome) })
            }
            fn write_all<'a>(
                &'a mut self,
                _buf: &'a [u8],
                _timeout: Duration,
            ) -> TransportFuture<'a, Result<()>> {
                Box::pin(async { Ok(()) })
            }
            fn close<'a>(&'a mut self) -> TransportFuture<'a, Result<()>> {
                Box::pin(async { Ok(()) })
            }
        }

        let client = super::super::tests::client();
        let clock = Arc::new(StepClock(AtomicU64::new(100)));
        let (key, iv) = (vec![1; 16], vec![2; 12]);
        // One new-message push (command 24, selector 6) as the first server
        // record after the handshake.
        let packet = crate::mmtls::pack_longlink(24, 0, &6u32.to_be_bytes()).unwrap();
        let record = crate::mmtls::seal(0x17, &packet, &key, &iv, 5).unwrap();
        let stream = OneRecordStream {
            record: Some(record),
            clock: clock.clone(),
        };
        let session =
            crate::mmtls::tests::async_session_for_test(Box::new(stream), clock.clone(), key, iv);
        let mut push_conn = AsyncPushConnection {
            client: client.clone(),
            connection: push::AsyncConnection::from_session_for_test(session, clock.clone()),
            clock: clock.clone(),
            credential_generation: 0,
        };
        let received = push_conn.poll(Duration::from_secs(5)).await.unwrap();
        assert_eq!(
            received,
            Some(push::Notification {
                command: 24,
                selector: 6
            })
        );
        let before = clock.monotonic_ms();
        let quiet = push_conn.poll(Duration::from_secs(3)).await.unwrap();
        assert_eq!(quiet, None);
        assert_eq!(clock.monotonic_ms() - before, 3_000);
        assert_eq!(client.account_status().unwrap().in_flight, 0);
    }
}
