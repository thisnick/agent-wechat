//! End-to-end tests for compact media replies (`3`/`43`/`47`) carrying `<partialtext>`,
//! plus voice (`34`) rejection and recall/verification fail-closed behavior.
use super::*;
use crate::downloads::{MSG_TYPE_IMAGE, MSG_TYPE_TEXT, MSG_TYPE_VIDEO, MSG_TYPE_VOICE};
use crate::quote_send::QuotePartialSelection;
use wechat_protocol::quote_send::PartialQuoteText;

#[tokio::test]
async fn photo_and_video_partial_quote_replies_project_and_read_back_excerpt() {
    let (_dir, core, upstream) = managed_reply_core();
    let original_text =
        "Meet Tuesday at 3pm near the station, or Tuesday at 5pm if the train is late";
    let target = seed_message(
        &core,
        PEER,
        MSG_TYPE_TEXT as u32,
        original_text,
        QUOTED_CREATE_TIME,
        QUOTED_SERVER_ID,
        "seed-partial-media-original",
    );
    let partial_target = QuoteSendReference {
        partial: Some(QuotePartialSelection {
            text: "Tuesday".into(),
            occurrence: Some(1),
        }),
        ..target.clone()
    };
    let start = original_text.rfind("Tuesday").unwrap();
    let expected_partial =
        PartialQuoteText::from_byte_range(original_text, start, start + "Tuesday".len()).unwrap();
    let expected_quote =
        MediaQuote::new(QUOTED_SERVER_ID.parse().unwrap(), QUOTED_CREATE_TIME as u32)
            .unwrap()
            .with_partial_text(expected_partial)
            .unwrap();

    // 1. Photo reply with partial excerpt.
    let photo_src = core
        .upload_source("one", "photo.png", "image/png", &png(48))
        .unwrap();
    let photo_job = core
        .send_media(
            "one",
            "partial-photo-reply-1",
            quoted_request(MediaKind::Image, photo_src.id, partial_target.clone()),
        )
        .await
        .unwrap();
    let photo_done = wait_job_done(&core, &photo_job.id).await;
    assert_eq!(photo_done.state, "accepted", "{photo_done:?}");
    let photo_msg_id = photo_done.result["messageIds"][0].as_str().unwrap();
    let (photo_type, photo_xml) = profile_message_xml(&core, photo_msg_id);
    assert_eq!(photo_type, MSG_TYPE_IMAGE);
    assert!(
        photo_xml.ends_with(&format!("{expected_quote}</msg>")),
        "{photo_xml}"
    );
    let photo_read = core.message("one", photo_msg_id).unwrap();
    assert_eq!(photo_read["quote"]["serverId"], QUOTED_SERVER_ID);
    assert_eq!(
        photo_read["quote"]["partial"],
        json!({
            "text": "Tuesday",
            "truncatedBefore": true,
            "truncatedAfter": true,
        })
    );

    // 2. Video reply with partial excerpt.
    let video_src = core
        .upload_source(
            "one",
            "clip.mp4",
            "video/mp4",
            b"\0\0\0\x18ftypisomsynthetic-video",
        )
        .unwrap();
    let thumb_src = core
        .upload_source("one", "thumb.jpg", "image/jpeg", &jpeg(32))
        .unwrap();
    let guard = core.lock_media_job("one").await.unwrap();
    let video_job = core
        .send_media(
            "one",
            "partial-video-reply-1",
            MediaSendRequest {
                thread_id: PEER.into(),
                kind: MediaKind::Video,
                source_id: video_src.id.clone(),
                standard_source_id: None,
                thumbnail_source_id: Some(thumb_src.id),
                play_seconds: Some(3),
                duration_ms: None,
                video_quality: None,
                image_quality: None,
                quote: Some(partial_target),
            },
        )
        .await
        .unwrap();
    let mut plan = tests::saved_plan(&core, &video_job.id);
    assert_eq!(plan.media_quote.as_ref(), Some(&expected_quote));
    plan.prepared_video_source_id = Some(video_src.id);
    core.save_send_plan("one", &video_job.id, &plan).unwrap();
    drop(guard);

    let video_done = wait_job_done(&core, &video_job.id).await;
    assert_eq!(video_done.state, "accepted", "{video_done:?}");
    let video_msg_id = video_done.result["messageIds"][0].as_str().unwrap();
    let (video_type, video_xml) = profile_message_xml(&core, video_msg_id);
    assert_eq!(video_type, MSG_TYPE_VIDEO);
    assert!(
        video_xml.ends_with(&format!("{expected_quote}</msg>")),
        "{video_xml}"
    );
    let video_read = core.message("one", video_msg_id).unwrap();
    assert_eq!(video_read["quote"]["partial"]["text"], "Tuesday");

    // 3. Upstream received the exact partial MediaQuote on both photo and video.
    let submissions = upstream.submissions.lock().unwrap();
    assert_eq!(submissions.len(), 2);
    assert_eq!(submissions[0].quote.as_ref(), Some(&expected_quote));
    assert_eq!(submissions[1].quote.as_ref(), Some(&expected_quote));

    // 4. Recalling the original strips `partial` from compact media replies on readback.
    recall_message(&core, PEER, QUOTED_SERVER_ID);
    let recalled_read = core.message("one", photo_msg_id).unwrap();
    assert_eq!(recalled_read["quote"]["state"], "recalled");
    assert!(
        recalled_read["quote"].get("partial").is_none(),
        "{recalled_read}"
    );
}

#[tokio::test]
async fn voice_reply_rejects_partial_quote_and_receive_ignores_partialtext_on_voice_or_bad_hash() {
    let (_dir, core, _upstream) = managed_reply_core();
    let original_text = "Alpha beta gamma";
    let target = seed_message(
        &core,
        PEER,
        MSG_TYPE_TEXT as u32,
        original_text,
        QUOTED_CREATE_TIME,
        QUOTED_SERVER_ID,
        "seed-voice-partial-target",
    );
    let voice_src = core
        .upload_source("one", "note.wav", "audio/wav", b"RIFFsynthetic")
        .unwrap();
    let err = core
        .send_media(
            "one",
            "voice-partial-reject",
            MediaSendRequest {
                thread_id: PEER.into(),
                kind: MediaKind::Voice,
                source_id: voice_src.id,
                standard_source_id: None,
                thumbnail_source_id: None,
                play_seconds: None,
                duration_ms: Some(1000),
                video_quality: None,
                image_quality: None,
                quote: Some(QuoteSendReference {
                    partial: Some(QuotePartialSelection {
                        text: "beta".into(),
                        occurrence: None,
                    }),
                    ..target
                }),
            },
        )
        .await
        .unwrap_err();
    assert!(codes::UNSUPPORTED_QUOTE_SEND_KIND.is_in(&err), "{err:#}");

    // Seed an incoming photo reply with valid single-char `<start>`/`<end>` and indices for
    // `"beta"` in `"Alpha beta gamma"` (`a` at index 4, `a` at index 9 -> `endindex = 1`), but
    // a tampered `<quotemd5>` so it reaches MD5 verification and fails closed.
    let bad_hash_photo = seed_message(
        &core,
        PEER,
        MSG_TYPE_IMAGE as u32,
        &format!(
            "<msg><img length=\"10\" md5=\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\" />\
             <extcommoninfo><refermsg><svrid>{QUOTED_SERVER_ID}</svrid>\
             <createtime>{QUOTED_CREATE_TIME}</createtime>\
             <partialtext><start><![CDATA[b]]></start><end><![CDATA[a]]></end>\
             <startindex>0</startindex><endindex>1</endindex>\
             <quotemd5>00000000000000000000000000000000</quotemd5></partialtext>\
             </refermsg></extcommoninfo></msg>"
        ),
        QUOTED_CREATE_TIME + 5,
        "9000000000000000201",
        "seed-bad-hash-photo",
    );
    let bad_read = core
        .message("one", bad_hash_photo.message_id.as_deref().unwrap())
        .unwrap();
    assert_eq!(bad_read["quote"]["serverId"], QUOTED_SERVER_ID);
    assert!(bad_read["quote"].get("partial").is_none(), "{bad_read}");

    // Seed an incoming voice reply carrying a valid `<partialtext>` — voice ignores `<partialtext>`.
    let valid_partial = PartialQuoteText::from_byte_range(original_text, 6, 10).unwrap();
    let voice_quote = MediaQuote::new(QUOTED_SERVER_ID.parse().unwrap(), QUOTED_CREATE_TIME as u32)
        .unwrap()
        .with_partial_text(valid_partial)
        .unwrap();
    let voice_with_partial = seed_message(
        &core,
        PEER,
        MSG_TYPE_VOICE as u32,
        &format!("<msg><voicemsg voicelength=\"1000\" length=\"40\" />{voice_quote}</msg>"),
        QUOTED_CREATE_TIME + 6,
        "9000000000000000202",
        "seed-voice-with-partial",
    );
    let voice_read = core
        .message("one", voice_with_partial.message_id.as_deref().unwrap())
        .unwrap();
    assert_eq!(voice_read["quote"]["serverId"], QUOTED_SERVER_ID);
    assert!(voice_read["quote"].get("partial").is_none(), "{voice_read}");

    // An oversized (>16 KiB) partial excerpt on a compact media reply is omitted, matching 49/57.
    let long_original = format!("A{}Z", "x".repeat(17_000));
    let long_server_id = "9000000000000000203";
    seed_message(
        &core,
        PEER,
        MSG_TYPE_TEXT as u32,
        &long_original,
        QUOTED_CREATE_TIME + 7,
        long_server_id,
        "seed-long-media-partial-original",
    );
    let oversized_partial =
        PartialQuoteText::from_byte_range(&long_original, 1, 1 + 16_385).unwrap();
    let oversized_quote = MediaQuote::new(
        long_server_id.parse().unwrap(),
        (QUOTED_CREATE_TIME + 7) as u32,
    )
    .unwrap()
    .with_partial_text(oversized_partial)
    .unwrap();
    let oversized_photo = seed_message(
        &core,
        PEER,
        MSG_TYPE_IMAGE as u32,
        &format!(
            "<msg><img length=\"10\" md5=\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\" />{oversized_quote}</msg>"
        ),
        QUOTED_CREATE_TIME + 8,
        "9000000000000000204",
        "seed-oversized-partial-photo",
    );
    let oversized_read = core
        .message("one", oversized_photo.message_id.as_deref().unwrap())
        .unwrap();
    assert_eq!(oversized_read["quote"]["serverId"], long_server_id);
    assert!(
        oversized_read["quote"].get("partial").is_none(),
        "{oversized_read}"
    );
}
