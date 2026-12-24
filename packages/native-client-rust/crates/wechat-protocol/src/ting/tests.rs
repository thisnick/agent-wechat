use super::*;
use crate::protobuf as p;

fn ok_base() -> Vec<u8> {
    p::message(&[p::uint(1, 0), p::bytes(2, b"")]).unwrap()
}

#[test]
fn ting_track_play_lyric_and_comments_roundtrip() {
    let music = p::message(&[
        p::bytes(1, b"Song A"),
        p::bytes(2, b"Artist"),
        p::bytes(3, b"https://cdn.example/song.mp3"),
        p::bytes(9, b"https://cdn.example/cover.jpg"),
        p::uint(15, 210_000),
    ])
    .unwrap();
    let item_raw = p::message(&[
        p::bytes(1, b"lid_1"),
        p::uint(2, 1),
        p::uint(10, 1),
        p::uint(12, 1),
        p::bytes(106, &music),
    ])
    .unwrap();
    let track = decode_ting_track_item(&item_raw).unwrap();
    assert_eq!(track.listen_id, "lid_1");
    assert_eq!(track.title, "Song A");
    assert_eq!(track.duration_ms, 210_000);
    assert!(track.is_liked);
    assert!(track.is_playable);

    let play_raw = p::message(&[
        p::bytes(1, &ok_base()),
        p::bytes(2, b"https://cdn.example/play.mp3"),
        p::uint(9, 1),
    ])
    .unwrap();
    let play = decode_ting_play_response(&play_raw, "lid_1").unwrap();
    assert_eq!(
        play.play_url.as_deref(),
        Some("https://cdn.example/play.mp3")
    );
    assert!(play.is_limit_free);

    let lrc_item = p::message(&[
        p::bytes(3, b"[00:01]Hi"),
        p::bytes(5, "[00:01]你好".as_bytes()),
    ])
    .unwrap();
    let lrc_raw = p::message(&[p::bytes(1, &ok_base()), p::bytes(2, &lrc_item)]).unwrap();
    let lrc = decode_ting_lyric_response(&lrc_raw).unwrap();
    assert_eq!(lrc.lyric.as_deref(), Some("[00:01]Hi"));
    assert_eq!(lrc.translate_lyric.as_deref(), Some("[00:01]你好"));

    let cmt = p::message(&[
        p::bytes(1, b"c1"),
        p::bytes(7, b"Nice track"),
        p::uint(5, 3),
    ])
    .unwrap();
    let wrap = p::message(&[p::uint(7, 1), p::bytes(11, &cmt)]).unwrap();
    let cmts_raw = p::message(&[p::bytes(1, &ok_base()), p::bytes(2, &wrap)]).unwrap();
    let cmts = decode_ting_comment_info_response(&cmts_raw).unwrap();
    assert_eq!(cmts.comment_num, 1);
    assert_eq!(cmts.comments[0].content, "Nice track");
}

#[test]
fn ting_config_sync_album_and_biz_listen_roundtrip() {
    let cfg_msg = p::message(&[p::uint(1, 1), p::uint(4, 1), p::uint(13, 1)]).unwrap();
    let cfg_raw = p::message(&[p::bytes(1, &ok_base()), p::bytes(2, &cfg_msg)]).unwrap();
    let cfg = decode_ting_user_config_response(&cfg_raw).unwrap();
    assert!(cfg.is_personalized_recommend);
    assert!(cfg.use_sq_url_in_mobile_network);
    assert!(cfg.is_shared_listen_radio_visible_to_friend);

    let sync_item = p::message(&[p::bytes(1, b"s1"), p::bytes(3, b"Item")]).unwrap();
    let sync_raw = p::message(&[
        p::bytes(1, &ok_base()),
        p::bytes(2, &sync_item),
        p::bytes(4, b"buf"),
    ])
    .unwrap();
    let sync = decode_ting_sync_response(&sync_raw).unwrap();
    assert_eq!(sync.items.len(), 1);
    assert!(sync.sync_buffer_base64.is_some());

    let sug_raw = p::message(&[p::bytes(1, &ok_base()), p::bytes(2, b"jazz")]).unwrap();
    assert_eq!(
        decode_ting_search_sug_response(&sug_raw).unwrap(),
        vec!["jazz"]
    );

    let alb_raw = p::message(&[p::bytes(1, &ok_base()), p::bytes(2, b"cat_1")]).unwrap();
    assert_eq!(
        decode_ting_create_album_response(&alb_raw)
            .unwrap()
            .as_deref(),
        Some("cat_1")
    );
    assert!(decode_ting_ok_response(&p::message(&[p::bytes(1, &ok_base())]).unwrap()).is_ok());

    let biz_raw = p::message(&[
        p::bytes(1, &ok_base()),
        p::bytes(2, b"lid_art"),
        p::bytes(3, b"https://audio.example/art.mp3"),
    ])
    .unwrap();
    let biz = decode_biz_listen_audio_init_response(&biz_raw).unwrap();
    assert_eq!(biz.listen_id.as_deref(), Some("lid_art"));
    assert_eq!(
        biz.audio_url.as_deref(),
        Some("https://audio.example/art.mp3")
    );

    let biz_nested = p::message(&[
        p::bytes(1, b"lid_nested"),
        p::bytes(5, b"https://audio.example/nested.mp3"),
    ])
    .unwrap();
    let biz_nested_raw = p::message(&[p::bytes(1, &ok_base()), p::bytes(4, &biz_nested)]).unwrap();
    let biz_n = decode_biz_listen_audio_init_response(&biz_nested_raw).unwrap();
    assert_eq!(biz_n.listen_id.as_deref(), Some("lid_nested"));
    assert_eq!(
        biz_n.audio_url.as_deref(),
        Some("https://audio.example/nested.mp3")
    );

    let asr_raw = p::message(&[p::bytes(1, &ok_base()), p::bytes(6, b"Summary")]).unwrap();
    assert_eq!(
        decode_biz_listen_asr_response(&asr_raw).unwrap().as_deref(),
        Some("Summary")
    );
}

#[test]
fn ting_tts_and_feed_and_search_roundtrip() {
    let tts_seg = p::message(&[
        p::uint(2, 4200),
        p::bytes(3, b"https://audio.example/tts.mp3"),
        p::bytes(4, b"Hello"),
    ])
    .unwrap();
    let info_raw = p::message(&[p::bytes(1, &ok_base()), p::bytes(3, &tts_seg)]).unwrap();
    let info = decode_ting_tts_info_response(&info_raw, "lid_t").unwrap();
    assert_eq!(
        info.play_url.as_deref(),
        Some("https://audio.example/tts.mp3")
    );
    assert_eq!(info.duration_ms, 4200);
    assert_eq!(info.tts_text.as_deref(), Some("Hello"));

    let play_raw = p::message(&[p::bytes(1, &ok_base()), p::bytes(2, &tts_seg)]).unwrap();
    let play = decode_ting_tts_play_response(&play_raw, "lid_t").unwrap();
    assert_eq!(
        play.play_url.as_deref(),
        Some("https://audio.example/tts.mp3")
    );
    assert_eq!(play.tts_text.as_deref(), Some("Hello"));

    let track = p::message(&[p::bytes(1, b"lid_f"), p::bytes(13, b"Track F")]).unwrap();
    let disc_item = p::message(&[p::bytes(1, b"di1"), p::bytes(101, &track)]).unwrap();
    let line = p::message(&[
        p::bytes(1, b"l1"),
        p::bytes(3, b"Daily"),
        p::bytes(4, &disc_item),
    ])
    .unwrap();
    let disc_raw = p::message(&[
        p::bytes(1, &ok_base()),
        p::bytes(2, b"ignored_tag2"),
        p::bytes(4, b"real_cursor"),
        p::bytes(25, &line),
    ])
    .unwrap();
    let disc = decode_ting_discover_response(&disc_raw).unwrap();
    assert_eq!(disc.tracks.len(), 1);
    assert_eq!(disc.sections[0].title, "Daily");
    assert_eq!(
        disc.session_buffer_base64.as_deref(),
        Some("cmVhbF9jdXJzb3I=")
    );

    let cat = p::message(&[p::bytes(1, b"cat_9"), p::bytes(2, b"Jazz")]).unwrap();
    let sec = p::message(&[p::bytes(1, b"My Lists"), p::bytes(2, &cat)]).unwrap();
    let up_raw = p::message(&[p::bytes(1, &ok_base()), p::bytes(3, &sec)]).unwrap();
    let up = decode_ting_user_page_response(&up_raw).unwrap();
    assert_eq!(up.categories[0].name, "Jazz");

    let cats_raw = p::message(&[p::bytes(1, &ok_base()), p::bytes(3, &cat)]).unwrap();
    assert_eq!(
        decode_ting_categories_response(&cats_raw, "")
            .unwrap()
            .categories[0]
            .category_id,
        "cat_9"
    );

    let feed_raw = p::message(&[
        p::bytes(1, &ok_base()),
        p::bytes(3, &track),
        p::uint(5, 1),
        p::bytes(2, b"cur"),
    ])
    .unwrap();
    let feed = decode_ting_feed_response(&feed_raw).unwrap();
    assert_eq!(feed.tracks.len(), 1);
    assert!(feed.has_more);
    assert_eq!(feed.session_buffer_base64.as_deref(), Some("Y3Vy"));

    let cat_feed_line = p::message(&[
        p::bytes(2, &disc_item),
        p::uint(3, 1),
        p::bytes(4, b"cf_cur"),
    ])
    .unwrap();
    let cat_feed_raw = p::message(&[p::bytes(1, &ok_base()), p::bytes(2, &cat_feed_line)]).unwrap();
    let cat_feed = decode_ting_category_feed_response(&cat_feed_raw).unwrap();
    assert_eq!(cat_feed.tracks.len(), 1);
    assert!(cat_feed.has_more);
    assert_eq!(cat_feed.session_buffer_base64.as_deref(), Some("Y2ZfY3Vy"));

    let idlist_row = p::message(&[p::bytes(6, &track)]).unwrap();
    let idlist_raw = p::message(&[
        p::bytes(1, &ok_base()),
        p::bytes(2, &idlist_row),
        p::bytes(3, b"id_cur"),
        p::uint(4, 1),
    ])
    .unwrap();
    let idlist = decode_ting_feed_id_list_response(&idlist_raw).unwrap();
    assert_eq!(idlist.tracks[0].listen_id, "lid_f");
    assert!(idlist.has_more);
    assert_eq!(idlist.session_buffer_base64.as_deref(), Some("aWRfY3Vy"));

    let mixed_row = p::message(&[p::bytes(3, &track)]).unwrap();
    let mixed_raw = p::message(&[
        p::bytes(1, &ok_base()),
        p::bytes(2, &mixed_row),
        p::bytes(3, b"mx_cur"),
        p::uint(4, 1),
    ])
    .unwrap();
    let mixed = decode_ting_feed_mixed_list_response(&mixed_raw).unwrap();
    assert_eq!(mixed.tracks[0].listen_id, "lid_f");
    assert!(mixed.has_more);
    assert_eq!(mixed.session_buffer_base64.as_deref(), Some("bXhfY3Vy"));

    let item_raw = p::message(&[p::bytes(1, &ok_base()), p::bytes(2, &track)]).unwrap();
    assert_eq!(
        decode_ting_listen_item_response(&item_raw).unwrap()[0].listen_id,
        "lid_f"
    );

    let bucket = p::message(&[p::bytes(1, &track)]).unwrap();
    let search_raw = p::message(&[p::bytes(1, &ok_base()), p::bytes(2, &bucket)]).unwrap();
    let search = decode_ting_search_response(&search_raw).unwrap();
    assert_eq!(search.tracks[0].title, "Track F");
}
