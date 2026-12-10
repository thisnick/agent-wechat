//! Count-based unit tests for Favorites CDN `/uploadstorage` and
//! `/uploadstoragev4` uploads. Zero real sleeps, zero wall-clock assertions,
//! and zero on-disk 200 MiB fixtures: large inputs stream from deterministic
//! virtual `AsyncUploadSource`s.
use super::*;
use crate::favorites::{
    FavoriteFileDigest, FavoriteFileType, PreparedFavoriteSource, FAVORITE_V4_THRESHOLD,
    NOTE_FILE_SIZE_LIMIT,
};
use crate::media::{AsyncUploadSource, CdnConfig};
use crate::transport::{
    Clock, HttpRequest, HttpResponse, HttpTransport, TransportError, TransportFuture,
};
use std::collections::VecDeque;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const TEST_KEY: [u8; 16] = [
    0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f,
];
const TEST_FILE_KEY: &str = "92fe57a8231d2332214361e206afa6ec";

/// Monotonic test clock that advances deterministically on `sleep` without
/// blocking, recording every requested sleep duration.
struct TestClock {
    now_ms: AtomicU64,
    sleeps: Mutex<Vec<Duration>>,
}

impl TestClock {
    fn new() -> Self {
        Self {
            now_ms: AtomicU64::new(1_000),
            sleeps: Mutex::new(Vec::new()),
        }
    }

    fn advance(&self, delta: Duration) {
        self.now_ms
            .fetch_add(delta.as_millis() as u64, Ordering::AcqRel);
    }

    fn sleeps(&self) -> Vec<Duration> {
        self.sleeps.lock().unwrap().clone()
    }
}

impl Clock for TestClock {
    fn unix_time_ms(&self) -> Result<u64> {
        Ok(1_700_000_000_000)
    }

    fn monotonic_ms(&self) -> u64 {
        self.now_ms.load(Ordering::Acquire)
    }

    fn sleep<'a>(&'a self, duration: Duration) -> TransportFuture<'a, ()> {
        self.sleeps.lock().unwrap().push(duration);
        self.advance(duration);
        Box::pin(async {})
    }
}

/// Deterministic virtual byte source that synthesizes bytes by offset so tests
/// can stream > 25 MiB without allocating the whole plaintext buffer.
struct PatternSource {
    len: u64,
    max_read: AtomicUsize,
    total_reads: AtomicUsize,
    total_bytes_read: AtomicU64,
}

impl PatternSource {
    fn new(len: u64) -> Arc<Self> {
        Arc::new(Self {
            len,
            max_read: AtomicUsize::new(0),
            total_reads: AtomicUsize::new(0),
            total_bytes_read: AtomicU64::new(0),
        })
    }

    fn byte_at(offset: u64) -> u8 {
        ((offset.wrapping_mul(31)) ^ (offset >> 7)) as u8
    }

    fn materialize(&self) -> Vec<u8> {
        (0..self.len).map(Self::byte_at).collect()
    }
}

impl AsyncUploadSource for PatternSource {
    fn read_at<'a>(&'a self, offset: u64, buf: &'a mut [u8]) -> TransportFuture<'a, Result<()>> {
        Box::pin(async move {
            let end = offset
                .checked_add(buf.len() as u64)
                .ok_or_else(|| anyhow::anyhow!("pattern offset overflow"))?;
            ensure!(end <= self.len, "read past end of pattern source");
            self.total_reads.fetch_add(1, Ordering::AcqRel);
            self.total_bytes_read
                .fetch_add(buf.len() as u64, Ordering::AcqRel);
            self.max_read.fetch_max(buf.len(), Ordering::AcqRel);
            for (idx, slot) in buf.iter_mut().enumerate() {
                *slot = Self::byte_at(offset + idx as u64);
            }
            Ok(())
        })
    }
}

struct SliceSource(Vec<u8>);

impl AsyncUploadSource for SliceSource {
    fn read_at<'a>(&'a self, offset: u64, buf: &'a mut [u8]) -> TransportFuture<'a, Result<()>> {
        Box::pin(async move {
            let start = usize::try_from(offset)?;
            let end = start + buf.len();
            ensure!(end <= self.0.len(), "read past slice source");
            buf.copy_from_slice(&self.0[start..end]);
            Ok(())
        })
    }
}

/// Source that panics if `read_at` is ever called (used to verify size caps
/// reject oversized inputs before reading a single byte).
struct NeverReadSource;

impl AsyncUploadSource for NeverReadSource {
    fn read_at<'a>(&'a self, _offset: u64, _buf: &'a mut [u8]) -> TransportFuture<'a, Result<()>> {
        panic!("source must not be read when length exceeds NOTE_FILE_SIZE_LIMIT");
    }
}

fn cdn_config_with(ip: Ipv4Addr, auth_key: &[u8]) -> CdnConfig {
    CdnConfig {
        version: 1,
        uin: 123_456,
        client_version: 0x1800_0000,
        client_os_type: "Linux".into(),
        auth_key: auth_key.to_vec(),
        server_ips: vec![ip],
        front_id: 0,
        location: None,
    }
}

fn test_client() -> CdnClient {
    CdnClient::new(
        cdn_config_with(Ipv4Addr::new(1, 1, 1, 1), b"auth-key-initial"),
        Duration::from_secs(25),
    )
    .unwrap()
}

struct RecordedRequest {
    path: String,
    host_ip: String,
    timeout: Duration,
    fields: CdnFields,
}

enum ScriptedReply {
    /// Reply with `retcode = 0`, echoing `seq`/`rangestart`/`rangeend`, and
    /// setting `fileid` when `rangeend + 1 == totalsize`.
    AutoAck,
    /// Return a custom reply built from the request fields.
    Custom(CdnFields),
    /// Simulate a retryable transport drop/timeout error.
    TransportError(&'static str),
}

struct ScriptedHttp {
    script: Mutex<VecDeque<ScriptedReply>>,
    recorded: Mutex<Vec<RecordedRequest>>,
    in_flight: AtomicUsize,
    max_in_flight: AtomicUsize,
    advance_on_reply: Option<(Arc<TestClock>, Mutex<VecDeque<Duration>>)>,
}

impl ScriptedHttp {
    fn auto_ack() -> Self {
        Self::with_script(Vec::new())
    }

    fn with_script(replies: Vec<ScriptedReply>) -> Self {
        Self {
            script: Mutex::new(replies.into()),
            recorded: Mutex::new(Vec::new()),
            in_flight: AtomicUsize::new(0),
            max_in_flight: AtomicUsize::new(0),
            advance_on_reply: None,
        }
    }

    fn with_clock_steps(mut self, clock: Arc<TestClock>, steps: Vec<Duration>) -> Self {
        self.advance_on_reply = Some((clock, Mutex::new(steps.into())));
        self
    }

    fn recorded(&self) -> std::sync::MutexGuard<'_, Vec<RecordedRequest>> {
        self.recorded.lock().unwrap()
    }
}

impl HttpTransport for ScriptedHttp {
    fn send<'a>(&'a self, request: HttpRequest) -> TransportFuture<'a, Result<HttpResponse>> {
        Box::pin(async move {
            let current = self.in_flight.fetch_add(1, Ordering::AcqRel) + 1;
            self.max_in_flight.fetch_max(current, Ordering::AcqRel);
            let fields = unpack_cdn(&request.body)?;
            let action = self
                .script
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(ScriptedReply::AutoAck);
            let host_ip = request.url.host_str().unwrap_or_default().to_owned();
            self.recorded.lock().unwrap().push(RecordedRequest {
                path: request.url.path().to_owned(),
                host_ip,
                timeout: request.timeout,
                fields: fields.clone(),
            });
            if let Some((clock, steps)) = &self.advance_on_reply {
                if let Some(step) = steps.lock().unwrap().pop_front() {
                    clock.advance(step);
                }
            }
            let outcome = match action {
                ScriptedReply::TransportError(msg) => {
                    Err(anyhow::Error::new(TransportError::Timeout).context(msg))
                }
                ScriptedReply::Custom(reply) => Ok(HttpResponse {
                    status: 200,
                    headers: vec![],
                    body: pack_cdn(&reply)?,
                }),
                ScriptedReply::AutoAck => {
                    let mut reply = CdnFields::new();
                    put(&mut reply, "retcode", 0);
                    for key in ["seq", "rangestart", "rangeend"] {
                        reply.insert(key.into(), fields[key].clone());
                    }
                    if integer(&fields, "rangeend")? + 1 == integer(&fields, "totalsize")? {
                        reply.insert("fileid".into(), b"synthetic-v4-fileid".to_vec());
                    }
                    Ok(HttpResponse {
                        status: 200,
                        headers: vec![],
                        body: pack_cdn(&reply)?,
                    })
                }
            };
            self.in_flight.fetch_sub(1, Ordering::AcqRel);
            outcome
        })
    }
}

fn reply_fields(pairs: &[(&str, &str)]) -> CdnFields {
    let mut fields = CdnFields::new();
    for (k, v) in pairs {
        fields.insert((*k).into(), v.as_bytes().to_vec());
    }
    fields
}

fn complete_reply(file_id: &str) -> ScriptedReply {
    ScriptedReply::Custom(reply_fields(&[("retcode", "0"), ("fileid", file_id)]))
}

async fn prepare_pattern(
    len: u64,
    file_type: FavoriteFileType,
) -> (Arc<PatternSource>, PreparedFavoriteSource) {
    let source = PatternSource::new(len);
    let digest = FavoriteFileDigest::from_source(&*source, len)
        .await
        .unwrap();
    let prepared = PreparedFavoriteSource::with_key(
        source.clone(),
        digest,
        file_type,
        TEST_FILE_KEY,
        &TEST_KEY,
    )
    .unwrap();
    (source, prepared)
}

#[tokio::test]
async fn boundaries_select_uploadstorage_at_25_mib_and_v4_above_25_mib() {
    // 26,214,400 B (= 25 MiB) stays on /uploadstorage for both Image (10001) and Video (10002).
    for (file_type, expected_code) in [
        (FavoriteFileType::Image, 10001),
        (FavoriteFileType::Video, 10002),
    ] {
        let (_, prepared) = prepare_pattern(FAVORITE_V4_THRESHOLD as u64, file_type).await;
        assert!(!prepared.uses_v4());
        let http = ScriptedHttp::auto_ack();
        let clock = TestClock::new();
        let uploaded = test_client()
            .upload_favorite_source_async(&prepared, &http, &clock)
            .await
            .unwrap();
        assert_eq!(uploaded.url, "synthetic-v4-fileid");
        assert_eq!(http.max_in_flight.load(Ordering::Acquire), 1);
        let reqs = http.recorded();
        // 25 MiB = 200 * 128 KiB exact multiple -> 200 full chunks + 16-byte spillover = 201.
        assert_eq!(reqs.len(), 201);
        assert_eq!(reqs[0].path, "/uploadstorage");
        assert_eq!(reqs[0].timeout, Duration::from_secs(10));
        assert_eq!(integer(&reqs[0].fields, "filetype").unwrap(), expected_code);
        assert_eq!(integer(&reqs[0].fields, "rangestart").unwrap(), 0);
        assert_eq!(integer(&reqs[0].fields, "rangeend").unwrap(), 131_071);
        assert_eq!(integer(&reqs[0].fields, "acceptdupack").unwrap(), 1);
    }

    // 26,214,401 B (= 25 MiB + 1) uses /uploadstoragev4 (filetype = 10007, 512 KiB chunks, 30 s).
    let len = FAVORITE_V4_THRESHOLD as u64 + 1;
    let (_, prepared) = prepare_pattern(len, FavoriteFileType::Image).await;
    assert!(prepared.uses_v4());
    let http = ScriptedHttp::auto_ack();
    let clock = TestClock::new();
    let uploaded = test_client()
        .upload_favorite_source_async(&prepared, &http, &clock)
        .await
        .unwrap();
    assert_eq!(uploaded.url, "synthetic-v4-fileid");
    assert_eq!(http.max_in_flight.load(Ordering::Acquire), 1);
    let reqs = http.recorded();
    // 26,214,401 padded to 26,214,416 = 50 * 524,288 + 16 -> 51 chunks.
    assert_eq!(reqs.len(), 51);
    let mut expected_start = 0i64;
    for (idx, req) in reqs.iter().enumerate() {
        assert_eq!(req.path, "/uploadstoragev4");
        assert_eq!(req.timeout, Duration::from_secs(30));
        assert_eq!(integer(&req.fields, "filetype").unwrap(), 10007);
        assert_eq!(integer(&req.fields, "totalsize").unwrap(), 26_214_416);
        assert_eq!(integer(&req.fields, "rawtotalsize").unwrap(), len as i64);
        assert_eq!(integer(&req.fields, "seq").unwrap(), (idx + 1) as i64);
        assert_eq!(integer(&req.fields, "acceptdupack").unwrap(), 1);
        let start = integer(&req.fields, "rangestart").unwrap();
        let end = integer(&req.fields, "rangeend").unwrap();
        assert_eq!(start, expected_start);
        let expected_len = if idx < 50 { 524_288 } else { 16 };
        assert_eq!(end - start + 1, expected_len);
        assert!(req.fields.contains_key("blockmd5"));
        assert!(req.fields.contains_key("filedatamd5"));
        expected_start = end + 1;
    }
    assert_eq!(expected_start, 26_214_416);
}

#[tokio::test]
async fn exact_v4_multiple_sends_16_byte_spillover_alone_without_filedatamd5() {
    let len = 51u64 * 524_288; // 26,738,688 B (> 25 MiB, exact 512 KiB multiple)
    let (source, prepared) = prepare_pattern(len, FavoriteFileType::Video).await;
    let reads_after_digest = source.total_reads.load(Ordering::Acquire);
    let http = ScriptedHttp::auto_ack();
    let clock = TestClock::new();
    let uploaded = test_client()
        .upload_favorite_source_async(&prepared, &http, &clock)
        .await
        .unwrap();
    assert_eq!(uploaded.url, "synthetic-v4-fileid");
    assert_eq!(http.max_in_flight.load(Ordering::Acquire), 1);

    let reqs = http.recorded();
    assert_eq!(reqs.len(), 52);
    // Spillover chunk did not touch the source: only the 51 full chunks read plaintext.
    assert_eq!(
        source.total_reads.load(Ordering::Acquire) - reads_after_digest,
        51
    );
    for (idx, req) in reqs[..51].iter().enumerate() {
        let start = (idx as i64) * 524_288;
        assert_eq!(integer(&req.fields, "rangestart").unwrap(), start);
        assert_eq!(integer(&req.fields, "rangeend").unwrap(), start + 524_287);
        assert!(req.fields.contains_key("filedatamd5"));
        assert_eq!(req.fields["blockmd5"], req.fields["filedatamd5"]);
    }
    let spillover = &reqs[51];
    assert_eq!(
        integer(&spillover.fields, "rangestart").unwrap(),
        len as i64
    );
    assert_eq!(
        integer(&spillover.fields, "rangeend").unwrap(),
        len as i64 + 15
    );
    assert_eq!(spillover.fields["filedata"].len(), 16);
    assert!(spillover.fields.contains_key("blockmd5"));
    assert!(!spillover.fields.contains_key("filedatamd5"));
    // Independent expected bytes generated with OpenSSL (`openssl enc -aes-128-ecb -K 00..0f -nopad`)
    // for the 16-byte PKCS#7 spillover block `[0x10; 16]`.
    assert_eq!(
        hex::encode(&spillover.fields["filedata"]),
        "954f64f2e4e86e9eee82d20216684899"
    );
    assert_eq!(
        spillover.fields["blockmd5"],
        b"6ea3c5ff08b8effca5bc06396cb63819"
    );
}

#[tokio::test]
async fn streaming_ciphertext_matches_whole_file_aes_ecb_and_openssl_vectors() {
    // 1. Independent OpenSSL vectors (`openssl enc -aes-128-ecb -K 000102030405060708090a0b0c0d0e0f`).
    let non_mult = b"favorites-v4-vector!";
    let digest = FavoriteFileDigest::of(non_mult).unwrap();
    assert_eq!(digest.full_md5, "71f0445912edd7f7d2e62db627d70449");
    let prepared = PreparedFavoriteSource::with_key(
        Arc::new(SliceSource(non_mult.to_vec())),
        digest,
        FavoriteFileType::Image,
        TEST_FILE_KEY,
        &TEST_KEY,
    )
    .unwrap();
    let http = ScriptedHttp::auto_ack();
    test_client()
        .upload_favorite_source_async(&prepared, &http, &TestClock::new())
        .await
        .unwrap();
    {
        let reqs = http.recorded();
        assert_eq!(reqs.len(), 1);
        assert_eq!(
            hex::encode(&reqs[0].fields["filedata"]),
            "5e676d04f8ebe4e58ed34410a5c4b701b03608cb6c8e7dbf7fa2b222032bf79e"
        );
        assert_eq!(
            reqs[0].fields["blockmd5"],
            b"71bf88b8661f72ae9436d53aa203dc43"
        );
    }

    // 2. Compare concatenated streaming v4 chunks against whole-file `aes_128_ecb_encrypt`
    // for both exact-multiple (`51 * 524_288`) and non-multiple (`26_214_401`).
    for len in [FAVORITE_V4_THRESHOLD as u64 + 1, 51u64 * 524_288] {
        let (source, prepared) = prepare_pattern(len, FavoriteFileType::Image).await;
        let http = ScriptedHttp::auto_ack();
        test_client()
            .upload_favorite_source_async(&prepared, &http, &TestClock::new())
            .await
            .unwrap();
        let mut streamed_ct = Vec::with_capacity(prepared.encrypted_len() as usize);
        for req in http.recorded().iter() {
            let chunk = &req.fields["filedata"];
            assert_eq!(req.fields["blockmd5"], hex::encode(md5(chunk)).into_bytes());
            streamed_ct.extend_from_slice(chunk);
        }
        let whole_ct =
            crate::crypto::aes_128_ecb_encrypt(&TEST_KEY, &source.materialize()).unwrap();
        assert_eq!(streamed_ct, *whole_ct, "ciphertext mismatch for len {len}");
    }
}

#[tokio::test]
async fn lost_reply_resends_same_range_with_new_seq_and_acceptdupack() {
    let (_, prepared) =
        prepare_pattern(FAVORITE_V4_THRESHOLD as u64 + 1, FavoriteFileType::Image).await;
    let http = ScriptedHttp::with_script(vec![
        ScriptedReply::AutoAck,
        ScriptedReply::TransportError("simulated reply timeout"),
        complete_reply("file-after-retry"),
    ]);
    let clock = TestClock::new();
    let uploaded = test_client()
        .upload_favorite_source_async(&prepared, &http, &clock)
        .await
        .unwrap();
    assert_eq!(uploaded.url, "file-after-retry");
    let reqs = http.recorded();
    assert_eq!(reqs.len(), 3);
    // Attempt 1 acks chunk 0; attempt 2 drops on chunk 1; attempt 3 resends chunk 1 with seq 3.
    assert_eq!(integer(&reqs[1].fields, "rangestart").unwrap(), 524_288);
    assert_eq!(integer(&reqs[2].fields, "rangestart").unwrap(), 524_288);
    assert_eq!(integer(&reqs[1].fields, "rangeend").unwrap(), 1_048_575);
    assert_eq!(integer(&reqs[2].fields, "rangeend").unwrap(), 1_048_575);
    assert_eq!(integer(&reqs[1].fields, "seq").unwrap(), 2);
    assert_eq!(integer(&reqs[2].fields, "seq").unwrap(), 3);
    assert_eq!(integer(&reqs[2].fields, "acceptdupack").unwrap(), 1);
    assert_eq!(clock.sleeps(), vec![Duration::from_secs(1)]);
}

#[tokio::test]
async fn server_error_restart_keep_progress_non_retryable_and_overload_rules() {
    let (_, prepared) =
        prepare_pattern(FAVORITE_V4_THRESHOLD as u64 + 1, FavoriteFileType::Image).await;

    // -5103205 restarts from chunk 0 with same filekey; -5103216 keeps progress;
    // retrans=1 and -5103179 restart from chunk 0.
    let http = ScriptedHttp::with_script(vec![
        ScriptedReply::AutoAck,                                          // chunk 0
        ScriptedReply::AutoAck,                                          // chunk 1
        ScriptedReply::Custom(reply_fields(&[("retcode", "-5103205")])), // reset -> chunk 0
        ScriptedReply::AutoAck,                                          // chunk 0
        ScriptedReply::AutoAck,                                          // chunk 1
        ScriptedReply::Custom(reply_fields(&[("retcode", "-5103216")])), // keep -> chunk 2
        ScriptedReply::Custom(reply_fields(&[("retcode", "0"), ("retrans", "1")])), // reset -> chunk 0
        ScriptedReply::AutoAck,                                                     // chunk 0
        ScriptedReply::Custom(reply_fields(&[("retcode", "-5103179")])), // reset -> chunk 0
        complete_reply("recovered-id"),
    ]);
    let clock = TestClock::new();
    let uploaded = test_client()
        .upload_favorite_source_async(&prepared, &http, &clock)
        .await
        .unwrap();
    assert_eq!(uploaded.url, "recovered-id");
    let starts: Vec<i64> = http
        .recorded()
        .iter()
        .map(|r| integer(&r.fields, "rangestart").unwrap())
        .collect();
    assert_eq!(
        starts,
        vec![
            0, 524_288, 1_048_576, // -5103205
            0, 524_288, 1_048_576, // -5103216
            1_048_576, // retrans=1 (kept chunk 2!)
            0, 524_288, // -5103179
            0,       // completed
        ]
    );
    assert!(http
        .recorded()
        .iter()
        .all(|r| r.fields["filekey"] == TEST_FILE_KEY.as_bytes()));

    // Immediate non-retryable failures: isretry=0 on retryable code, unknown code, overload cases.
    let immediate_cases = [
        reply_fields(&[("retcode", "-5103205"), ("isretry", "0")]),
        reply_fields(&[("retcode", "0"), ("retrans", "1"), ("isretry", "0")]),
        reply_fields(&[("retcode", "-5109999")]),
        reply_fields(&[("retcode", "0"), ("isoverload", "1")]),
        reply_fields(&[("retcode", "-5102902")]),
        reply_fields(&[("retcode", "-5202156")]),
        reply_fields(&[("retcode", "-5202157")]),
    ];
    for reply in immediate_cases {
        let http = ScriptedHttp::with_script(vec![ScriptedReply::Custom(reply)]);
        let clock = TestClock::new();
        assert!(test_client()
            .upload_favorite_source_async(&prepared, &http, &clock)
            .await
            .is_err());
        assert_eq!(http.recorded().len(), 1);
        assert!(clock.sleeps().is_empty());
    }
}

#[tokio::test]
async fn authkey_refresh_restarts_up_to_seven_times_and_fails_on_eighth() {
    let (_, prepared) =
        prepare_pattern(FAVORITE_V4_THRESHOLD as u64 + 1, FavoriteFileType::Image).await;

    // 1. Succeeds after 7 refreshes (8th attempt succeeds) with updated authkey and IP.
    let mut script = vec![ScriptedReply::AutoAck];
    for _ in 0..7 {
        script.push(ScriptedReply::Custom(reply_fields(&[(
            "retcode", "-5103011",
        )])));
    }
    script.push(complete_reply("after-7-refreshes"));
    let http = ScriptedHttp::with_script(script);
    let clock = TestClock::new();
    let refreshes = Arc::new(AtomicUsize::new(0));
    let refreshes_cb = refreshes.clone();
    let uploaded = test_client()
        .upload_favorite_source_with_refresh_async(&prepared, &http, &clock, move || {
            let n = refreshes_cb.fetch_add(1, Ordering::AcqRel) + 1;
            async move {
                Ok(cdn_config_with(
                    Ipv4Addr::new(1, 1, 1, 1 + n as u8),
                    format!("refreshed-key-{n}").as_bytes(),
                ))
            }
        })
        .await
        .unwrap();
    assert_eq!(uploaded.url, "after-7-refreshes");
    assert_eq!(refreshes.load(Ordering::Acquire), 7);
    {
        let reqs = http.recorded();
        assert_eq!(reqs.len(), 9);
        assert_eq!(reqs[0].fields["authkey"], b"auth-key-initial");
        assert_eq!(reqs[2].fields["authkey"], b"refreshed-key-1");
        assert_eq!(reqs[2].host_ip, "1.1.1.2");
        assert_eq!(integer(&reqs[2].fields, "rangestart").unwrap(), 0);
        assert_eq!(reqs[8].fields["authkey"], b"refreshed-key-7");
        assert_eq!(reqs[8].host_ip, "1.1.1.8");
        assert_eq!(integer(&reqs[8].fields, "rangestart").unwrap(), 0);
    }

    // 2. Fails on 8th -5103011 (8 attempts, 7 refreshes).
    let http = ScriptedHttp::with_script(
        (0..9)
            .map(|_| ScriptedReply::Custom(reply_fields(&[("retcode", "-5103011")])))
            .collect(),
    );
    let refreshes = Arc::new(AtomicUsize::new(0));
    let refreshes_cb = refreshes.clone();
    assert!(test_client()
        .upload_favorite_source_with_refresh_async(&prepared, &http, &TestClock::new(), move || {
            refreshes_cb.fetch_add(1, Ordering::AcqRel);
            async { Ok(cdn_config_with(Ipv4Addr::new(1, 1, 1, 9), b"fresh-key")) }
        })
        .await
        .is_err());
    assert_eq!(http.recorded().len(), 8);
    assert_eq!(refreshes.load(Ordering::Acquire), 7);

    // 3. Without a refresher, fails on the very first -5103011.
    let http = ScriptedHttp::with_script(vec![ScriptedReply::Custom(reply_fields(&[(
        "retcode", "-5103011",
    )]))]);
    assert!(test_client()
        .upload_favorite_source_async(&prepared, &http, &TestClock::new())
        .await
        .is_err());
    assert_eq!(http.recorded().len(), 1);
}

#[tokio::test]
async fn retry_caps_fail_at_9th_server_error_and_51st_network_error() {
    let (_, prepared) =
        prepare_pattern(FAVORITE_V4_THRESHOLD as u64 + 1, FavoriteFileType::Image).await;

    // 8 retryable server errors + success on 9th attempt succeeds; 9th server error fails.
    let mut script: Vec<_> = (0..8)
        .map(|_| ScriptedReply::Custom(reply_fields(&[("retcode", "-5103205")])))
        .collect();
    script.push(complete_reply("ok-on-9th"));
    let http = ScriptedHttp::with_script(script);
    let uploaded = test_client()
        .upload_favorite_source_async(&prepared, &http, &TestClock::new())
        .await
        .unwrap();
    assert_eq!(uploaded.url, "ok-on-9th");
    assert_eq!(http.recorded().len(), 9);

    let http = ScriptedHttp::with_script(
        (0..10)
            .map(|_| ScriptedReply::Custom(reply_fields(&[("retcode", "-5103205")])))
            .collect(),
    );
    assert!(test_client()
        .upload_favorite_source_async(&prepared, &http, &TestClock::new())
        .await
        .is_err());
    assert_eq!(http.recorded().len(), 9);

    // 50 network retries succeed on attempt 51; 51st failure hits MAX_GENERAL_RETRIES = 50.
    let mut script: Vec<_> = (0..50)
        .map(|_| ScriptedReply::TransportError("drop"))
        .collect();
    script.push(complete_reply("ok-on-51st"));
    let http = ScriptedHttp::with_script(script);
    let clock = TestClock::new();
    let uploaded = test_client()
        .upload_favorite_source_async(&prepared, &http, &clock)
        .await
        .unwrap();
    assert_eq!(uploaded.url, "ok-on-51st");
    assert_eq!(http.recorded().len(), 51);
    assert_eq!(clock.sleeps().len(), 50);

    let http = ScriptedHttp::with_script(
        (0..55)
            .map(|_| ScriptedReply::TransportError("drop"))
            .collect(),
    );
    let clock = TestClock::new();
    assert!(test_client()
        .upload_favorite_source_async(&prepared, &http, &clock)
        .await
        .is_err());
    assert_eq!(http.recorded().len(), 51);
    assert_eq!(clock.sleeps().len(), 50);
}

#[tokio::test]
async fn stepped_backoff_fast_retry_reset_retrysec_and_wall_clock_extension() {
    let (_, prepared) =
        prepare_pattern(FAVORITE_V4_THRESHOLD as u64 + 1, FavoriteFileType::Image).await;

    // 1. Stepped backoff table: [1,1,1, 3,3,3, 6,6,6, 9,9,9, 10,10], then fast retry resets to 1.
    let mut script: Vec<_> = (0..14)
        .map(|_| ScriptedReply::TransportError("drop"))
        .collect();
    script.push(ScriptedReply::Custom(reply_fields(&[(
        "retcode", "-5103205",
    )]))); // fast: 0s, reset
    script.push(ScriptedReply::TransportError("drop")); // stepped back to 1s!
    script.push(complete_reply("backoff-ok"));
    let http = ScriptedHttp::with_script(script);
    let clock = TestClock::new();
    test_client()
        .upload_favorite_source_async(&prepared, &http, &clock)
        .await
        .unwrap();
    let expected: Vec<Duration> = [1, 1, 1, 3, 3, 3, 6, 6, 6, 9, 9, 9, 10, 10, 1]
        .into_iter()
        .map(Duration::from_secs)
        .collect();
    assert_eq!(clock.sleeps(), expected);

    // 2. retrysec in [0, 900) honoured; 900 and -1 ignored (fallback to table / fast retry).
    let http = ScriptedHttp::with_script(vec![
        ScriptedReply::Custom(reply_fields(&[("retcode", "-5202163"), ("retrysec", "7")])),
        ScriptedReply::Custom(reply_fields(&[("retcode", "-5202163"), ("retrysec", "0")])),
        ScriptedReply::Custom(reply_fields(&[
            ("retcode", "-5202163"),
            ("retrysec", "900"),
        ])),
        ScriptedReply::Custom(reply_fields(&[("retcode", "-5202163"), ("retrysec", "-1")])),
        complete_reply("retrysec-ok"),
    ]);
    let clock = TestClock::new();
    test_client()
        .upload_favorite_source_async(&prepared, &http, &clock)
        .await
        .unwrap();
    // retrysec=7 -> 7s (step 1); retrysec=0 -> 0s (no sleep, step 2);
    // retrysec=900 ignored -> step 3 = 1s; retrysec=-1 ignored -> step 4 = 3s.
    assert_eq!(
        clock.sleeps(),
        vec![
            Duration::from_secs(7),
            Duration::from_secs(1),
            Duration::from_secs(3),
        ]
    );

    // retrysec=899 fits within the 900 s v4 wall-clock budget.
    let http = ScriptedHttp::with_script(vec![
        ScriptedReply::Custom(reply_fields(&[
            ("retcode", "-5202163"),
            ("retrysec", "899"),
        ])),
        complete_reply("retrysec-899"),
    ]);
    let clock = TestClock::new();
    test_client()
        .upload_favorite_source_async(&prepared, &http, &clock)
        .await
        .unwrap();
    assert_eq!(clock.sleeps(), vec![Duration::from_secs(899)]);

    // 3. Wall-clock timeout: 900 s initial budget fails when crossed without extension.
    let clock = Arc::new(TestClock::new());
    let http = ScriptedHttp::with_script(vec![ScriptedReply::AutoAck, complete_reply("late")])
        .with_clock_steps(clock.clone(), vec![Duration::from_secs(901)]);
    assert!(test_client()
        .upload_favorite_source_async(&prepared, &http, &*clock)
        .await
        .is_err());
    assert_eq!(http.recorded().len(), 1);

    // 4. Reply arriving with <= 120 s left extends deadline by +120 s, allowing a 3rd packet
    // sent after t = 950 s (> initial 900 s budget) to succeed.
    let clock = Arc::new(TestClock::new());
    let http = ScriptedHttp::with_script(vec![
        ScriptedReply::AutoAck, // arrives at t=850s (50s left <= 120s -> budget 1020s)
        ScriptedReply::AutoAck, // arrives at t=950s (> 900s, 70s left -> budget 1140s)
        complete_reply("extended-ok"), // sent at t=950s (> 900s initial budget!), succeeds
    ])
    .with_clock_steps(
        clock.clone(),
        vec![Duration::from_secs(850), Duration::from_secs(100)],
    );
    let uploaded = test_client()
        .upload_favorite_source_async(&prepared, &http, &*clock)
        .await
        .unwrap();
    assert_eq!(uploaded.url, "extended-ok");
    assert_eq!(http.recorded().len(), 3);
}

#[tokio::test]
async fn early_fileid_completes_immediately_and_filebitmap_is_ignored() {
    let (_, prepared) =
        prepare_pattern(FAVORITE_V4_THRESHOLD as u64 + 1, FavoriteFileType::Image).await;
    // Chunk 0 reply includes a misleading filebitmap; chunk 1 returns fileid immediately.
    let http = ScriptedHttp::with_script(vec![
        ScriptedReply::Custom(reply_fields(&[
            ("retcode", "0"),
            ("seq", "1"),
            ("rangestart", "0"),
            ("rangeend", "524287"),
            ("filebitmap", "ffffffff"),
        ])),
        ScriptedReply::Custom(reply_fields(&[
            ("retcode", "0"),
            ("seq", "2"),
            ("rangestart", "524288"),
            ("rangeend", "1048575"),
            ("fileid", "early-hit-id"),
        ])),
    ]);
    let uploaded = test_client()
        .upload_favorite_source_async(&prepared, &http, &TestClock::new())
        .await
        .unwrap();
    assert_eq!(uploaded.url, "early-hit-id");
    assert_eq!(http.recorded().len(), 2);
    assert_eq!(
        integer(&http.recorded()[1].fields, "rangestart").unwrap(),
        524_288
    );
}

#[tokio::test]
async fn oversize_rejected_before_any_read_and_streaming_bound_stays_within_512_kib() {
    // 1. Size cap (> 200 MiB) rejects BEFORE calling AsyncUploadSource::read_at.
    assert!(
        FavoriteFileDigest::from_source(&NeverReadSource, NOTE_FILE_SIZE_LIMIT + 1)
            .await
            .is_err()
    );
    assert!(FavoriteFileDigest::from_source(&NeverReadSource, 0)
        .await
        .is_err());
    let bogus_digest = FavoriteFileDigest {
        head256md5: "0".repeat(32),
        full_md5: "0".repeat(32),
        size: (NOTE_FILE_SIZE_LIMIT + 1) as u32,
    };
    assert!(PreparedFavoriteSource::with_key(
        Arc::new(NeverReadSource),
        bogus_digest,
        FavoriteFileType::Image,
        TEST_FILE_KEY,
        &TEST_KEY,
    )
    .is_err());

    // 2. Streaming bound: across both digest calculation and full v4 upload of 26,738,688 B,
    // no single `read_at` exceeds 512 KiB and total bytes read equals 2 * length (digest + upload).
    let len = 51u64 * 524_288;
    let (source, prepared) = prepare_pattern(len, FavoriteFileType::Image).await;
    let http = ScriptedHttp::auto_ack();
    test_client()
        .upload_favorite_source_async(&prepared, &http, &TestClock::new())
        .await
        .unwrap();
    assert!(source.max_read.load(Ordering::Acquire) <= V4_UPLOAD_CHUNK);
    assert_eq!(source.total_bytes_read.load(Ordering::Acquire), 2 * len);
}

fn multi_ip_client(ips: Vec<Ipv4Addr>) -> CdnClient {
    let mut cfg = cdn_config_with(ips[0], b"auth-key-initial");
    cfg.server_ips = ips;
    CdnClient::new(cfg, Duration::from_secs(25)).unwrap()
}

#[tokio::test]
async fn redirect_5103100_retries_on_next_ip_with_stepped_backoff_keeping_progress() {
    let (_, prepared) =
        prepare_pattern(FAVORITE_V4_THRESHOLD as u64 + 1, FavoriteFileType::Image).await;

    // 2-IP client: chunk 0 acks on 1.1.1.1, chunk 1 gets -5103100 (no isretry)
    // -> switches to 8.8.8.8, keeps progress at chunk 1, waits stepped 1 s.
    let client = multi_ip_client(vec![Ipv4Addr::new(1, 1, 1, 1), Ipv4Addr::new(8, 8, 8, 8)]);
    let http = ScriptedHttp::with_script(vec![
        ScriptedReply::AutoAck,
        ScriptedReply::Custom(reply_fields(&[("retcode", "-5103100")])),
        complete_reply("redirected-ok"),
    ]);
    let clock = TestClock::new();
    let uploaded = client
        .upload_favorite_source_async(&prepared, &http, &clock)
        .await
        .unwrap();
    assert_eq!(uploaded.url, "redirected-ok");
    assert_eq!(clock.sleeps(), vec![Duration::from_secs(1)]);
    {
        let reqs = http.recorded();
        assert_eq!(reqs.len(), 3);
        assert_eq!(reqs[0].host_ip, "1.1.1.1");
        assert_eq!(reqs[1].host_ip, "1.1.1.1");
        assert_eq!(reqs[2].host_ip, "8.8.8.8");
        assert_eq!(integer(&reqs[1].fields, "rangestart").unwrap(), 524_288);
        assert_eq!(integer(&reqs[2].fields, "rangestart").unwrap(), 524_288);
    }

    // Single-IP client: -5103100 still retries on the only IP keeping progress.
    let http = ScriptedHttp::with_script(vec![
        ScriptedReply::AutoAck,
        ScriptedReply::Custom(reply_fields(&[("retcode", "-5103100")])),
        complete_reply("single-ip-redirected"),
    ]);
    let clock = TestClock::new();
    let uploaded = test_client()
        .upload_favorite_source_async(&prepared, &http, &clock)
        .await
        .unwrap();
    assert_eq!(uploaded.url, "single-ip-redirected");
    assert_eq!(clock.sleeps(), vec![Duration::from_secs(1)]);
    assert_eq!(
        integer(&http.recorded()[2].fields, "rangestart").unwrap(),
        524_288
    );
}

#[tokio::test]
async fn error_replies_neither_extend_deadline_nor_mark_ip_healthy() {
    let (_, prepared) =
        prepare_pattern(FAVORITE_V4_THRESHOLD as u64 + 1, FavoriteFileType::Image).await;

    // 1. A retryable server error arriving with <= 120 s left (at t=850 s of a
    // 900 s budget) must NOT extend the deadline: when the next reply finishes
    // at t=905 s (> 900 s), the loop fails instead of sending a 3rd packet.
    let clock = Arc::new(TestClock::new());
    let http = ScriptedHttp::with_script(vec![
        ScriptedReply::Custom(reply_fields(&[("retcode", "-5103205")])),
        ScriptedReply::AutoAck,
        complete_reply("must-not-be-sent"),
    ])
    .with_clock_steps(
        clock.clone(),
        vec![Duration::from_secs(850), Duration::from_secs(55)],
    );
    assert!(test_client()
        .upload_favorite_source_async(&prepared, &http, &*clock)
        .await
        .is_err());
    assert_eq!(http.recorded().len(), 2);

    // 2. An error reply on a secondary IP must NOT mark that IP healthy on the
    // shared `CdnClient` (`preferred_ip`). Here attempt 1 times out on 1.1.1.1,
    // fails over to 8.8.8.8, and 8.8.8.8 returns a fatal error (-5109999); a
    // subsequent upload on the same client must still start on 1.1.1.1, not
    // 8.8.8.8.
    let client = multi_ip_client(vec![
        Ipv4Addr::new(1, 1, 1, 1),
        Ipv4Addr::new(8, 8, 8, 8),
        Ipv4Addr::new(9, 9, 9, 9),
    ]);
    let http_fail = ScriptedHttp::with_script(vec![
        ScriptedReply::TransportError("timeout on primary"),
        ScriptedReply::Custom(reply_fields(&[("retcode", "-5109999")])),
    ]);
    assert!(client
        .upload_favorite_source_async(&prepared, &http_fail, &TestClock::new())
        .await
        .is_err());
    {
        let ips: Vec<String> = http_fail
            .recorded()
            .iter()
            .map(|r| r.host_ip.clone())
            .collect();
        assert_eq!(ips, vec!["1.1.1.1", "8.8.8.8"]);
    }

    let http_next = ScriptedHttp::with_script(vec![
        ScriptedReply::Custom(reply_fields(&[("retcode", "-5103205")])), // 1.1.1.1 -> 8.8.8.8
        ScriptedReply::TransportError("timeout on unacked secondary"),   // 8.8.8.8 -> 9.9.9.9
        complete_reply("healthy-ip-ok"),
    ]);
    let uploaded = client
        .upload_favorite_source_async(&prepared, &http_next, &TestClock::new())
        .await
        .unwrap();
    assert_eq!(uploaded.url, "healthy-ip-ok");
    let ips: Vec<String> = http_next
        .recorded()
        .iter()
        .map(|r| r.host_ip.clone())
        .collect();
    assert_eq!(ips, vec!["1.1.1.1", "8.8.8.8", "9.9.9.9"]);
}

#[tokio::test]
async fn exact_128_kib_multiple_on_uploadstorage_sends_16_byte_spillover_without_filedatamd5() {
    let len = 2u64 * STORAGE_UPLOAD_CHUNK as u64; // 262,144 B (<= 25 MiB, exact 128 KiB multiple)
    for (file_type, expected_code) in [
        (FavoriteFileType::Image, 10001),
        (FavoriteFileType::Video, 10002),
    ] {
        let (source, prepared) = prepare_pattern(len, file_type).await;
        assert!(!prepared.uses_v4());
        let reads_after_digest = source.total_reads.load(Ordering::Acquire);
        let http = ScriptedHttp::auto_ack();
        let uploaded = test_client()
            .upload_favorite_source_async(&prepared, &http, &TestClock::new())
            .await
            .unwrap();
        assert_eq!(uploaded.url, "synthetic-v4-fileid");
        assert_eq!(
            source.total_reads.load(Ordering::Acquire) - reads_after_digest,
            2
        );
        let reqs = http.recorded();
        assert_eq!(reqs.len(), 3);
        for (idx, req) in reqs[..2].iter().enumerate() {
            let start = (idx as i64) * STORAGE_UPLOAD_CHUNK as i64;
            assert_eq!(req.path, "/uploadstorage");
            assert_eq!(req.timeout, Duration::from_secs(10));
            assert_eq!(integer(&req.fields, "filetype").unwrap(), expected_code);
            assert_eq!(integer(&req.fields, "rangestart").unwrap(), start);
            assert_eq!(
                integer(&req.fields, "rangeend").unwrap(),
                start + STORAGE_UPLOAD_CHUNK as i64 - 1
            );
            assert!(req.fields.contains_key("filedatamd5"));
            assert_eq!(req.fields["blockmd5"], req.fields["filedatamd5"]);
        }
        let spillover = &reqs[2];
        assert_eq!(spillover.path, "/uploadstorage");
        assert_eq!(
            integer(&spillover.fields, "rangestart").unwrap(),
            len as i64
        );
        assert_eq!(
            integer(&spillover.fields, "rangeend").unwrap(),
            len as i64 + 15
        );
        assert_eq!(
            integer(&spillover.fields, "totalsize").unwrap(),
            len as i64 + 16
        );
        assert_eq!(spillover.fields["filedata"].len(), 16);
        assert!(spillover.fields.contains_key("blockmd5"));
        assert!(!spillover.fields.contains_key("filedatamd5"));
        // Independent OpenSSL vector for PKCS#7 `[0x10; 16]` under `TEST_KEY`.
        assert_eq!(
            hex::encode(&spillover.fields["filedata"]),
            "954f64f2e4e86e9eee82d20216684899"
        );
        assert_eq!(
            spillover.fields["blockmd5"],
            b"6ea3c5ff08b8effca5bc06396cb63819"
        );
    }
}

#[tokio::test]
async fn mixed_network_server_and_authkey_retries_share_the_50_retry_cap() {
    let (_, prepared) =
        prepare_pattern(FAVORITE_V4_THRESHOLD as u64 + 1, FavoriteFileType::Image).await;

    // 6 server errors (< 8) + 5 authkey refreshes (< 7) + 39 network drops = 50
    // total retries -> succeeds on attempt 51.
    let mut pass_script = Vec::with_capacity(51);
    for _ in 0..6 {
        pass_script.push(ScriptedReply::Custom(reply_fields(&[(
            "retcode", "-5103205",
        )])));
    }
    for _ in 0..5 {
        pass_script.push(ScriptedReply::Custom(reply_fields(&[(
            "retcode", "-5103011",
        )])));
    }
    for _ in 0..39 {
        pass_script.push(ScriptedReply::TransportError("drop"));
    }
    pass_script.push(complete_reply("mixed-50-ok"));

    let http = ScriptedHttp::with_script(pass_script);
    let refreshes = Arc::new(AtomicUsize::new(0));
    let refreshes_cb = refreshes.clone();
    let uploaded = test_client()
        .upload_favorite_source_with_refresh_async(&prepared, &http, &TestClock::new(), move || {
            let n = refreshes_cb.fetch_add(1, Ordering::AcqRel) + 1;
            async move {
                Ok(cdn_config_with(
                    Ipv4Addr::new(1, 1, 1, 1 + n as u8),
                    format!("mixed-key-{n}").as_bytes(),
                ))
            }
        })
        .await
        .unwrap();
    assert_eq!(uploaded.url, "mixed-50-ok");
    assert_eq!(http.recorded().len(), 51);
    assert_eq!(refreshes.load(Ordering::Acquire), 5);

    // One more failure (6 server + 5 authkey + 40 network = 51 failures) hits
    // the shared 50-retry cap even though neither sub-cap was reached.
    let mut fail_script = Vec::with_capacity(52);
    for _ in 0..6 {
        fail_script.push(ScriptedReply::Custom(reply_fields(&[(
            "retcode", "-5103205",
        )])));
    }
    for _ in 0..5 {
        fail_script.push(ScriptedReply::Custom(reply_fields(&[(
            "retcode", "-5103011",
        )])));
    }
    for _ in 0..41 {
        fail_script.push(ScriptedReply::TransportError("drop"));
    }
    let http = ScriptedHttp::with_script(fail_script);
    let refreshes = Arc::new(AtomicUsize::new(0));
    let refreshes_cb = refreshes.clone();
    assert!(test_client()
        .upload_favorite_source_with_refresh_async(&prepared, &http, &TestClock::new(), move || {
            let n = refreshes_cb.fetch_add(1, Ordering::AcqRel) + 1;
            async move {
                Ok(cdn_config_with(
                    Ipv4Addr::new(1, 1, 1, 1 + n as u8),
                    format!("mixed-fail-{n}").as_bytes(),
                ))
            }
        })
        .await
        .is_err());
    assert_eq!(http.recorded().len(), 51);
    assert_eq!(refreshes.load(Ordering::Acquire), 5);
}
