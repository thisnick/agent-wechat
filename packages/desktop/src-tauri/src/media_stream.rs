//! Authenticated `wxmedia` custom URI scheme for streaming media and Moments
//! video directly from the active hub into `<video>`/`<audio>` elements with
//! HTTP `Range` support and bounded per-IPC slice size (at most 4 MiB per callback).
use crate::Desktop;
use tauri::{
    http::{Method, Request, Response, StatusCode, Uri},
    Manager, UriSchemeContext, UriSchemeResponder,
};

/// Maximum bytes returned in a single Tauri custom-protocol response callback.
const MAX_SLICE_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
struct ParsedMediaStreamRequest {
    connection_id: String,
    hub_path: String,
}

fn empty_response(status: StatusCode) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header("cache-control", "no-store")
        .header("x-content-type-options", "nosniff")
        .body(Vec::new())
        .expect("valid status response")
}

/// Parse `wxmedia://localhost/v1/accounts/...` (macOS/Linux) or
/// `http(s)://wxmedia.localhost/v1/accounts/...` (Windows WebView2), extract
/// the required `connectionId`, strip it, and validate the resulting hub path.
fn parse_media_stream_uri(uri: &Uri) -> Result<ParsedMediaStreamRequest, &'static str> {
    let scheme = uri.scheme_str().ok_or("Missing URI scheme")?;
    let authority = uri.authority().ok_or("Missing URI authority")?;
    if authority.port().is_some() || authority.as_str().contains('@') {
        return Err("Unexpected URI authority");
    }
    let host = authority.host();
    let allowed_origin = (scheme.eq_ignore_ascii_case("wxmedia")
        && host.eq_ignore_ascii_case("localhost"))
        || ((scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
            && host.eq_ignore_ascii_case("wxmedia.localhost"));
    if !allowed_origin {
        return Err("Unexpected media stream host");
    }
    let query = uri.query().ok_or("Missing connectionId")?;
    let mut connection_id: Option<String> = None;
    let mut forwarded_query: Vec<&str> = Vec::new();
    for pair in query.split('&') {
        let Some((key, value)) = pair.split_once('=') else {
            return Err("Invalid query parameter");
        };
        if key == "connectionId" {
            if connection_id.is_some()
                || value.is_empty()
                || value.len() > 128
                || !value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            {
                return Err("Invalid connectionId");
            }
            connection_id = Some(value.to_owned());
        } else {
            forwarded_query.push(pair);
        }
    }
    let connection_id = connection_id.ok_or("Missing connectionId")?;
    let hub_path = if forwarded_query.is_empty() {
        uri.path().to_owned()
    } else {
        format!("{}?{}", uri.path(), forwarded_query.join("&"))
    };
    crate::files::validate_media_content_path(&hub_path)?;
    Ok(ParsedMediaStreamRequest {
        connection_id,
        hub_path,
    })
}

/// Cap a single `Range` header so one Tauri URI callback never buffers more
/// than `max_slice` bytes. WebViews automatically request subsequent `206`
/// slices as playback continues.
fn cap_range_header(raw: &str, max_slice: u64) -> String {
    let trimmed = raw.trim();
    let Some((start_str, end_str)) = trimmed
        .strip_prefix("bytes=")
        .and_then(|s| s.split_once('-'))
    else {
        return trimmed.to_owned();
    };
    if end_str.contains(',') {
        return trimmed.to_owned();
    }
    if start_str.is_empty() {
        if let Ok(suffix) = end_str.parse::<u64>() {
            if suffix > max_slice {
                return format!("bytes=-{max_slice}");
            }
        }
        return trimmed.to_owned();
    }
    let Ok(start) = start_str.parse::<u64>() else {
        return trimmed.to_owned();
    };
    let capped_end = start.saturating_add(max_slice.saturating_sub(1));
    if end_str.is_empty() {
        return format!("bytes={start}-{capped_end}");
    }
    if let Ok(end) = end_str.parse::<u64>() {
        if end >= start && end.saturating_sub(start).saturating_add(1) > max_slice {
            return format!("bytes={start}-{capped_end}");
        }
    }
    trimmed.to_owned()
}

/// True when a `Content-Range: bytes 0-<end>/<total>` header covers the entire
/// file (`start == 0 && end + 1 == total`).
fn content_range_is_complete_file(value: &str) -> bool {
    let Some((unit, rest)) = value.trim().split_once(char::is_whitespace) else {
        return false;
    };
    if !unit.eq_ignore_ascii_case("bytes") {
        return false;
    }
    let Some((bounds, total)) = rest.trim().split_once('/') else {
        return false;
    };
    let Some((start, end)) = bounds.split_once('-') else {
        return false;
    };
    let (Ok(start), Ok(end), Ok(total)) = (
        start.parse::<u64>(),
        end.parse::<u64>(),
        total.parse::<u64>(),
    ) else {
        return false;
    };
    start == 0 && end.checked_add(1) == Some(total)
}

async fn fetch_media_slice(
    http: &reqwest::Client,
    url: reqwest::Url,
    bearer: &str,
    method: &Method,
    incoming_range: Option<&str>,
    if_range: Option<&str>,
    if_none_match: Option<&str>,
) -> Response<Vec<u8>> {
    let is_head = *method == Method::HEAD;
    let req_method = if is_head {
        reqwest::Method::HEAD
    } else {
        reqwest::Method::GET
    };
    let synthesized_range = !is_head && incoming_range.is_none();
    let effective_range = if is_head {
        incoming_range.map(str::to_owned)
    } else if let Some(raw) = incoming_range {
        Some(cap_range_header(raw, MAX_SLICE_BYTES))
    } else {
        Some(format!("bytes=0-{}", MAX_SLICE_BYTES - 1))
    };

    let send_upstream = |forward_if_range: bool| {
        let mut builder = http
            .request(req_method.clone(), url.clone())
            .bearer_auth(bearer);
        if let Some(range) = &effective_range {
            builder = builder.header("range", range);
        }
        if forward_if_range {
            if let Some(value) = if_range {
                builder = builder.header("if-range", value);
            }
        }
        if let Some(value) = if_none_match {
            builder = builder.header("if-none-match", value);
        }
        builder.send()
    };

    let mut upstream = match send_upstream(true).await {
        Ok(resp) => resp,
        Err(_) => return empty_response(StatusCode::BAD_GATEWAY),
    };

    // If a forwarded `If-Range` validator no longer matches (for example when a
    // Channels video updates its ETag after the CDN reports its exact length),
    // the daemon answers 200 OK with the full body. When that body exceeds
    // `MAX_SLICE_BYTES` (or has unknown length), retry once with the capped
    // `Range` and no `If-Range` so playback receives a bounded 206 slice
    // instead of hitting the per-IPC size limit.
    if !is_head
        && if_range.is_some()
        && effective_range.is_some()
        && upstream.status().as_u16() == 200
        && upstream
            .content_length()
            .is_none_or(|len| len > MAX_SLICE_BYTES)
    {
        drop(upstream);
        upstream = match send_upstream(false).await {
            Ok(resp) => resp,
            Err(_) => return empty_response(StatusCode::BAD_GATEWAY),
        };
    }

    let raw_status = upstream.status().as_u16();
    let content_range = upstream
        .headers()
        .get("content-range")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    // If the WebView sent an un-ranged GET and our capped 0..4MiB probe covered
    // the entire file, return a clean 200 OK without Content-Range.
    let promote_to_ok = synthesized_range
        && raw_status == 206
        && content_range
            .as_deref()
            .is_some_and(content_range_is_complete_file);

    let status = if promote_to_ok {
        StatusCode::OK
    } else {
        StatusCode::from_u16(raw_status).unwrap_or(StatusCode::BAD_GATEWAY)
    };

    let body = if is_head || matches!(status, StatusCode::NOT_MODIFIED | StatusCode::NO_CONTENT) {
        Vec::new()
    } else {
        let mut buf = Vec::new();
        loop {
            match upstream.chunk().await {
                Ok(Some(chunk)) => {
                    if (buf.len() + chunk.len()) as u64 > MAX_SLICE_BYTES {
                        return empty_response(StatusCode::BAD_GATEWAY);
                    }
                    buf.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(_) => return empty_response(StatusCode::BAD_GATEWAY),
            }
        }
        buf
    };

    let mut out = Response::builder()
        .status(status)
        .header("x-content-type-options", "nosniff");
    for name in [
        "content-type",
        "accept-ranges",
        "etag",
        "cache-control",
        "content-range",
        "content-length",
    ] {
        if promote_to_ok && name == "content-range" {
            continue;
        }
        if name == "content-length" && !is_head {
            continue;
        }
        if let Some(val) = upstream.headers().get(name) {
            out = out.header(name, val.as_bytes());
        }
    }
    if !is_head && !matches!(status, StatusCode::NOT_MODIFIED | StatusCode::NO_CONTENT) {
        out = out.header("content-length", body.len().to_string());
    }
    out.body(body)
        .unwrap_or_else(|_| empty_response(StatusCode::INTERNAL_SERVER_ERROR))
}

/// Tauri asynchronous URI scheme handler for `wxmedia`.
pub fn protocol(
    ctx: UriSchemeContext<'_, tauri::Wry>,
    request: Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    let method = request.method().clone();
    if method != Method::GET && method != Method::HEAD {
        responder.respond(empty_response(StatusCode::METHOD_NOT_ALLOWED));
        return;
    }
    let parsed = match parse_media_stream_uri(request.uri()) {
        Ok(parsed) => parsed,
        Err(_) => {
            responder.respond(empty_response(StatusCode::BAD_REQUEST));
            return;
        }
    };
    let header_str = |name: &str| {
        request
            .headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    let incoming_range = header_str("range");
    let if_range = header_str("if-range");
    let if_none_match = header_str("if-none-match");
    let desktop = ctx.app_handle().state::<Desktop>().inner().clone();

    tauri::async_runtime::spawn(async move {
        let active = {
            let inner = desktop.inner.lock().await;
            let Some(active) = inner
                .active
                .clone()
                .filter(|active| active.connection.id == parsed.connection_id)
            else {
                responder.respond(empty_response(StatusCode::UNAUTHORIZED));
                return;
            };
            if active.connection.local && desktop.check_local_hub_running(&inner).is_err() {
                responder.respond(empty_response(StatusCode::SERVICE_UNAVAILABLE));
                return;
            }
            active
        };
        let Ok(base) = crate::config::endpoint(&active.connection.endpoint) else {
            responder.respond(empty_response(StatusCode::BAD_GATEWAY));
            return;
        };
        let Ok(url) = base.join(&parsed.hub_path) else {
            responder.respond(empty_response(StatusCode::BAD_REQUEST));
            return;
        };
        if url.origin() != base.origin() {
            responder.respond(empty_response(StatusCode::BAD_REQUEST));
            return;
        }
        let response = fetch_media_slice(
            &active.http,
            url,
            active.key.as_str(),
            &method,
            incoming_range.as_deref(),
            if_range.as_deref(),
            if_none_match.as_deref(),
        )
        .await;
        responder.respond(response);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn parse_media_stream_uri_accepts_desktop_schemes_and_strips_connection_id() {
        let unix: Uri =
            "wxmedia://localhost/v1/accounts/one/moments/15072954910392160858/media/0/content?connectionId=local&variant=full"
                .parse()
                .unwrap();
        assert_eq!(
            parse_media_stream_uri(&unix).unwrap(),
            ParsedMediaStreamRequest {
                connection_id: "local".into(),
                hub_path:
                    "/v1/accounts/one/moments/15072954910392160858/media/0/content?variant=full"
                        .into(),
            }
        );

        let win: Uri =
            "http://wxmedia.localhost/v1/accounts/one/media/asset_1/content?representation=preview&connectionId=hub-2"
                .parse()
                .unwrap();
        assert_eq!(
            parse_media_stream_uri(&win).unwrap(),
            ParsedMediaStreamRequest {
                connection_id: "hub-2".into(),
                hub_path: "/v1/accounts/one/media/asset_1/content?representation=preview".into(),
            }
        );

        for bad in [
            "wxmedia://evil.example/v1/accounts/one/media/a/content?connectionId=local",
            "http://localhost/v1/accounts/one/media/a/content?connectionId=local",
            "wxmedia://localhost:8080/v1/accounts/one/media/a/content?connectionId=local",
            "wxmedia://localhost/v1/accounts/one/media/a/content",
            "wxmedia://localhost/v1/accounts/one/media/a/content?connectionId=a&connectionId=b",
            "wxmedia://localhost/v1/accounts/one/threads?connectionId=local",
            "wxmedia://localhost/v1/accounts/one/media/../x/content?connectionId=local",
            "wxmedia://localhost/v1/accounts/one/moments/123/media/64/content?connectionId=local",
            "wxmedia://localhost/v1/accounts/one/media/a/content?connectionId=local&ticket=abc",
        ] {
            let uri: Uri = bad.parse().unwrap();
            assert!(parse_media_stream_uri(&uri).is_err(), "{bad}");
        }
    }

    #[test]
    fn cap_range_header_bounds_open_and_oversized_slices() {
        let cap = 4 * 1024 * 1024;
        assert_eq!(cap_range_header("bytes=0-", cap), "bytes=0-4194303");
        assert_eq!(
            cap_range_header("bytes=1000-", cap),
            format!("bytes=1000-{}", 1000 + cap - 1)
        );
        assert_eq!(cap_range_header("bytes=0-10000000", cap), "bytes=0-4194303");
        assert_eq!(cap_range_header("bytes=0-1023", cap), "bytes=0-1023");
        assert_eq!(
            cap_range_header("bytes=-9999999", cap),
            format!("bytes=-{cap}")
        );
        assert_eq!(cap_range_header("bytes=-512", cap), "bytes=-512");
    }

    #[tokio::test]
    async fn fetch_media_slice_forwards_bearer_caps_range_and_promotes_small_unranged_get() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            // Request 1: open-ended Range gets capped to 4 MiB and returns 206.
            // Request 2: un-ranged GET on a small 5-byte file returns 200 OK.
            for expected in ["range: bytes=100-4194403", "range: bytes=0-4194303"] {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut req_buf = [0u8; 2048];
                let n = socket.read(&mut req_buf).await.unwrap();
                let text = String::from_utf8_lossy(&req_buf[..n]).to_ascii_lowercase();
                assert!(
                    text.contains("authorization: bearer secret-hub-key"),
                    "{text}"
                );
                assert!(text.contains(expected), "{text}");
                let resp = if expected.contains("100-") {
                    "HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nAccept-Ranges: bytes\r\nContent-Range: bytes 100-103/900000000\r\nContent-Length: 4\r\nConnection: close\r\n\r\nabcd"
                } else {
                    "HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nAccept-Ranges: bytes\r\nContent-Range: bytes 0-4/5\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello"
                };
                socket.write_all(resp.as_bytes()).await.unwrap();
                let _ = socket.shutdown().await;
            }
        });

        let client = reqwest::Client::new();
        let url = reqwest::Url::parse(&format!(
            "http://{addr}/v1/accounts/one/moments/99/media/0/content"
        ))
        .unwrap();

        let partial = fetch_media_slice(
            &client,
            url.clone(),
            "secret-hub-key",
            &Method::GET,
            Some("bytes=100-"),
            None,
            None,
        )
        .await;
        assert_eq!(partial.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            partial
                .headers()
                .get("content-range")
                .and_then(|v| v.to_str().ok()),
            Some("bytes 100-103/900000000")
        );
        assert_eq!(partial.body().as_slice(), b"abcd");

        let promoted = fetch_media_slice(
            &client,
            url,
            "secret-hub-key",
            &Method::GET,
            None,
            None,
            None,
        )
        .await;
        assert_eq!(promoted.status(), StatusCode::OK);
        assert!(promoted.headers().get("content-range").is_none());
        assert_eq!(promoted.body().as_slice(), b"hello");

        server.await.unwrap();
    }

    #[tokio::test]
    async fn fetch_media_slice_retries_without_if_range_when_mismatch_returns_large_200() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            // Request 1 carries If-Range and gets a 200 OK larger than MAX_SLICE_BYTES.
            let (mut s1, _) = listener.accept().await.unwrap();
            let mut buf1 = [0u8; 2048];
            let n1 = s1.read(&mut buf1).await.unwrap();
            let t1 = String::from_utf8_lossy(&buf1[..n1]).to_ascii_lowercase();
            assert!(t1.contains("if-range: \"old-etag\""), "{t1}");
            assert!(t1.contains("range: bytes=100-4194403"), "{t1}");
            let big_len = MAX_SLICE_BYTES + 1024;
            let resp1 = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nETag: \"new-etag\"\r\nContent-Length: {big_len}\r\nConnection: close\r\n\r\n"
            );
            s1.write_all(resp1.as_bytes()).await.unwrap();
            let _ = s1.shutdown().await;

            // Request 2 retries without If-Range and returns the bounded 206 slice.
            let (mut s2, _) = listener.accept().await.unwrap();
            let mut buf2 = [0u8; 2048];
            let n2 = s2.read(&mut buf2).await.unwrap();
            let t2 = String::from_utf8_lossy(&buf2[..n2]).to_ascii_lowercase();
            assert!(!t2.contains("if-range:"), "{t2}");
            assert!(t2.contains("range: bytes=100-4194403"), "{t2}");
            let resp2 = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nETag: \"new-etag\"\r\nContent-Range: bytes 100-103/{big_len}\r\nContent-Length: 4\r\nConnection: close\r\n\r\nwxyz"
            );
            s2.write_all(resp2.as_bytes()).await.unwrap();
            let _ = s2.shutdown().await;
        });

        let client = reqwest::Client::new();
        let url = reqwest::Url::parse(&format!(
            "http://{addr}/v1/accounts/one/favorites/16/channels/content"
        ))
        .unwrap();
        let resp = fetch_media_slice(
            &client,
            url,
            "secret-hub-key",
            &Method::GET,
            Some("bytes=100-"),
            Some("\"old-etag\""),
            None,
        )
        .await;
        assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            resp.headers().get("etag").and_then(|v| v.to_str().ok()),
            Some("\"new-etag\"")
        );
        assert_eq!(resp.body().as_slice(), b"wxyz");

        server.await.unwrap();
    }

    #[tokio::test]
    async fn fetch_media_slice_preserves_stable_etag_head_and_206_across_channels_probes() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let etag = "\"channels-900-2000\"";
        let full_payload: Vec<u8> = (0..2000).map(|i| (i % 251) as u8).collect();
        let server_payload = full_payload.clone();
        let server = tokio::spawn(async move {
            let responses: [(&str, &str, &str, Vec<u8>); 4] = [
                (
                    "head ",
                    "",
                    "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nAccept-Ranges: bytes\r\nETag: \"channels-900-2000\"\r\nContent-Length: 2000\r\nConnection: close\r\n\r\n",
                    Vec::new(),
                ),
                (
                    "get ",
                    "range: bytes=0-1",
                    "HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nAccept-Ranges: bytes\r\nETag: \"channels-900-2000\"\r\nContent-Range: bytes 0-1/2000\r\nContent-Length: 2\r\nConnection: close\r\n\r\n",
                    server_payload[..2].to_vec(),
                ),
                (
                    "get ",
                    "range: bytes=8-27",
                    "HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nAccept-Ranges: bytes\r\nETag: \"channels-900-2000\"\r\nContent-Range: bytes 8-27/2000\r\nContent-Length: 20\r\nConnection: close\r\n\r\n",
                    server_payload[8..=27].to_vec(),
                ),
                (
                    "get ",
                    "range: bytes=0-4194303",
                    "HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nAccept-Ranges: bytes\r\nETag: \"channels-900-2000\"\r\nContent-Range: bytes 0-1999/2000\r\nContent-Length: 2000\r\nConnection: close\r\n\r\n",
                    server_payload,
                ),
            ];
            for (method_prefix, range_expect, head, body) in responses {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 2048];
                let n = socket.read(&mut buf).await.unwrap();
                let text = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                assert!(text.starts_with(method_prefix), "{text}");
                if !range_expect.is_empty() {
                    assert!(text.contains(range_expect), "{text}");
                    assert!(text.contains("if-range: \"channels-900-2000\""), "{text}");
                }
                socket.write_all(head.as_bytes()).await.unwrap();
                socket.write_all(&body).await.unwrap();
                let _ = socket.shutdown().await;
            }
        });

        let client = reqwest::Client::new();
        let url = reqwest::Url::parse(&format!(
            "http://{addr}/v1/accounts/one/moments/900/media/0/content"
        ))
        .unwrap();

        let head =
            fetch_media_slice(&client, url.clone(), "k", &Method::HEAD, None, None, None).await;
        assert_eq!(head.status(), StatusCode::OK);
        assert_eq!(
            head.headers()
                .get("content-length")
                .and_then(|v| v.to_str().ok()),
            Some("2000")
        );
        assert_eq!(
            head.headers().get("etag").and_then(|v| v.to_str().ok()),
            Some(etag)
        );
        assert!(head.body().is_empty());

        for (range, expected_cr, expected_body) in [
            ("bytes=0-1", "bytes 0-1/2000", &full_payload[..2]),
            ("bytes=8-27", "bytes 8-27/2000", &full_payload[8..=27]),
            // Explicit open-ended Range on a < 4 MiB video must stay 206, never promote to 200.
            ("bytes=0-", "bytes 0-1999/2000", &full_payload[..]),
        ] {
            let resp = fetch_media_slice(
                &client,
                url.clone(),
                "k",
                &Method::GET,
                Some(range),
                Some(etag),
                None,
            )
            .await;
            assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT, "{range}");
            assert_eq!(
                resp.headers()
                    .get("content-range")
                    .and_then(|v| v.to_str().ok()),
                Some(expected_cr),
                "{range}"
            );
            assert_eq!(
                resp.headers()
                    .get("content-length")
                    .and_then(|v| v.to_str().ok()),
                Some(expected_body.len().to_string().as_str()),
                "{range}"
            );
            assert_eq!(
                resp.headers().get("etag").and_then(|v| v.to_str().ok()),
                Some(etag),
                "{range}"
            );
            assert_eq!(resp.body().as_slice(), expected_body, "{range}");
        }

        server.await.unwrap();
    }
}
