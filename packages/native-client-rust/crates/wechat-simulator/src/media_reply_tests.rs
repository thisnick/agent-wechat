//! End-to-end simulator + hub tests for media reply sending, delivery, readback, and recall.
use crate::{
    contract::{Control, MediaGroupSeedItem},
    test_hub::{TestHub, HUB_TOKEN, SETTLE_TIMEOUT},
};
use serde_json::{json, Value};
use std::{
    io::Cursor,
    time::{Duration, Instant},
};
use wechat_api::contracts::{NativeMessage, NativePage, NativePageItem};
use wechat_core::MediaJob;

const MSG_TYPE_TEXT: i32 = 1;
const MSG_TYPE_IMAGE: i32 = 3;
const MSG_TYPE_VOICE: i32 = 34;
const MSG_TYPE_VIDEO: i32 = 43;
const MSG_TYPE_STICKER: i32 = 47;

fn synthetic_pcm16k_wav(duration_ms: usize) -> Vec<u8> {
    let samples = (16_000 * duration_ms) / 1000;
    let pcm: Vec<i16> = (0..samples)
        .map(|n| ((n as f32 * 440.0 * std::f32::consts::TAU / 16_000.0).sin() * 1800.0) as i16)
        .collect();
    wechat_protocol::silk::wav(&pcm).unwrap()
}

fn image_fixture(format: image::ImageFormat) -> Vec<u8> {
    let image = image::RgbImage::from_fn(32, 24, |x, y| {
        image::Rgb([(x * 7) as u8, (y * 9) as u8, 120])
    });
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, format).unwrap();
    out.into_inner()
}

async fn upload_source(hub: &TestHub, name: &str, mime: &str, bytes: &[u8]) -> String {
    let boundary = "----agentwechat-sim-media-reply-boundary";
    let mut body = Vec::with_capacity(bytes.len() + 256);
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!("Content-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\n")
            .as_bytes(),
    );
    body.extend_from_slice(format!("Content-Type: {mime}\r\n\r\n").as_bytes());
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let uploaded: Value = hub
        .client
        .post(format!("{}/uploads", hub.base))
        .bearer_auth(HUB_TOKEN)
        .header(
            reqwest::header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(body)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    uploaded["id"].as_str().unwrap().to_owned()
}

async fn wait_job_accepted(hub: &TestHub, job_id: &str, expected_messages: usize) -> MediaJob {
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let job: MediaJob = hub
            .client
            .get(format!("{}/media-jobs/{job_id}", hub.base))
            .bearer_auth(HUB_TOKEN)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let ready = job.state == "accepted"
            && job.result["messageIds"].as_array().is_some_and(|ids| {
                ids.len() >= expected_messages && ids.iter().all(|v| v.is_string())
            });
        if ready {
            return job;
        }
        assert!(
            !matches!(
                job.state.as_str(),
                "failed" | "cancelled" | "needs_review" | "partial" | "unsupported"
            ),
            "media job {job_id} ended unexpectedly: {job:?}"
        );
        assert!(
            Instant::now() < deadline,
            "media job {job_id} did not settle: {job:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn wait_messages<F>(hub: &TestHub, peer: &str, check: F) -> Vec<NativeMessage>
where
    F: Fn(&[NativeMessage]) -> bool,
{
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let page: NativePage<NativeMessage> = hub
            .client
            .get(format!("{}/threads/{peer}/messages?limit=50", hub.base))
            .bearer_auth(HUB_TOKEN)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let items: Vec<NativeMessage> = page
            .items
            .into_iter()
            .filter_map(|item| match item {
                NativePageItem::Resource(message) => Some(message),
                NativePageItem::Tombstone(_) => None,
            })
            .collect();
        if check(&items) {
            return items;
        }
        assert!(
            Instant::now() < deadline,
            "messages in {peer} did not satisfy predicate; got {} items",
            items.len()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn get_message(hub: &TestHub, id: &str) -> NativeMessage {
    hub.client
        .get(format!("{}/messages/{id}", hub.base))
        .bearer_auth(HUB_TOKEN)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap()
}

async fn post_media_send(hub: &TestHub, key: &str, body: &Value) -> MediaJob {
    hub.client
        .post(format!("{}/sends", hub.base))
        .bearer_auth(HUB_TOKEN)
        .header("Idempotency-Key", key)
        .json(body)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn simulator_accepts_quoted_image_and_batch_sends_and_returns_quote_on_readback() {
    let hub = TestHub::start("sim-media-reply-send-", "personal").await;

    let caps: Value = hub
        .client
        .get(format!("{}/capabilities", hub.base))
        .bearer_auth(HUB_TOKEN)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(caps["quotedMediaSend"], true);
    assert_eq!(caps["quotedMediaSendScopes"], json!(["read", "send"]));

    hub.engine
        .control(Control::Inbound {
            account: "personal".into(),
            peer: "sim_mei".into(),
            body: "Original text for media replies".into(),
            self_sent: false,
            notify: true,
            sender: None,
            reply_to: None,
            partial: None,
        })
        .unwrap();
    let messages = wait_messages(&hub, "sim_mei", |items| {
        items
            .iter()
            .any(|m| m.body.as_deref() == Some("Original text for media replies"))
    })
    .await;
    let target = messages
        .iter()
        .find(|m| m.body.as_deref() == Some("Original text for media replies"))
        .unwrap();
    let target_server_id = target.server_id.clone().unwrap();
    let quote = json!({"messageId": target.id, "serverId": target_server_id});

    // 1. Single image reply via POST /sends.
    let png = image_fixture(image::ImageFormat::Png);
    let src_single = upload_source(&hub, "reply.png", "image/png", &png).await;
    let image_job = post_media_send(
        &hub,
        "sim-img-reply-1",
        &json!({
            "kind": "image",
            "threadId": "sim_mei",
            "sourceId": src_single,
            "standardSourceId": null,
            "thumbnailSourceId": null,
            "playSeconds": null,
            "durationMs": null,
            "quote": quote,
        }),
    )
    .await;
    let accepted = wait_job_accepted(&hub, &image_job.id, 1).await;
    let image_msg = get_message(&hub, accepted.result["messageIds"][0].as_str().unwrap()).await;
    assert_eq!(image_msg.message_type, MSG_TYPE_IMAGE);
    let image_quote = image_msg
        .quote
        .expect("sent image reply should carry quote");
    assert_eq!(image_quote.server_id, target_server_id);
    assert_eq!(image_quote.message_type, MSG_TYPE_TEXT);
    assert_eq!(image_quote.state.as_deref(), Some("missing"));
    assert_eq!(image_quote.sender_id.as_deref(), Some("sim_mei"));
    assert_eq!(image_quote.direction.as_deref(), Some("incoming"));

    // 2. Single video reply via POST /sends.
    let mp4 = include_bytes!("../fixtures/sample.mp4");
    let thumb = image_fixture(image::ImageFormat::Jpeg);
    let src_vid = upload_source(&hub, "reply.mp4", "video/mp4", mp4).await;
    let src_thumb = upload_source(&hub, "thumb.jpg", "image/jpeg", &thumb).await;
    let video_job = post_media_send(
        &hub,
        "sim-vid-reply-1",
        &json!({
            "kind": "video",
            "threadId": "sim_mei",
            "sourceId": src_vid,
            "standardSourceId": null,
            "thumbnailSourceId": src_thumb,
            "playSeconds": 1,
            "durationMs": null,
            "quote": quote,
        }),
    )
    .await;
    let accepted_video = wait_job_accepted(&hub, &video_job.id, 1).await;
    let video_msg = get_message(
        &hub,
        accepted_video.result["messageIds"][0].as_str().unwrap(),
    )
    .await;
    assert_eq!(video_msg.message_type, MSG_TYPE_VIDEO);
    let video_quote = video_msg
        .quote
        .expect("sent video reply should carry quote");
    assert_eq!(video_quote.server_id, target_server_id);
    assert_eq!(video_quote.state.as_deref(), Some("missing"));

    // 3. Media batch reply (`asSet: true`): only the first item carries `quote`.
    let src_a = upload_source(&hub, "batch-1.png", "image/png", &png).await;
    let src_b = upload_source(&hub, "batch-2.png", "image/png", &png).await;
    let src_c = upload_source(&hub, "batch-3.png", "image/png", &png).await;
    let batch_job = post_media_send(
        &hub,
        "sim-batch-reply-1",
        &json!({
            "kind": "media_batch",
            "threadId": "sim_mei",
            "asSet": true,
            "quote": quote,
            "items": [
                {"kind": "image", "sourceId": src_a},
                {"kind": "image", "sourceId": src_b},
                {"kind": "image", "sourceId": src_c},
            ],
        }),
    )
    .await;
    let accepted_batch = wait_job_accepted(&hub, &batch_job.id, 3).await;
    let ids: Vec<&str> = accepted_batch.result["messageIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(ids.len(), 3);
    let first_batch = get_message(&hub, ids[0]).await;
    let second_batch = get_message(&hub, ids[1]).await;
    let third_batch = get_message(&hub, ids[2]).await;
    let first_quote = first_batch
        .quote
        .expect("first media_batch item should carry quote");
    assert_eq!(first_quote.server_id, target_server_id);
    assert_eq!(first_quote.state.as_deref(), Some("missing"));
    assert!(second_batch.quote.is_none());
    assert!(third_batch.quote.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn simulator_receive_media_delivers_incoming_outgoing_and_recalled_media_replies() {
    let hub = TestHub::start("sim-media-reply-recv-", "personal").await;

    hub.engine
        .control(Control::Inbound {
            account: "personal".into(),
            peer: "sim_mei".into(),
            body: "Quoted original".into(),
            self_sent: false,
            notify: true,
            sender: None,
            reply_to: None,
            partial: None,
        })
        .unwrap();
    let initial = wait_messages(&hub, "sim_mei", |items| {
        items
            .iter()
            .any(|m| m.body.as_deref() == Some("Quoted original"))
    })
    .await;
    let target_server_id = initial
        .iter()
        .find(|m| m.body.as_deref() == Some("Quoted original"))
        .unwrap()
        .server_id
        .clone()
        .unwrap();

    // Unsupported kind rejects `reply_to`.
    assert!(hub
        .engine
        .control(Control::ReceiveMedia {
            account: "personal".into(),
            peer: "sim_mei".into(),
            kind: "file".into(),
            sender: None,
            reply_to: Some(target_server_id.clone()),
            self_sent: false,
        })
        .is_err());

    for (kind, self_sent) in [
        ("image", false),
        ("video", false),
        ("voice", false),
        ("sticker", false),
        ("sticker", true),
    ] {
        hub.engine
            .control(Control::ReceiveMedia {
                account: "personal".into(),
                peer: "sim_mei".into(),
                kind: kind.into(),
                sender: None,
                reply_to: Some(target_server_id.clone()),
                self_sent,
            })
            .unwrap();
    }

    let messages = wait_messages(&hub, "sim_mei", |items| {
        items
            .iter()
            .filter(|m| {
                m.quote
                    .as_ref()
                    .is_some_and(|q| q.server_id == target_server_id)
            })
            .count()
            == 5
    })
    .await;
    let replies: Vec<&NativeMessage> = messages
        .iter()
        .filter(|m| {
            m.quote
                .as_ref()
                .is_some_and(|q| q.server_id == target_server_id)
        })
        .collect();
    for msg in &replies {
        let quote = msg.quote.as_ref().unwrap();
        assert_eq!(quote.state.as_deref(), Some("missing"));
        assert_eq!(quote.sender_id.as_deref(), Some("sim_mei"));
        assert_eq!(quote.direction.as_deref(), Some("incoming"));
    }
    assert!(replies
        .iter()
        .any(|m| m.message_type == MSG_TYPE_STICKER && m.direction.as_deref() == Some("outgoing")));
    assert!(replies
        .iter()
        .any(|m| m.message_type == MSG_TYPE_STICKER && m.direction.as_deref() == Some("incoming")));
    assert!(replies.iter().any(|m| m.message_type == MSG_TYPE_VOICE));
    assert!(replies.iter().any(|m| m.message_type == MSG_TYPE_VIDEO));

    // Recalling the original flips all five media replies' quote state to `recalled`.
    hub.engine
        .control(Control::RecallMessage {
            account: "personal".into(),
            peer: "sim_mei".into(),
            server_id: target_server_id.clone(),
            replacement_text: None,
            sender: None,
        })
        .unwrap();
    let after = wait_messages(&hub, "sim_mei", |items| {
        items
            .iter()
            .filter(|m| {
                m.quote.as_ref().is_some_and(|q| {
                    q.server_id == target_server_id && q.state.as_deref() == Some("recalled")
                })
            })
            .count()
            == 5
    })
    .await;
    for msg in after.iter().filter(|m| {
        m.quote
            .as_ref()
            .is_some_and(|q| q.server_id == target_server_id)
    }) {
        let quote = msg.quote.as_ref().unwrap();
        assert_eq!(quote.state.as_deref(), Some("recalled"));
        assert!(quote.sender_id.is_none());
        assert!(quote.direction.is_none());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn simulator_accepts_quoted_voice_send_and_receive_media_group_reply() {
    let hub = TestHub::start("sim-media-reply-voice-group-", "personal").await;

    hub.engine
        .control(Control::Inbound {
            account: "personal".into(),
            peer: "sim_mei".into(),
            body: "Original for voice and group".into(),
            self_sent: false,
            notify: true,
            sender: None,
            reply_to: None,
            partial: None,
        })
        .unwrap();
    let initial = wait_messages(&hub, "sim_mei", |items| {
        items
            .iter()
            .any(|m| m.body.as_deref() == Some("Original for voice and group"))
    })
    .await;
    let target = initial
        .iter()
        .find(|m| m.body.as_deref() == Some("Original for voice and group"))
        .unwrap();
    let target_server_id = target.server_id.clone().unwrap();
    let quote = json!({"messageId": target.id, "serverId": target_server_id});

    // 1. Single voice reply via POST /sends.
    let wav = synthetic_pcm16k_wav(500);
    let src_voice = upload_source(&hub, "reply.wav", "audio/wav", &wav).await;
    let voice_job = post_media_send(
        &hub,
        "sim-voice-reply-1",
        &json!({
            "kind": "voice",
            "threadId": "sim_mei",
            "sourceId": src_voice,
            "standardSourceId": null,
            "thumbnailSourceId": null,
            "playSeconds": null,
            "durationMs": null,
            "quote": quote,
        }),
    )
    .await;
    let accepted_voice = wait_job_accepted(&hub, &voice_job.id, 1).await;
    let voice_msg = get_message(
        &hub,
        accepted_voice.result["messageIds"][0].as_str().unwrap(),
    )
    .await;
    assert_eq!(voice_msg.message_type, MSG_TYPE_VOICE);
    let voice_quote = voice_msg
        .quote
        .expect("sent voice reply should carry quote");
    assert_eq!(voice_quote.server_id, target_server_id);
    assert_eq!(voice_quote.message_type, MSG_TYPE_TEXT);
    assert_eq!(voice_quote.state.as_deref(), Some("missing"));
    assert_eq!(voice_quote.sender_id.as_deref(), Some("sim_mei"));
    assert_eq!(voice_quote.direction.as_deref(), Some("incoming"));

    // 2. ReceiveMediaGroup attaches `reply_to` only to the first item of the group.
    let image_item = || MediaGroupSeedItem {
        kind: "image".into(),
        art: None,
    };
    hub.engine
        .control(Control::ReceiveMediaGroup {
            account: "personal".into(),
            peer: "sim_mei".into(),
            items: vec![image_item(), image_item(), image_item()],
            sender: None,
            self_sent: false,
            group_id: Some("group-reply-test".into()),
            count: None,
            reply_to: Some(target_server_id.clone()),
        })
        .unwrap();
    let messages = wait_messages(&hub, "sim_mei", |items| {
        items
            .iter()
            .filter(|m| {
                m.media_group
                    .as_ref()
                    .is_some_and(|g| g.id == "group-reply-test")
            })
            .count()
            == 3
    })
    .await;
    let mut group_items: Vec<&NativeMessage> = messages
        .iter()
        .filter(|m| {
            m.media_group
                .as_ref()
                .is_some_and(|g| g.id == "group-reply-test")
        })
        .collect();
    group_items.sort_by_key(|m| {
        m.server_id
            .as_deref()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0)
    });
    assert_eq!(group_items.len(), 3);
    let first_quote = group_items[0]
        .quote
        .as_ref()
        .expect("first ReceiveMediaGroup item should carry quote");
    assert_eq!(first_quote.server_id, target_server_id);
    assert_eq!(first_quote.state.as_deref(), Some("missing"));
    assert!(group_items[1].quote.is_none());
    assert!(group_items[2].quote.is_none());
}
