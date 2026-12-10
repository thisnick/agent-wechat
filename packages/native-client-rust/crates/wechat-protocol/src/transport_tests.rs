//! Tests of the transport traits and HTTP over a byte stream.
use super::*;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Mutex,
};

struct FakeClock {
    monotonic: AtomicU64,
    unix_ms: AtomicU64,
}
impl FakeClock {
    fn new(unix_ms: u64) -> Self {
        Self {
            monotonic: AtomicU64::new(1000),
            unix_ms: AtomicU64::new(unix_ms),
        }
    }
}
impl Clock for FakeClock {
    fn monotonic_ms(&self) -> u64 {
        self.monotonic.load(Ordering::Acquire)
    }
    fn unix_time_ms(&self) -> Result<u64> {
        Ok(self.unix_ms.load(Ordering::Acquire))
    }
}

struct ScriptedStream {
    reads: Vec<ReadOutcomeOrBytes>,
    written: Arc<Mutex<Vec<u8>>>,
    closed: Arc<Mutex<bool>>,
}
enum ReadOutcomeOrBytes {
    Data(Vec<u8>),
    Eof,
    TimedOut,
}
impl AsyncByteStream for ScriptedStream {
    fn read<'a>(
        &'a mut self,
        buf: &'a mut [u8],
        _timeout: Duration,
    ) -> TransportFuture<'a, Result<ReadOutcome>> {
        Box::pin(async move {
            if self.reads.is_empty() {
                return Ok(ReadOutcome::Eof);
            }
            match self.reads.remove(0) {
                ReadOutcomeOrBytes::Data(mut data) => {
                    let n = data.len().min(buf.len());
                    buf[..n].copy_from_slice(&data[..n]);
                    if n < data.len() {
                        self.reads
                            .insert(0, ReadOutcomeOrBytes::Data(data.split_off(n)));
                    }
                    Ok(ReadOutcome::Bytes(n))
                }
                ReadOutcomeOrBytes::Eof => Ok(ReadOutcome::Eof),
                ReadOutcomeOrBytes::TimedOut => Ok(ReadOutcome::TimedOut),
            }
        })
    }
    fn write_all<'a>(
        &'a mut self,
        buf: &'a [u8],
        _timeout: Duration,
    ) -> TransportFuture<'a, Result<()>> {
        Box::pin(async move {
            self.written.lock().unwrap().extend_from_slice(buf);
            Ok(())
        })
    }
    fn close<'a>(&'a mut self) -> TransportFuture<'a, Result<()>> {
        Box::pin(async move {
            *self.closed.lock().unwrap() = true;
            Ok(())
        })
    }
}

struct SingleStreamTransport {
    expected: Mutex<Option<(String, u16)>>,
    reads: Mutex<Vec<ReadOutcomeOrBytes>>,
    written: Arc<Mutex<Vec<u8>>>,
    closed: Arc<Mutex<bool>>,
}
impl SingleStreamTransport {
    fn new(host: &str, port: u16, reads: Vec<ReadOutcomeOrBytes>) -> Self {
        Self {
            expected: Mutex::new(Some((host.to_string(), port))),
            reads: Mutex::new(reads),
            written: Arc::new(Mutex::new(Vec::new())),
            closed: Arc::new(Mutex::new(false)),
        }
    }
}
impl StreamTransport for SingleStreamTransport {
    fn connect<'a>(
        &'a self,
        host: &'a str,
        port: u16,
        _timeout: Duration,
    ) -> TransportFuture<'a, Result<Box<dyn AsyncByteStream>>> {
        let host = host.to_string();
        Box::pin(async move {
            if let Some((eh, ep)) = self.expected.lock().unwrap().as_ref() {
                ensure!(host == *eh && port == *ep, "unexpected connect target");
            }
            let reads = std::mem::take(&mut *self.reads.lock().unwrap());
            Ok(Box::new(ScriptedStream {
                reads,
                written: self.written.clone(),
                closed: self.closed.clone(),
            }) as Box<dyn AsyncByteStream>)
        })
    }
}

#[tokio::test]
async fn http_over_stream_handles_post_content_length_and_headers() {
    let streams = Arc::new(SingleStreamTransport::new(
        "short.weixin.qq.com",
        80,
        vec![
            ReadOutcomeOrBytes::Data(
                b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nX-Test: ok\r\n\r\nhe".to_vec(),
            ),
            ReadOutcomeOrBytes::Data(b"llo".to_vec()),
        ],
    ));
    let client = HttpOverStream::new(streams.clone(), Arc::new(FakeClock::new(1_700_000_000_000)));
    let response = client
        .send(HttpRequest {
            method: HttpMethod::Post,
            url: Url::parse("http://short.weixin.qq.com/mmtls/01020304").unwrap(),
            headers: vec![
                ("Content-Type".into(), "application/octet-stream".into()),
                ("Upgrade".into(), "mmtls".into()),
                ("Connection".into(), "close".into()),
            ],
            body: b"ping".to_vec(),
            timeout: Duration::from_secs(5),
            max_response_bytes: 1024,
        })
        .await
        .unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(response.body, b"hello");
    assert_eq!(response.header("x-test"), Some("ok"));
    assert!(*streams.closed.lock().unwrap());
    let sent = String::from_utf8(streams.written.lock().unwrap().clone()).unwrap();
    assert!(sent.starts_with(
        "POST /mmtls/01020304 HTTP/1.1\r\nHost: short.weixin.qq.com\r\nContent-Length: 4\r\n"
    ));
    assert_eq!(sent.matches("Connection: close").count(), 1);
    assert!(sent.ends_with("\r\n\r\nping"));
}

#[tokio::test]
async fn http_over_stream_decodes_byte_split_chunked_body_and_enforces_budget() {
    let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6;ext=1\r\n world\r\n0\r\nX-Trail: 1\r\n\r\n";
    let reads = raw
        .iter()
        .map(|&b| ReadOutcomeOrBytes::Data(vec![b]))
        .collect();
    let streams = Arc::new(SingleStreamTransport::new("203.0.113.10", 443, reads));
    let client = HttpOverStream::new(streams, Arc::new(FakeClock::new(1_700_000_000_000)));
    let response = client
        .send(HttpRequest {
            method: HttpMethod::Post,
            url: Url::parse("http://203.0.113.10:443/download").unwrap(),
            headers: vec![],
            body: vec![],
            timeout: Duration::from_secs(5),
            max_response_bytes: 11,
        })
        .await
        .unwrap();
    assert_eq!(response.body, b"hello world");

    let over_reads = vec![ReadOutcomeOrBytes::Data(raw.to_vec())];
    let streams = Arc::new(SingleStreamTransport::new("203.0.113.10", 443, over_reads));
    let client = HttpOverStream::new(streams, Arc::new(FakeClock::new(1_700_000_000_000)));
    assert!(client
        .send(HttpRequest {
            method: HttpMethod::Post,
            url: Url::parse("http://203.0.113.10:443/download").unwrap(),
            headers: vec![],
            body: vec![],
            timeout: Duration::from_secs(5),
            max_response_bytes: 10,
        })
        .await
        .is_err());
}

#[tokio::test]
async fn http_over_stream_rejects_https_smuggling_oversized_and_timeouts() {
    let clock = Arc::new(FakeClock::new(1_700_000_000_000));
    let empty = Arc::new(SingleStreamTransport::new(
        "short.weixin.qq.com",
        80,
        vec![],
    ));
    let client = HttpOverStream::new(empty, clock.clone());
    // Refuses HTTPS rather than downgrading.
    assert!(client
        .send(HttpRequest {
            method: HttpMethod::Get,
            url: Url::parse("https://short.weixin.qq.com/x").unwrap(),
            headers: vec![],
            body: vec![],
            timeout: Duration::from_secs(5),
            max_response_bytes: 1024,
        })
        .await
        .is_err());
    // Refuses CRLF header injection and restricted framing headers.
    for (k, v) in [
        ("X-Bad", "ok\r\nInjected: 1"),
        ("Host", "evil.example"),
        ("Content-Length", "0"),
        ("Transfer-Encoding", "chunked"),
    ] {
        assert!(client
            .send(HttpRequest {
                method: HttpMethod::Get,
                url: Url::parse("http://short.weixin.qq.com/x").unwrap(),
                headers: vec![(k.into(), v.into())],
                body: vec![],
                timeout: Duration::from_secs(5),
                max_response_bytes: 1024,
            })
            .await
            .is_err());
    }
    // Rejects conflicting Content-Length + Transfer-Encoding.
    let bad_frames = [
        b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nContent-Length: 6\r\n\r\nhello".as_slice(),
        b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nContent-Length: 9999\r\n\r\n",
    ];
    for raw in bad_frames {
        let s = Arc::new(SingleStreamTransport::new(
            "short.weixin.qq.com",
            80,
            vec![ReadOutcomeOrBytes::Data(raw.to_vec())],
        ));
        let c = HttpOverStream::new(s, clock.clone());
        assert!(c
            .send(HttpRequest {
                method: HttpMethod::Get,
                url: Url::parse("http://short.weixin.qq.com/x").unwrap(),
                headers: vec![],
                body: vec![],
                timeout: Duration::from_secs(5),
                max_response_bytes: 64,
            })
            .await
            .is_err());
    }
    // Timeout classifies as TransportError::Timeout.
    let s = Arc::new(SingleStreamTransport::new(
        "short.weixin.qq.com",
        80,
        vec![ReadOutcomeOrBytes::TimedOut],
    ));
    let c = HttpOverStream::new(s, clock);
    let err = c
        .send(HttpRequest {
            method: HttpMethod::Get,
            url: Url::parse("http://short.weixin.qq.com/x").unwrap(),
            headers: vec![],
            body: vec![],
            timeout: Duration::from_secs(5),
            max_response_bytes: 64,
        })
        .await
        .unwrap_err();
    assert_eq!(
        err.downcast_ref::<TransportError>(),
        Some(&TransportError::Timeout)
    );
}

#[tokio::test]
async fn http_over_stream_reads_close_delimited_body_within_budget() {
    let s = Arc::new(SingleStreamTransport::new(
        "short.weixin.qq.com",
        80,
        vec![
            ReadOutcomeOrBytes::Data(b"HTTP/1.1 200 OK\r\n\r\nabc".to_vec()),
            ReadOutcomeOrBytes::Data(b"def".to_vec()),
            ReadOutcomeOrBytes::Eof,
        ],
    ));
    let c = HttpOverStream::new(s, Arc::new(FakeClock::new(1_700_000_000_000)));
    let resp = c
        .send(HttpRequest {
            method: HttpMethod::Get,
            url: Url::parse("http://short.weixin.qq.com/x").unwrap(),
            headers: vec![],
            body: vec![],
            timeout: Duration::from_secs(5),
            max_response_bytes: 6,
        })
        .await
        .unwrap();
    assert_eq!(resp.body, b"abcdef");
}

#[tokio::test]
async fn http_over_stream_handles_302_204_strict_headers_truncation_and_close_on_error() {
    let clock = Arc::new(FakeClock::new(1_700_000_000_000));

    // 302 must NOT follow Location; only one connection is opened.
    let s302 = Arc::new(SingleStreamTransport::new(
        "short.weixin.qq.com",
        80,
        vec![ReadOutcomeOrBytes::Data(
            b"HTTP/1.1 302 Found\r\nLocation: http://evil.example/\r\nContent-Length: 0\r\n\r\n"
                .to_vec(),
        )],
    ));
    let resp = HttpOverStream::new(s302.clone(), clock.clone())
        .send(HttpRequest {
            method: HttpMethod::Get,
            url: Url::parse("http://short.weixin.qq.com/x").unwrap(),
            headers: vec![],
            body: vec![],
            timeout: Duration::from_secs(5),
            max_response_bytes: 64,
        })
        .await
        .unwrap();
    assert_eq!(resp.status, 302);
    assert_eq!(resp.header("location"), Some("http://evil.example/"));
    assert!(resp.body.is_empty());

    // 204 No Content returns empty body cleanly without Content-Length.
    let s204 = Arc::new(SingleStreamTransport::new(
        "short.weixin.qq.com",
        80,
        vec![ReadOutcomeOrBytes::Data(
            b"HTTP/1.1 204 No Content\r\n\r\n".to_vec(),
        )],
    ));
    let resp = HttpOverStream::new(s204, clock.clone())
        .send(HttpRequest {
            method: HttpMethod::Get,
            url: Url::parse("http://short.weixin.qq.com/x").unwrap(),
            headers: vec![],
            body: vec![],
            timeout: Duration::from_secs(5),
            max_response_bytes: 64,
        })
        .await
        .unwrap();
    assert_eq!(resp.status, 204);
    assert!(resp.body.is_empty());

    // Reject port 0.
    let s0 = Arc::new(SingleStreamTransport::new(
        "short.weixin.qq.com",
        80,
        vec![],
    ));
    assert!(HttpOverStream::new(s0, clock.clone())
        .send(HttpRequest {
            method: HttpMethod::Get,
            url: Url::parse("http://short.weixin.qq.com:0/x").unwrap(),
            headers: vec![],
            body: vec![],
            timeout: Duration::from_secs(5),
            max_response_bytes: 64,
        })
        .await
        .is_err());

    // Reject strict HTTP parser edge cases AND verify stream is closed on error.
    let mut oversized_head = b"HTTP/1.1 200 OK\r\nX-Pad: ".to_vec();
    oversized_head.extend(vec![b'a'; MAX_HTTP_HEADER_BYTES + 32]);
    oversized_head.extend_from_slice(b"\r\n\r\n");

    let bad_responses: &[&[u8]] = &[
        b"HTTP/1.1 2000 OK\r\nContent-Length: 0\r\n\r\n",
        b"HTTP/1.1 200OK\r\nContent-Length: 0\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nContent-Length : 0\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nX-Bad: a\nb\r\nContent-Length: 0\r\n\r\n",
        oversized_head.as_slice(),
    ];
    for raw in bad_responses {
        let s = Arc::new(SingleStreamTransport::new(
            "short.weixin.qq.com",
            80,
            vec![ReadOutcomeOrBytes::Data(raw.to_vec())],
        ));
        let err = HttpOverStream::new(s.clone(), clock.clone())
            .send(HttpRequest {
                method: HttpMethod::Get,
                url: Url::parse("http://short.weixin.qq.com/x").unwrap(),
                headers: vec![],
                body: vec![],
                timeout: Duration::from_secs(5),
                max_response_bytes: 64,
            })
            .await;
        assert!(err.is_err(), "expected error for malformed HTTP head");
        assert!(
            *s.closed.lock().unwrap(),
            "stream must be closed on response error"
        );
    }

    // Truncated Content-Length EOF classifies as TransportError::Interrupted and closes stream.
    let s_eof = Arc::new(SingleStreamTransport::new(
        "short.weixin.qq.com",
        80,
        vec![
            ReadOutcomeOrBytes::Data(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nhi".to_vec()),
            ReadOutcomeOrBytes::Eof,
        ],
    ));
    let err = HttpOverStream::new(s_eof.clone(), clock)
        .send(HttpRequest {
            method: HttpMethod::Get,
            url: Url::parse("http://short.weixin.qq.com/x").unwrap(),
            headers: vec![],
            body: vec![],
            timeout: Duration::from_secs(5),
            max_response_bytes: 64,
        })
        .await
        .unwrap_err();
    assert_eq!(
        err.downcast_ref::<TransportError>(),
        Some(&TransportError::Interrupted)
    );
    assert!(*s_eof.closed.lock().unwrap());

    // Oversized Content-Length, chunked, and close-delimited bodies classify as
    // TransportError::ResponseTooLarge and close the stream.
    let oversized_cases: &[&[u8]] = &[
        b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n41\r\n",
        b"HTTP/1.1 200 OK\r\n\r\n0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdefX",
    ];
    for raw in oversized_cases {
        let s_big = Arc::new(SingleStreamTransport::new(
            "short.weixin.qq.com",
            80,
            vec![ReadOutcomeOrBytes::Data(raw.to_vec())],
        ));
        let err = HttpOverStream::new(s_big.clone(), Arc::new(FakeClock::new(1_700_000_000_000)))
            .send(HttpRequest {
                method: HttpMethod::Get,
                url: Url::parse("http://short.weixin.qq.com/x").unwrap(),
                headers: vec![],
                body: vec![],
                timeout: Duration::from_secs(5),
                max_response_bytes: 64,
            })
            .await
            .unwrap_err();
        assert_eq!(
            find_transport_error(&err),
            Some(TransportError::ResponseTooLarge)
        );
        assert!(*s_big.closed.lock().unwrap());
    }

    // Arc<T: Clock> delegates Clock directly without dereferencing.
    let arc_clock: Arc<dyn Clock> = Arc::new(FakeClock::new(1_700_000_000_000));
    assert_eq!(arc_clock.unix_time_secs().unwrap(), 1_700_000_000);
    arc_clock.sleep(Duration::from_millis(1)).await;
}

#[tokio::test]
async fn default_send_streaming_async_caps_unbounded_max_response_bytes() {
    struct RecordingBufferedHttp(Mutex<Option<usize>>);

    impl HttpTransport for RecordingBufferedHttp {
        fn send<'a>(&'a self, request: HttpRequest) -> TransportFuture<'a, Result<HttpResponse>> {
            *self.0.lock().unwrap() = Some(request.max_response_bytes);
            Box::pin(async {
                Ok(HttpResponse {
                    status: 200,
                    headers: vec![],
                    body: b"ok".to_vec(),
                })
            })
        }
    }

    struct CountingSink(Vec<u8>);
    impl AsyncHttpBodySink for CountingSink {
        fn head<'a>(&'a mut self, _head: &'a HttpResponseHead) -> TransportFuture<'a, Result<()>> {
            Box::pin(async { Ok(()) })
        }

        fn chunk<'a>(&'a mut self, bytes: &'a [u8]) -> TransportFuture<'a, Result<()>> {
            self.0.extend_from_slice(bytes);
            Box::pin(async { Ok(()) })
        }
    }

    let http = RecordingBufferedHttp(Mutex::new(None));
    let mut sink = CountingSink(Vec::new());
    http.send_streaming_async(
        HttpRequest {
            method: HttpMethod::Get,
            url: Url::parse("https://finder.video.qq.com/test").unwrap(),
            headers: vec![],
            body: vec![],
            timeout: Duration::from_secs(5),
            max_response_bytes: usize::MAX,
        },
        &mut sink,
    )
    .await
    .unwrap();
    assert_eq!(
        *http.0.lock().unwrap(),
        Some(crate::media::MAX_VIDEO_DOWNLOAD_BYTES)
    );
    assert_eq!(sink.0, b"ok");
}
