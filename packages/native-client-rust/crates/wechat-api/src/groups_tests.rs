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
const PIN_ID: Expected = (400, Some("group_pin_id_invalid"));
const NO_KEY: Expected = (400, Some("idempotency_key_required"));
const REJECTED: Expected = (400, None);

fn cases() -> Vec<Case> {
    let room = |tail: &str| format!("groups/{ROOM}{tail}");
    let k = Some("k");
    let members = || Some(json!({"members":["peer"]}));
    let named = || Some(json!({"name":"New"}));
    let approval = || Some(json!({"required":true}));
    let pinned = || Some(json!({"messageId":"m"}));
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
        case("PUT", &room("/administrators/peer"), None, None, changed),
        case("DELETE", &room("/administrators/peer"), None, None, changed),
        case("PUT", &room("/join-approval"), approval(), None, changed),
        case(
            "PUT",
            "groups/peer/join-approval",
            approval(),
            None,
            [ACCOUNT, GROUP_ID, GROUP_ID],
        ),
        case("GET", &room("/pins"), None, None, changed),
        case("GET", "groups/peer/pins", None, None, [GROUP_ID; 3]),
        case("POST", &room("/pins"), pinned(), None, changed),
        case("DELETE", &room("/pins/4"), None, None, changed),
        case("DELETE", &room("/pins/x"), None, None, [PIN_ID; 3]),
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
        ]
    );
}

/// Every group change needs the admin scope. Changes others can see also need
/// an Idempotency-Key; settings changes (own display name, mute, pin, clearing
/// the announcement) don't, and neither does pinning a message, which sends
/// nothing when it is already done.
#[tokio::test]
async fn every_group_change_requires_admin_and_visible_ones_a_key() {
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
    let visible = StatusCode::BAD_REQUEST;
    // Without a login, a change the daemon admits stops at auth_required.
    let setting = StatusCode::CONFLICT;
    for (method, path, body, without_key) in [
        ("POST", "groups", json!({"members":["peer"]}), visible),
        (
            "PATCH",
            "groups/room%40chatroom",
            json!({"name":"New"}),
            visible,
        ),
        (
            "PATCH",
            "groups/room%40chatroom",
            json!({"remark":"Hikes"}),
            setting,
        ),
        ("POST", "groups/room%40chatroom/leave", json!({}), visible),
        (
            "POST",
            "groups/room%40chatroom/members",
            json!({"members":["peer"]}),
            visible,
        ),
        (
            "DELETE",
            "groups/room%40chatroom/members",
            json!({"members":["peer"]}),
            visible,
        ),
        (
            "PUT",
            "groups/room%40chatroom/my-name",
            json!({"displayName":"Me"}),
            setting,
        ),
        (
            "DELETE",
            "groups/room%40chatroom/announcement",
            json!({}),
            setting,
        ),
        (
            "PUT",
            "groups/room%40chatroom/announcement",
            json!({"text":"Hike on Saturday"}),
            visible,
        ),
        (
            "PUT",
            "groups/room%40chatroom/administrators/peer",
            json!({}),
            setting,
        ),
        (
            "DELETE",
            "groups/room%40chatroom/administrators/peer",
            json!({}),
            setting,
        ),
        (
            "PUT",
            "groups/room%40chatroom/join-approval",
            json!({"required":true}),
            setting,
        ),
        (
            "POST",
            "groups/room%40chatroom/pins",
            json!({"messageId":"m"}),
            setting,
        ),
        (
            "DELETE",
            "groups/room%40chatroom/pins/4",
            json!({}),
            setting,
        ),
        (
            "PUT",
            "threads/room%40chatroom/notifications",
            json!({"muted":true}),
            setting,
        ),
        (
            "PUT",
            "threads/room%40chatroom/pin",
            json!({"pinned":true}),
            setting,
        ),
        ("PUT", "threads/peer/pin", json!({"pinned":false}), setting),
    ] {
        for (bearer, key, status) in [
            (&read, Some("key"), StatusCode::FORBIDDEN),
            (&token.to_string(), None, without_key),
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
            assert_eq!(response.status(), status, "{method} {path} {body}");
        }
    }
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
