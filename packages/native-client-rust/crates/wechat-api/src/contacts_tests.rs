//! The contact routes reach the account through `ContactAccount`. These tests
//! pin the responses each route gave before that routing: for an account that
//! does not exist, for input that is checked before the account, without an
//! idempotency key, for IDs that name nothing and for a signed-out account.
use super::*;
use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tower::ServiceExt;
use wechat_core::Core;
use wechat_store::Store;

const OWNER: &str = "0123456789abcdef0123456789abcdef";
/// `fr_` and the unpadded URL-safe Base64 of `missing_peer`, a well-formed request ID.
const MISSING_REQUEST: &str = "fr_bWlzc2luZ19wZWVy";

fn setup() -> (tempfile::TempDir, Arc<Core>, Router) {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store, None).unwrap();
    let app = router(core.clone(), OWNER);
    (temp, core, app)
}

/// Give account `one` an empty official profile and its keys.
fn attach_profile(core: &Core) {
    let account = core.store.account("one").unwrap();
    let (_, keys, _) =
        wechat_profile::initialize_profile(&account.profile_path, &[42; 32]).unwrap();
    let keyfile = core.store.root.join("accounts/one/agent/profile-keys.json");
    keys.write_new(&keyfile).unwrap();
    core.store.set_keys_file("one", &keyfile).unwrap();
}

/// One owner request and the status and error code it must get (no code on success).
struct Case {
    method: &'static str,
    path: String,
    body: Option<Value>,
    key: Option<&'static str>,
    expected: (u16, &'static str),
}

fn case(method: &'static str, path: impl Into<String>, expected: (u16, &'static str)) -> Case {
    Case {
        method,
        path: path.into(),
        body: None,
        key: None,
        expected,
    }
}

impl Case {
    fn body(mut self, body: Value) -> Self {
        self.body = Some(body);
        self
    }
    fn key(mut self, key: &'static str) -> Self {
        self.key = Some(key);
        self
    }
}

/// Send every case and fail once, listing each response that differs.
async fn check(app: &Router, cases: Vec<Case>) {
    check_as(app, OWNER, cases).await;
}

/// Like `check`, sending the cases with the given bearer token.
async fn check_as(app: &Router, bearer: &str, cases: Vec<Case>) {
    let mut wrong = Vec::new();
    for case in cases {
        let mut request = Request::builder()
            .method(case.method)
            .uri(format!("/v1/accounts/{}", case.path))
            .header("authorization", format!("Bearer {bearer}"));
        if let Some(key) = case.key {
            request = request.header("idempotency-key", key);
        }
        if case.body.is_some() {
            request = request.header("content-type", "application/json");
        }
        let body = case
            .body
            .map_or_else(Body::empty, |v| Body::from(serde_json::to_vec(&v).unwrap()));
        let response = app
            .clone()
            .oneshot(request.body(body).unwrap())
            .await
            .unwrap();
        let status = response.status().as_u16();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        let code = value["error"]["code"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if (status, code.as_str()) != case.expected {
            wrong.push(format!(
                "{} {}: expected {:?}, got ({status}, {code:?})",
                case.method, case.path, case.expected
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

fn privacy() -> Value {
    json!({"chatsOnly":true,"hideMyPosts":false,"hideTheirPosts":false})
}

#[tokio::test]
async fn an_unknown_account_is_reported_on_every_contact_route() {
    let (_temp, _core, app) = setup();
    let missing = (404, "account_not_found");
    let cases = vec![
        case("GET", "nobody/contacts", missing),
        case("GET", "nobody/contacts/peer", missing),
        case("POST", "nobody/contacts/lookup", missing).body(json!({"ids":["peer"]})),
        case("POST", "nobody/search/contacts", missing).body(json!({"query":"peer"})),
        case("GET", "nobody/contact-requests", missing),
        case(
            "GET",
            format!("nobody/contact-requests/{MISSING_REQUEST}"),
            missing,
        ),
        case("POST", "nobody/contact-requests", missing)
            .key("k")
            .body(json!({"recipientRef":"opaque","message":"hello"})),
        case(
            "POST",
            format!("nobody/contact-requests/{MISSING_REQUEST}/accept"),
            missing,
        )
        .key("k")
        .body(json!({"expectedVersion":"v"})),
        case(
            "DELETE",
            format!("nobody/contact-requests/{MISSING_REQUEST}"),
            missing,
        )
        .key("k")
        .body(json!({"expectedVersion":"v"})),
        case("DELETE", "nobody/contacts/peer", missing).key("k"),
        case("PATCH", "nobody/contacts/peer", missing)
            .key("k")
            .body(json!({"privacy":privacy(),"expectedVersion":"v"})),
        case(
            "GET",
            "nobody/contact-mutations/by-idempotency-key?key=k",
            missing,
        ),
        case("POST", "nobody/contacts/peer/refresh", missing),
        case("POST", "nobody/avatars/peer/refresh", missing),
        case("POST", "nobody/contact-sync", missing),
        case("GET", "nobody/avatars/peer", missing),
        case("GET", "nobody/messages/m1/card-avatar", missing),
    ];
    check(&app, cases).await;
}

#[tokio::test]
async fn input_checked_before_the_account_is_reported_first() {
    let (_temp, _core, app) = setup();
    let long_name = "a".repeat(257);
    let long_key = "k".repeat(201);
    let cases = vec![
        case("PATCH", "nobody/contacts/peer", (400, "no_contact_change"))
            .key("k")
            .body(json!({"expectedVersion":"v"})),
        case(
            "PATCH",
            "nobody/contacts/peer",
            (400, "one_contact_change_per_request"),
        )
        .key("k")
        .body(json!({"privacy":privacy(),"remark":"name","expectedVersion":"v"})),
        case(
            "PATCH",
            "nobody/contacts/peer",
            (400, "one_contact_change_per_request"),
        )
        .key("k")
        .body(json!({"labelIds":[1],"remark":"name","expectedVersion":"v"})),
        case(
            "PATCH",
            "nobody/contacts/peer",
            (400, "invalid_contact_input"),
        )
        .key("k")
        .body(json!({"remark":"bell\u{7}","expectedVersion":"v"})),
        case(
            "GET",
            format!("nobody/contact-mutations/by-idempotency-key?key={long_key}"),
            (400, "invalid_contact_idempotency_key"),
        ),
        case(
            "POST",
            format!("nobody/contacts/{long_name}/refresh"),
            (400, "invalid_request"),
        ),
        case(
            "POST",
            "nobody/avatars/peer/refresh",
            (400, "invalid_request"),
        )
        .body(json!({"roomId":"not-a-room"})),
        case(
            "POST",
            "nobody/avatars/peer/refresh",
            (400, "invalid_avatar_request"),
        )
        .body(json!({"url":"https://example.com"})),
    ];
    check(&app, cases).await;
}

#[tokio::test]
async fn contact_mutations_need_a_valid_idempotency_key_where_one_is_taken() {
    let (_temp, _core, app) = setup();
    let mut cases = Vec::new();
    for account in ["one", "nobody"] {
        for (key, expected) in [
            (None, (400, "idempotency_key_required")),
            (Some(""), (400, "invalid_idempotency_key")),
        ] {
            let with_key = |case: Case| match key {
                Some(key) => case.key(key),
                None => case,
            };
            cases.extend([
                with_key(
                    case("POST", format!("{account}/contact-requests"), expected)
                        .body(json!({"recipientRef":"opaque","message":"hello"})),
                ),
                with_key(
                    case(
                        "POST",
                        format!("{account}/contact-requests/{MISSING_REQUEST}/accept"),
                        expected,
                    )
                    .body(json!({"expectedVersion":"v"})),
                ),
            ]);
        }
        // Editing or removing a contact and deleting a request's history take
        // no key: with or without one, even a malformed one, the request goes
        // on to the account.
        let (signed_out, change) = if account == "one" {
            ((409, "auth_required"), (400, "no_contact_change"))
        } else {
            ((404, "account_not_found"), (400, "no_contact_change"))
        };
        for key in [None, Some("")] {
            let with_key = |case: Case| match key {
                Some(key) => case.key(key),
                None => case,
            };
            cases.extend([
                with_key(case(
                    "DELETE",
                    format!("{account}/contacts/peer"),
                    signed_out,
                )),
                with_key(
                    case("PATCH", format!("{account}/contacts/peer"), change)
                        .body(json!({"expectedVersion":"v"})),
                ),
                with_key(
                    case(
                        "DELETE",
                        format!("{account}/contact-requests/{MISSING_REQUEST}"),
                        signed_out,
                    )
                    .body(json!({"expectedVersion":"v"})),
                ),
            ]);
        }
    }
    check(&app, cases).await;
}

#[tokio::test]
async fn contact_reads_of_ids_that_name_nothing() {
    let (_temp, core, app) = setup();
    attach_profile(&core);
    let cases = vec![
        case("GET", "one/contacts", (200, "")),
        case("GET", "one/contacts/missing_peer", (404, "not_found")),
        // A missing request and a missing avatar are both reported as not cached.
        case(
            "GET",
            format!("one/contact-requests/{MISSING_REQUEST}"),
            (404, "media_not_cached"),
        ),
        // `fr_peer` decodes to bytes that are not UTF-8.
        case(
            "GET",
            "one/contact-requests/fr_peer",
            (400, "invalid_request"),
        ),
        case(
            "GET",
            "one/contact-requests/peer",
            (400, "invalid_contact_request_id"),
        ),
        case("GET", "one/avatars/missing_peer", (404, "media_not_cached")),
        case(
            "GET",
            "one/messages/missing/card-avatar",
            (400, "invalid_request"),
        ),
        case(
            "GET",
            "one/contact-mutations/by-idempotency-key?key=unknown",
            (404, "not_found"),
        ),
    ];
    check(&app, cases).await;
}

#[tokio::test]
async fn contact_operations_of_a_signed_out_account() {
    let (_temp, _core, app) = setup();
    let signed_out = (409, "auth_required");
    let cases = vec![
        case("GET", "one/contacts", (409, "profile_keys_missing")),
        case("GET", "one/contact-requests", (409, "profile_keys_missing")),
        case("POST", "one/contacts/lookup", signed_out).body(json!({"ids":["peer"]})),
        case("POST", "one/search/contacts", signed_out).body(json!({"query":"peer"})),
        case("POST", "one/contacts/peer/refresh", signed_out),
        case("POST", "one/avatars/peer/refresh", signed_out),
        case("POST", "one/contact-sync", signed_out),
        case("GET", "one/avatars/peer", (409, "profile_keys_missing")),
    ];
    check(&app, cases).await;
}

/// Issue a token for account `one` with one scope; return its bearer value.
fn scoped_token(core: &Core, name: &str, scope: &str) -> String {
    let bearer = format!("{:0>32}", name);
    core.store
        .issue_token(
            name,
            &format!("{:x}", Sha256::digest(bearer.as_bytes())),
            &["one".into()],
            &[scope.into()],
            None,
        )
        .unwrap();
    bearer
}

#[tokio::test]
async fn contact_routes_check_the_scope_before_the_key_and_the_account() {
    let (_temp, core, app) = setup();
    let read = scoped_token(&core, "reader", "read");
    let media = scoped_token(&core, "mediaonly", "media");
    let forbidden = (403, "forbidden");
    // Mutations and the by-key lookup need admin, and say so before the missing key.
    let mut cases = vec![
        case("POST", "one/contact-requests", forbidden)
            .body(json!({"recipientRef":"opaque","message":"hello"})),
        case(
            "POST",
            format!("one/contact-requests/{MISSING_REQUEST}/accept"),
            forbidden,
        )
        .body(json!({"expectedVersion":"v"})),
        case(
            "DELETE",
            format!("one/contact-requests/{MISSING_REQUEST}"),
            forbidden,
        )
        .body(json!({"expectedVersion":"v"})),
        case("DELETE", "one/contacts/peer", forbidden),
        case("PATCH", "one/contacts/peer", forbidden)
            .body(json!({"privacy":privacy(),"expectedVersion":"v"})),
        case(
            "GET",
            "one/contact-mutations/by-idempotency-key?key=k",
            forbidden,
        ),
        // Avatars need the media scope.
        case("GET", "one/avatars/peer", forbidden),
        case("GET", "one/messages/m1/card-avatar", forbidden),
        case("POST", "one/avatars/peer/refresh", forbidden),
    ];
    // A token for account `one` is refused on another account before that
    // account is looked up.
    for tail in [
        "contacts",
        "contacts/peer",
        "contact-requests",
        "contact-mutations/by-idempotency-key?key=k",
    ] {
        cases.push(case("GET", format!("nobody/{tail}"), forbidden));
    }
    cases.push(case("POST", "nobody/contacts/peer/refresh", forbidden));
    cases.push(case("POST", "nobody/contact-sync", forbidden));
    check_as(&app, &read, cases).await;
    // Refreshing an avatar needs read as well as media.
    check_as(
        &app,
        &media,
        vec![case("POST", "one/avatars/peer/refresh", forbidden)],
    )
    .await;
}

#[tokio::test]
async fn contact_label_edits_need_admin_a_numeric_id_and_the_account_but_no_key() {
    let (_temp, core, app) = setup();
    let read = scoped_token(&core, "reader", "read");
    let name = json!({"name":"Work"});
    let edits = |account: &str| {
        vec![
            case("POST", format!("{account}/contact-labels"), (0, "")).body(name.clone()),
            case("PATCH", format!("{account}/contact-labels/7"), (0, "")).body(name.clone()),
            case("DELETE", format!("{account}/contact-labels/7"), (0, "")),
        ]
    };
    let expect = |cases: Vec<Case>, expected: (u16, &'static str), key: Option<&'static str>| {
        cases
            .into_iter()
            .map(|mut case| {
                case.expected = expected;
                case.key = key;
                case
            })
            .collect::<Vec<_>>()
    };
    check_as(&app, &read, expect(edits("one"), (403, "forbidden"), None)).await;
    // No key is needed, and a key sent, even one keyed routes refuse, is
    // ignored: every request reaches the account the same way.
    for key in [None, Some("k"), Some("")] {
        check(
            &app,
            expect(edits("nobody"), (404, "account_not_found"), key),
        )
        .await;
        check(&app, expect(edits("one"), (409, "auth_required"), key)).await;
    }
    let bad_id = (400, "contact_label_id_invalid");
    check(
        &app,
        vec![
            case("PATCH", "nobody/contact-labels/seven", bad_id).body(name.clone()),
            case("DELETE", "nobody/contact-labels/4294967296", bad_id),
            case("POST", "nobody/contact-labels", (422, ""))
                .body(json!({"name":"Work","color":"red"})),
            // A name or label list is checked before the account.
            case(
                "POST",
                "nobody/contact-labels",
                (400, "contact_label_name_empty"),
            )
            .body(json!({"name":" "})),
            case(
                "PATCH",
                "nobody/contact-labels/7",
                (400, "contact_label_name_invalid_character"),
            )
            .body(json!({"name":"a,b"})),
            case("PATCH", "nobody/contacts/peer", bad_id)
                .key("k")
                .body(json!({"labelIds":[0],"expectedVersion":"v"})),
        ],
    )
    .await;
}

#[tokio::test]
async fn remark_image_routes_check_scopes_and_the_image_first() {
    let (_temp, _core, app) = setup();
    let send = |method: &str, token: String, body: Vec<u8>| {
        let request = Request::builder()
            .method(method)
            .uri("/v1/accounts/one/contacts/peer/remark-image")
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "image/png")
            .body(Body::from(body))
            .unwrap();
        let app = app.clone();
        async move {
            let response = app.oneshot(request).await.unwrap();
            let status = response.status().as_u16();
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            let code = body["error"]["code"].as_str().unwrap_or_default();
            (status, code.to_owned())
        }
    };
    let token = |scope: &str| {
        let grant = json!({"name": scope, "accounts": ["one"], "scopes": [scope]});
        let request = Request::post("/v1/tokens")
            .header("authorization", format!("Bearer {OWNER}"))
            .header("content-type", "application/json")
            .body(Body::from(grant.to_string()))
            .unwrap();
        let app = app.clone();
        async move {
            let response = app.oneshot(request).await.unwrap();
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            body["token"].as_str().unwrap().to_owned()
        }
    };
    let (read, media) = (token("read").await, token("media").await);
    let forbidden = (403, "forbidden".to_owned());
    assert_eq!(send("GET", read, vec![]).await, forbidden);
    assert_ne!(send("GET", media.clone(), vec![]).await, forbidden);
    assert_eq!(send("PUT", media.clone(), vec![1]).await, forbidden);
    assert_eq!(send("DELETE", media, vec![]).await, forbidden);

    let invalid = (400, "invalid_contact_remark_image".to_owned());
    assert_eq!(send("PUT", OWNER.into(), vec![]).await, invalid);
    let large = vec![0; wechat_core::MAX_PROFILE_IMAGE_INPUT_BYTES + 1];
    let (_, code) = send("PUT", OWNER.into(), large).await;
    assert_eq!(code, "image_size_limit");
}
