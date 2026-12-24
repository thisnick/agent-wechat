//! Tracks accepted TCP streams on Windows so lingering peers cannot pin a port
//! in `FIN_WAIT_2` and block an immediate `SO_EXCLUSIVEADDRUSE` restart.
//!
//! Normal requests close gracefully. If the server closes a socket while the
//! hub is running (for example after a `Connection: close` response) before the
//! peer has sent `FIN`, a bounded background reaper holds the handle until the
//! peer closes cleanly, the `FIN_WAIT_2` window elapses, or hub shutdown enters
//! its final abort phase. Once hub shutdown starts, pending TLS handshakes are
//! cancelled at once and in-progress requests finish under the server's normal
//! graceful-shutdown waits. After the listeners exit, any remaining closing or
//! pre-shutdown lingering sockets whose peer has not yet sent `FIN` are drained
//! concurrently for a brief window and then closed abortively via `SO_LINGER`
//! (`Duration::ZERO`), sending TCP `RST` and releasing the port at once.

use std::{
    collections::VecDeque,
    future::Future,
    io,
    net::SocketAddr,
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpStream},
    runtime::Handle,
    sync::{oneshot, watch, Notify},
};

/// How long a server-closed socket dropped while the hub is running (such as a
/// `Connection: close` response whose peer has not yet sent `FIN`) waits for
/// peer close before aborting. Matches Windows's default `FIN_WAIT_2` timeout
/// so slow clients draining buffered bytes are not reset while the hub runs;
/// hub shutdown wakes all tracked sockets immediately via `Phase::Aborting`.
const PRE_SHUTDOWN_DRAIN: Duration = Duration::from_secs(120);
/// Maximum concurrent pre-shutdown lingering sockets retained by background
/// reapers so a flood of unclosed `Connection: close` peers cannot exhaust FDs.
const MAX_PRE_SHUTDOWN_DRAIN: usize = 256;
/// Maximum unexpected post-close bytes drained while waiting for peer `FIN`
/// (enough for a TLS `close_notify` alert, bounded against flooding peers).
const MAX_DRAIN_DISCARD_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Running,
    Draining,
    Aborting,
}

struct State {
    phase: Phase,
    drained: bool,
    pending_close: Vec<TcpStream>,
    next_reaper_id: u64,
    reapers: VecDeque<(u64, oneshot::Sender<()>)>,
}

pub(crate) struct ShutdownSockets {
    state: Mutex<State>,
    phase_tx: watch::Sender<Phase>,
    external_stopping: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    runtime: Option<Handle>,
    max_pre_shutdown_drain: usize,
    active_handshakes: AtomicUsize,
    active_reapers: AtomicUsize,
    idle_notify: Notify,
}

impl ShutdownSockets {
    #[cfg(test)]
    pub(crate) fn new() -> Arc<Self> {
        Self::build(None, MAX_PRE_SHUTDOWN_DRAIN)
    }

    #[cfg(test)]
    fn with_max_reapers(limit: usize) -> Arc<Self> {
        Self::build(None, limit)
    }

    pub(crate) fn with_external_stop(
        external_stopping: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Arc<Self> {
        Self::build(Some(Arc::new(external_stopping)), MAX_PRE_SHUTDOWN_DRAIN)
    }

    fn build(
        external_stopping: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
        max_pre_shutdown_drain: usize,
    ) -> Arc<Self> {
        let (phase_tx, _) = watch::channel(Phase::Running);
        Arc::new(Self {
            state: Mutex::new(State {
                phase: Phase::Running,
                drained: false,
                pending_close: Vec::new(),
                next_reaper_id: 0,
                reapers: VecDeque::new(),
            }),
            phase_tx,
            external_stopping,
            runtime: Handle::try_current().ok(),
            max_pre_shutdown_drain,
            active_handshakes: AtomicUsize::new(0),
            active_reapers: AtomicUsize::new(0),
            idle_notify: Notify::new(),
        })
    }

    pub(crate) fn begin_shutdown(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.phase == Phase::Running {
            state.phase = Phase::Draining;
            let _ = self.phase_tx.send(Phase::Draining);
        }
    }

    fn is_externally_stopping(&self) -> bool {
        self.external_stopping.as_ref().is_some_and(|check| check())
    }

    fn is_shutting_down(&self) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).phase != Phase::Running
            || self.is_externally_stopping()
    }

    pub(crate) fn track(self: &Arc<Self>, stream: TcpStream) -> TrackedTcpStream {
        TrackedTcpStream {
            inner: Some(stream),
            tracker: Arc::clone(self),
            peer_closed: false,
            write_shutdown: false,
        }
    }

    fn defer_or_abort(&self, stream: TcpStream) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !state.drained {
            state.pending_close.push(stream);
            return;
        }
        drop(state);
        let _ = stream.set_zero_linger();
    }

    /// Cancels any remaining in-progress TLS handshakes, wakes any pre-shutdown
    /// lingering-socket reapers, waits up to `grace` concurrently for each
    /// closing socket's peer to send `FIN`, and closes any still-open sockets
    /// abortively with zero linger. Switches the tracker to `Aborting` so any
    /// straggler dropped afterwards (for example during runtime shutdown) also
    /// closes abortively.
    pub(crate) async fn drain_or_abort(&self, grace: Duration) {
        let deadline = tokio::time::Instant::now() + grace;
        let mut streams = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.phase = Phase::Aborting;
            let _ = self.phase_tx.send(Phase::Aborting);
            std::mem::take(&mut state.pending_close)
        };

        // Wait (bounded by `deadline`) for cancelled handshake tasks and woken
        // pre-shutdown reapers to hand back or abort their sockets.
        let _ = tokio::time::timeout_at(deadline, async {
            loop {
                let notified = self.idle_notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if self.active_handshakes.load(Ordering::Acquire) == 0
                    && self.active_reapers.load(Ordering::Acquire) == 0
                {
                    break;
                }
                notified.await;
            }
        })
        .await;

        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.drained = true;
            streams.extend(std::mem::take(&mut state.pending_close));
        }

        if streams.is_empty() {
            return;
        }
        let mut handles = Vec::with_capacity(streams.len());
        for stream in streams {
            handles.push(tokio::spawn(async move {
                let guarded = AbortOnDrop(Some(stream));
                let closed_by_peer = wait_for_peer_close(guarded.stream(), deadline).await;
                if closed_by_peer {
                    drop(guarded.into_clean());
                }
            }));
        }
        for handle in handles {
            let _ = handle.await;
        }
    }
}

/// Closes the wrapped socket abortively (`SO_LINGER=0` -> TCP `RST`) on drop
/// unless explicitly disarmed via [`AbortOnDrop::into_clean`], so even a
/// cancelled reaper or drain task cannot leave a lingering `FIN_WAIT_2` socket.
struct AbortOnDrop(Option<TcpStream>);

impl AbortOnDrop {
    fn stream(&self) -> &TcpStream {
        self.0
            .as_ref()
            .expect("AbortOnDrop stream accessed before disarming")
    }

    fn into_clean(mut self) -> Option<TcpStream> {
        self.0.take()
    }
}

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        if let Some(stream) = self.0.take() {
            let _ = stream.set_zero_linger();
        }
    }
}

struct HandshakeGuard {
    tracker: Arc<ShutdownSockets>,
}

impl HandshakeGuard {
    fn enter(tracker: Arc<ShutdownSockets>) -> Self {
        tracker.active_handshakes.fetch_add(1, Ordering::AcqRel);
        Self { tracker }
    }
}

impl Drop for HandshakeGuard {
    fn drop(&mut self) {
        if self
            .tracker
            .active_handshakes
            .fetch_sub(1, Ordering::AcqRel)
            == 1
        {
            self.tracker.idle_notify.notify_waiters();
        }
    }
}

struct ReaperGuard {
    tracker: Arc<ShutdownSockets>,
    id: u64,
}

impl ReaperGuard {
    fn enter_locked(
        tracker: Arc<ShutdownSockets>,
        state: &mut State,
    ) -> (Self, oneshot::Receiver<()>, Option<oneshot::Sender<()>>) {
        let evicted = (state.reapers.len() >= tracker.max_pre_shutdown_drain)
            .then(|| state.reapers.pop_front().map(|(_, tx)| tx))
            .flatten();
        let id = state.next_reaper_id;
        state.next_reaper_id = state.next_reaper_id.wrapping_add(1);
        let (evict_tx, evict_rx) = oneshot::channel();
        state.reapers.push_back((id, evict_tx));
        tracker.active_reapers.fetch_add(1, Ordering::AcqRel);
        (Self { tracker, id }, evict_rx, evicted)
    }
}

impl Drop for ReaperGuard {
    fn drop(&mut self) {
        {
            let mut state = self.tracker.state.lock().unwrap_or_else(|e| e.into_inner());
            state.reapers.retain(|(entry_id, _)| *entry_id != self.id);
        }
        if self.tracker.active_reapers.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.tracker.idle_notify.notify_waiters();
        }
    }
}

enum ReaperOutcome {
    Shutdown,
    Evicted,
    PeerClosed,
    TimedOut,
}

async fn reap_pre_shutdown(
    tracker: Arc<ShutdownSockets>,
    stream: TcpStream,
    evict_rx: oneshot::Receiver<()>,
    _guard: ReaperGuard,
) {
    let guarded = AbortOnDrop(Some(stream));
    let mut phase_rx = tracker.phase_tx.subscribe();
    let deadline = tokio::time::Instant::now() + PRE_SHUTDOWN_DRAIN;
    let outcome = tokio::select! {
        biased;
        _ = phase_rx.wait_for(|phase| *phase == Phase::Aborting) => ReaperOutcome::Shutdown,
        _ = evict_rx => ReaperOutcome::Evicted,
        closed_by_peer = wait_for_peer_close(guarded.stream(), deadline) => {
            if closed_by_peer {
                ReaperOutcome::PeerClosed
            } else {
                ReaperOutcome::TimedOut
            }
        }
    };
    match outcome {
        ReaperOutcome::Shutdown => {
            if let Some(stream) = guarded.into_clean() {
                tracker.defer_or_abort(stream);
            }
        }
        ReaperOutcome::PeerClosed => {
            drop(guarded.into_clean());
        }
        ReaperOutcome::Evicted | ReaperOutcome::TimedOut => {}
    }
}

async fn wait_for_peer_close(stream: &TcpStream, deadline: tokio::time::Instant) -> bool {
    let mut buf = [0u8; 256];
    let mut discarded = 0usize;
    tokio::time::timeout_at(deadline, async {
        loop {
            if stream.readable().await.is_err() {
                return true;
            }
            match stream.try_read(&mut buf) {
                Ok(0) => return true,
                Ok(n) => {
                    discarded = discarded.saturating_add(n);
                    if discarded > MAX_DRAIN_DISCARD_BYTES {
                        return false;
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => continue,
                Err(_) => return true,
            }
        }
    })
    .await
    .unwrap_or(false)
}

fn shutdown_write(stream: &mut TcpStream) {
    let mut cx = Context::from_waker(std::task::Waker::noop());
    let _ = Pin::new(stream).poll_shutdown(&mut cx);
}

pub(crate) struct TrackedTcpStream {
    inner: Option<TcpStream>,
    tracker: Arc<ShutdownSockets>,
    peer_closed: bool,
    write_shutdown: bool,
}

impl AsyncRead for TrackedTcpStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let Some(stream) = self.inner.as_mut() else {
            return Poll::Ready(Ok(()));
        };
        let before = buf.filled().len();
        let had_capacity = buf.remaining() > 0;
        let poll = Pin::new(stream).poll_read(cx, buf);
        if let Poll::Ready(Ok(())) = &poll {
            if had_capacity && buf.filled().len() == before {
                self.peer_closed = true;
            }
        }
        poll
    }
}

impl AsyncWrite for TrackedTcpStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.inner.as_mut() {
            Some(stream) => Pin::new(stream).poll_write(cx, buf),
            None => Poll::Ready(Ok(0)),
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.inner.as_mut() {
            Some(stream) => Pin::new(stream).poll_flush(cx),
            None => Poll::Ready(Ok(())),
        }
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        // Send TCP FIN normally in every phase so polite keep-alive and
        // `Connection: close` clients see EOF and close cleanly within
        // milliseconds; if a peer never sends FIN, `drain_or_abort` still holds
        // the handle and aborts it via `SO_LINGER=0` (TCP RST).
        self.write_shutdown = true;
        match self.inner.as_mut() {
            Some(stream) => Pin::new(stream).poll_shutdown(cx),
            None => Poll::Ready(Ok(())),
        }
    }

    fn is_write_vectored(&self) -> bool {
        self.inner
            .as_ref()
            .is_some_and(AsyncWrite::is_write_vectored)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        match self.inner.as_mut() {
            Some(stream) => Pin::new(stream).poll_write_vectored(cx, bufs),
            None => Poll::Ready(Ok(0)),
        }
    }
}

impl Drop for TrackedTcpStream {
    fn drop(&mut self) {
        let Some(mut stream) = self.inner.take() else {
            return;
        };
        if self.peer_closed {
            return;
        }
        // Fast path: if the peer has already sent FIN (or reset), drop cleanly
        // without locking or spawning a pre-shutdown reaper.
        let mut probe = [0u8; 64];
        match stream.try_read(&mut probe) {
            Ok(0) => return,
            Err(err) if err.kind() != io::ErrorKind::WouldBlock => return,
            Ok(_) | Err(_) => {}
        }
        let externally_stopping = self.tracker.is_externally_stopping();
        let mut state = self.tracker.state.lock().unwrap_or_else(|e| e.into_inner());
        match state.phase {
            Phase::Running if !externally_stopping => {
                let handle = self
                    .tracker
                    .runtime
                    .clone()
                    .or_else(|| Handle::try_current().ok());
                if let Some(handle) = handle {
                    let (guard, evict_rx, evicted) =
                        ReaperGuard::enter_locked(Arc::clone(&self.tracker), &mut state);
                    drop(state);
                    if let Some(evict_tx) = evicted {
                        let _ = evict_tx.send(());
                    }
                    if !self.write_shutdown {
                        shutdown_write(&mut stream);
                    }
                    let tracker = Arc::clone(&self.tracker);
                    handle.spawn(reap_pre_shutdown(tracker, stream, evict_rx, guard));
                } else {
                    drop(state);
                    let _ = stream.set_zero_linger();
                }
            }
            Phase::Running | Phase::Draining => {
                // Force-dropped streams (for example TLS streams dropped when
                // `axum-server`'s 30 s grace expires or a handshake is cancelled)
                // skip `AsyncWrite::poll_shutdown`; half-close here so the peer
                // sees EOF immediately while we still keep the handle for
                // `drain_or_abort` if the peer never closes its side.
                if !self.write_shutdown {
                    shutdown_write(&mut stream);
                }
                state.pending_close.push(stream);
            }
            Phase::Aborting => {
                drop(state);
                let _ = stream.set_zero_linger();
            }
        }
    }
}

pub(crate) struct TrackedListener {
    inner: TcpListener,
    tracker: Arc<ShutdownSockets>,
}

impl TrackedListener {
    pub(crate) fn new(inner: TcpListener, tracker: Arc<ShutdownSockets>) -> Self {
        Self { inner, tracker }
    }
}

impl axum::serve::Listener for TrackedListener {
    type Io = TrackedTcpStream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        let (stream, addr) = axum::serve::Listener::accept(&mut self.inner).await;
        (self.tracker.track(stream), addr)
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.inner.local_addr()
    }
}

#[derive(Clone)]
pub(crate) struct TrackedAcceptor<A> {
    inner: A,
    tracker: Arc<ShutdownSockets>,
}

impl<A> TrackedAcceptor<A> {
    pub(crate) fn new(inner: A, tracker: Arc<ShutdownSockets>) -> Self {
        Self { inner, tracker }
    }
}

impl<A, S> axum_server::accept::Accept<TcpStream, S> for TrackedAcceptor<A>
where
    A: axum_server::accept::Accept<TrackedTcpStream, S>,
    A::Future: Send + 'static,
    A::Stream: Send + 'static,
    A::Service: Send + 'static,
{
    type Stream = A::Stream;
    type Service = A::Service;
    type Future = Pin<Box<dyn Future<Output = io::Result<(Self::Stream, Self::Service)>> + Send>>;

    fn accept(&self, stream: TcpStream, service: S) -> Self::Future {
        let guard = HandshakeGuard::enter(Arc::clone(&self.tracker));
        let tracked = self.tracker.track(stream);
        let accept_fut = self.inner.accept(tracked, service);
        let tracker = Arc::clone(&self.tracker);
        Box::pin(async move {
            let mut phase_rx = tracker.phase_tx.subscribe();
            let result = if tracker.is_shutting_down() {
                drop(accept_fut);
                Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "hub shutting down",
                ))
            } else {
                tokio::select! {
                    res = accept_fut => res,
                    _ = phase_rx.wait_for(|phase| *phase != Phase::Running) => {
                        Err(io::Error::new(
                            io::ErrorKind::ConnectionAborted,
                            "hub shutting down",
                        ))
                    }
                }
            };
            drop(guard);
            result
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{routing::get, Router};
    use std::{
        io::{Read, Write},
        net::{Ipv4Addr, TcpStream as StdTcpStream},
    };
    use tokio::sync::oneshot;

    fn read_http_200_body(stream: &mut impl Read) -> String {
        let mut raw = Vec::new();
        let mut chunk = [0u8; 512];
        let header_end = loop {
            let n = stream.read(&mut chunk).expect("read HTTP headers");
            assert!(n > 0, "unexpected EOF while reading headers");
            raw.extend_from_slice(&chunk[..n]);
            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let headers = String::from_utf8_lossy(&raw[..header_end]);
        assert!(
            headers.starts_with("HTTP/1.1 200 OK\r\n"),
            "expected HTTP 200 OK, got: {headers}"
        );
        let content_length: usize = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse().ok())
                    .flatten()
            })
            .expect("missing Content-Length");
        while raw.len() < header_end + content_length {
            let n = stream.read(&mut chunk).expect("read HTTP body");
            assert!(n > 0, "unexpected EOF while reading body");
            raw.extend_from_slice(&chunk[..n]);
        }
        String::from_utf8_lossy(&raw[header_end..header_end + content_length]).into_owned()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn in_flight_response_during_draining_completes_without_reset_and_lingering_peer_aborts()
    {
        let tracker = ShutdownSockets::new();
        let std_listener = wechat_platform::bind_tcp_exclusive((Ipv4Addr::LOCALHOST, 0).into())
            .expect("bind test listener");
        let addr = std_listener.local_addr().unwrap();
        std_listener.set_nonblocking(true).unwrap();
        let listener = TcpListener::from_std(std_listener).unwrap();

        let (entered_tx, entered_rx) = oneshot::channel::<()>();
        let (release_tx, release_rx) = oneshot::channel::<()>();
        let entered = Arc::new(Mutex::new(Some(entered_tx)));
        let release = Arc::new(Mutex::new(Some(release_rx)));

        let (tx, mut rx) = watch::channel(false);
        let router = Router::new()
            .route("/ping", get(|| async { "pong" }))
            .route(
                "/shutdown-reply",
                get({
                    let entered = Arc::clone(&entered);
                    let release = Arc::clone(&release);
                    move || {
                        let entered = Arc::clone(&entered);
                        let release = Arc::clone(&release);
                        async move {
                            let tx = entered.lock().unwrap().take();
                            if let Some(tx) = tx {
                                let _ = tx.send(());
                            }
                            let rx = release.lock().unwrap().take();
                            if let Some(rx) = rx {
                                let _ = rx.await;
                            }
                            "stopping-ok"
                        }
                    }
                }),
            );
        let server = tokio::spawn({
            let tracker = Arc::clone(&tracker);
            async move {
                axum::serve(TrackedListener::new(listener, tracker), router)
                    .with_graceful_shutdown(async move {
                        let _ = rx.wait_for(|done| *done).await;
                    })
                    .await
                    .unwrap();
            }
        });

        // 1. A lingering keep-alive client stays open and never closes its side.
        let mut lingering = StdTcpStream::connect(addr).unwrap();
        lingering
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        lingering
            .write_all(b"GET /ping HTTP/1.1\r\nHost: localhost\r\nConnection: keep-alive\r\n\r\n")
            .unwrap();
        assert_eq!(read_http_200_body(&mut lingering), "pong");

        // 2. An in-flight client (like POST /v1/daemon/shutdown) is mid-request
        // when shutdown begins, reads its full Content-Length response cleanly
        // without RST, and closes its side during Phase::Draining.
        let in_flight_client = std::thread::spawn(move || {
            let mut stream = StdTcpStream::connect(addr).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            stream
                .write_all(
                    b"GET /shutdown-reply HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
                )
                .unwrap();
            let mut full = String::new();
            stream.read_to_string(&mut full).unwrap();
            assert!(
                full.starts_with("HTTP/1.1 200 OK\r\n") && full.ends_with("stopping-ok"),
                "expected clean 200 OK + EOF during shutdown, got: {full:?}"
            );
            drop(stream);
        });

        tokio::time::timeout(Duration::from_secs(5), entered_rx)
            .await
            .expect("in-flight request reached handler")
            .unwrap();

        // Trigger shutdown while the in-flight request is still running AND
        // `lingering` remains open without closing its side.
        tracker.begin_shutdown();
        tx.send_replace(true);
        let _ = release_tx.send(());

        tokio::time::timeout(Duration::from_secs(10), server)
            .await
            .expect("tracked axum server must exit promptly on shutdown")
            .unwrap();
        tracker.drain_or_abort(Duration::from_millis(200)).await;
        in_flight_client.join().unwrap();

        // Rebinding the exact same address exclusively must succeed while
        // `lingering` is still open in scope.
        let rebound = wechat_platform::bind_tcp_exclusive(addr).unwrap_or_else(|err| {
            panic!("immediate exclusive rebind on {addr} failed with lingering client: {err}")
        });
        assert_eq!(rebound.local_addr().unwrap(), addr);
        drop(rebound);
        drop(lingering);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn tracked_acceptor_cancels_handshakes_and_aborts_lingering_tls_peers() {
        use openssl::ssl::{SslConnector, SslMethod, SslVerifyMode};

        let tracker = ShutdownSockets::new();
        let (cert, key) = crate::tests::self_signed();
        if rustls::crypto::CryptoProvider::get_default().is_none() {
            let _ = rustls::crypto::ring::default_provider().install_default();
        }
        let tls = axum_server::tls_rustls::RustlsConfig::from_pem(cert, key)
            .await
            .unwrap();
        let std_listener = wechat_platform::bind_tcp_exclusive((Ipv4Addr::LOCALHOST, 0).into())
            .expect("bind tls test listener");
        let addr = std_listener.local_addr().unwrap();
        std_listener.set_nonblocking(true).unwrap();
        let handle = axum_server::Handle::new();
        let acceptor = TrackedAcceptor::new(
            axum_server::tls_rustls::RustlsAcceptor::new(tls),
            Arc::clone(&tracker),
        );
        let router = Router::new().route("/ping", get(|| async { "pong" }));
        let server = tokio::spawn({
            let handle = handle.clone();
            async move {
                axum_server::from_tcp(std_listener)
                    .unwrap()
                    .acceptor(acceptor)
                    .handle(handle)
                    .serve(router.into_make_service())
                    .await
                    .unwrap();
            }
        });

        // 1. Hold an established TLS HTTP/1.1 keep-alive peer open without closing.
        let mut ssl_builder = SslConnector::builder(SslMethod::tls()).unwrap();
        ssl_builder.set_verify(SslVerifyMode::NONE);
        let connector = ssl_builder.build();
        let tls_tcp = StdTcpStream::connect(addr).unwrap();
        tls_tcp
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut lingering_tls = connector.connect("127.0.0.1", tls_tcp).unwrap();
        lingering_tls
            .write_all(b"GET /ping HTTP/1.1\r\nHost: localhost\r\nConnection: keep-alive\r\n\r\n")
            .unwrap();
        assert_eq!(read_http_200_body(&mut lingering_tls), "pong");

        // 2. Also hold an unclosed raw TCP socket stalled before TLS ClientHello.
        let lingering_raw = StdTcpStream::connect(addr).unwrap();
        let wait_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tracker.active_handshakes.load(Ordering::Acquire) == 0
            && tokio::time::Instant::now() < wait_deadline
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            tracker.active_handshakes.load(Ordering::Acquire) >= 1,
            "raw TCP connection never entered TLS handshake"
        );

        tracker.begin_shutdown();
        handle.graceful_shutdown(Some(Duration::from_millis(500)));
        tokio::time::timeout(Duration::from_secs(5), server)
            .await
            .expect("tracked axum-server must exit promptly on shutdown")
            .unwrap();
        tracker.drain_or_abort(Duration::from_millis(200)).await;
        assert_eq!(tracker.active_handshakes.load(Ordering::Acquire), 0);

        let rebound = wechat_platform::bind_tcp_exclusive(addr).unwrap_or_else(|err| {
            panic!("immediate exclusive rebind on TLS {addr} failed with lingering clients: {err}")
        });
        assert_eq!(rebound.local_addr().unwrap(), addr);
        drop(rebound);
        drop(lingering_tls);
        drop(lingering_raw);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn external_stop_flag_captures_closing_sockets_before_begin_shutdown() {
        use std::sync::atomic::AtomicBool;

        let stopping = Arc::new(AtomicBool::new(false));
        let tracker = ShutdownSockets::with_external_stop({
            let stopping = Arc::clone(&stopping);
            move || stopping.load(Ordering::Acquire)
        });
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let client = StdTcpStream::connect(addr).unwrap();
        let (accepted, _) = listener.accept().await.unwrap();
        let tracked = tracker.track(accepted);

        // Even before `begin_shutdown()` runs, flipping the external stop flag
        // captures a closing socket in `pending_close` so it cannot enter FIN_WAIT_2.
        stopping.store(true, Ordering::Release);
        drop(tracked);
        assert_eq!(tracker.state.lock().unwrap().pending_close.len(), 1);

        tracker.drain_or_abort(Duration::from_millis(50)).await;
        assert!(tracker.state.lock().unwrap().pending_close.is_empty());
        drop(client);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pre_shutdown_connection_close_lingering_peer_aborts_on_shutdown() {
        let tracker = ShutdownSockets::new();
        let std_listener = wechat_platform::bind_tcp_exclusive((Ipv4Addr::LOCALHOST, 0).into())
            .expect("bind pre-shutdown test listener");
        let addr = std_listener.local_addr().unwrap();
        std_listener.set_nonblocking(true).unwrap();
        let listener = TcpListener::from_std(std_listener).unwrap();

        let (tx, mut rx) = watch::channel(false);
        let router = Router::new().route("/ping", get(|| async { "pong" }));
        let server = tokio::spawn({
            let tracker = Arc::clone(&tracker);
            async move {
                axum::serve(TrackedListener::new(listener, tracker), router)
                    .with_graceful_shutdown(async move {
                        let _ = rx.wait_for(|done| *done).await;
                    })
                    .await
                    .unwrap();
            }
        });

        // 1. A polite `Connection: close` client reads to EOF and closes cleanly
        // while the hub is running; its reaper must finish without leaking.
        let mut polite = StdTcpStream::connect(addr).unwrap();
        polite
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        polite
            .write_all(b"GET /ping HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .unwrap();
        let mut polite_response = String::new();
        polite.read_to_string(&mut polite_response).unwrap();
        assert!(polite_response.ends_with("pong"));
        drop(polite);

        // 2. A second `Connection: close` client reads the response AND server
        // EOF while the hub is still running, then holds its socket open without
        // ever closing its side (the Windows pre-shutdown FIN_WAIT_2 case).
        let mut lingering_closed = StdTcpStream::connect(addr).unwrap();
        lingering_closed
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        lingering_closed
            .write_all(b"GET /ping HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .unwrap();
        let mut closed_response = String::new();
        lingering_closed
            .read_to_string(&mut closed_response)
            .unwrap();
        assert!(closed_response.ends_with("pong"));

        let wait_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tracker.active_reapers.load(Ordering::Acquire) != 1
            && tokio::time::Instant::now() < wait_deadline
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(
            tracker.active_reapers.load(Ordering::Acquire),
            1,
            "expected exactly the lingering pre-shutdown socket to remain tracked"
        );

        tracker.begin_shutdown();
        tx.send_replace(true);
        tokio::time::timeout(Duration::from_secs(5), server)
            .await
            .expect("server must exit promptly without waiting on pre-shutdown peer")
            .unwrap();
        tracker.drain_or_abort(Duration::from_millis(200)).await;
        assert_eq!(tracker.active_reapers.load(Ordering::Acquire), 0);

        let rebound = wechat_platform::bind_tcp_exclusive(addr).unwrap_or_else(|err| {
            panic!(
                "immediate exclusive rebind on {addr} failed with pre-shutdown lingering \
                 Connection: close peer: {err}"
            )
        });
        assert_eq!(rebound.local_addr().unwrap(), addr);
        drop(rebound);
        drop(lingering_closed);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pre_shutdown_reaper_cap_evicts_oldest_without_resetting_newest() {
        let tracker = ShutdownSockets::with_max_reapers(1);
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();

        let mut oldest_client = StdTcpStream::connect(addr).unwrap();
        oldest_client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let (oldest_server, _) = listener.accept().await.unwrap();
        drop(tracker.track(oldest_server));

        let mut newest_client = StdTcpStream::connect(addr).unwrap();
        newest_client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let (newest_server, _) = listener.accept().await.unwrap();
        newest_server.writable().await.unwrap();
        assert_eq!(newest_server.try_write(b"newest").unwrap(), 6);
        drop(tracker.track(newest_server));

        // Dropping the second socket must evict the oldest reaper while keeping
        // `newest_client`'s buffered response and clean EOF intact until
        // `newest_client` closes its side.
        let mut buf = [0u8; 16];
        let oldest_res = oldest_client.read(&mut buf);
        assert!(
            matches!(oldest_res, Ok(0))
                || matches!(
                    oldest_res,
                    Err(ref err)
                        if !matches!(
                            err.kind(),
                            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                        )
                ),
            "expected oldest evicted socket to close or reset, got {oldest_res:?}"
        );

        let mut newest_body = Vec::new();
        newest_client
            .read_to_end(&mut newest_body)
            .expect("newest socket must deliver buffered bytes and clean EOF without reset");
        assert_eq!(newest_body, b"newest");

        let wait_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tracker.active_reapers.load(Ordering::Acquire) != 1
            && tokio::time::Instant::now() < wait_deadline
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(tracker.active_reapers.load(Ordering::Acquire), 1);

        // Dropping `newest_client` while `oldest_client` is still open drops
        // `active_reapers` to 0, proving `newest` (not `oldest`) held the slot.
        drop(newest_client);
        let wait_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tracker.active_reapers.load(Ordering::Acquire) != 0
            && tokio::time::Instant::now() < wait_deadline
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(tracker.active_reapers.load(Ordering::Acquire), 0);
        drop(oldest_client);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn force_dropped_stream_during_draining_sends_fin_before_drain_or_abort() {
        let tracker = ShutdownSockets::new();
        let std_listener = wechat_platform::bind_tcp_exclusive((Ipv4Addr::LOCALHOST, 0).into())
            .expect("bind force-drop test listener");
        let addr = std_listener.local_addr().unwrap();
        std_listener.set_nonblocking(true).unwrap();
        let listener = TcpListener::from_std(std_listener).unwrap();

        let mut client = StdTcpStream::connect(addr).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let (server, _) = listener.accept().await.unwrap();
        let tracked = tracker.track(server);

        // Enter `Draining` and drop `tracked` without calling `poll_shutdown`,
        // matching `axum-server` aborting a TLS connection when its 30 s grace
        // expires while `local` / `core.shutdown_gracefully()` is still pending.
        tracker.begin_shutdown();
        drop(tracked);
        assert_eq!(tracker.state.lock().unwrap().pending_close.len(), 1);

        // The peer must see EOF immediately (before `drain_or_abort` runs),
        // while the lingering socket stays tracked for abort on shutdown.
        let mut buf = [0u8; 16];
        let n = client
            .read(&mut buf)
            .expect("force-dropped stream during draining must send FIN immediately");
        assert_eq!(n, 0, "expected EOF after server half-close");

        drop(listener);
        tracker.drain_or_abort(Duration::from_millis(50)).await;
        assert!(tracker.state.lock().unwrap().pending_close.is_empty());

        let rebound = wechat_platform::bind_tcp_exclusive(addr).unwrap_or_else(|err| {
            panic!("immediate exclusive rebind on {addr} failed after force-drop abort: {err}")
        });
        assert_eq!(rebound.local_addr().unwrap(), addr);
        drop(rebound);
        drop(client);
    }
}
