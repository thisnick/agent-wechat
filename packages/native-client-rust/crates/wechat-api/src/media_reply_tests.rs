//! HTTP API tests for quoted photo, video, voice, media-batch and sticker sends:
//! scope checks (`send` + `read` when `quote` is set) and `unsupported_quote_send_kind`
//! refusals on file and other non-quotable send kinds.
use super::*;
use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt;
use sha2::{Digest, Sha256};
use tower::ServiceExt;

const OWNER: &str = "0123456789abcdef0123456789abcdef";

fn setup() -> (tempfile::TempDir, Arc<Core>, Router) {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(wechat_store::Store::open(&temp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store, None).unwrap();
    let app = crate::router(core.clone(), OWNER);
    (temp, core, app)
}

fn issue(core: &Core, secret: &str, scopes: &[&str]) {
    let scopes: Vec<String> = scopes.iter().map(|s| (*s).into()).collect();
    core.store
        .issue_token(
            secret,
            &format!("{:x}", Sha256::digest(secret.as_bytes())),
            &["one".into()],
            &scopes,
            None,
        )
        .unwrap();
}

async fn post_send(app: &Router, token: &str, key: &str, body: &Value) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/accounts/one/sends")
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .header("idempotency-key", key)
                .body(Body::from(serde_json::to_vec(body).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, json)
}

#[tokio::test]
async fn quoted_media_batch_and_sticker_sends_require_read_and_send_scopes() {
    let (_temp, core, app) = setup();
    let read = "11111111111111111111111111111111";
    let send = "22222222222222222222222222222222";
    let both = "33333333333333333333333333333333";
    issue(&core, read, &["read"]);
    issue(&core, send, &["send"]);
    issue(&core, both, &["read", "send"]);

    let msg_id = wechat_core::message_id(&wechat_profile::SourceMessageId {
        database: "message/message_0.db".into(),
        table: "Msg_synthetic".into(),
        local_id: "1".into(),
    })
    .unwrap();
    let quote = json!({"messageId": msg_id, "serverId": "18446744073709551615"});

    let cases = [
        (
            "image",
            json!({
                "kind": "image",
                "threadId": "peer",
                "sourceId": "src_1",
                "standardSourceId": null,
                "thumbnailSourceId": null,
                "playSeconds": null,
                "durationMs": null,
                "quote": quote,
            }),
            json!({
                "kind": "image",
                "threadId": "peer",
                "sourceId": "src_1",
                "standardSourceId": null,
                "thumbnailSourceId": null,
                "playSeconds": null,
                "durationMs": null,
            }),
        ),
        (
            "video",
            json!({
                "kind": "video",
                "threadId": "peer",
                "sourceId": "src_1",
                "standardSourceId": null,
                "thumbnailSourceId": null,
                "playSeconds": null,
                "durationMs": null,
                "quote": quote,
            }),
            json!({
                "kind": "video",
                "threadId": "peer",
                "sourceId": "src_1",
                "standardSourceId": null,
                "thumbnailSourceId": null,
                "playSeconds": null,
                "durationMs": null,
            }),
        ),
        (
            "voice",
            json!({
                "kind": "voice",
                "threadId": "peer",
                "sourceId": "src_1",
                "standardSourceId": null,
                "thumbnailSourceId": null,
                "playSeconds": null,
                "durationMs": null,
                "quote": quote,
            }),
            json!({
                "kind": "voice",
                "threadId": "peer",
                "sourceId": "src_1",
                "standardSourceId": null,
                "thumbnailSourceId": null,
                "playSeconds": null,
                "durationMs": null,
            }),
        ),
        (
            "media_batch",
            json!({
                "kind": "media_batch",
                "threadId": "peer",
                "items": [
                    {"kind": "image", "sourceId": "src_1"},
                    {"kind": "video", "sourceId": "src_2"},
                ],
                "quote": quote,
            }),
            json!({
                "kind": "media_batch",
                "threadId": "peer",
                "items": [
                    {"kind": "image", "sourceId": "src_1"},
                    {"kind": "video", "sourceId": "src_2"},
                ],
            }),
        ),
        (
            "sticker",
            json!({
                "kind": "sticker",
                "threadId": "peer",
                "source": {"kind": "saved", "stickerId": "0123456789abcdef0123456789abcdef"},
                "quote": quote,
            }),
            json!({
                "kind": "sticker",
                "threadId": "peer",
                "source": {"kind": "saved", "stickerId": "0123456789abcdef0123456789abcdef"},
            }),
        ),
    ];

    for (label, quoted_body, unquoted_body) in cases {
        // Quoted send requires both `read` and `send`.
        for token in [read, send] {
            let (status, _) =
                post_send(&app, token, &format!("q-{label}-forbid"), &quoted_body).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{label}");
        }
        // With both scopes, the request passes schema + scope checks and reaches core (`auth_required`).
        let (status, body) = post_send(&app, both, &format!("q-{label}-both"), &quoted_body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{label}: {body}");
        assert_eq!(body["error"]["code"], "auth_required", "{label}");

        // Without `quote`, a `send`-only token still reaches core without needing `read`.
        let (status, body) =
            post_send(&app, send, &format!("u-{label}-send"), &unquoted_body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{label}: {body}");
        assert_eq!(body["error"]["code"], "auth_required", "{label}");
    }
}

#[tokio::test]
async fn quote_on_unsupported_send_kinds_returns_declared_error_code() {
    let (_temp, core, app) = setup();
    let both = "44444444444444444444444444444444";
    issue(&core, both, &["read", "send"]);

    let msg_id = wechat_core::message_id(&wechat_profile::SourceMessageId {
        database: "message/message_0.db".into(),
        table: "Msg_synthetic".into(),
        local_id: "1".into(),
    })
    .unwrap();
    let quote = json!({"messageId": msg_id, "serverId": "18446744073709551615"});

    for kind in [
        "file",
        "share",
        "music",
        "contact_card",
        "location",
        "group_note",
        "pat",
    ] {
        let body = json!({
            "kind": kind,
            "threadId": "peer",
            "sourceId": "src_1",
            "quote": quote,
        });
        let (status, reply) = post_send(&app, both, &format!("unsupported-{kind}"), &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{kind}: {reply}");
        assert_eq!(
            reply["error"]["code"],
            codes::UNSUPPORTED_QUOTE_SEND_KIND.as_str(),
            "{kind}: {reply}"
        );
    }
}

#[tokio::test]
async fn a_location_send_needs_send_scope_and_a_valid_pin() {
    let (_temp, core, app) = setup();
    let (read, send) = (
        "77777777777777777777777777777777",
        "88888888888888888888888888888888",
    );
    issue(&core, read, &["read"]);
    issue(&core, send, &["send"]);
    let pin = |latitude: f64, name: &str| json!({"kind":"location","threadId":"peer","latitude":latitude,"longitude":2.0,"name":name});
    let (status, _) = post_send(&app, read, "scope", &pin(1.0, "Pier")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let mut extra = pin(1.0, "Pier");
    extra["poiId"] = json!("p");
    let mut nowhere = pin(1.0, "Pier");
    nowhere["threadId"] = json!("");
    for (body, code) in [
        (nowhere, "invalid_location_request"),
        (pin(91.0, "Pier"), "invalid_location_request"),
        (pin(1.0, " "), "invalid_location_request"),
        (
            json!({"kind":"location","threadId":"peer","name":"Pier"}),
            "invalid_request",
        ),
        (extra, "invalid_request"),
    ] {
        let (status, reply) = post_send(&app, send, "bad", &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {reply}");
        assert_eq!(reply["error"]["code"], code, "{body}: {reply}");
    }
}

#[tokio::test]
async fn malformed_or_unknown_kind_and_null_quote_follow_schema_errors() {
    let (_temp, core, app) = setup();
    let send = "55555555555555555555555555555555";
    let both = "66666666666666666666666666666666";
    issue(&core, send, &["send"]);
    issue(&core, both, &["read", "send"]);

    let msg_id = wechat_core::message_id(&wechat_profile::SourceMessageId {
        database: "message/message_0.db".into(),
        table: "Msg_synthetic".into(),
        local_id: "1".into(),
    })
    .unwrap();
    let quote = json!({"messageId": msg_id, "serverId": "18446744073709551615"});

    // Non-string and unrecognized `kind` values fail schema validation as `invalid_request`,
    // never `unsupported_quote_send_kind`.
    for (label, body) in [
        (
            "null-kind",
            json!({"kind": null, "threadId": "peer", "text": "hi", "quote": quote}),
        ),
        (
            "numeric-kind",
            json!({"kind": 123, "threadId": "peer", "quote": quote}),
        ),
        (
            "unknown-kind",
            json!({"kind": "bogus", "threadId": "peer", "quote": quote}),
        ),
    ] {
        let (status, reply) = post_send(&app, both, &format!("bad-{label}"), &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{label}: {reply}");
        assert_eq!(
            reply["error"]["code"], "invalid_request",
            "{label}: {reply}"
        );
    }

    // Explicit `"quote": null` on media kinds keeps `send`-only tokens working without
    // triggering `read` scope checks or `unsupported_quote_send_kind`.
    for kind in ["image", "file", "voice"] {
        let body = json!({
            "kind": kind,
            "threadId": "peer",
            "sourceId": "src_1",
            "standardSourceId": null,
            "thumbnailSourceId": null,
            "playSeconds": null,
            "durationMs": null,
            "quote": null,
        });
        let (status, reply) = post_send(&app, send, &format!("null-quote-{kind}"), &body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{kind}: {reply}");
        assert_eq!(reply["error"]["code"], "auth_required", "{kind}: {reply}");
    }

    // Strict send structs (`share`, `pat`) reject unknown `"quote": null` as `invalid_request`,
    // not `unsupported_quote_send_kind`.
    for (label, body) in [
        (
            "share",
            json!({
                "kind": "share",
                "threadId": "peer",
                "title": "t",
                "url": "https://example.invalid",
                "quote": null,
            }),
        ),
        (
            "pat",
            json!({
                "kind": "pat",
                "threadId": "peer",
                "target": "peer",
                "quote": null,
            }),
        ),
    ] {
        let (status, reply) = post_send(&app, both, &format!("null-quote-{label}"), &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{label}: {reply}");
        assert_eq!(
            reply["error"]["code"], "invalid_request",
            "{label}: {reply}"
        );
    }
}

#[tokio::test]
async fn quote_reference_shapes_enforce_scopes_validation_and_rejection_across_send_routes() {
    let (_temp, core, app) = setup();
    let read = "77777777777777777777777777777777";
    let send = "88888888888888888888888888888888";
    let both = "99999999999999999999999999999999";
    issue(&core, read, &["read"]);
    issue(&core, send, &["send"]);
    issue(&core, both, &["read", "send"]);

    let msg_id = wechat_core::message_id(&wechat_profile::SourceMessageId {
        database: "message/message_0.db".into(),
        table: "Msg_synthetic".into(),
        local_id: "1".into(),
    })
    .unwrap();

    let shapes = [
        (
            "both",
            json!({"messageId": msg_id, "serverId": "18446744073709551615"}),
        ),
        ("message-id-only", json!({"messageId": msg_id})),
        (
            "server-id-only",
            json!({"serverId": "18446744073709551615"}),
        ),
    ];

    for (shape_name, quote) in &shapes {
        let send_bodies = [
            (
                "text",
                json!({"kind": "text", "threadId": "peer", "text": "Reply", "quote": quote}),
            ),
            (
                "image",
                json!({
                    "kind": "image",
                    "threadId": "peer",
                    "sourceId": "src_1",
                    "standardSourceId": null,
                    "thumbnailSourceId": null,
                    "playSeconds": null,
                    "durationMs": null,
                    "quote": quote,
                }),
            ),
            (
                "video",
                json!({
                    "kind": "video",
                    "threadId": "peer",
                    "sourceId": "src_1",
                    "standardSourceId": null,
                    "thumbnailSourceId": null,
                    "playSeconds": null,
                    "durationMs": null,
                    "quote": quote,
                }),
            ),
            (
                "voice",
                json!({
                    "kind": "voice",
                    "threadId": "peer",
                    "sourceId": "src_1",
                    "standardSourceId": null,
                    "thumbnailSourceId": null,
                    "playSeconds": null,
                    "durationMs": null,
                    "quote": quote,
                }),
            ),
            (
                "media_batch",
                json!({
                    "kind": "media_batch",
                    "threadId": "peer",
                    "items": [
                        {"kind": "image", "sourceId": "src_1"},
                        {"kind": "video", "sourceId": "src_2"},
                    ],
                    "quote": quote,
                }),
            ),
            (
                "sticker",
                json!({
                    "kind": "sticker",
                    "threadId": "peer",
                    "source": {"kind": "saved", "stickerId": "0123456789abcdef0123456789abcdef"},
                    "quote": quote,
                }),
            ),
        ];
        for (kind, body) in send_bodies {
            for token in [read, send] {
                let (status, _) =
                    post_send(&app, token, &format!("{shape_name}-{kind}-forbid"), &body).await;
                assert_eq!(status, StatusCode::FORBIDDEN, "{shape_name}/{kind}");
            }
            let (status, reply) =
                post_send(&app, both, &format!("{shape_name}-{kind}-ok"), &body).await;
            assert_eq!(status, StatusCode::CONFLICT, "{shape_name}/{kind}: {reply}");
            assert_eq!(
                reply["error"]["code"], "auth_required",
                "{shape_name}/{kind}"
            );
        }

        // Unsupported kinds still return unsupported_quote_send_kind for single-ID shapes too.
        let file_body =
            json!({"kind": "file", "threadId": "peer", "sourceId": "src_1", "quote": quote});
        let (status, reply) =
            post_send(&app, both, &format!("{shape_name}-file"), &file_body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{shape_name}: {reply}");
        assert_eq!(
            reply["error"]["code"],
            codes::UNSUPPORTED_QUOTE_SEND_KIND.as_str(),
            "{shape_name}: {reply}"
        );
    }
}

#[tokio::test]
async fn invalid_and_malformed_quote_references_return_expected_errors() {
    let (_temp, core, app) = setup();
    let both = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    issue(&core, both, &["read", "send"]);

    let msg_id = wechat_core::message_id(&wechat_profile::SourceMessageId {
        database: "message/message_0.db".into(),
        table: "Msg_synthetic".into(),
        local_id: "1".into(),
    })
    .unwrap();

    // Invalid quote references fail with `invalid_quote_reference` on text and sticker.
    for (idx, invalid_quote) in [
        json!({}),
        json!({"messageId": ""}),
        json!({"serverId": ""}),
        json!({"serverId": "0"}),
        json!({"messageId": "not-a-source-id"}),
        json!({"messageId": "", "serverId": "42"}),
        json!({"messageId": msg_id, "serverId": ""}),
    ]
    .into_iter()
    .enumerate()
    {
        for (kind, body) in [
            (
                "text",
                json!({"kind": "text", "threadId": "peer", "text": "Reply", "quote": invalid_quote}),
            ),
            (
                "media_batch",
                json!({
                    "kind": "media_batch",
                    "threadId": "peer",
                    "items": [
                        {"kind": "image", "sourceId": "src_1"},
                        {"kind": "video", "sourceId": "src_2"},
                    ],
                    "quote": invalid_quote,
                }),
            ),
            (
                "sticker",
                json!({
                    "kind": "sticker",
                    "threadId": "peer",
                    "source": {"kind": "saved", "stickerId": "0123456789abcdef0123456789abcdef"},
                    "quote": invalid_quote,
                }),
            ),
        ] {
            let (status, reply) =
                post_send(&app, both, &format!("invalid-quote-{kind}-{idx}"), &body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{kind}/{idx}: {reply}");
            assert_eq!(
                reply["error"]["code"],
                codes::INVALID_QUOTE_REFERENCE.as_str(),
                "{kind}/{idx}: {reply}"
            );
        }
    }

    // Unknown fields and wrong JSON types fail deserialization as `invalid_request`.
    for (idx, malformed) in [
        json!({"serverId": 42}),
        json!({"messageId": 42}),
        json!({"serverId": "42", "content": "untrusted"}),
    ]
    .into_iter()
    .enumerate()
    {
        let body = json!({"kind": "text", "threadId": "peer", "text": "Reply", "quote": malformed});
        let (status, reply) = post_send(&app, both, &format!("malformed-{idx}"), &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{idx}: {reply}");
        assert_eq!(reply["error"]["code"], "invalid_request", "{idx}: {reply}");
    }
}
