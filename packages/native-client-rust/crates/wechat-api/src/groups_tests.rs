//! The group routes reach the account through `GroupAccount`, whose binding
//! does not look the account up. These tests pin each route's responses from
//! before the handle existed: an unknown account still gets the input checks
//! that came first, and a known account's errors are unchanged.
use super::*;
use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use tower::ServiceExt;

const OWNER: &str = "0123456789abcdef0123456789abcdef";
const ROOM: &str = "room%40chatroom";

fn setup() -> (tempfile::TempDir, Arc<Core>, Router) {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store, None).unwrap();
    let app = crate::router(core.clone(), OWNER);
    (temp, core, app)
}

/// Give account `one` an official profile holding a friend and a group contact
/// without a saved member list.
fn profile(core: &Core) {
    let account = core.store.account("one").unwrap();
    let (location, keys, _) =
        wechat_profile::initialize_profile(&account.profile_path, &[42; 32]).unwrap();
    let keyfile = core.store.root.join("accounts/one/agent/profile-keys.json");
    keys.write_new(&keyfile).unwrap();
    core.store.set_keys_file("one", &keyfile).unwrap();
    let options = wechat_profile::WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "http-group-handle-fixture".into(),
    };
    let integer = |v: &str| wechat_profile::SqlValue::Integer(v.into());
    let friend = vec![
        ("local_type", integer("1")),
        ("flag", integer("1")),
        ("delete_flag", integer("0")),
    ];
    let group = vec![
        ("local_type", integer("2")),
        ("flag", integer("2")),
        ("delete_flag", integer("0")),
        ("is_in_chat_room", integer("1")),
    ];
    for (name, fields) in [("peer", friend), ("room@chatroom", group)] {
        wechat_profile::apply_contact_patch(
            &location,
            &keys,
            &wechat_profile::ContactProjection {
                username: name.into(),
                fields: fields.into_iter().map(|(k, v)| (k.into(), v)).collect(),
            },
            &options,
        )
        .unwrap();
    }
}

/// Send one owner request; return the status, the headers and the JSON body
/// (`Null` when the body is not JSON).
async fn send(
    app: &Router,
    method: &str,
    uri: &str,
    body: Option<Value>,
    key: Option<&str>,
) -> (StatusCode, HeaderMap, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {OWNER}"));
    if let Some(key) = key {
        request = request.header("idempotency-key", key);
    }
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let body = body.map_or_else(Body::empty, |v| Body::from(serde_json::to_vec(&v).unwrap()));
    let response = app
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        headers,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// An expected error: its status and code, or no code for a body that is not
/// JSON (an axum query rejection).
type Expected = (u16, Option<&'static str>);

/// One request and its expected response for an unknown account, for account
/// `one` without a login or profile, and for `one` with a profile but no login.
struct Case {
    method: &'static str,
    tail: String,
    body: Option<Value>,
    key: Option<&'static str>,
    expected: [Expected; 3],
}

fn case(
    method: &'static str,
    tail: &str,
    body: Option<Value>,
    key: Option<&'static str>,
    expected: [Expected; 3],
) -> Case {
    Case {
        method,
        tail: tail.into(),
        body,
        key,
        expected,
    }
}

const UNKNOWN: usize = 0;
const BARE: usize = 1;
const PROFILE: usize = 2;
const ACCOUNT: Expected = (404, Some("account_not_found"));
const AUTH: Expected = (409, Some("auth_required"));
const KEYS: Expected = (409, Some("profile_keys_missing"));
const NOT_FOUND: Expected = (404, Some("not_found"));
const NOT_CACHED: Expected = (404, Some("media_not_cached"));
const INVALID: Expected = (400, Some("invalid_request"));
const GROUP_ID: Expected = (400, Some("invalid_group_identity"));
const NO_KEY: Expected = (400, Some("idempotency_key_required"));
const BAD_KEY: Expected = (400, Some("invalid_group_idempotency_key"));
const REJECTED: Expected = (400, None);

fn cases() -> Vec<Case> {
    let room = |tail: &str| format!("groups/{ROOM}{tail}");
    let k = Some("k");
    let members = || Some(json!({"members":["peer"]}));
    let named = || Some(json!({"name":"New"}));
    let changed = [ACCOUNT, AUTH, AUTH];
    vec![
        case("GET", "groups?limit=0", None, None, [INVALID; 3]),
        case("GET", &room(""), None, None, [ACCOUNT, KEYS, NOT_FOUND]),
        case("GET", "groups/peer", None, None, [ACCOUNT, KEYS, NOT_FOUND]),
        case(
            "GET",
            &room("/members"),
            None,
            None,
            [ACCOUNT, KEYS, NOT_CACHED],
        ),
        case("GET", &room("/members?limit=0"), None, None, [INVALID; 3]),
        case(
            "GET",
            &room("/members/peer"),
            None,
            None,
            [ACCOUNT, KEYS, NOT_CACHED],
        ),
        case("GET", &room("/lookup"), None, None, changed),
        case("GET", &room("/lookup?version=x"), None, None, [REJECTED; 3]),
        case("POST", &room("/refresh"), None, None, changed),
        case("POST", "groups/peer/refresh", None, None, [GROUP_ID; 3]),
        case("POST", &room("/members/refresh"), None, None, changed),
        case(
            "POST",
            "groups/peer/members/refresh",
            None,
            None,
            [GROUP_ID; 3],
        ),
        case("POST", "group-sync", None, None, changed),
        case(
            "GET",
            "group-mutations/by-idempotency-key?key=k",
            None,
            None,
            [ACCOUNT, NOT_FOUND, NOT_FOUND],
        ),
        case(
            "GET",
            "group-mutations/by-idempotency-key?key=",
            None,
            None,
            [BAD_KEY; 3],
        ),
        case(
            "GET",
            "group-mutations/by-idempotency-key",
            None,
            None,
            [REJECTED; 3],
        ),
        case("POST", "groups", members(), k, changed),
        case("POST", "groups", Some(json!({"members":[]})), k, changed),
        case("POST", "groups", members(), None, [NO_KEY; 3]),
        case("PATCH", &room(""), named(), k, changed),
        case("PATCH", "groups/peer", named(), k, changed),
        case("PATCH", &room(""), named(), None, [NO_KEY; 3]),
        case(
            "PATCH",
            &room(""),
            Some(json!({"remark":"Hikes"})),
            k,
            changed,
        ),
        case(
            "PATCH",
            &room(""),
            Some(json!({"savedToContacts":true})),
            k,
            changed,
        ),
        // Exactly one setting per request; none or two is refused first.
        case("PATCH", &room(""), Some(json!({})), k, [INVALID; 3]),
        case(
            "PATCH",
            &room(""),
            Some(json!({"remark":"  "})),
            k,
            [INVALID; 3],
        ),
        case(
            "PATCH",
            &room(""),
            Some(json!({"name":"New","remark":"Hikes"})),
            k,
            [INVALID; 3],
        ),
        case("POST", &room("/leave"), None, k, changed),
        case("POST", &room("/members"), members(), k, changed),
        case("DELETE", &room("/members"), members(), k, changed),
        case(
            "PUT",
            &room("/my-name"),
            Some(json!({"displayName":"Me"})),
            k,
            changed,
        ),
        case("DELETE", &room("/announcement"), None, k, changed),
        case(
            "PUT",
            &room("/announcement"),
            Some(json!({"text":"Hike on Saturday"})),
            k,
            changed,
        ),
        case(
            "PUT",
            &format!("threads/{ROOM}/notifications"),
            Some(json!({"muted":true})),
            k,
            changed,
        ),
        case(
            "PUT",
            &format!("threads/{ROOM}/pin"),
            Some(json!({"pinned":true})),
            k,
            changed,
        ),
        case(
            "PUT",
            "threads/peer/pin",
            Some(json!({"pinned":false})),
            k,
            changed,
        ),
    ]
}

/// Run every case against one account and compare all responses at once.
async fn check(app: &Router, account: &str, column: usize) {
    let mut expected = Vec::new();
    let mut actual = Vec::new();
    for case in cases() {
        let uri = format!("/v1/accounts/{account}/{}", case.tail);
        let (status, _, body) = send(app, case.method, &uri, case.body.clone(), case.key).await;
        let (code, kind) = case.expected[column];
        let want = kind.map_or(Value::Null, |kind| json!({"error":{"code":kind}}));
        expected.push(format!("{} {uri} => {code} {want}", case.method));
        actual.push(format!(
            "{} {uri} => {} {body}",
            case.method,
            status.as_u16()
        ));
    }
    assert_eq!(actual, expected);
}

#[tokio::test]
async fn an_unknown_account_still_gets_the_input_checks_that_came_first() {
    let (_temp, _core, app) = setup();
    check(&app, "nobody", UNKNOWN).await;
    let (status, _, body) = send(&app, "GET", "/v1/accounts/nobody/groups", None, None).await;
    assert_eq!(
        (status, body),
        (
            StatusCode::NOT_FOUND,
            json!({"error":{"code":"account_not_found"}})
        )
    );
}

#[tokio::test]
async fn a_known_account_keeps_its_errors_without_a_login_or_profile() {
    let (_temp, _core, app) = setup();
    check(&app, "one", BARE).await;
    let (status, _, body) = send(&app, "GET", "/v1/accounts/one/groups", None, None).await;
    assert_eq!(
        (status, body),
        (
            StatusCode::CONFLICT,
            json!({"error":{"code":"profile_keys_missing"}})
        )
    );
}

#[tokio::test]
async fn a_group_missing_from_the_profile_keeps_its_errors() {
    let (_temp, core, app) = setup();
    profile(&core);
    check(&app, "one", PROFILE).await;
    let (status, headers, body) = send(&app, "GET", "/v1/accounts/one/groups", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["items"], json!([]));
    assert_eq!(body["nextCursor"], Value::Null);
    assert!(headers.contains_key("server-timing"));
}

/// The group routes that moved between routers answer the same methods, in
/// the same `Allow` order, and another method still runs no handler.
#[tokio::test]
async fn group_routes_keep_their_allowed_methods() {
    let (_temp, _core, app) = setup();
    let mut actual = Vec::new();
    for (method, tail) in [
        ("PUT", "groups".to_owned()),
        ("PUT", format!("groups/{ROOM}")),
        ("PUT", format!("groups/{ROOM}/members")),
        ("PUT", format!("groups/{ROOM}/lookup")),
        ("GET", format!("groups/{ROOM}/refresh")),
        ("GET", format!("groups/{ROOM}/members/refresh")),
        ("POST", format!("groups/{ROOM}/members/peer")),
        ("GET", "group-sync".to_owned()),
        ("POST", "group-mutations/by-idempotency-key".to_owned()),
    ] {
        let uri = format!("/v1/accounts/one/{tail}");
        let (status, headers, _) = send(&app, method, &uri, None, None).await;
        let allow = headers.get("allow").map(|v| v.to_str().unwrap().to_owned());
        actual.push(format!("{method} {tail} => {} {allow:?}", status.as_u16()));
    }
    assert_eq!(
        actual,
        [
            r#"PUT groups => 405 Some("GET,HEAD,POST")"#,
            r#"PUT groups/room%40chatroom => 405 Some("GET,HEAD,PATCH")"#,
            r#"PUT groups/room%40chatroom/members => 405 Some("GET,HEAD,POST,DELETE")"#,
            r#"PUT groups/room%40chatroom/lookup => 405 Some("GET,HEAD")"#,
            r#"GET groups/room%40chatroom/refresh => 405 Some("POST")"#,
            r#"GET groups/room%40chatroom/members/refresh => 405 Some("POST")"#,
            r#"POST groups/room%40chatroom/members/peer => 405 Some("GET,HEAD")"#,
            r#"GET group-sync => 405 Some("POST")"#,
            r#"POST group-mutations/by-idempotency-key => 405 Some("GET,HEAD")"#,
        ]
    );
}

#[tokio::test]
async fn every_group_mutation_requires_account_admin_and_a_key() {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let token = "0123456789abcdef0123456789abcdef";
    let read = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned();
    store
        .issue_token(
            "reader",
            &format!("{:x}", Sha256::digest(read.as_bytes())),
            &["one".into()],
            &["read".into()],
            None,
        )
        .unwrap();
    let app = crate::router(Core::new(store, None).unwrap(), token);
    for (method, path, body) in [
        ("POST", "groups", json!({"members":["peer"]})),
        ("PATCH", "groups/room%40chatroom", json!({"name":"New"})),
        ("POST", "groups/room%40chatroom/leave", json!({})),
        (
            "POST",
            "groups/room%40chatroom/members",
            json!({"members":["peer"]}),
        ),
        (
            "DELETE",
            "groups/room%40chatroom/members",
            json!({"members":["peer"]}),
        ),
        (
            "PUT",
            "groups/room%40chatroom/my-name",
            json!({"displayName":"Me"}),
        ),
        ("DELETE", "groups/room%40chatroom/announcement", json!({})),
        (
            "PUT",
            "groups/room%40chatroom/announcement",
            json!({"text":"Hike on Saturday"}),
        ),
        (
            "PUT",
            "threads/room%40chatroom/notifications",
            json!({"muted":true}),
        ),
        ("PUT", "threads/room%40chatroom/pin", json!({"pinned":true})),
        ("PUT", "threads/peer/pin", json!({"pinned":false})),
    ] {
        for (bearer, key, status) in [
            (&read, Some("key"), StatusCode::FORBIDDEN),
            (&token.to_string(), None, StatusCode::BAD_REQUEST),
        ] {
            let mut request = Request::builder()
                .method(method)
                .uri(format!("/v1/accounts/one/{path}"))
                .header("authorization", format!("Bearer {bearer}"))
                .header("content-type", "application/json");
            if let Some(key) = key {
                request = request.header("idempotency-key", key);
            }
            let response = app
                .clone()
                .oneshot(request.body(Body::from(body.to_string())).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), status, "{method} {path}");
        }
    }
}

#[tokio::test]
async fn the_by_key_lookup_returns_the_recorded_change() {
    let (_temp, core, app) = setup();
    let op = wechat_store::Operation {
        id: "op_group_by_key".into(),
        account_id: "one".into(),
        kind: "group_mutation".into(),
        state: "queued".into(),
        result: json!({"profileProjection":"pending"}),
        created_at: "2026-12-04T00:00:00Z".into(),
        updated_at: "2026-12-04T00:00:00Z".into(),
    };
    core.store
        .create_group_mutation(&op, "k", &"0".repeat(64), b"{}", b"[]")
        .unwrap();
    let uri = "/v1/accounts/one/group-mutations/by-idempotency-key?key=k";
    let (status, _, body) = send(&app, "GET", uri, None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["id"], "op_group_by_key");
    assert_eq!(body["kind"], "group_mutation");
    assert_eq!(body["state"], "queued");
}

/// A change submitted while the daemon shuts down is refused as unavailable,
/// so a caller can send it again. The shutdown check runs before the account
/// check, so an unknown account gets the same answer as a known one.
#[tokio::test]
async fn every_group_change_during_shutdown_reports_service_stopping() {
    let (_temp, core, app) = setup();
    core.shutdown();
    let mut expected = Vec::new();
    let mut actual = Vec::new();
    for account in ["nobody", "one"] {
        for case in cases()
            .into_iter()
            // A body with no setting or two is refused before the shutdown
            // check, since sending it again can never succeed.
            .filter(|case| {
                case.method != "GET" && case.key.is_some() && case.expected[BARE] != INVALID
            })
        {
            let uri = format!("/v1/accounts/{account}/{}", case.tail);
            let (status, _, body) = send(&app, case.method, &uri, case.body, case.key).await;
            expected.push(format!(
                "{} {uri} => 503 {}",
                case.method,
                json!({"error":{"code":"service_stopping"}})
            ));
            actual.push(format!(
                "{} {uri} => {} {body}",
                case.method,
                status.as_u16()
            ));
        }
    }
    assert_eq!(expected.len(), 30);
    assert_eq!(actual, expected);
}
