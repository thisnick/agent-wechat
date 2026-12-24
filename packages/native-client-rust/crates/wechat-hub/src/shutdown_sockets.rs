//! Tracks accepted TCP streams during Windows hub shutdown so lingering peers
//! cannot pin a port in `FIN_WAIT_2` and block an immediate `SO_EXCLUSIVEADDRUSE`
//! restart.
//!
//! Normal requests close gracefully. Once hub shutdown starts, pending TLS
//! handshakes are cancelled at once and closing sockets whose peer has not yet
//! sent `FIN` are drained concurrently for a brief window so in-flight responses
//! (including `POST /v1/daemon/shutdown`) finish cleanly; any socket whose peer
//! still holds the connection open is then closed abortively via `SO_LINGER`
//! (`Duration::ZERO`), sending TCP `RST` and releasing the port at once.

use std::{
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
    sync::{watch, Notify},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Running,
    Draining,
    Aborting,
}

struct State {
    phase: Phase,
    pending_close: Vec<TcpStream>,
}

pub(crate) struct ShutdownSockets {
    state: Mutex<State>,
    phase_tx: watch::Sender<Phase>,
    external_stopping: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    active_handshakes: AtomicUsize,
    handshakes_done: Notify,
}

impl ShutdownSockets {
    #[cfg(test)]
    pub(crate) fn new() -> Arc<Self> {
        Self::build(None)
    }

    pub(crate) fn with_external_stop(
        external_stopping: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Arc<Self> {
        Self::build(Some(Arc::new(external_stopping)))
    }

    fn build(external_stopping: Option<Arc<dyn Fn() -> bool + Send + Sync>>) -> Arc<Self> {
        let (phase_tx, _) = watch::channel(Phase::Running);
        Arc::new(Self {
            state: Mutex::new(State {
                phase: Phase::Running,
                pending_close: Vec::new(),
            }),
            phase_tx,
            external_stopping,
            active_handshakes: AtomicUsize::new(0),
            handshakes_done: Notify::new(),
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
        }
    }

    /// Cancels any remaining in-progress TLS handshakes, waits up to `grace`
    /// concurrently for each closing socket's peer to send `FIN`, and closes
    /// any still-open sockets abortively with zero linger. Switches the tracker
    /// to `Aborting` so any straggler dropped afterwards (for example during
    /// runtime shutdown) also closes abortively.
    pub(crate) async fn drain_or_abort(&self, grace: Duration) {
        let deadline = tokio::time::Instant::now() + grace;
        let mut streams = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.phase = Phase::Aborting;
            let _ = self.phase_tx.send(Phase::Aborting);
            std::mem::take(&mut state.pending_close)
        };

        // Wait (bounded by `deadline`) for any cancelled handshake tasks to
        // finish dropping their TrackedTcpStreams (which set zero linger in
        // Phase::Aborting).
        let _ = tokio::time::timeout_at(deadline, async {
            loop {
                let notified = self.handshakes_done.notified();
                if self.active_handshakes.load(Ordering::Acquire) == 0 {
                    break;
                }
                notified.await;
            }
        })
        .await;

        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            streams.extend(std::mem::take(&mut state.pending_close));
        }

        if streams.is_empty() {
            return;
        }
        let mut handles = Vec::with_capacity(streams.len());
        for stream in streams {
            handles.push(tokio::spawn(async move {
                let closed_by_peer = wait_for_peer_close(&stream, deadline).await;
                if !closed_by_peer {
                    let _ = stream.set_zero_linger();
                }
                drop(stream);
            }));
        }
        for handle in handles {
            let _ = handle.await;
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
            self.tracker.handshakes_done.notify_waiters();
        }
    }
}

async fn wait_for_peer_close(stream: &TcpStream, deadline: tokio::time::Instant) -> bool {
    let mut buf = [0u8; 256];
    tokio::time::timeout_at(deadline, async {
        loop {
            if stream.readable().await.is_err() {
                return true;
            }
            match stream.try_read(&mut buf) {
                Ok(0) => return true,
                Ok(_) => continue,
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => continue,
                Err(_) => return true,
            }
        }
    })
    .await
    .unwrap_or(false)
}

pub(crate) struct TrackedTcpStream {
    inner: Option<TcpStream>,
    tracker: Arc<ShutdownSockets>,
    peer_closed: bool,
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
        if self.tracker.is_shutting_down() {
            // Defer TCP FIN while draining so sockets whose peer never closes
            // remain in ESTABLISHED and can be closed abortively (SO_LINGER=0
            // -> RST) instead of lingering in FIN_WAIT_2.
            return Poll::Ready(Ok(()));
        }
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
        let Some(stream) = self.inner.take() else {
            return;
        };
        if self.peer_closed {
            return;
        }
        let externally_stopping = self.tracker.is_externally_stopping();
        let mut state = self.tracker.state.lock().unwrap_or_else(|e| e.into_inner());
        match state.phase {
            Phase::Running if !externally_stopping => {}
            Phase::Running | Phase::Draining => state.pending_close.push(stream),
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
        let tracked = self.tracker.track(stream);
        let accept_fut = self.inner.accept(tracked, service);
        let tracker = Arc::clone(&self.tracker);
        Box::pin(async move {
            let guard = HandshakeGuard::enter(Arc::clone(&tracker));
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
            let body = read_http_200_body(&mut stream);
            assert_eq!(body, "stopping-ok");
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
}
