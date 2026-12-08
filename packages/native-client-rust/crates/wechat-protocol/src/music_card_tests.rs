use super::*;

fn draft() -> MusicCardDraft {
    MusicCardDraft {
        subtype: 3,
        title: "Song & Title".into(),
        url: "https://example.invalid/song?id=1".into(),
        singer: Some("Singer".into()),
        album: Some("Album".into()),
        cover_url: Some("https://example.invalid/cover.jpg".into()),
        data_url: Some("https://example.invalid/stream.mp3".into()),
        low_data_url: Some("https://example.invalid/low.mp3".into()),
        app_id: Some("wx_test-app".into()),
        app_name: Some("Music App".into()),
        mid: Some("mid123".into()),
        duration_ms: Some(215_000),
        lyric: Some("la la".into()),
        ..Default::default()
    }
}

#[test]
fn builds_and_reads_back_a_song_card() {
    let xml = music_card_xml("wxid_sender", &draft()).unwrap();
    assert!(xml.contains("<type>3</type>"));
    assert!(xml.contains("Song &amp; Title"));
    assert_eq!(content_subtype(&xml), 3);
    let card = parse_music_card(&format!("<msg>{xml}</msg>")).unwrap();
    assert_eq!(card.subtype, 3);
    assert_eq!(card.title.as_deref(), Some("Song & Title"));
    assert_eq!(card.singer.as_deref(), Some("Singer"));
    assert_eq!(card.album.as_deref(), Some("Album"));
    assert_eq!(
        card.data_url.as_deref(),
        Some("https://example.invalid/stream.mp3")
    );
    assert_eq!(
        card.low_data_url.as_deref(),
        Some("https://example.invalid/low.mp3")
    );
    assert_eq!(
        card.cover_url.as_deref(),
        Some("https://example.invalid/cover.jpg")
    );
    assert_eq!(card.app_id.as_deref(), Some("wx_test-app"));
    assert_eq!(card.app_name.as_deref(), Some("Music App"));
    assert_eq!(card.mid.as_deref(), Some("mid123"));
    assert_eq!(card.duration_ms, Some(215_000));
    assert_eq!(card.lyric.as_deref(), Some("la la"));
}

#[test]
fn builds_and_reads_back_a_music_video_card() {
    let mut d = draft();
    d.subtype = 76;
    d.mv_object_id = Some("obj_1".into());
    d.mv_nonce_id = Some("nonce_2".into());
    d.mv_maker_nickname = Some("Maker".into());
    d.mv_operation_url = Some("https://example.invalid/op".into());
    let xml = music_card_xml("wxid_sender", &d).unwrap();
    assert_eq!(content_subtype(&xml), 76);
    let card = parse_music_card(&format!("<msg>{xml}</msg>")).unwrap();
    assert_eq!(card.subtype, 76);
    assert_eq!(card.mv_object_id.as_deref(), Some("obj_1"));
    assert_eq!(card.mv_nonce_id.as_deref(), Some("nonce_2"));
    assert_eq!(card.mv_maker_nickname.as_deref(), Some("Maker"));
    assert_eq!(
        card.mv_operation_url.as_deref(),
        Some("https://example.invalid/op")
    );
}

#[test]
fn rejects_bad_drafts() {
    let bad = |f: fn(&mut MusicCardDraft)| {
        let mut d = draft();
        f(&mut d);
        assert!(music_card_xml("wxid_sender", &d).is_err());
    };
    bad(|d| d.subtype = 5);
    bad(|d| d.title.clear());
    bad(|d| d.title = " padded ".into());
    bad(|d| d.url = "javascript:alert(1)".into());
    bad(|d| d.url = "https://user:pw@example.invalid/".into());
    bad(|d| d.data_url = Some("ftp://example.invalid/a.mp3".into()));
    bad(|d| d.cover_url = Some("not a url".into()));
    bad(|d| d.app_id = Some("bad id!".into()));
    bad(|d| d.duration_ms = Some(0));
    bad(|d| d.singer = Some("line\u{0}break".into()));
    assert!(music_card_xml("", &draft()).is_err());
}

#[test]
fn ignores_other_subtypes_and_unsafe_addresses() {
    let link = "<msg><appmsg><title>t</title><type>5</type><url>https://example.invalid/</url></appmsg></msg>";
    assert!(parse_music_card(link).is_none());
    assert_eq!(content_subtype(link), 5);
    let unsafe_card = "<msg><appmsg><title>t</title><type>3</type><url>javascript:x</url>\
        <dataurl>file:///etc/passwd</dataurl></appmsg></msg>";
    let card = parse_music_card(unsafe_card).unwrap();
    assert_eq!(card.title.as_deref(), Some("t"));
    assert!(card.url.is_none() && card.data_url.is_none());
    assert!(parse_music_card("<msg><appmsg><type>3</type></appmsg></msg>").is_none());
    assert!(parse_music_card("not xml").is_none());
}
