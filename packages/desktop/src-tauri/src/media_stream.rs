//! Authenticated loopback HTTP/1.1 streaming proxy for desktop media and
//! video playback (`http://127.0.0.1:<port>/<token>/v1/accounts/.../content`).
//!
//! Serving media over real loopback HTTP instead of a custom `WKURLSchemeHandler`
//! keeps macOS `WKWebView` / `AVFoundation` on its native streaming HTTP
//! pipeline (avoiding the 8-byte MP4 atom-walk storm), eliminates 4 MiB whole-
//! slice buffering, and immediately cancels upstream hub transfers when the
//! player seeks or closes the video.
use crate::Desktop;
use anyhow::{Context, Result};
use bytes::Bytes;
use futures_util::StreamExt;
use http_body_util::{combinators::UnsyncBoxBody, BodyExt, Empty, StreamBody};
use hyper::{
    body::{Frame, Incoming},
    header::{HeaderName, HeaderValue},
    server::conn::http1,
    service::service_fn,
    Method, Request, Response, StatusCode, Uri,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use rand::{rngs::OsRng, RngCore};
use std::{
    convert::Infallible,
    net::TcpListener as StdTcpListener,
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

/// Upper bound on concurrent loopback media proxy connections.
const MAX_CONCURRENT_CONNECTIONS: usize = 32;
/// Maximum time allowed to receive HTTP request headers on a loopback socket.
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);

type ProxyBody = UnsyncBoxBody<Bytes, std::io::Error>;

/// Lifecycle and address state for the desktop loopback media streaming proxy.
pub struct MediaStreamState {
    base_url: OnceLock<String>,
    pub(crate) cancel: CancellationToken,
}

impl MediaStreamState {
    pub fn new() -> Self {
        Self {
            base_url: OnceLock::new(),
            cancel: CancellationToken::new(),
        }
    }

    pub fn base_url(&self) -> Option<String> {
        self.base_url.get().cloned()
    }

    pub fn child_token(&self) -> CancellationToken {
        self.cancel.child_token()
    }

    /// Replace or clear the active hub slot, immediately cancelling any
    /// in-flight media streams bound to the previous hub connection.
    pub fn replace_active(slot: &mut Option<Arc<crate::Active>>, next: Option<Arc<crate::Active>>) {
        if let Some(prev) = std::mem::replace(slot, next) {
            prev.stream_cancel.cancel();
        }
    }

    /// Cancel all in-flight media streams on the current active hub while
    /// keeping the active connection slot intact with a fresh child token.
    pub fn reset_active_streams(&self, slot: &mut Option<Arc<crate::Active>>) {
        if let Some(prev) = slot.take() {
            prev.stream_cancel.cancel();
            *slot = Some(Arc::new(crate::Active {
                connection: prev.connection.clone(),
                key: prev.key.clone(),
                http: prev.http.clone(),
                stream_cancel: self.cancel.child_token(),
            }));
        }
    }

    pub fn shutdown(&self) {
        self.cancel.cancel();
    }
}

#[derive(Debug, PartialEq, Eq)]
struct ParsedProxyRequest {
    connection_id: String,
    hub_path: String,
}

#[derive(Clone)]
struct ResolvedUpstream {
    http: reqwest::Client,
    url: reqwest::Url,
    bearer: Zeroizing<String>,
    cancel: CancellationToken,
}

type UpstreamResolver = Arc<
    dyn Fn(
            String,
            String,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = std::result::Result<ResolvedUpstream, StatusCode>>
                    + Send,
            >,
        > + Send
        + Sync,
>;

fn fresh_token() -> Zeroizing<String> {
    let mut raw = [0u8; 32];
    OsRng.fill_bytes(&mut raw);
    let mut hex = String::with_capacity(64);
    for byte in raw {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Zeroizing::new(hex)
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn empty_response(status: StatusCode) -> Response<ProxyBody> {
    Response::builder()
        .status(status)
        .header("connection", "close")
        .header("cache-control", "no-store")
        .header("referrer-policy", "no-referrer")
        .header("x-content-type-options", "nosniff")
        .body(
            Empty::<Bytes>::new()
                .map_err(|never| match never {})
                .boxed_unsync(),
        )
        .expect("valid status response")
}

fn is_allowed_origin(origin: &str) -> bool {
    if origin.ends_with('/') {
        return false;
    }
    let Ok(url) = reqwest::Url::parse(origin) else {
        return false;
    };
    if (!url.path().is_empty() && url.path() != "/")
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    match url.scheme() {
        "tauri" => host.eq_ignore_ascii_case("localhost") && url.port().is_none(),
        "http" | "https" if host.eq_ignore_ascii_case("tauri.localhost") => url.port().is_none(),
        #[cfg(any(debug_assertions, test))]
        "http" => host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1",
        _ => false,
    }
}

/// Parse `/<token>/v1/accounts/.../content?connectionId=...`, verifying the
/// per-launch token in constant time, stripping `connectionId`, and validating
/// the remaining hub path against `validate_media_content_path`.
fn parse_proxy_request(
    uri: &Uri,
    expected_token: &str,
) -> std::result::Result<ParsedProxyRequest, StatusCode> {
    let raw_path = uri.path();
    let Some(after_slash) = raw_path.strip_prefix('/') else {
        return Err(StatusCode::NOT_FOUND);
    };
    let Some((candidate_token, rest)) = after_slash.split_once('/') else {
        return Err(StatusCode::NOT_FOUND);
    };
    if !ct_eq(candidate_token.as_bytes(), expected_token.as_bytes()) {
        return Err(StatusCode::NOT_FOUND);
    }
    let query = uri.query().ok_or(StatusCode::BAD_REQUEST)?;
    let mut connection_id: Option<String> = None;
    let mut forwarded_query: Vec<&str> = Vec::new();
    for pair in query.split('&') {
        let Some((key, value)) = pair.split_once('=') else {
            return Err(StatusCode::BAD_REQUEST);
        };
        if key == "connectionId" {
            if connection_id.is_some()
                || value.is_empty()
                || value.len() > 128
                || !value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            {
                return Err(StatusCode::BAD_REQUEST);
            }
            connection_id = Some(value.to_owned());
        } else {
            forwarded_query.push(pair);
        }
    }
    let connection_id = connection_id.ok_or(StatusCode::BAD_REQUEST)?;
    let hub_path = if forwarded_query.is_empty() {
        format!("/{rest}")
    } else {
        format!("/{rest}?{}", forwarded_query.join("&"))
    };
    crate::files::validate_media_content_path(&hub_path).map_err(|_| StatusCode::BAD_REQUEST)?;
    Ok(ParsedProxyRequest {
        connection_id,
        hub_path,
    })
}

async fn handle_proxy_request(
    req: Request<Incoming>,
    expected_host: Arc<String>,
    token: Arc<Zeroizing<String>>,
    resolver: UpstreamResolver,
) -> std::result::Result<Response<ProxyBody>, Infallible> {
    let method = req.method().clone();
    if method != Method::GET && method != Method::HEAD {
        return Ok(empty_response(StatusCode::METHOD_NOT_ALLOWED));
    }
    let host_ok = req
        .headers()
        .get("host")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|h| h.eq_ignore_ascii_case(expected_host.as_str()));
    if !host_ok {
        return Ok(empty_response(StatusCode::FORBIDDEN));
    }
    for origin in req.headers().get_all("origin") {
        let allowed = origin.to_str().ok().is_some_and(is_allowed_origin);
        if !allowed {
            return Ok(empty_response(StatusCode::FORBIDDEN));
        }
    }
    let parsed = match parse_proxy_request(req.uri(), token.as_str()) {
        Ok(parsed) => parsed,
        Err(status) => return Ok(empty_response(status)),
    };
    let header_str = |name: &str| {
        req.headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    let range = header_str("range");
    let if_range = header_str("if-range");
    let if_none_match = header_str("if-none-match");

    let resolved = match resolver(parsed.connection_id, parsed.hub_path).await {
        Ok(resolved) => resolved,
        Err(status) => return Ok(empty_response(status)),
    };

    let req_method = if method == Method::HEAD {
        reqwest::Method::HEAD
    } else {
        reqwest::Method::GET
    };
    let mut builder = resolved
        .http
        .request(req_method, resolved.url)
        .bearer_auth(resolved.bearer.as_str());
    if let Some(val) = &range {
        builder = builder.header("range", val);
    }
    if let Some(val) = &if_range {
        builder = builder.header("if-range", val);
    }
    if let Some(val) = &if_none_match {
        builder = builder.header("if-none-match", val);
    }

    let upstream = tokio::select! {
        biased;
        _ = resolved.cancel.cancelled() => return Ok(empty_response(StatusCode::SERVICE_UNAVAILABLE)),
        result = builder.send() => match result {
            Ok(resp) => resp,
            Err(_) => return Ok(empty_response(StatusCode::BAD_GATEWAY)),
        }
    };

    let status =
        StatusCode::from_u16(upstream.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut out = Response::builder()
        .status(status)
        .header("referrer-policy", "no-referrer")
        .header("x-content-type-options", "nosniff");
    for name in [
        "content-type",
        "accept-ranges",
        "etag",
        "cache-control",
        "content-range",
        "content-length",
    ] {
        if let Some(val) = upstream.headers().get(name) {
            if let (Ok(hname), Ok(hval)) = (
                HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_bytes(val.as_bytes()),
            ) {
                out = out.header(hname, hval);
            }
        }
    }

    let body: ProxyBody = if method == Method::HEAD
        || matches!(status, StatusCode::NOT_MODIFIED | StatusCode::NO_CONTENT)
    {
        Empty::<Bytes>::new()
            .map_err(|never| match never {})
            .boxed_unsync()
    } else {
        let cancel = resolved.cancel;
        let frames = futures_util::stream::unfold(
            (upstream.bytes_stream(), cancel, false),
            |(mut stream, cancel, done)| async move {
                if done {
                    return None;
                }
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => Some((
                        Err(std::io::Error::new(
                            std::io::ErrorKind::ConnectionAborted,
                            "media stream cancelled",
                        )),
                        (stream, cancel, true),
                    )),
                    next = stream.next() => match next {
                        Some(Ok(bytes)) => Some((Ok(Frame::data(bytes)), (stream, cancel, false))),
                        Some(Err(err)) => Some((
                            Err(std::io::Error::other(err.to_string())),
                            (stream, cancel, true),
                        )),
                        None => None,
                    },
                }
            },
        );
        StreamBody::new(frames).boxed_unsync()
    };

    Ok(out
        .body(body)
        .unwrap_or_else(|_| empty_response(StatusCode::INTERNAL_SERVER_ERROR)))
}

async fn serve_listener(
    std_listener: StdTcpListener,
    port: u16,
    token: Arc<Zeroizing<String>>,
    cancel: CancellationToken,
    resolver: UpstreamResolver,
) {
    let Ok(listener) = tokio::net::TcpListener::from_std(std_listener) else {
        return;
    };
    let expected_host = Arc::new(format!("127.0.0.1:{port}"));
    let semaphore = Arc::new(Semaphore::new(MAX_CONCURRENT_CONNECTIONS));
    loop {
        let accepted = tokio::select! {
            biased;
            _ = cancel.cancelled() => break,
            res = listener.accept() => res,
        };
        let Ok((stream, _)) = accepted else {
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        let _ = stream.set_nodelay(true);
        let Ok(permit) = semaphore.clone().try_acquire_owned() else {
            drop(stream);
            continue;
        };
        let expected_host = expected_host.clone();
        let token = token.clone();
        let resolver = resolver.clone();
        let conn_cancel = cancel.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let io = TokioIo::new(stream);
            let service = service_fn(move |req| {
                handle_proxy_request(req, expected_host.clone(), token.clone(), resolver.clone())
            });
            let mut builder = http1::Builder::new();
            builder
                .keep_alive(true)
                .timer(TokioTimer::new())
                .header_read_timeout(HEADER_READ_TIMEOUT);
            let conn = builder.serve_connection(io, service);
            tokio::pin!(conn);
            tokio::select! {
                _ = conn_cancel.cancelled() => {
                    conn.as_mut().graceful_shutdown();
                }
                _ = &mut conn => {}
            }
        });
    }
}

fn desktop_resolver(desktop: Desktop) -> UpstreamResolver {
    Arc::new(move |connection_id: String, hub_path: String| {
        let desktop = desktop.clone();
        Box::pin(async move {
            let active = {
                let inner = desktop.inner.lock().await;
                let Some(active) = inner
                    .active
                    .clone()
                    .filter(|active| active.connection.id == connection_id)
                else {
                    return Err(StatusCode::UNAUTHORIZED);
                };
                if active.connection.local && desktop.check_local_hub_running(&inner).is_err() {
                    return Err(StatusCode::SERVICE_UNAVAILABLE);
                }
                active
            };
            let base = crate::config::endpoint(&active.connection.endpoint)
                .map_err(|_| StatusCode::BAD_GATEWAY)?;
            let url = base.join(&hub_path).map_err(|_| StatusCode::BAD_REQUEST)?;
            if url.origin() != base.origin() {
                return Err(StatusCode::BAD_REQUEST);
            }
            Ok(ResolvedUpstream {
                http: active.http.clone(),
                url,
                bearer: active.key.clone(),
                cancel: active.stream_cancel.clone(),
            })
        })
    })
}

/// Bind the loopback streaming media proxy synchronously and spawn its accept
/// loop on the Tauri async runtime.
pub fn start(desktop: Desktop) -> Result<()> {
    let listener = StdTcpListener::bind("127.0.0.1:0")
        .context("Failed to bind loopback media streaming proxy")?;
    listener
        .set_nonblocking(true)
        .context("Failed to configure loopback media streaming proxy")?;
    let port = listener
        .local_addr()
        .context("Failed to read loopback media proxy address")?
        .port();
    let token = Arc::new(fresh_token());
    let base_url = format!("http://127.0.0.1:{port}/{}", token.as_str());
    let _ = desktop.media_stream.base_url.set(base_url);
    let cancel = desktop.media_stream.cancel.clone();
    let resolver = desktop_resolver(desktop);
    tauri::async_runtime::spawn(serve_listener(listener, port, token, cancel, resolver));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn spawn_test_proxy(
        upstream_base: String,
        bearer: &str,
        hub_cancel: CancellationToken,
    ) -> (String, u16, String, CancellationToken) {
        let listener = StdTcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let token = Arc::new(fresh_token());
        let token_str = token.as_str().to_owned();
        let base_url = format!("http://127.0.0.1:{port}/{token_str}");
        let server_cancel = CancellationToken::new();
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let key = Zeroizing::new(bearer.to_owned());
        let resolver: UpstreamResolver = Arc::new(move |connection_id, hub_path| {
            let upstream_base = upstream_base.clone();
            let http = http.clone();
            let key = key.clone();
            let hub_cancel = hub_cancel.clone();
            Box::pin(async move {
                if connection_id != "conn-1" {
                    return Err(StatusCode::UNAUTHORIZED);
                }
                let base = reqwest::Url::parse(&upstream_base).unwrap();
                let url = base.join(&hub_path).map_err(|_| StatusCode::BAD_REQUEST)?;
                Ok(ResolvedUpstream {
                    http,
                    url,
                    bearer: key,
                    cancel: hub_cancel,
                })
            })
        });
        tokio::spawn(serve_listener(
            listener,
            port,
            token,
            server_cancel.clone(),
            resolver,
        ));
        (base_url, port, token_str, server_cancel)
    }

    #[test]
    fn parse_proxy_request_validates_token_connection_id_and_content_paths() {
        let tok = "a".repeat(64);
        let ok_moment: Uri = format!(
            "/{tok}/v1/accounts/one/moments/9000000000000000001/media/0/content?connectionId=local&variant=full"
        )
        .parse()
        .unwrap();
        assert_eq!(
            parse_proxy_request(&ok_moment, &tok).unwrap(),
            ParsedProxyRequest {
                connection_id: "local".into(),
                hub_path:
                    "/v1/accounts/one/moments/9000000000000000001/media/0/content?variant=full"
                        .into(),
            }
        );

        let ok_asset: Uri = format!(
            "/{tok}/v1/accounts/one/media/asset_1/content?representation=preview&connectionId=hub-2"
        )
        .parse()
        .unwrap();
        assert_eq!(
            parse_proxy_request(&ok_asset, &tok).unwrap(),
            ParsedProxyRequest {
                connection_id: "hub-2".into(),
                hub_path: "/v1/accounts/one/media/asset_1/content?representation=preview".into(),
            }
        );

        let wrong_tok: Uri = format!(
            "/{}/v1/accounts/one/media/a/content?connectionId=local",
            "b".repeat(64)
        )
        .parse()
        .unwrap();
        assert_eq!(
            parse_proxy_request(&wrong_tok, &tok).unwrap_err(),
            StatusCode::NOT_FOUND
        );

        for bad in [
            format!("/{tok}/v1/accounts/one/media/a/content"),
            format!("/{tok}/v1/accounts/one/media/a/content?connectionId=a&connectionId=b"),
            format!("/{tok}/v1/accounts/one/threads?connectionId=local"),
            format!("/{tok}/v1/accounts/one/media/../x/content?connectionId=local"),
            format!("/{tok}/v1/accounts/one/moments/123/media/64/content?connectionId=local"),
            format!("/{tok}/v1/accounts/one/media/a/content?connectionId=local&ticket=abc"),
        ] {
            let uri: Uri = bad.parse().unwrap();
            assert_eq!(
                parse_proxy_request(&uri, &tok).unwrap_err(),
                StatusCode::BAD_REQUEST,
                "{bad}"
            );
        }
    }

    #[test]
    fn origin_allowlist_accepts_only_desktop_and_loopback_origins() {
        for ok in [
            "tauri://localhost",
            "http://tauri.localhost",
            "https://tauri.localhost",
            "http://localhost:5173",
            "http://127.0.0.1:4173",
        ] {
            assert!(is_allowed_origin(ok), "expected allowed: {ok}");
        }
        for bad in [
            "https://evil.example",
            "http://localhost.evil.example",
            "http://127.0.0.1.evil.example",
            "https://127.0.0.1:4173",
            "tauri://evil.example",
            "tauri://localhost:1234",
            "http://tauri.localhost:8080",
            "http://localhost/path",
        ] {
            assert!(!is_allowed_origin(bad), "expected rejected: {bad}");
        }
    }

    #[tokio::test]
    async fn proxy_streams_incrementally_without_whole_slice_buffering_and_cancels_on_disconnect() {
        let upstream = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_addr = upstream.local_addr().unwrap();
        let (release_chunk2_tx, release_chunk2_rx) = tokio::sync::oneshot::channel::<()>();
        let (upstream_saw_close_tx, upstream_saw_close_rx) = tokio::sync::oneshot::channel::<()>();

        tokio::spawn(async move {
            let (mut sock, _) = upstream.accept().await.unwrap();
            let mut req_buf = vec![0u8; 4096];
            let n = sock.read(&mut req_buf).await.unwrap();
            let req_text = String::from_utf8_lossy(&req_buf[..n]);
            assert!(req_text.contains("authorization: Bearer secret-hub-key"));
            assert!(req_text.contains("range: bytes=0-"));

            // Send 206 headers + first chunk immediately; hold remaining bytes until released.
            let total = 6 * 1024 * 1024usize;
            let hdr = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nAccept-Ranges: bytes\r\nETag: \"v1\"\r\nCache-Control: private, no-store\r\nContent-Range: bytes 0-{}/{total}\r\nContent-Length: {total}\r\n\r\n",
                total - 1
            );
            sock.write_all(hdr.as_bytes()).await.unwrap();
            sock.write_all(&vec![0xAB; 16 * 1024]).await.unwrap();
            sock.flush().await.unwrap();

            let _ = release_chunk2_rx.await;
            // After the downstream client drops, writing further chunks must fail promptly.
            let chunk = vec![0xCD; 64 * 1024];
            for _ in 0..128 {
                if sock.write_all(&chunk).await.is_err() {
                    let _ = upstream_saw_close_tx.send(());
                    return;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        });

        let hub_cancel = CancellationToken::new();
        let (base_url, _port, _tok, server_cancel) = spawn_test_proxy(
            format!("http://{upstream_addr}"),
            "secret-hub-key",
            hub_cancel,
        )
        .await;

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let mut resp = client
            .get(format!(
                "{base_url}/v1/accounts/one/media/vid_1/content?connectionId=conn-1"
            ))
            .header("range", "bytes=0-")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 206);
        assert_eq!(resp.headers()["content-type"], "video/mp4");
        assert_eq!(resp.headers()["accept-ranges"], "bytes");
        assert_eq!(resp.headers()["etag"], "\"v1\"");

        // First chunk MUST arrive immediately while the remaining 6 MiB is still held upstream.
        let first = tokio::time::timeout(Duration::from_secs(2), resp.chunk())
            .await
            .expect("first chunk must stream without buffering the full response")
            .unwrap()
            .unwrap();
        assert!(!first.is_empty());
        assert!(first.iter().all(|&b| b == 0xAB));

        // Drop the client response (simulating AVFoundation seek/close) and confirm upstream aborts.
        drop(resp);
        drop(client);
        let _ = release_chunk2_tx.send(());
        tokio::time::timeout(Duration::from_secs(3), upstream_saw_close_rx)
            .await
            .expect("upstream socket must close promptly when player disconnects")
            .unwrap();
        server_cancel.cancel();
    }

    #[tokio::test]
    async fn proxy_enforces_host_origin_token_and_streams_over_4mib_and_head() {
        let payload = vec![0x5Au8; 5 * 1024 * 1024];
        let payload_len = payload.len();
        let upstream = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_addr = upstream.local_addr().unwrap();

        tokio::spawn(async move {
            for _ in 0..2 {
                let (mut sock, _) = upstream.accept().await.unwrap();
                let mut req_buf = vec![0u8; 4096];
                let n = sock.read(&mut req_buf).await.unwrap();
                let req_text = String::from_utf8_lossy(&req_buf[..n]);
                let is_head = req_text.starts_with("HEAD ");
                let hdr = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nAccept-Ranges: bytes\r\nETag: \"big\"\r\nContent-Range: bytes 0-{}/{payload_len}\r\nContent-Length: {payload_len}\r\nConnection: close\r\n\r\n",
                    payload_len - 1
                );
                sock.write_all(hdr.as_bytes()).await.unwrap();
                if !is_head {
                    sock.write_all(&payload).await.unwrap();
                }
                let _ = sock.shutdown().await;
            }
        });

        let (base_url, port, tok, server_cancel) = spawn_test_proxy(
            format!("http://{upstream_addr}"),
            "secret-hub-key",
            CancellationToken::new(),
        )
        .await;
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        // Wrong Host header (DNS rebinding) rejected with 403.
        let mut raw_sock = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        raw_sock
            .write_all(
                format!(
                    "GET /{tok}/v1/accounts/one/media/v/content?connectionId=conn-1 HTTP/1.1\r\nHost: evil.example:{port}\r\nConnection: close\r\n\r\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut raw_reply = String::new();
        raw_sock.read_to_string(&mut raw_reply).await.unwrap();
        assert!(raw_reply.starts_with("HTTP/1.1 403"), "{raw_reply}");

        // Untrusted Origin (including when paired with a valid Origin) rejected with 403 + Connection: close.
        let bad_origin = client
            .get(format!(
                "{base_url}/v1/accounts/one/media/v/content?connectionId=conn-1"
            ))
            .header("origin", "https://evil.example")
            .send()
            .await
            .unwrap();
        assert_eq!(bad_origin.status(), 403);
        assert_eq!(
            bad_origin
                .headers()
                .get("connection")
                .and_then(|v| v.to_str().ok()),
            Some("close")
        );

        let mixed_origin = client
            .get(format!(
                "{base_url}/v1/accounts/one/media/v/content?connectionId=conn-1"
            ))
            .header("origin", "tauri://localhost")
            .header("origin", "https://evil.example")
            .send()
            .await
            .unwrap();
        assert_eq!(mixed_origin.status(), 403);

        // Wrong token rejected with 404.
        let bad_tok = client
            .get(format!(
                "http://127.0.0.1:{port}/{}/v1/accounts/one/media/v/content?connectionId=conn-1",
                "0".repeat(64)
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_tok.status(), 404);

        // HEAD preserves Content-Length with empty body.
        let head = client
            .head(format!(
                "{base_url}/v1/accounts/one/media/v/content?connectionId=conn-1"
            ))
            .header("range", "bytes=0-")
            .send()
            .await
            .unwrap();
        assert_eq!(head.status(), 206);
        assert_eq!(head.headers()["content-length"], payload_len.to_string());
        assert!(head.bytes().await.unwrap().is_empty());

        // Full >4 MiB (5 MiB) open-ended Range streams completely without any 4 MiB cap.
        let get = client
            .get(format!(
                "{base_url}/v1/accounts/one/media/v/content?connectionId=conn-1"
            ))
            .header("range", "bytes=0-")
            .send()
            .await
            .unwrap();
        assert_eq!(get.status(), 206);
        let body = get.bytes().await.unwrap();
        assert_eq!(body.len(), payload_len);
        assert!(body.iter().all(|&b| b == 0x5A));

        server_cancel.cancel();
    }
}
