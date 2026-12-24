//! End-to-end tests for voice-note replies (`<extcommoninfo><refermsg>`):
//! upstream quote propagation, official `<msg><voicemsg .../><extcommoninfo>` profile projection,
//! read-side quote attribution before and after target recall, multi-part (>60 s) voice splitting
//! where only the first part carries the reply, idempotent replay, and refusals.
use super::*;
use crate::{
    downloads::{MSG_TYPE_SYSTEM_MIN, MSG_TYPE_TEXT, MSG_TYPE_VOICE},
    CatalogQuery,
};
use serde_json::Value;

const ROOM: &str = "synthetic-room@chatroom";

/// Valid 16 kHz mono 16-bit PCM WAV parsed directly by `pcm16k_wav` without FFmpeg.
fn synthetic_pcm16k_wav(duration_ms: usize) -> Vec<u8> {
    let samples = (16_000 * duration_ms) / 1000;
    let pcm: Vec<i16> = (0..samples)
        .map(|n| ((n as f32 * 440.0 * std::f32::consts::TAU / 16_000.0).sin() * 1800.0) as i16)
        .collect();
    wechat_protocol::silk::wav(&pcm).unwrap()
}

fn voice_request(
    thread_id: &str,
    source_id: String,
    quote: Option<QuoteSendReference>,
) -> MediaSendRequest {
    MediaSendRequest {
        thread_id: thread_id.into(),
        kind: MediaKind::Voice,
        source_id,
        standard_source_id: None,
        thumbnail_source_id: None,
        play_seconds: None,
        duration_ms: None,
        video_quality: None,
        image_quality: None,
        quote,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn voice_reply_submits_quote_projects_official_xml_and_reads_back() {
    let (_dir, core, upstream) = managed_reply_core();
    let own = core.profile_username("one").unwrap().unwrap();
    let expected_quote =
        MediaQuote::new(QUOTED_SERVER_ID.parse().unwrap(), QUOTED_CREATE_TIME as u32).unwrap();
    let wav = synthetic_pcm16k_wav(500);
    let voice_src = core
        .upload_source("one", "reply.wav", "audio/wav", &wav)
        .unwrap();

    // 1. Direct chat voice reply + readback + recall transition.
    let target = seed_message(
        &core,
        PEER,
        MSG_TYPE_TEXT as u32,
        "direct original",
        QUOTED_CREATE_TIME,
        QUOTED_SERVER_ID,
        "seed-voice-direct-target",
    );
    let job = core
        .send_media(
            "one",
            "voice-reply-direct",
            voice_request(PEER, voice_src.id.clone(), Some(target)),
        )
        .await
        .unwrap();
    let done = wait_job_done(&core, &job.id).await;
    assert_eq!(done.state, "accepted", "{done:?}");

    let msg_id = done.result["messageIds"][0].as_str().unwrap();
    let (msg_type, xml) = profile_message_xml(&core, msg_id);
    assert_eq!(msg_type, MSG_TYPE_VOICE);
    assert!(xml.starts_with("<msg><voicemsg "), "{xml}");
    assert!(xml.ends_with(&format!("{expected_quote}</msg>")), "{xml}");

    // Readback via detail and message list resolves quote attribution identically.
    let detail = core.message("one", msg_id).unwrap();
    let page = core
        .catalog_page(
            "one",
            "messages",
            Some(PEER),
            &CatalogQuery {
                limit: Some(1),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(page["items"][0]["id"], msg_id);
    assert_eq!(page["items"][0]["quote"], detail["quote"]);
    assert_eq!(detail["type"], MSG_TYPE_VOICE);
    assert_eq!(detail["quote"]["serverId"], QUOTED_SERVER_ID);
    assert_eq!(detail["quote"]["type"], MSG_TYPE_TEXT);
    assert_eq!(detail["quote"]["senderId"], own);
    assert_eq!(detail["quote"]["direction"], "outgoing");
    assert_eq!(detail["quote"]["state"], "missing");

    // Recalling the original rewrites its row to a system recall notice (type 10000) and
    // transitions the voice reply's quote state to `recalled`.
    recall_message(&core, PEER, QUOTED_SERVER_ID);
    let after_recall = core.message("one", msg_id).unwrap();
    assert_eq!(after_recall["quote"]["serverId"], QUOTED_SERVER_ID);
    assert_eq!(after_recall["quote"]["type"], MSG_TYPE_SYSTEM_MIN);
    assert_eq!(after_recall["quote"]["state"], "recalled");

    // 2. Group chat voice reply: identical outgoing XML (no group sender prefix) and readback.
    let group_target_svr = "9000000000000000112";
    let group_time = QUOTED_CREATE_TIME + 10;
    let group_expected =
        MediaQuote::new(group_target_svr.parse().unwrap(), group_time as u32).unwrap();
    let group_target = seed_message(
        &core,
        ROOM,
        MSG_TYPE_TEXT as u32,
        "group original",
        group_time,
        group_target_svr,
        "seed-voice-group-target",
    );
    let group_job = core
        .send_media(
            "one",
            "voice-reply-group",
            voice_request(ROOM, voice_src.id, Some(group_target)),
        )
        .await
        .unwrap();
    let group_done = wait_job_done(&core, &group_job.id).await;
    assert_eq!(group_done.state, "accepted", "{group_done:?}");
    let group_msg_id = group_done.result["messageIds"][0].as_str().unwrap();
    let (group_type, group_xml) = profile_message_xml(&core, group_msg_id);
    assert_eq!(group_type, MSG_TYPE_VOICE);
    assert!(group_xml.starts_with("<msg><voicemsg "), "{group_xml}");
    assert!(
        group_xml.ends_with(&format!("{group_expected}</msg>")),
        "{group_xml}"
    );
    let group_detail = core.message("one", group_msg_id).unwrap();
    assert_eq!(group_detail["quote"]["serverId"], group_target_svr);
    assert_eq!(group_detail["quote"]["type"], MSG_TYPE_TEXT);
    assert_eq!(group_detail["quote"]["senderId"], own);
    assert_eq!(group_detail["quote"]["direction"], "outgoing");
    assert_eq!(group_detail["quote"]["state"], "missing");

    let submissions = upstream.submissions.lock().unwrap();
    assert_eq!(submissions.len(), 2);
    assert_eq!(submissions[0].kind, "voice");
    assert_eq!(submissions[0].destination, PEER);
    assert_eq!(submissions[0].group, None);
    assert_eq!(submissions[0].quote, Some(expected_quote));
    assert_eq!(submissions[1].kind, "voice");
    assert_eq!(submissions[1].destination, ROOM);
    assert_eq!(submissions[1].group, None);
    assert_eq!(submissions[1].quote, Some(group_expected));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn multipart_voice_reply_attaches_quote_only_to_first_part() {
    let (_dir, core, upstream) = managed_reply_core();
    let target = seed_message(
        &core,
        PEER,
        MSG_TYPE_TEXT as u32,
        "multipart voice original",
        QUOTED_CREATE_TIME,
        QUOTED_SERVER_ID,
        "seed-multipart-voice-target",
    );
    let expected_quote =
        MediaQuote::new(QUOTED_SERVER_ID.parse().unwrap(), QUOTED_CREATE_TIME as u32).unwrap();
    let wav = synthetic_pcm16k_wav(400);
    let encoded_part = wechat_protocol::silk::encode(&vec![0i16; 16_000 / 2]).unwrap();
    let voice_src = core
        .upload_source("one", "long.wav", "audio/wav", &wav)
        .unwrap();

    // Hold the media job lock while pre-seeding two prepared voice parts, matching
    // what `send_voice_notes` writes when an audio clip exceeds 60 seconds.
    let guard = core.lock_media_job("one").await.unwrap();
    let job = core
        .send_media(
            "one",
            "voice-reply-multipart",
            voice_request(PEER, voice_src.id, Some(target)),
        )
        .await
        .unwrap();
    let mut plan = tests::saved_plan(&core, &job.id);
    assert_eq!(plan.media_quote.as_ref(), Some(&expected_quote));
    plan.voice = vec![
        VoicePart {
            client_id: format!("{}_0", plan.client_id),
            encoded: encoded_part.clone(),
            duration_ms: 500,
            status: "prepared".into(),
            server_id: None,
        },
        VoicePart {
            client_id: format!("{}_1", plan.client_id),
            encoded: encoded_part,
            duration_ms: 500,
            status: "prepared".into(),
            server_id: None,
        },
    ];
    core.save_send_plan("one", &job.id, &plan).unwrap();
    drop(guard);

    let done = wait_job_done(&core, &job.id).await;
    assert_eq!(done.state, "accepted", "{done:?}");
    let ids = done.result["messageIds"].as_array().unwrap();
    assert_eq!(ids.len(), 2);

    // Upstream received the quote on part 0 only.
    let submissions = upstream.submissions.lock().unwrap();
    assert_eq!(submissions.len(), 2);
    assert_eq!(submissions[0].kind, "voice");
    assert_eq!(submissions[0].quote.as_ref(), Some(&expected_quote));
    assert_eq!(submissions[1].kind, "voice");
    assert_eq!(submissions[1].quote, None);

    // Projected profile XML and readback carry the quote on part 0 only.
    let (type0, xml0) = profile_message_xml(&core, ids[0].as_str().unwrap());
    let (type1, xml1) = profile_message_xml(&core, ids[1].as_str().unwrap());
    assert_eq!(type0, MSG_TYPE_VOICE);
    assert_eq!(type1, MSG_TYPE_VOICE);
    assert!(xml0.ends_with(&format!("{expected_quote}</msg>")), "{xml0}");
    assert!(!xml1.contains("<extcommoninfo>"), "{xml1}");
    assert!(!xml1.contains("<refermsg>"), "{xml1}");

    let msg0 = core.message("one", ids[0].as_str().unwrap()).unwrap();
    let msg1 = core.message("one", ids[1].as_str().unwrap()).unwrap();
    assert_eq!(msg0["quote"]["serverId"], QUOTED_SERVER_ID);
    assert!(msg1.get("quote").is_none_or(Value::is_null), "{msg1}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn voice_reply_replays_idempotently_after_target_recalled_and_detects_conflict() {
    let (_dir, core, upstream) = managed_reply_core();
    let target = seed_message(
        &core,
        PEER,
        MSG_TYPE_TEXT as u32,
        "idempotent voice original",
        QUOTED_CREATE_TIME,
        QUOTED_SERVER_ID,
        "seed-idempotent-voice-target",
    );
    let other_target = seed_message(
        &core,
        PEER,
        MSG_TYPE_TEXT as u32,
        "second voice original",
        QUOTED_CREATE_TIME + 5,
        "9000000000000000119",
        "seed-idempotent-voice-other",
    );
    let voice_src = core
        .upload_source("one", "replay.wav", "audio/wav", &synthetic_pcm16k_wav(400))
        .unwrap();
    let request = voice_request(PEER, voice_src.id.clone(), Some(target));

    let first = core
        .send_media("one", "voice-reply-idem", request.clone())
        .await
        .unwrap();
    let done = wait_job_done(&core, &first.id).await;
    assert_eq!(done.state, "accepted", "{done:?}");
    assert_eq!(upstream.submissions.lock().unwrap().len(), 1);

    // Recall the quoted target; repeating the exact request still replays cleanly.
    recall_message(&core, PEER, QUOTED_SERVER_ID);
    let replay = core
        .send_media("one", "voice-reply-idem", request)
        .await
        .unwrap();
    assert_eq!(replay.id, first.id);
    assert_eq!(upstream.submissions.lock().unwrap().len(), 1);

    // Reusing the same idempotency key without the quote or with another quote conflicts.
    let unquoted_err = core
        .send_media(
            "one",
            "voice-reply-idem",
            voice_request(PEER, voice_src.id.clone(), None),
        )
        .await
        .unwrap_err();
    assert!(
        codes::IDEMPOTENCY_CONFLICT.is_in(&unquoted_err),
        "{unquoted_err:#}"
    );
    let other_quote_err = core
        .send_media(
            "one",
            "voice-reply-idem",
            voice_request(PEER, voice_src.id, Some(other_target)),
        )
        .await
        .unwrap_err();
    assert!(
        codes::IDEMPOTENCY_CONFLICT.is_in(&other_quote_err),
        "{other_quote_err:#}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn voice_reply_refuses_invalid_recalled_wrong_thread_and_system_targets() {
    let (_dir, core, _upstream) = managed_reply_core();
    let target = seed_message(
        &core,
        PEER,
        MSG_TYPE_TEXT as u32,
        "valid target",
        QUOTED_CREATE_TIME,
        QUOTED_SERVER_ID,
        "seed-voice-refuse-valid",
    );
    let system_target = seed_message(
        &core,
        PEER,
        MSG_TYPE_SYSTEM_MIN as u32,
        "system notice",
        QUOTED_CREATE_TIME + 1,
        "9000000000000000121",
        "seed-voice-refuse-sys",
    );
    let announcement = seed_message_with_source(
        &core,
        PEER,
        MSG_TYPE_TEXT as u32,
        "group announcement",
        "<msgsource><atuserlist>announcement@all</atuserlist></msgsource>",
        QUOTED_CREATE_TIME + 2,
        "9000000000000000122",
        "seed-voice-refuse-ann",
    );
    let other_thread = seed_message(
        &core,
        "other_peer",
        MSG_TYPE_TEXT as u32,
        "other chat",
        QUOTED_CREATE_TIME + 3,
        "9000000000000000123",
        "seed-voice-refuse-other",
    );
    let recalled = seed_message(
        &core,
        PEER,
        MSG_TYPE_TEXT as u32,
        "recalled target",
        QUOTED_CREATE_TIME + 4,
        "9000000000000000124",
        "seed-voice-refuse-recalled",
    );
    recall_message(&core, PEER, "9000000000000000124");

    let voice_src = core
        .upload_source("one", "bad.wav", "audio/wav", &synthetic_pcm16k_wav(400))
        .unwrap();
    let missing_id = crate::message_id(&wechat_profile::SourceMessageId {
        database: "message/message_0.db".into(),
        table: "Msg_00000000000000000000000000000000".into(),
        local_id: "99999".into(),
    })
    .unwrap();
    for (key, quote, expected) in [
        (
            "voice-refuse-zero",
            QuoteSendReference {
                message_id: target.message_id.clone(),
                server_id: Some("0".into()),
                partial: None,
            },
            codes::INVALID_QUOTE_REFERENCE,
        ),
        (
            "voice-refuse-mismatch",
            QuoteSendReference {
                message_id: target.message_id,
                server_id: Some("9000000000000000999".into()),
                partial: None,
            },
            codes::QUOTE_TARGET_MISMATCH,
        ),
        (
            "voice-refuse-other-thread",
            other_thread,
            codes::QUOTE_TARGET_MISMATCH,
        ),
        (
            "voice-refuse-missing",
            QuoteSendReference {
                message_id: Some(missing_id),
                server_id: Some(QUOTED_SERVER_ID.into()),
                partial: None,
            },
            codes::QUOTE_TARGET_UNAVAILABLE,
        ),
        ("voice-refuse-recalled", recalled, codes::MESSAGE_RECALLED),
        (
            "voice-refuse-system",
            system_target,
            codes::UNSUPPORTED_QUOTE_TYPE,
        ),
        (
            "voice-refuse-announcement",
            announcement,
            codes::UNSUPPORTED_QUOTE_TYPE,
        ),
    ] {
        let err = core
            .send_media(
                "one",
                key,
                voice_request(PEER, voice_src.id.clone(), Some(quote)),
            )
            .await
            .unwrap_err();
        assert!(expected.is_in(&err), "{key}: {err:#}");
    }
}
