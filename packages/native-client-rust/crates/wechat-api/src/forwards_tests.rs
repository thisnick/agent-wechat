//! The forward routes reach the account through `ForwardAccount`, whose
//! binding does not look the account up. These tests pin each route's
//! responses from before the handle existed: the scope and key checks come
//! first, admission checks shutdown and the request before the account, and a
//! recorded key replays its operation under the same request hash.
use super::*;
use axum::{
    body::Body,
    http::{HeaderValue, Request},
};
use http_body_util::BodyExt;
use tower::ServiceExt;

const OWNER: &str = "0123456789abcdef0123456789abcdef";
const READ: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SEND: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const READ_SEND: &str = "cccccccccccccccccccccccccccccccc";
/// The canonical form of the forward request the cases send.
const VALID: &str = r#"{"destination":"wxid_dest","messageIds":["msg_one"],"mode":"separate"}"#;

fn setup() -> (tempfile::TempDir, Arc<Core>, Router) {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    for (name, token, scopes) in [
        ("read", READ, vec!["read".to_owned()]),
        ("send", SEND, vec!["send".to_owned()]),
        ("read-send", READ_SEND, vec!["read".into(), "send".into()]),
    ] {
        let hash = format!("{:x}", Sha256::digest(token.as_bytes()));
        store
            .issue_token(name, &hash, &["one".into()], &scopes, None)
            .unwrap();
    }
    let core = Core::new(store, None).unwrap();
    let app = crate::router(core.clone(), OWNER);
    (temp, core, app)
}

/// One request: its bearer token, method, path after the account, JSON body
/// text and raw `Idempotency-Key` bytes.
struct Call {
    token: &'static str,
    method: &'static str,
    tail: String,
    body: Option<&'static str>,
    key: Option<Vec<u8>>,
}

/// Send one request; return the status and the JSON body (`Null` when the
/// body is not JSON, such as an axum extractor rejection).
async fn send(app: &Router, account: &str, call: &Call) -> (u16, Value) {
    let mut request = Request::builder()
        .method(call.method)
        .uri(format!("/v1/accounts/{account}/{}", call.tail))
        .header("authorization", format!("Bearer {}", call.token));
    if let Some(key) = &call.key {
        request = request.header("idempotency-key", HeaderValue::from_bytes(key).unwrap());
    }
    if call.body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let body = call.body.map_or_else(Body::empty, Body::from);
    let response = app
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status().as_u16();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// An expected response: its status and error code, or no code for a body
/// that is not JSON.
type Expected = (u16, Option<&'static str>);

const UNKNOWN: usize = 0;
const BARE: usize = 1;
const ACCOUNT: Expected = (404, Some("account_not_found"));
const AUTH: Expected = (409, Some("auth_required"));
const FORBIDDEN: Expected = (403, Some("forbidden"));
const NOT_FOUND: Expected = (404, Some("forward_not_found"));
const OPERATION: Expected = (404, Some("not_found"));
const REQUEST: Expected = (400, Some("invalid_forward_request"));
const NO_KEY: Expected = (400, Some("idempotency_key_required"));
const BAD_KEY: Expected = (400, Some("invalid_idempotency_key"));
const STOPPING: Expected = (503, Some("service_stopping"));
const SYNTAX: Expected = (400, None);
const UNPROCESSABLE: Expected = (422, None);

/// One case: a request and its expected response for an unknown account and
/// for account `one` without a login or profile.
type Case = (Call, [Expected; 2]);

/// A forward with a JSON body and raw `Idempotency-Key` bytes.
fn post(
    token: &'static str,
    body: &'static str,
    key: Option<&[u8]>,
    expected: [Expected; 2],
) -> Case {
    let call = Call {
        token,
        method: "POST",
        tail: "forwards".into(),
        body: Some(body),
        key: key.map(<[u8]>::to_vec),
    };
    (call, expected)
}

/// A request without a body or key on the path after the account.
fn get(token: &'static str, method: &'static str, tail: &str, expected: [Expected; 2]) -> Case {
    let call = Call {
        token,
        method,
        tail: tail.into(),
        body: None,
        key: None,
    };
    (call, expected)
}

/// Admission: the scope, key and body checks, then the account.
fn admission_cases() -> Vec<Case> {
    let long = "k".repeat(201);
    let k: Option<&[u8]> = Some(b"k");
    let empty = r#"{"destination":"wxid_dest","messageIds":[],"mode":"separate"}"#;
    let extra =
        r#"{"destination":"wxid_dest","messageIds":["msg_one"],"mode":"separate","extra":true}"#;
    vec![
        post(OWNER, VALID, k, [ACCOUNT, AUTH]),
        post(OWNER, empty, k, [REQUEST; 2]),
        post(OWNER, empty, None, [NO_KEY; 2]),
        post(OWNER, empty, Some(b""), [BAD_KEY; 2]),
        post(OWNER, VALID, None, [NO_KEY; 2]),
        post(OWNER, VALID, Some(long.as_bytes()), [BAD_KEY; 2]),
        post(OWNER, VALID, Some(b"a\tb"), [BAD_KEY; 2]),
        post(OWNER, VALID, Some(b""), [BAD_KEY; 2]),
        post(OWNER, VALID, Some(b"\xc3\xa9"), [NO_KEY; 2]),
        post(OWNER, VALID, Some(b"a b"), [ACCOUNT, AUTH]),
        post(OWNER, extra, k, [UNPROCESSABLE; 2]),
        post(OWNER, "{", k, [SYNTAX; 2]),
        post(READ, VALID, None, [FORBIDDEN; 2]),
        post(READ, extra, None, [UNPROCESSABLE; 2]),
        post(SEND, VALID, k, [FORBIDDEN; 2]),
        post(READ_SEND, VALID, k, [FORBIDDEN, AUTH]),
        post(READ_SEND, VALID, None, [FORBIDDEN, NO_KEY]),
    ]
}

/// The by-key lookup, and the generic operation routes that report and
/// cancel a forward.
fn lookup_cases() -> Vec<Case> {
    let long = format!("?key={}", "k".repeat(201));
    let by_key = |token: &'static str, query: &str, expected: [Expected; 2]| {
        get(
            token,
            "GET",
            &format!("forwards/by-idempotency-key{query}"),
            expected,
        )
    };
    vec![
        by_key(OWNER, "?key=k", [ACCOUNT, NOT_FOUND]),
        by_key(OWNER, "?key=a%20b", [ACCOUNT, NOT_FOUND]),
        by_key(OWNER, "?key=%C3%A9", [ACCOUNT, NOT_FOUND]),
        by_key(OWNER, "?key=", [BAD_KEY; 2]),
        by_key(OWNER, "?key=%01", [BAD_KEY; 2]),
        by_key(OWNER, "?key=a%09b", [BAD_KEY; 2]),
        by_key(OWNER, &long, [BAD_KEY; 2]),
        by_key(OWNER, "", [SYNTAX; 2]),
        by_key(OWNER, "?key=k&x=1", [SYNTAX; 2]),
        by_key(READ, "?key=", [FORBIDDEN; 2]),
        by_key(SEND, "?key=k", [FORBIDDEN; 2]),
        by_key(READ_SEND, "?key=", [FORBIDDEN, BAD_KEY]),
        by_key(READ_SEND, "?key=k", [FORBIDDEN, NOT_FOUND]),
        get(OWNER, "GET", "operations/missing", [ACCOUNT, OPERATION]),
        get(OWNER, "DELETE", "operations/missing", [ACCOUNT, OPERATION]),
    ]
}

/// Run every case against one account and compare all responses at once.
async fn check(app: &Router, account: &str, column: usize) {
    let mut expected = Vec::new();
    let mut actual = Vec::new();
    for (call, want) in admission_cases().into_iter().chain(lookup_cases()) {
        let label = format!("{} {} {}", call.token, call.method, call.tail);
        let (status, body) = send(app, account, &call).await;
        let (code, kind) = want[column];
        let want = kind.map_or(Value::Null, |kind| json!({"error":{"code":kind}}));
        expected.push(format!("{label} => {code} {want}"));
        actual.push(format!("{label} => {status} {body}"));
    }
    assert_eq!(actual, expected);
}

#[tokio::test]
async fn an_unknown_account_still_gets_the_checks_that_came_first() {
    let (_temp, _core, app) = setup();
    check(&app, "nobody", UNKNOWN).await;
}

#[tokio::test]
async fn a_known_account_keeps_its_errors_without_a_login_or_profile() {
    let (_temp, _core, app) = setup();
    check(&app, "one", BARE).await;
}

#[tokio::test]
async fn a_forward_during_shutdown_reports_service_stopping_for_any_account() {
    let (_temp, core, app) = setup();
    core.shutdown();
    let k = Some(b"k".to_vec());
    let empty = r#"{"destination":"wxid_dest","messageIds":[],"mode":"separate"}"#;
    let mut actual = Vec::new();
    for (account, body) in [("nobody", VALID), ("one", VALID), ("nobody", empty)] {
        let call = Call {
            token: OWNER,
            method: "POST",
            tail: "forwards".into(),
            body: Some(body),
            key: k.clone(),
        };
        let (status, body) = send(&app, account, &call).await;
        actual.push((status, body["error"]["code"].clone()));
    }
    // The shutdown check runs before the request and account checks.
    let (status, code) = STOPPING;
    assert_eq!(actual, vec![(status, json!(code)); 3]);
    let call = Call {
        token: OWNER,
        method: "GET",
        tail: "forwards/by-idempotency-key?key=k".into(),
        body: None,
        key: None,
    };
    let (status, body) = send(&app, "one", &call).await;
    assert_eq!(
        (status, body),
        (404, json!({"error":{"code":"forward_not_found"}}))
    );
}

/// A key recorded with the canonical request hash replays its operation
/// before any login or profile check, with any media scope, and another
/// request under the same key conflicts.
#[tokio::test]
async fn a_recorded_key_replays_its_operation_under_the_same_request_hash() {
    let (_temp, core, app) = setup();
    let op = wechat_store::Operation {
        id: "fwd-recorded".into(),
        account_id: "one".into(),
        kind: "message_forward".into(),
        state: "queued".into(),
        result: json!({"destination":"wxid_dest","mode":"separate","messageIds":["msg_one"],"items":[]}),
        created_at: "2026-12-04T00:00:00Z".into(),
        updated_at: "2026-12-04T00:00:00Z".into(),
    };
    let hash = format!("{:x}", Sha256::digest(VALID.as_bytes()));
    core.store
        .create_message_forward(&op, "k", &hash, b"req", b"rec")
        .unwrap();
    let recorded = serde_json::to_value(&op).unwrap();
    let other = r#"{"destination":"wxid_other","messageIds":["msg_one"],"mode":"separate"}"#;
    let mut actual = Vec::new();
    for (token, method, tail, body) in [
        (OWNER, "POST", "forwards", Some(VALID)),
        (READ_SEND, "POST", "forwards", Some(VALID)),
        (OWNER, "POST", "forwards", Some(other)),
        (OWNER, "GET", "forwards/by-idempotency-key?key=k", None),
        (READ_SEND, "GET", "forwards/by-idempotency-key?key=k", None),
    ] {
        let call = Call {
            token,
            method,
            tail: tail.into(),
            body,
            key: body.map(|_| b"k".to_vec()),
        };
        actual.push(send(&app, "one", &call).await);
    }
    let conflict = json!({"error":{"code":"idempotency_conflict"}});
    assert_eq!(
        actual,
        vec![
            (202, recorded.clone()),
            (202, recorded.clone()),
            (409, conflict),
            (200, recorded.clone()),
            (200, recorded),
        ]
    );
    // A replay leaves the recorded operation as it was.
    assert_eq!(
        core.store.operation("one", "fwd-recorded").unwrap().state,
        "queued"
    );
}

/// The forward routes answer the same methods, in the same `Allow` order.
#[tokio::test]
async fn forward_routes_keep_their_allowed_methods() {
    let (_temp, _core, app) = setup();
    let mut actual = Vec::new();
    for (method, tail) in [("GET", "forwards"), ("POST", "forwards/by-idempotency-key")] {
        let request = Request::builder()
            .method(method)
            .uri(format!("/v1/accounts/one/{tail}"))
            .header("authorization", format!("Bearer {OWNER}"))
            .body(Body::empty())
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        let allow = response
            .headers()
            .get("allow")
            .map(|v| v.to_str().unwrap().to_owned());
        actual.push(format!(
            "{method} {tail} => {} {allow:?}",
            response.status().as_u16()
        ));
    }
    assert_eq!(
        actual,
        [
            r#"GET forwards => 405 Some("POST")"#,
            r#"POST forwards/by-idempotency-key => 405 Some("GET,HEAD")"#,
        ]
    );
}
