//! The call routes reach calls only through `Core::call_service`, the account's
//! one `CallService`. These tests pin each route's responses to the checks that
//! run before a call operation: token, scope, daemon shutdown, origin, an unknown
//! account and an unknown call. They also pass on the code from before the
//! service's other entry points became crate-private.
use super::*;
use crate::router;
use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use std::{net::SocketAddr, sync::atomic::Ordering};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    task::JoinHandle,
};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{client::IntoClientRequest, Message as ClientMessage},
    MaybeTlsStream, WebSocketStream,
};
use tower::ServiceExt;
use wechat_core::Core;
use wechat_store::Store;

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

const OWNER: &str = "synthetic-owner-token-for-call-entry-tests";
/// `calls` scope for account `one`.
const CALLS: &str = "synthetic-calls-grant-for-account-one";
/// `read` scope for account `one`.
const READ: &str = "synthetic-read-grant-for-account-one";
/// `calls` scope for account `two`.
const OTHER: &str = "synthetic-calls-grant-for-account-two";
/// `calls` scope for every account.
const ANY: &str = "synthetic-calls-grant-for-every-account";

/// An expected response: its status and error code, or no code for a body
/// that is not a JSON error (an upgrade, a ticket or an axum rejection).
type Expected = (u16, Option<&'static str>);
const UPGRADED: Expected = (101, None);
const ISSUED: Expected = (200, None);
const UNAUTHORIZED: Expected = (401, Some("unauthorized"));
const FORBIDDEN: Expected = (403, Some("forbidden"));
const ACCOUNT: Expected = (404, Some("account_not_found"));
const INVALID: Expected = (400, Some("invalid_request"));
const STOPPING: Expected = (503, Some("daemon_stopping"));

struct Fixture {
    _temp: tempfile::TempDir,
    core: Arc<Core>,
    routes: axum::Router,
    address: SocketAddr,
    server: JoinHandle<()>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}
impl Fixture {
    /// Accounts `one` and `two` with the production call backend, served on a
    /// local port so WebSocket upgrades reach the handlers.
    async fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&temp.path().join("data")).unwrap());
        store.create_account("one").unwrap();
        store.create_account("two").unwrap();
        for (token, scope, account) in [
            (CALLS, "calls", "one"),
            (READ, "read", "one"),
            (OTHER, "calls", "two"),
            (ANY, "calls", "*"),
        ] {
            store
                .issue_token(
                    "call-entry-fixture",
                    &format!("{:x}", Sha256::digest(token)),
                    &[account.to_owned()],
                    &[scope.to_owned()],
                    None,
                )
                .unwrap();
        }
        let core = Core::new(store, None).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let routes = router(core.clone(), OWNER);
        let served = routes.clone();
        let server = tokio::spawn(async move {
            axum::serve(listener, served).await.unwrap();
        });
        Self {
            _temp: temp,
            core,
            routes,
            address,
            server,
        }
    }
    fn stop(&self) {
        self.core.stopping.store(true, Ordering::Release);
    }
    /// Send one HTTP request; return the status, the headers and the JSON body
    /// (`Null` when the body is not JSON).
    async fn send(
        &self,
        method: &str,
        uri: &str,
        token: Option<&str>,
        body: Option<&str>,
    ) -> (StatusCode, HeaderMap, Value) {
        let mut request = Request::builder().method(method).uri(uri);
        if let Some(token) = token {
            request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        if body.is_some() {
            request = request.header(header::CONTENT_TYPE, "application/json");
        }
        let body = body.map_or_else(Body::empty, |v| Body::from(v.to_owned()));
        let response = self
            .routes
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
    /// Send a WebSocket upgrade request as raw HTTP/1.1 with these extra
    /// headers; return the status and the JSON body (`Null` for none).
    async fn upgrade(&self, path: &str, headers: &[(&str, String)]) -> (u16, Value) {
        let mut stream = TcpStream::connect(self.address).await.unwrap();
        let mut request = format!(
            "GET {path} HTTP/1.1\r\nHost: {}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
             Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n",
            self.address
        );
        for (name, value) in headers {
            request.push_str(&format!("{name}: {value}\r\n"));
        }
        request.push_str("\r\n");
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut received = Vec::new();
        let end = loop {
            if let Some(end) = received.windows(4).position(|w| w == b"\r\n\r\n") {
                break end + 4;
            }
            read_more(&mut stream, &mut received).await;
        };
        let head = String::from_utf8_lossy(&received[..end]).into_owned();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        let length = head
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().unwrap())
            })
            .unwrap_or(0);
        while received.len() < end + length {
            read_more(&mut stream, &mut received).await;
        }
        let body = serde_json::from_slice(&received[end..end + length]).unwrap_or(Value::Null);
        (status, body)
    }
    async fn socket(&self, path: &str) -> Socket {
        let mut request = format!("ws://{}{path}", self.address)
            .into_client_request()
            .unwrap();
        request.headers_mut().insert(
            header::AUTHORIZATION,
            format!("Bearer {OWNER}").parse().unwrap(),
        );
        connect_async(request).await.unwrap().0
    }
}

/// Append what the stream has next, failing if it closes first.
async fn read_more(stream: &mut TcpStream, received: &mut Vec<u8>) {
    let mut chunk = [0u8; 1024];
    let n = timeout(Duration::from_secs(3), stream.read(&mut chunk))
        .await
        .unwrap()
        .unwrap();
    assert!(n > 0, "connection closed before the response ended");
    received.extend_from_slice(&chunk[..n]);
}

fn check(label: &str, status: u16, body: &Value, expected: Expected) {
    assert_eq!(status, expected.0, "{label}: {body}");
    match expected.1 {
        Some(code) => assert_eq!(body, &json!({"error":{"code":code}}), "{label}"),
        None if status != 200 => assert_eq!(body, &Value::Null, "{label}"),
        None => {}
    }
}

async fn send_json(socket: &mut Socket, body: Value) {
    socket
        .send(ClientMessage::Text(body.to_string().into()))
        .await
        .unwrap();
}

async fn next_json(socket: &mut Socket) -> Value {
    loop {
        let message = timeout(Duration::from_secs(3), socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        match message {
            ClientMessage::Text(text) => return serde_json::from_str(&text).unwrap(),
            ClientMessage::Ping(_) | ClientMessage::Pong(_) => {}
            other => panic!("unexpected socket message {other:?}"),
        }
    }
}

#[tokio::test]
async fn current_checks_token_scope_shutdown_then_account() {
    let f = Fixture::new().await;
    let cases: [(&str, Option<&str>, Expected); 9] = [
        ("one", None, UNAUTHORIZED),
        ("one", Some("wrong"), UNAUTHORIZED),
        ("one", Some(READ), FORBIDDEN),
        ("one", Some(OTHER), FORBIDDEN),
        ("ghost", Some(READ), FORBIDDEN),
        ("ghost", Some(OWNER), ACCOUNT),
        ("ghost", Some(ANY), ACCOUNT),
        ("one", Some(CALLS), ISSUED),
        ("one", Some(OWNER), ISSUED),
    ];
    for (account, token, expected) in cases {
        let uri = format!("/v1/accounts/{account}/calls/current");
        let (status, headers, body) = f.send("GET", &uri, token, None).await;
        check(
            &format!("{account} {token:?}"),
            status.as_u16(),
            &body,
            expected,
        );
        if status == StatusCode::OK {
            assert_eq!(headers.get(header::CACHE_CONTROL).unwrap(), "no-store");
            assert_eq!(
                body["availability"],
                json!({"busy":false,"ownedByThisClient":false})
            );
            assert_eq!(body["currentOffer"], Value::Null);
            assert_eq!(body["currentCall"], Value::Null);
        }
    }
    f.stop();
    for (account, token, expected) in [
        ("one", Some(READ), FORBIDDEN),
        ("ghost", Some(OWNER), STOPPING),
        ("one", Some(OWNER), STOPPING),
    ] {
        let uri = format!("/v1/accounts/{account}/calls/current");
        let (status, _, body) = f.send("GET", &uri, token, None).await;
        check(
            &format!("stopping {account}"),
            status.as_u16(),
            &body,
            expected,
        );
    }
}

#[tokio::test]
async fn tickets_check_the_body_then_scope_account_and_ticket_rules() {
    let f = Fixture::new().await;
    let control = r#"{"socket":"control"}"#;
    let unknown_call = r#"{"socket":"media","callId":"unknown-call"}"#;
    let cases: [(&str, Option<&str>, Option<&str>, Expected); 14] = [
        ("one", None, Some(control), UNAUTHORIZED),
        (
            "one",
            Some(READ),
            Some(r#"{"socket":"bogus"}"#),
            (422, None),
        ),
        (
            "ghost",
            Some(OWNER),
            Some(r#"{"socket":"bogus"}"#),
            (422, None),
        ),
        ("ghost", Some(OWNER), Some("{"), (400, None)),
        ("ghost", Some(OWNER), None, (415, None)),
        ("one", Some(READ), Some(control), FORBIDDEN),
        ("one", Some(OTHER), Some(control), FORBIDDEN),
        ("ghost", Some(OWNER), Some(control), ACCOUNT),
        (
            "ghost",
            Some(OWNER),
            Some(r#"{"socket":"control","callId":"call"}"#),
            ACCOUNT,
        ),
        (
            "one",
            Some(OWNER),
            Some(r#"{"socket":"control","callId":"call"}"#),
            INVALID,
        ),
        ("one", Some(OWNER), Some(r#"{"socket":"media"}"#), INVALID),
        (
            "one",
            Some(OWNER),
            Some(r#"{"socket":"media","callId":"bad id"}"#),
            INVALID,
        ),
        ("one", Some(CALLS), Some(control), ISSUED),
        ("one", Some(OWNER), Some(unknown_call), ISSUED),
    ];
    for (account, token, body, expected) in cases {
        let uri = format!("/v1/accounts/{account}/calls/tickets");
        let (status, headers, value) = f.send("POST", &uri, token, body).await;
        let label = format!("{account} {token:?} {body:?}");
        check(&label, status.as_u16(), &value, expected);
        if status == StatusCode::OK {
            assert_eq!(headers.get(header::CACHE_CONTROL).unwrap(), "no-store");
            let request: Value = serde_json::from_str(body.unwrap()).unwrap();
            assert_eq!(value["socket"], request["socket"], "{label}");
            assert_eq!(value.get("callId"), request.get("callId"), "{label}");
            assert_eq!(value["expiresInSeconds"], 20, "{label}");
            let ticket = value["ticket"].as_str().unwrap();
            assert!(ticket.len() == 64 && ticket.bytes().all(|b| b.is_ascii_hexdigit()));
        }
    }
    f.stop();
    for (account, token, expected) in [
        ("one", READ, FORBIDDEN),
        ("ghost", OWNER, STOPPING),
        ("one", OWNER, STOPPING),
    ] {
        let uri = format!("/v1/accounts/{account}/calls/tickets");
        let (status, _, body) = f.send("POST", &uri, Some(token), Some(control)).await;
        check(
            &format!("stopping {account}"),
            status.as_u16(),
            &body,
            expected,
        );
    }
}

#[tokio::test]
async fn sockets_check_token_scope_shutdown_origin_then_account() {
    let f = Fixture::new().await;
    let bearer = |token: &str| ("Authorization", format!("Bearer {token}"));
    let elsewhere = ("Origin", "https://elsewhere.example".to_owned());
    let same = ("Origin", format!("http://{}", f.address));
    let cases = [
        ("one", vec![], None, UNAUTHORIZED),
        ("one", vec![bearer("wrong")], None, UNAUTHORIZED),
        ("one", vec![], Some("0".repeat(64)), UNAUTHORIZED),
        ("one", vec![bearer(READ)], None, FORBIDDEN),
        ("one", vec![bearer(OTHER)], None, FORBIDDEN),
        ("ghost", vec![bearer(READ)], None, FORBIDDEN),
        (
            "ghost",
            vec![bearer(OWNER), elsewhere.clone()],
            None,
            FORBIDDEN,
        ),
        (
            "one",
            vec![bearer(OWNER), elsewhere.clone()],
            None,
            FORBIDDEN,
        ),
        ("ghost", vec![bearer(OWNER)], None, ACCOUNT),
        ("ghost", vec![bearer(ANY), same.clone()], None, ACCOUNT),
        ("one", vec![bearer(CALLS)], None, UPGRADED),
        ("one", vec![bearer(OWNER), same.clone()], None, UPGRADED),
    ];
    for tail in ["calls/socket", "calls/unknown-call/media"] {
        for (account, headers, ticket, expected) in &cases {
            let query = ticket.as_ref().map(|t| format!("?ticket={t}"));
            let path = format!("/v1/accounts/{account}/{tail}{}", query.unwrap_or_default());
            let (status, body) = f.upgrade(&path, headers).await;
            check(&format!("{path} {headers:?}"), status, &body, *expected);
        }
    }
    f.stop();
    for tail in ["calls/socket", "calls/unknown-call/media"] {
        for (account, headers, expected) in [
            ("one", vec![bearer(READ)], FORBIDDEN),
            ("ghost", vec![bearer(OWNER)], STOPPING),
            ("one", vec![bearer(OWNER), elsewhere.clone()], STOPPING),
        ] {
            let path = format!("/v1/accounts/{account}/{tail}");
            let (status, body) = f.upgrade(&path, &headers).await;
            check(&format!("stopping {path}"), status, &body, expected);
        }
    }
}

#[tokio::test]
async fn media_attach_to_an_unknown_call_or_client_reports_a_call_error() {
    let f = Fixture::new().await;
    let hello = json!({"type":"call.hello","supportedProtocolVersions":[CALL_PROTOCOL_VERSION]});
    let mut controls = Vec::new();
    let mut clients = Vec::new();
    for account in ["one", "two"] {
        let mut control = f
            .socket(&format!("/v1/accounts/{account}/calls/socket"))
            .await;
        send_json(&mut control, hello.clone()).await;
        let event = next_json(&mut control).await;
        assert_eq!(event["type"], "hello");
        clients.push(event["clientId"].as_str().unwrap().to_owned());
        controls.push(control);
    }
    for (client, code) in [
        ("no-such-client", "forbidden"),
        (clients[1].as_str(), "forbidden"),
        (clients[0].as_str(), "stale"),
    ] {
        let mut media = f.socket("/v1/accounts/one/calls/unknown-call/media").await;
        send_json(
            &mut media,
            json!({
                "type":"media.attach",
                "supportedProtocolVersions":[CALL_PROTOCOL_VERSION],
                "clientId":client,
                "ownerToken":"0".repeat(64),
            }),
        )
        .await;
        assert_eq!(
            next_json(&mut media).await,
            json!({"type":"call.error","code":code}),
            "{client}"
        );
    }
}
