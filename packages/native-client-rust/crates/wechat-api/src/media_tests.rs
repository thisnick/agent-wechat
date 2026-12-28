//! Media route tests. The media routes reach the account through
//! `MediaAccount`, whose binding does not look the account up; the tables
//! below pin each route's responses from before the handle existed.
use super::*;
use axum::http::Request;
use http_body_util::BodyExt;
use tower::ServiceExt;
#[test]
fn upload_body_ends_only_at_the_end_marker() {
    use std::io::Read;
    let reader = |pieces: Vec<UploadPiece>| {
        let (sender, chunks) = tokio::sync::mpsc::channel(pieces.len().max(1));
        for piece in pieces {
            sender.try_send(piece).unwrap();
        }
        ChunkReader {
            chunks,
            current: axum::body::Bytes::new(),
            ended: false,
        }
    };
    let mut body = Vec::new();
    reader(vec![
        Ok(Some(axum::body::Bytes::from_static(b"GIF"))),
        Ok(Some(axum::body::Bytes::from_static(b"89a"))),
        Ok(None),
    ])
    .read_to_end(&mut body)
    .unwrap();
    assert_eq!(body, b"GIF89a");
    // A request dropped mid-body closes the channel without the marker.
    let error = reader(vec![Ok(Some(axum::body::Bytes::from_static(b"GIF")))])
        .read_to_end(&mut Vec::new())
        .expect_err("a truncated body must not read as complete");
    assert_eq!(error.to_string(), "upload_interrupted");
}
#[test]
fn completed_upload_reuse_requires_the_named_boolean_opt_in() {
    use contracts::NativeMediaJobRetryRequest;
    let default: NativeMediaJobRetryRequest = serde_json::from_value(json!({})).unwrap();
    assert_eq!(default.reuse_completed_upload, None);
    let requested: NativeMediaJobRetryRequest =
        serde_json::from_value(json!({"reuseCompletedUpload":true})).unwrap();
    assert_eq!(requested.reuse_completed_upload, Some(true));
    for invalid in [
        json!({"reuseCompletedUpload":"true"}),
        json!({"resume":true}),
        json!({"reuseCompletedUpload":true,"skipReadback":true}),
    ] {
        assert!(serde_json::from_value::<NativeMediaJobRetryRequest>(invalid).is_err());
    }
}
#[tokio::test]
async fn range_body_reuses_the_verified_allocation() {
    let bytes = vec![1, 2, 3, 4, 5];
    let address = bytes.as_ptr() as usize;
    let media = wechat_core::media_types::MediaContent {
        bytes,
        content_type: "application/octet-stream".into(),
        sha256: "a".repeat(64),
        filename: None,
        source_sha256: None,
    };
    let mut headers = HeaderMap::new();
    headers.insert("range", "bytes=1-3".parse().unwrap());
    let response = content_response(media, &headers, None).unwrap();
    assert_eq!(response.headers()["content-length"], "3");
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(bytes.as_ref(), &[2, 3, 4]);
    assert_eq!(bytes.as_ptr() as usize, address + 1);
}
#[test]
fn upload_chunk_limit_accepts_exact_maximum_and_rejects_overflow_without_allocation() {
    assert!(validate_upload_chunk(MAX_SOURCE_BYTES - 1, 1).is_ok());
    assert!(validate_upload_chunk(MAX_SOURCE_BYTES, 0).is_ok());
    for (current, next) in [
        (MAX_SOURCE_BYTES, 1),
        (0, MAX_SOURCE_BYTES + 1),
        (usize::MAX, 1),
    ] {
        assert_eq!(
            validate_upload_chunk(current, next).unwrap_err().status,
            StatusCode::PAYLOAD_TOO_LARGE
        );
    }
}
#[tokio::test]
async fn preview_response_binds_source_hash_and_ranges_to_preview_bytes() {
    let source = "a".repeat(64);
    let preview_hash = "b".repeat(64);
    let make = || wechat_core::media_types::MediaContent {
        bytes: vec![1, 2, 3, 4],
        content_type: "image/jpeg".into(),
        sha256: preview_hash.clone(),
        filename: Some("synthetic.still.jpg".into()),
        source_sha256: Some(source.clone()),
    };
    let mut headers = HeaderMap::new();
    headers.insert("range", "bytes=1-2".parse().unwrap());
    let response = content_response(make(), &headers, None).unwrap();
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(response.headers()["content-range"], "bytes 1-2/4");
    assert_eq!(response.headers()["x-source-sha256"], source);
    assert_eq!(response.headers()["etag"], format!("\"{preview_hash}\""));
    assert_eq!(
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .as_ref(),
        &[2, 3]
    );
    headers.insert(
        "if-none-match",
        format!("\"{preview_hash}\"").parse().unwrap(),
    );
    let response = content_response(make(), &headers, None).unwrap();
    assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(response.headers()["x-source-sha256"], source);
}
#[test]
fn ranges_are_single_bounded_and_support_suffixes() {
    assert_eq!(
        wechat_core::parse_byte_range_u64("bytes=2-5", 10),
        Some((2, 5))
    );
    assert_eq!(
        wechat_core::parse_byte_range_u64("bytes=2-50", 10),
        Some((2, 9))
    );
    assert_eq!(
        wechat_core::parse_byte_range_u64("bytes=7-", 10),
        Some((7, 9))
    );
    assert_eq!(
        wechat_core::parse_byte_range_u64("bytes=-3", 10),
        Some((7, 9))
    );
    for bad in [
        "bytes=10-",
        "bytes=3-1",
        "bytes=-0",
        "bytes=1-2,4-5",
        "bytes=184467440737095516160-",
        "invalid",
    ] {
        assert_eq!(wechat_core::parse_byte_range_u64(bad, 10), None);
    }
    assert_eq!(wechat_core::parse_byte_range_u64("bytes=0-", 0), None);
}

const OWNER: &str = "0123456789abcdef0123456789abcdef";
/// A well-formed message ID for a message that no profile holds.
const MSG: &str =
    "msg_eyJkYXRhYmFzZSI6Im1lc3NhZ2VfMC5kYiIsInRhYmxlIjoiTXNnXzAiLCJsb2NhbElkIjoiMSJ9";
const MULTIPART: &str = "multipart/form-data; boundary=test-boundary";

fn setup() -> (tempfile::TempDir, Arc<Core>, Router) {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store, None).unwrap();
    let app = crate::router(core.clone(), OWNER);
    (temp, core, app)
}

/// Give account `one` an empty official profile.
fn profile(core: &Core) {
    let account = core.store.account("one").unwrap();
    let (_, keys, _) =
        wechat_profile::initialize_profile(&account.profile_path, &[42; 32]).unwrap();
    let keyfile = core.store.root.join("accounts/one/agent/profile-keys.json");
    keys.write_new(&keyfile).unwrap();
    core.store.set_keys_file("one", &keyfile).unwrap();
}

/// Issue a token for account `one` with one scope and return its secret.
fn token(core: &Core, scope: &str) -> String {
    let secret = format!("{scope:a>32}");
    core.store
        .issue_token(
            scope,
            &format!("{:x}", Sha256::digest(secret.as_bytes())),
            &["one".into()],
            &[scope.into()],
            None,
        )
        .unwrap();
    secret
}

/// One response.
struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: axum::body::Bytes,
}
impl Reply {
    /// The JSON body, or `Null` for a body that is not JSON.
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
    fn header(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .map_or("-", |value| value.to_str().unwrap())
    }
    /// The status and JSON body on one line.
    fn line(&self) -> String {
        format!("{} {}", self.status.as_u16(), self.json())
    }
}

/// Send one request with `token`, extra headers and an optional body of the
/// given content type.
async fn request(
    app: &Router,
    token: &str,
    (method, uri): (&str, &str),
    headers: &[(&str, &str)],
    body: Option<(&str, Vec<u8>)>,
) -> Reply {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {token}"));
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let body = match body {
        Some((kind, bytes)) => {
            builder = builder.header("content-type", kind);
            axum::body::Body::from(bytes)
        }
        None => axum::body::Body::empty(),
    };
    let response = app
        .clone()
        .oneshot(builder.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    Reply {
        status,
        headers,
        body,
    }
}

/// Send one owner request without extra headers.
async fn owner(app: &Router, method: &str, uri: &str, body: Option<(&str, Vec<u8>)>) -> Reply {
    request(app, OWNER, (method, uri), &[], body).await
}

fn json_body(value: &Value) -> Option<(&'static str, Vec<u8>)> {
    Some(("application/json", serde_json::to_vec(value).unwrap()))
}

/// A multipart body with one part per `(field, filename, bytes)`.
fn multipart(parts: &[(&str, &str, &[u8])]) -> Option<(&'static str, Vec<u8>)> {
    let mut body = Vec::new();
    for (field, filename, bytes) in parts {
        let disposition = format!("form-data; name=\"{field}\"; filename=\"{filename}\"");
        let head = format!("--test-boundary\r\nContent-Disposition: {disposition}\r\n\r\n");
        body.extend_from_slice(head.as_bytes());
        body.extend_from_slice(bytes);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(b"--test-boundary--\r\n");
    Some((MULTIPART, body))
}

/// An expected status and JSON body (`Null` for a body that is not JSON, such
/// as an axum rejection).
type Expected = (u16, Value);

fn error(status: u16, code: &str) -> Expected {
    (status, json!({"error":{"code":code}}))
}

/// The same response for every account.
fn always(expected: Expected) -> [Expected; 3] {
    [expected.clone(), expected.clone(), expected]
}

/// One request, the scopes that may make it, and its expected response for an
/// unknown account, for account `one` without a login or profile, and for
/// `one` with an empty profile.
struct Case {
    method: &'static str,
    tail: String,
    body: Option<Value>,
    scopes: &'static [&'static str],
    expected: [Expected; 3],
}

fn case(
    (method, tail): (&'static str, &str),
    body: Option<Value>,
    scopes: &'static [&'static str],
    expected: [Expected; 3],
) -> Case {
    Case {
        method,
        tail: tail.into(),
        body,
        scopes,
        expected,
    }
}

const UNKNOWN: usize = 0;
const BARE: usize = 1;
const PROFILE: usize = 2;
const MEDIA: &[&str] = &["media"];
const SEND: &[&str] = &["send"];
const EITHER: &[&str] = &["media", "send"];

fn account() -> Expected {
    error(404, "account_not_found")
}
fn keys() -> Expected {
    error(409, "profile_keys_missing")
}
fn invalid() -> Expected {
    error(400, "invalid_request")
}
fn missing() -> Expected {
    error(404, "not_found")
}

/// A message's attachments, their downloads and the image route.
fn message_cases() -> Vec<Case> {
    let message = || Some(json!({"messageId": MSG}));
    let other = || Some(json!({"messageId": "other"}));
    let mismatch = || always(error(400, "message_identity_mismatch"));
    let route = |tail: &str| format!("messages/{MSG}{tail}");
    let lookup = |code: &str| json!({"items":[{"messageId":MSG,"assets":[],"error":code}]});
    // An empty profile has no message database, so even a well-formed ID is
    // not a message it can read.
    let found = [account(), keys(), invalid()];
    vec![
        case(("GET", &route("/media")), None, MEDIA, found.clone()),
        case(("GET", "messages/m/media"), None, MEDIA, found.clone()),
        case(
            ("POST", "media/lookup"),
            Some(json!({"messageIds": [MSG]})),
            MEDIA,
            [
                account(),
                (200, lookup("profile_keys_missing")),
                (200, lookup("invalid_request")),
            ],
        ),
        case(
            ("POST", "media/lookup"),
            Some(json!({"messageIds": []})),
            MEDIA,
            always(invalid()),
        ),
        case(
            ("POST", &route("/media-transfers")),
            message(),
            MEDIA,
            found.clone(),
        ),
        case(
            ("POST", &route("/media-transfers")),
            other(),
            MEDIA,
            mismatch(),
        ),
        case(
            ("POST", &route("/media-transfers?view=open")),
            message(),
            MEDIA,
            found.clone(),
        ),
        case(
            ("POST", &route("/media-transfers?view=other")),
            message(),
            MEDIA,
            always((400, Value::Null)),
        ),
        case(
            ("POST", &route("/items/0/media-transfers?view=screen")),
            message(),
            MEDIA,
            found.clone(),
        ),
        case(
            ("GET", &route("/items/0/media")),
            None,
            MEDIA,
            found.clone(),
        ),
        case(
            ("POST", &route("/items/0/media-transfers")),
            message(),
            MEDIA,
            found.clone(),
        ),
        case(
            ("POST", &route("/items/0/media-transfers")),
            other(),
            MEDIA,
            mismatch(),
        ),
        case(("GET", &route("/image")), None, MEDIA, found.clone()),
        case(
            ("GET", &route("/image?quality=other")),
            None,
            MEDIA,
            always(error(400, "invalid_quality")),
        ),
        case(("GET", "messages/m/image"), None, MEDIA, found),
    ]
}

/// Assets, uploads and writeback repair.
fn asset_cases() -> Vec<Case> {
    let asset = [account(), missing(), missing()];
    let released = (200, json!({"released": false}));
    vec![
        case(("GET", "media/asset_missing"), None, MEDIA, asset.clone()),
        case(
            ("GET", "media/asset_missing/content"),
            None,
            MEDIA,
            asset.clone(),
        ),
        case(
            ("GET", "media/asset_missing/content?representation=preview"),
            None,
            MEDIA,
            asset,
        ),
        case(
            ("GET", "media/asset_missing/content?representation=other"),
            None,
            MEDIA,
            always((400, Value::Null)),
        ),
        case(
            ("POST", "media-writeback/repair"),
            Some(json!({"limit": 0})),
            MEDIA,
            always(error(400, "invalid_media_repair_limit")),
        ),
        case(
            ("DELETE", "uploads/upload_missing"),
            None,
            SEND,
            [account(), released.clone(), released],
        ),
    ]
}

/// Media jobs, and the send routes that fall back to them.
fn job_cases() -> Vec<Case> {
    let job = [account(), missing(), missing()];
    let reuse = || Some(json!({"reuseCompletedUpload": true}));
    vec![
        case(("GET", "jobs/missing"), None, EITHER, job.clone()),
        case(("POST", "jobs/missing/cancel"), None, EITHER, job.clone()),
        case(("POST", "jobs/missing/retry"), None, EITHER, job.clone()),
        case(("POST", "jobs/missing/retry"), reuse(), EITHER, job.clone()),
        case(
            ("POST", "jobs/missing/retry-completed-upload"),
            reuse(),
            SEND,
            job.clone(),
        ),
        case(
            ("POST", "jobs/missing/retry-completed-upload"),
            Some(json!({})),
            SEND,
            always(error(400, "completed_upload_retry_opt_in_required")),
        ),
        case(("GET", "sends/missing"), None, SEND, job.clone()),
        case(("POST", "sends/missing/cancel"), None, SEND, job),
    ]
}

fn cases() -> Vec<Case> {
    let mut cases = message_cases();
    cases.extend(asset_cases());
    cases.extend(job_cases());
    cases
}

/// Run every case against one account as the owner and compare all
/// responses at once.
async fn check(app: &Router, account: &str, column: usize) {
    let mut expected = Vec::new();
    let mut actual = Vec::new();
    for case in cases() {
        let uri = format!("/v1/accounts/{account}/{}", case.tail);
        let body = case.body.as_ref().and_then(json_body);
        let reply = owner(app, case.method, &uri, body).await;
        let (status, want) = &case.expected[column];
        expected.push(format!("{} {uri} => {status} {want}", case.method));
        actual.push(format!("{} {uri} => {}", case.method, reply.line()));
    }
    for line in &actual {
        eprintln!("{line}");
    }
    assert_eq!(actual, expected);
}

#[tokio::test]
async fn an_unknown_account_keeps_its_media_responses() {
    let (_temp, _core, app) = setup();
    check(&app, "nobody", UNKNOWN).await;
}

#[tokio::test]
async fn an_account_without_a_profile_keeps_its_media_responses() {
    let (_temp, _core, app) = setup();
    check(&app, "one", BARE).await;
}

#[tokio::test]
async fn an_account_with_an_empty_profile_keeps_its_media_responses() {
    let (_temp, core, app) = setup();
    profile(&core);
    check(&app, "one", PROFILE).await;
}

/// A token without a route's scope gets 403 before the account, the job or
/// the request body is looked at. A query axum rejects is still rejected
/// first, since extractors run before the handler. None of these routes takes
/// an idempotency key.
#[tokio::test]
async fn a_token_without_the_route_scope_is_refused_first() {
    let (_temp, core, app) = setup();
    let mut cases = cases();
    let repair = Some(json!({"limit": 1}));
    // Only the 403 is checked here, so the expected responses are unused.
    cases.push(case(
        ("POST", "media-writeback/repair"),
        repair,
        MEDIA,
        always(invalid()),
    ));
    let mut actual = Vec::new();
    let mut expected = Vec::new();
    let forbidden = format!("403 {}", error(403, "forbidden").1);
    for scope in ["read", "media", "send"] {
        let secret = token(&core, scope);
        let mut requests: Vec<_> = cases
            .iter()
            .filter(|case| !case.scopes.contains(&scope))
            .map(|case| {
                let rejected = case.expected[BARE].1.is_null();
                let body = case.body.as_ref().and_then(json_body);
                (case.method, case.tail.clone(), body, rejected)
            })
            .collect();
        if scope != "send" {
            let file = multipart(&[("file", "a.txt", b"a")]);
            requests.push(("POST", "uploads".into(), file, false));
            requests.push(("POST", "uploads".into(), multipart(&[]), false));
        }
        for (method, tail, body, rejected) in requests {
            let uri = format!("/v1/accounts/one/{tail}");
            let reply = request(&app, &secret, (method, &uri), &[], body).await;
            let want = if rejected {
                "400 null"
            } else {
                forbidden.as_str()
            };
            expected.push(format!("{scope} {method} {uri} => {want}"));
            actual.push(format!("{scope} {method} {uri} => {}", reply.line()));
        }
    }
    assert_eq!(actual, expected);
}

/// Uploads check the account before reading the body, and an upload that
/// fails stores nothing.
#[tokio::test]
async fn uploads_keep_their_responses() {
    let (_temp, core, app) = setup();
    let file: &[(&str, &str, &[u8])] = &[("file", "a.txt", b"synthetic")];
    let two = |field: &str| multipart(&[("file", "a.txt", b"a"), (field, "b.txt", b"b")]);
    let mut actual = Vec::new();
    for (account, label, body) in [
        ("nobody", "file", multipart(file)),
        (
            "nobody",
            "other field",
            multipart(&[("other", "a.txt", b"a")]),
        ),
        ("nobody", "json", json_body(&json!({}))),
        ("one", "json", json_body(&json!({}))),
        ("one", "no parts", multipart(&[])),
        ("one", "other field", multipart(&[("other", "a.txt", b"a")])),
        ("one", "file then other", two("other")),
        ("one", "two files", two("file")),
        ("one", "empty file", multipart(&[("file", "a.txt", b"")])),
    ] {
        let reply = owner(
            &app,
            "POST",
            &format!("/v1/accounts/{account}/uploads"),
            body,
        )
        .await;
        actual.push(format!("{account} {label} => {}", reply.line()));
    }
    for line in &actual {
        eprintln!("{line}");
    }
    let account = r#"{"error":{"code":"account_not_found"}}"#;
    let invalid = r#"{"error":{"code":"invalid_upload"}}"#;
    assert_eq!(
        actual,
        [
            format!("nobody file => 404 {account}"),
            format!("nobody other field => 404 {account}"),
            "nobody json => 400 null".to_owned(),
            "one json => 400 null".to_owned(),
            r#"one no parts => 400 {"error":{"code":"file_required"}}"#.to_owned(),
            format!("one other field => 400 {invalid}"),
            format!("one file then other => 400 {invalid}"),
            format!("one two files => 400 {invalid}"),
            r#"one empty file => 413 {"error":{"code":"source_size_limit"}}"#.to_owned(),
        ]
    );
    // The rejected requests left no upload behind.
    let uploads = || {
        core.store
            .media_source_ids_with_prefix("one", "upload_", 10)
            .unwrap()
    };
    assert_eq!(uploads(), Vec::<String>::new());
    let reply = owner(&app, "POST", "/v1/accounts/one/uploads", multipart(file)).await;
    assert_eq!(reply.status, StatusCode::CREATED);
    let source = reply.json();
    assert_eq!(source["name"], "a.txt");
    assert_eq!(source["mediaType"], "application/octet-stream");
    assert_eq!(source["byteLength"], 9);
    assert_eq!(uploads(), [source["id"].as_str().unwrap()]);
}

#[tokio::test]
async fn writeback_repair_starts_an_operation_for_a_known_account() {
    let (_temp, _core, app) = setup();
    let body = || json_body(&json!({"limit": 1}));
    let reply = owner(
        &app,
        "POST",
        "/v1/accounts/nobody/media-writeback/repair",
        body(),
    )
    .await;
    assert_eq!((reply.status.as_u16(), reply.json()), account());
    let reply = owner(
        &app,
        "POST",
        "/v1/accounts/one/media-writeback/repair",
        body(),
    )
    .await;
    assert_eq!(reply.status, StatusCode::ACCEPTED);
    let operation = reply.json();
    assert_eq!(operation["kind"], "media-writeback");
    assert_eq!(operation["accountId"], "one");
}

/// The image route, which moved between routers, and its neighbours answer
/// the same methods.
#[tokio::test]
async fn media_routes_keep_their_allowed_methods() {
    let (_temp, _core, app) = setup();
    let mut actual = Vec::new();
    for (method, tail) in [
        ("POST", format!("messages/{MSG}/image")),
        ("POST", format!("messages/{MSG}/media")),
        ("PUT", "media/asset/content".to_owned()),
        ("DELETE", "jobs/job".to_owned()),
        ("GET", "uploads".to_owned()),
        ("GET", "uploads/upload".to_owned()),
    ] {
        let reply = owner(&app, method, &format!("/v1/accounts/one/{tail}"), None).await;
        actual.push(format!(
            "{method} {} {}",
            reply.status.as_u16(),
            reply.header("allow")
        ));
    }
    assert_eq!(
        actual,
        [
            "POST 405 GET,HEAD",
            "POST 405 GET,HEAD",
            "PUT 405 GET,HEAD",
            "DELETE 405 GET,HEAD",
            "GET 405 POST",
            "GET 405 DELETE",
        ]
    );
}

/// Prepare a sticker from an HTTP upload and return the upload's ID and the
/// finished preparation job.
async fn prepared_sticker(app: &Router) -> (String, Value) {
    let gif = include_bytes!("../../wechat-simulator/fixtures/sticker.gif");
    let parts: &[(&str, &str, &[u8])] = &[("file", "sticker.gif", gif)];
    let reply = owner(app, "POST", "/v1/accounts/one/uploads", multipart(parts)).await;
    assert_eq!(reply.status, StatusCode::CREATED);
    let source = reply.json()["id"].as_str().unwrap().to_owned();
    let reply = request(
        app,
        OWNER,
        ("POST", "/v1/accounts/one/sticker-preparations"),
        &[("idempotency-key", "media-tests")],
        json_body(&json!({"sourceId": source, "fit": false})),
    )
    .await;
    assert_eq!(reply.status, StatusCode::ACCEPTED);
    let path = format!(
        "/v1/accounts/one/media-jobs/{}",
        reply.json()["id"].as_str().unwrap()
    );
    let done = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let reply = owner(app, "GET", &path, None).await;
            assert_eq!(reply.status, StatusCode::OK);
            let job = reply.json();
            if job["state"] == "available" {
                break job;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    (source, done)
}

/// A content response's status, the headers a client relies on, and its
/// body. A tag, a source digest or a body whose SHA-256 is one of `known` is
/// shown by its name; another body by its length and first bytes, or its text
/// when it is JSON.
fn describe(label: &str, reply: &Reply, known: &[(&str, &str)]) -> String {
    let name = |value: &str| {
        let digest = value.trim_matches('"');
        known
            .iter()
            .find(|(_, sha256)| *sha256 == digest)
            .map_or_else(|| value.to_owned(), |(name, _)| (*name).to_owned())
    };
    let digest = format!("{:x}", Sha256::digest(&reply.body));
    let body = if reply.header("content-type") == "application/json" {
        String::from_utf8_lossy(&reply.body).into_owned()
    } else if known.iter().any(|(_, sha256)| *sha256 == digest) {
        name(&digest)
    } else {
        let head: String = reply
            .body
            .iter()
            .take(4)
            .map(|b| format!("{b:02x}"))
            .collect();
        format!("{} bytes {head}", reply.body.len())
    };
    let length = reply.header("content-length");
    let length = if length == reply.body.len().to_string() {
        "body"
    } else {
        length
    };
    format!(
        "{label} => {} {} | length {length} | {} | {} | {} | etag {} | source {} | timing {} | {body}",
        reply.status.as_u16(),
        reply.header("content-type"),
        reply.header("content-range"),
        reply.header("cache-control"),
        reply.header("accept-ranges"),
        name(reply.header("etag")),
        name(reply.header("x-source-sha256")),
        reply.headers.contains_key("server-timing"),
    )
}

/// An available asset keeps its content, range, conditional and preview
/// responses, and its job and upload keep theirs.
#[tokio::test]
async fn an_available_asset_keeps_its_content_responses() {
    let (_temp, _core, app) = setup();
    let (source, job) = prepared_sticker(&app).await;
    let original = job["result"]["original"]["id"].as_str().unwrap().to_owned();
    let preview = job["result"]["preview"]["id"].as_str().unwrap().to_owned();
    let asset = owner(
        &app,
        "GET",
        &format!("/v1/accounts/one/media/{original}"),
        None,
    )
    .await;
    assert_eq!(asset.status, StatusCode::OK);
    let asset = asset.json();
    assert_eq!(asset["state"], "available");
    let sha256 = asset["sha256"].as_str().unwrap();
    let etag = format!("\"{sha256}\"");
    let past = format!("bytes={}-", asset["byteLength"].as_u64().unwrap());
    let known = [
        ("original", sha256),
        (
            "preview",
            job["result"]["preview"]["sha256"].as_str().unwrap(),
        ),
    ];
    let content = format!("/v1/accounts/one/media/{original}/content");
    let preview_of = format!("{content}?representation=preview");
    let preview_asset = format!("/v1/accounts/one/media/{preview}/content");
    let mut actual = Vec::new();
    for (label, uri, headers) in [
        ("whole", &content, vec![]),
        ("first four", &content, vec![("range", "bytes=0-3")]),
        ("last two", &content, vec![("range", "bytes=-2")]),
        ("past the end", &content, vec![("range", past.as_str())]),
        ("two ranges", &content, vec![("range", "bytes=0-1,3-4")]),
        (
            "not modified",
            &content,
            vec![("if-none-match", etag.as_str())],
        ),
        (
            "stale if-range",
            &content,
            vec![("range", "bytes=0-3"), ("if-range", "\"x\"")],
        ),
        (
            "fresh if-range",
            &content,
            vec![("range", "bytes=0-3"), ("if-range", etag.as_str())],
        ),
        ("original preview", &preview_of, vec![]),
        (
            "original preview range",
            &preview_of,
            vec![("range", "bytes=0-3")],
        ),
        ("preview asset", &preview_asset, vec![]),
    ] {
        let reply = request(&app, OWNER, ("GET", uri), &headers, None).await;
        actual.push(describe(label, &reply, &known));
    }
    let job_id = job["id"].as_str().unwrap();
    for (label, method, tail) in [
        ("job", "GET", format!("jobs/{job_id}")),
        ("cancel", "POST", format!("jobs/{job_id}/cancel")),
        ("retry", "POST", format!("jobs/{job_id}/retry")),
        ("release", "DELETE", format!("uploads/{source}")),
        ("release again", "DELETE", format!("uploads/{source}")),
    ] {
        let reply = owner(&app, method, &format!("/v1/accounts/one/{tail}"), None).await;
        let body = reply.json();
        let summary = if body.get("state").is_some() {
            format!("state={} kind={}", body["state"], body["kind"])
        } else {
            body.to_string()
        };
        actual.push(format!("{label} => {} {summary}", reply.status.as_u16()));
    }
    for line in &actual {
        eprintln!("{line}");
    }
    let gif = "image/gif | length body";
    let cache = "private, no-store | bytes";
    let tags = "etag original | source - | timing true";
    let unavailable = r#"404 application/json | length body | - | - | - | etag - | source - | timing false | {"error":{"code":"media_preview_unavailable"}}"#;
    assert_eq!(
        actual,
        [
            format!("whole => 200 {gif} | - | {cache} | {tags} | original"),
            format!("first four => 206 {gif} | bytes 0-3/5527 | {cache} | {tags} | 4 bytes 47494638"),
            format!("last two => 206 {gif} | bytes 5525-5526/5527 | {cache} | {tags} | 2 bytes 003b"),
            format!("past the end => 416 - | length body | bytes */5527 | {cache} | {tags} | 0 bytes "),
            format!("two ranges => 416 - | length body | bytes */5527 | {cache} | {tags} | 0 bytes "),
            format!("not modified => 304 - | length body | - | {cache} | {tags} | 0 bytes "),
            format!("stale if-range => 200 {gif} | - | {cache} | {tags} | original"),
            format!("fresh if-range => 206 {gif} | bytes 0-3/5527 | {cache} | {tags} | 4 bytes 47494638"),
            format!("original preview => {unavailable}"),
            format!("original preview range => {unavailable}"),
            format!(
                "preview asset => 200 image/png | length body | - | {cache} | etag preview | source - | timing true | preview"
            ),
            r#"job => 200 state="available" kind="sticker_prepare""#.to_owned(),
            r#"cancel => 200 state="available" kind="sticker_prepare""#.to_owned(),
            r#"retry => 409 {"error":{"code":"media_job_not_retryable"}}"#.to_owned(),
            r#"release => 200 {"released":true}"#.to_owned(),
            r#"release again => 200 {"released":false}"#.to_owned(),
        ]
    );
}

/// A job's own kind decides the second scope check: a sticker preparation job
/// needs the media scope even through the job routes, at their current
/// `media-jobs` paths and their older `jobs` paths.
#[tokio::test]
async fn a_job_route_checks_the_scope_its_kind_needs() {
    let (_temp, core, app) = setup();
    let (_source, job) = prepared_sticker(&app).await;
    let id = job["id"].as_str().unwrap().to_owned();
    let send = token(&core, "send");
    for collection in ["media-jobs", "jobs"] {
        for (method, tail) in [
            ("GET", format!("{collection}/{id}")),
            ("POST", format!("{collection}/{id}/cancel")),
            ("POST", format!("{collection}/{id}/retry")),
        ] {
            let uri = format!("/v1/accounts/one/{tail}");
            let reply = request(&app, &send, (method, &uri), &[], None).await;
            assert_eq!(reply.status, StatusCode::FORBIDDEN, "{method} {tail}");
        }
    }
}

/// Retrying a finished upload is refused before it is admitted: while the
/// daemon stops as unavailable, so it can be sent again after a restart, and
/// while the account is disconnected as a conflict with its current state.
#[tokio::test]
async fn a_completed_upload_retry_reports_why_it_was_refused() {
    let uri = "/v1/accounts/one/media-jobs/missing/retry-completed-upload";
    let body = || json_body(&json!({"reuseCompletedUpload": true}));

    let (_temp, core, app) = setup();
    core.store
        .put_runtime("one", "desired", b"disconnected")
        .unwrap();
    let reply = owner(&app, "POST", uri, body()).await;
    assert_eq!(
        reply.line(),
        r#"409 {"error":{"code":"media_disconnected"}}"#
    );

    core.shutdown();
    let reply = owner(&app, "POST", uri, body()).await;
    assert_eq!(reply.line(), r#"503 {"error":{"code":"service_stopping"}}"#);
}

#[cfg(unix)]
#[tokio::test]
async fn upload_repairs_open_media_directory_and_refuses_symlink() {
    use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};

    let (_temp, core, app) = setup();
    let media_dir = core.store.root.join("accounts/one/agent/media");
    std::fs::create_dir_all(&media_dir).unwrap();
    std::fs::set_permissions(&media_dir, std::fs::Permissions::from_mode(0o755)).unwrap();

    let parts: &[(&str, &str, &[u8])] = &[("file", "a.txt", b"synthetic")];
    let reply = owner(&app, "POST", "/v1/accounts/one/uploads", multipart(parts)).await;
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.line());
    assert_eq!(
        std::fs::symlink_metadata(&media_dir).unwrap().mode() & 0o777,
        0o700
    );
    let upload_id = reply.json()["id"].as_str().unwrap().to_owned();
    let (meta, _) = core.store.media_source("one", &upload_id).unwrap();
    assert_eq!(meta.byte_length, 9);

    // Replace agent/media with a symlink and verify refusal leaves target untouched.
    std::fs::remove_dir_all(&media_dir).unwrap();
    let outside = core.store.root.join("outside-target");
    std::fs::create_dir(&outside).unwrap();
    std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o755)).unwrap();
    symlink(&outside, &media_dir).unwrap();

    let reply = owner(&app, "POST", "/v1/accounts/one/uploads", multipart(parts)).await;
    assert_eq!(
        reply.line(),
        r#"409 {"error":{"code":"media_storage_unsafe"}}"#
    );
    assert_eq!(
        std::fs::symlink_metadata(&outside).unwrap().mode() & 0o777,
        0o755
    );
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
}

#[tokio::test]
async fn upload_refuses_non_directory_media_path() {
    let (_temp, core, app) = setup();
    let media_dir = core.store.root.join("accounts/one/agent/media");
    std::fs::write(&media_dir, b"not-a-directory").unwrap();

    let parts: &[(&str, &str, &[u8])] = &[("file", "a.txt", b"synthetic")];
    let reply = owner(&app, "POST", "/v1/accounts/one/uploads", multipart(parts)).await;
    assert_eq!(
        reply.line(),
        r#"409 {"error":{"code":"media_storage_unsafe"}}"#
    );
    assert_eq!(std::fs::read(&media_dir).unwrap(), b"not-a-directory");
}

#[cfg(unix)]
#[tokio::test]
async fn media_content_repairs_open_payload_file_and_handles_symlinked_media_dir() {
    use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};

    let (_temp, core, app) = setup();
    let (_source, job) = prepared_sticker(&app).await;
    let original = job["result"]["original"]["id"].as_str().unwrap().to_owned();
    let content_uri = format!("/v1/accounts/one/media/{original}/content");
    let media_dir = core.store.root.join("accounts/one/agent/media");

    let payload_files: Vec<_> = std::fs::read_dir(&media_dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("bin"))
        .collect();
    assert!(!payload_files.is_empty());
    for file in &payload_files {
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o644)).unwrap();
    }

    let reply = owner(&app, "GET", &content_uri, None).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.line());
    assert_eq!(
        reply.body.as_ref(),
        include_bytes!("../../wechat-simulator/fixtures/sticker.gif")
    );
    // At least the asset's opened payload file is now tightened to 0600.
    assert!(payload_files
        .iter()
        .any(|file| std::fs::symlink_metadata(file).unwrap().mode() & 0o777 == 0o600));

    // Moving agent/media and symlinking it keeps already-private 0600 reads working.
    let moved = core.store.root.join("moved-media");
    std::fs::rename(&media_dir, &moved).unwrap();
    symlink(&moved, &media_dir).unwrap();
    let reply = owner(&app, "GET", &content_uri, None).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.line());
    assert_eq!(
        reply.body.as_ref(),
        include_bytes!("../../wechat-simulator/fixtures/sticker.gif")
    );

    // An open 0644 file inside a symlinked agent/media is refused without repairing its mode.
    let moved_files: Vec<_> = std::fs::read_dir(&moved)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("bin"))
        .collect();
    for file in &moved_files {
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    let reply = owner(&app, "GET", &content_uri, None).await;
    assert_eq!(
        reply.line(),
        r#"409 {"error":{"code":"media_storage_unsafe"}}"#
    );
    assert!(moved_files
        .iter()
        .all(|file| std::fs::symlink_metadata(file).unwrap().mode() & 0o777 == 0o644));
}
