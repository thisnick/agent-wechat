use super::*;
use crate::protobuf as p;

fn draft() -> MusicCardDraft {
    MusicCardDraft {
        subtype: SUBTYPE_MUSIC,
        title: "Song & Title".into(),
        url: "https://example.invalid/song?id=1".into(),
        singer: Some("Singer".into()),
        album: Some("Album".into()),
        cover_url: Some("https://example.invalid/cover.jpg".into()),
        data_url: Some("https://example.invalid/stream.mp3".into()),
        low_data_url: Some("https://example.invalid/low.mp3".into()),
        low_url: Some("https://example.invalid/m/song".into()),
        app_id: Some("wx_test-app".into()),
        mid: Some("mid123".into()),
        duration: Some(215_000),
        lyric: Some("la la".into()),
        ..Default::default()
    }
}

fn video_draft() -> MusicCardDraft {
    MusicCardDraft {
        subtype: SUBTYPE_MUSIC_VIDEO,
        title: "Video".into(),
        url: "https://example.invalid/mv".into(),
        singer: Some("Singer".into()),
        cover_url: Some("https://example.invalid/cover.jpg".into()),
        app_id: Some("wx_test-app".into()),
        duration: Some(215),
        mv_object_id: Some("obj_1".into()),
        mv_nonce_id: Some("nonce_2".into()),
        mv_maker_nickname: Some("Maker".into()),
        mv_maker_username: Some("v2_maker@finder".into()),
        mv_operation_url: Some("https://example.invalid/op".into()),
        ..Default::default()
    }
}

/// The `<appmsg>` children every card here shares, written from the tag layout of the official
/// Linux 4.1.13.26 client's app message writer (which also writes a pat's), up to `type`.
fn head(title: &str, singer: &str, subtype: u32) -> String {
    format!(
        concat!(
            "<appmsg appid=\"wx_test-app\" sdkver=\"0\"><title>{}</title><des>{}</des>",
            "<action>view</action><type>{}</type><showtype>0</showtype><soundtype>0</soundtype>",
        ),
        title, singer, subtype
    )
}

/// A sent song card, written by hand from the tag layout of the official Linux 4.1.13.26
/// client's forward of a song card (not produced by our encoder), without the empty
/// `<tingListenItem>` the forward adds. Values are synthetic.
const SENT_SONG_TAIL: &str = concat!(
    "<mediatagname></mediatagname><messageext></messageext><messageaction></messageaction>",
    "<content></content><contentattr>0</contentattr>",
    "<url>https://example.invalid/song?id=1</url><lowurl>https://example.invalid/m/song</lowurl>",
    "<dataurl>https://example.invalid/stream.mp3</dataurl>",
    "<lowdataurl>https://example.invalid/low.mp3</lowdataurl>",
    "<songalbumurl>https://example.invalid/cover.jpg</songalbumurl><songlyric>la la</songlyric>",
    "<template_id></template_id>",
    "<appattach><totallen>0</totallen><attachid></attachid><emoticonmd5></emoticonmd5>",
    "<fileext></fileext><aeskey></aeskey></appattach>",
    "<extinfo></extinfo><sourceusername></sourceusername><sourcedisplayname></sourcedisplayname>",
    "<thumburl>https://example.invalid/cover.jpg</thumburl><md5></md5><statextstr></statextstr>",
    "<musicShareItem><mid>mid123</mid><mvSingerName>Singer</mvSingerName>",
    "<mvAlbumName>Album</mvAlbumName><musicDuration>215000</musicDuration></musicShareItem>",
    "</appmsg><fromusername>wxid_sender</fromusername>",
);

/// A sent music-video card, written by hand: the song card's layout with type `76` and a
/// `<musicShareItem>` in the order the official Moments codec writes these tags. Sending one goes
/// beyond the Linux client, which can't send this subtype. Values are synthetic.
const SENT_VIDEO_TAIL: &str = concat!(
    "<mediatagname></mediatagname><messageext></messageext><messageaction></messageaction>",
    "<content></content><contentattr>0</contentattr>",
    "<url>https://example.invalid/mv</url><lowurl></lowurl><dataurl></dataurl>",
    "<lowdataurl></lowdataurl><songalbumurl>https://example.invalid/cover.jpg</songalbumurl>",
    "<songlyric></songlyric><template_id></template_id>",
    "<appattach><totallen>0</totallen><attachid></attachid><emoticonmd5></emoticonmd5>",
    "<fileext></fileext><aeskey></aeskey></appattach>",
    "<extinfo></extinfo><sourceusername></sourceusername><sourcedisplayname></sourcedisplayname>",
    "<thumburl>https://example.invalid/cover.jpg</thumburl><md5></md5><statextstr></statextstr>",
    "<musicShareItem><mvObjectId>obj_1</mvObjectId><mvNonceId>nonce_2</mvNonceId>",
    "<mvCoverUrl>https://example.invalid/cover.jpg</mvCoverUrl>",
    "<mvMakerFinderNickname>Maker</mvMakerFinderNickname>",
    "<mvMakerFinderUsername>v2_maker@finder</mvMakerFinderUsername>",
    "<mvSingerName>Singer</mvSingerName><musicDuration>215</musicDuration>",
    "<mvOperationUrl>https://example.invalid/op</mvOperationUrl>",
    "<appIdForSourceDisplay>wx_test-app</appIdForSourceDisplay></musicShareItem>",
    "</appmsg><fromusername>wxid_sender</fromusername>",
);

/// A received song card: the tag layout of the official Linux 4.1.13.26 client's song card
/// reader, including all nine `<musicShareItem>` tags it reads, inside the `<msg>` wrapper that
/// received app messages carry. Written by hand; values are synthetic.
const RECEIVED_SONG: &str = concat!(
    "<?xml version=\"1.0\"?>\n<msg>\n\t<appmsg appid=\"wx_music_app\" sdkver=\"0\">\n",
    "\t\t<title>Received Song</title>\n\t\t<des>Des Singer</des>\n\t\t<action>view</action>\n",
    "\t\t<type>3</type>\n\t\t<showtype>0</showtype>\n\t\t<content />\n",
    "\t\t<url>https://example.invalid/page</url>\n\t\t<lowurl>https://example.invalid/low-page</lowurl>\n",
    "\t\t<dataurl>https://example.invalid/hq.mp3</dataurl>\n",
    "\t\t<lowdataurl>https://example.invalid/lq.mp3</lowdataurl>\n",
    "\t\t<songalbumurl>https://example.invalid/album.jpg</songalbumurl>\n",
    "\t\t<songlyric>[00:01.00]line</songlyric>\n",
    "\t\t<appattach>\n\t\t\t<totallen>0</totallen>\n\t\t\t<attachid />\n\t\t</appattach>\n",
    "\t\t<sourcedisplayname>Display Name</sourcedisplayname>\n",
    "\t\t<thumburl>https://example.invalid/thumb.jpg</thumburl>\n",
    "\t\t<musicShareItem>\n\t\t\t<mvCoverUrl>https://example.invalid/mv-cover.jpg</mvCoverUrl>\n",
    "\t\t\t<mvSingerName>Item Singer</mvSingerName>\n\t\t\t<mvAlbumName>Item Album</mvAlbumName>\n",
    "\t\t\t<mvMusicGenre>Pop</mvMusicGenre>\n\t\t\t<mvIssueDate>0</mvIssueDate>\n",
    "\t\t\t<mvIdentification />\n\t\t\t<mvExtInfo />\n\t\t\t<musicDuration>215000</musicDuration>\n",
    "\t\t\t<mid>mid_received</mid>\n\t\t</musicShareItem>\n",
    "\t</appmsg>\n\t<fromusername>wxid_friend</fromusername>\n\t<scene>0</scene>\n",
    "\t<appinfo>\n\t\t<version>1</version>\n\t\t<appname>Music App</appname>\n\t</appinfo>\n",
    "\t<commenturl />\n</msg>",
);

/// A received music-video card with the Moments `<musicShareItem>` tags. The official Linux
/// client can't show this subtype, so its layout here is an assumption. Values are synthetic.
const RECEIVED_VIDEO: &str = concat!(
    "<msg><appmsg appid=\"wx_music_app\" sdkver=\"0\"><title>MV</title><type>76</type>",
    "<url>https://example.invalid/mv</url>",
    "<musicShareItem><mvObjectId>obj_9</mvObjectId><mvNonceId>nonce_9</mvNonceId>",
    "<mvMakerFinderNickname>Maker</mvMakerFinderNickname>",
    "<mvMakerFinderUsername>v2_maker@finder</mvMakerFinderUsername>",
    "<mvSingerName>Singer</mvSingerName><musicDuration>215</musicDuration>",
    "<mvOperationUrl>https://example.invalid/op</mvOperationUrl><mid>mid_mv</mid>",
    "<appIdForSourceDisplay>wx_music_app</appIdForSourceDisplay></musicShareItem>",
    "</appmsg><fromusername>wxid_friend</fromusername></msg>",
);

#[test]
fn sends_a_song_card_in_the_official_forward_layout() {
    let xml = music_card_xml("wxid_sender", &draft()).unwrap();
    let expected = head("Song &amp; Title", "Singer", 3) + SENT_SONG_TAIL;
    assert_eq!(xml, expected);
    // The wire XML has no `<msg>` wrapper and no `<appinfo>`, and only the four song tags.
    assert!(!xml.contains("<msg>") && !xml.contains("<appinfo>"));
    assert!(!xml.contains("mvCoverUrl") && !xml.contains("musicGenre"));
}

#[test]
fn a_song_card_without_song_details_has_no_music_share_item() {
    let bare = MusicCardDraft {
        subtype: SUBTYPE_MUSIC,
        title: "Song".into(),
        url: "https://example.invalid/s".into(),
        ..Default::default()
    };
    let xml = music_card_xml("wxid_sender", &bare).unwrap();
    assert!(xml.contains("<type>3</type>") && xml.contains(r#"<appmsg appid="" sdkver="0">"#));
    assert!(!xml.contains("musicShareItem") && !xml.contains("tingListenItem"));
    // A song card without a length leaves `musicDuration` out instead of writing 0, and never
    // carries the forward's empty `<tingListenItem>`.
    let mut with_mid = bare.clone();
    with_mid.mid = Some("m".into());
    let xml = music_card_xml("wxid_sender", &with_mid).unwrap();
    assert!(xml.contains("<mvAlbumName></mvAlbumName></musicShareItem>"));
    assert!(!xml.contains("musicDuration") && !xml.contains("tingListenItem"));
    assert_eq!(
        parse_music_card(&format!("<msg>{xml}</msg>"))
            .unwrap()
            .duration,
        None
    );
}

#[test]
fn sends_a_music_video_card_with_the_moments_tags() {
    let xml = music_card_xml("wxid_sender", &video_draft()).unwrap();
    assert_eq!(xml, head("Video", "Singer", 76) + SENT_VIDEO_TAIL);
    assert!(!xml.contains("tingListenItem"));
}

#[test]
fn sent_cards_read_back() {
    let card = parse_music_card(&format!(
        "<msg>{}</msg>",
        music_card_xml("wxid_sender", &draft()).unwrap()
    ))
    .unwrap();
    assert_eq!(card.subtype, 3);
    assert_eq!(card.title.as_deref(), Some("Song & Title"));
    assert_eq!(card.singer.as_deref(), Some("Singer"));
    assert_eq!(card.album.as_deref(), Some("Album"));
    assert_eq!(card.duration, Some(215_000));
    assert_eq!(card.app_id.as_deref(), Some("wx_test-app"));
    assert_eq!(card.app_name, None);
    let video = parse_music_card(&format!(
        "<msg>{}</msg>",
        music_card_xml("wxid_sender", &video_draft()).unwrap()
    ))
    .unwrap();
    assert_eq!(video.subtype, 76);
    assert_eq!(video.mv_object_id.as_deref(), Some("obj_1"));
    assert_eq!(video.mv_maker_username.as_deref(), Some("v2_maker@finder"));
}

#[test]
fn reads_a_received_song_card() {
    let card = parse_music_card(RECEIVED_SONG).unwrap();
    assert_eq!(card.subtype, 3);
    assert_eq!(card.title.as_deref(), Some("Received Song"));
    // The `musicShareItem` singer comes before `des`.
    assert_eq!(card.singer.as_deref(), Some("Item Singer"));
    assert_eq!(card.album.as_deref(), Some("Item Album"));
    // `songalbumurl` is the cover; `mvCoverUrl` is not read for it.
    assert_eq!(card.cover(), Some("https://example.invalid/album.jpg"));
    assert_eq!(
        card.thumbnail_url.as_deref(),
        Some("https://example.invalid/thumb.jpg")
    );
    assert_eq!(
        card.data_url.as_deref(),
        Some("https://example.invalid/hq.mp3")
    );
    assert_eq!(
        card.low_data_url.as_deref(),
        Some("https://example.invalid/lq.mp3")
    );
    assert_eq!(card.url.as_deref(), Some("https://example.invalid/page"));
    assert_eq!(
        card.low_url.as_deref(),
        Some("https://example.invalid/low-page")
    );
    assert_eq!(card.app_id.as_deref(), Some("wx_music_app"));
    assert_eq!(card.app_name.as_deref(), Some("Music App"));
    assert_eq!(card.mid.as_deref(), Some("mid_received"));
    assert_eq!(card.duration, Some(215_000));
    assert_eq!(card.lyric.as_deref(), Some("[00:01.00]line"));
    assert_eq!(card.mv_object_id, None);
}

#[test]
fn reading_falls_back_as_the_official_client_does() {
    let card = parse_music_card(concat!(
        "<msg><appmsg><type>3</type><des>Des Singer</des>",
        "<lowurl>https://example.invalid/low-page</lowurl>",
        "<streamdataurl>https://example.invalid/stream.mp3</streamdataurl>",
        "<thumburl>https://example.invalid/thumb.jpg</thumburl>",
        "<sourcedisplayname>Display Name</sourcedisplayname>",
        "<musicShareItem><mvAlbumName>Album Title</mvAlbumName></musicShareItem>",
        "</appmsg></msg>",
    ))
    .unwrap();
    assert_eq!(card.title.as_deref(), Some("Album Title"));
    assert_eq!(card.singer.as_deref(), Some("Des Singer"));
    assert_eq!(
        card.url.as_deref(),
        Some("https://example.invalid/low-page")
    );
    assert_eq!(card.cover_url, None);
    assert_eq!(card.cover(), Some("https://example.invalid/thumb.jpg"));
    assert_eq!(card.app_name.as_deref(), Some("Display Name"));
    // `streamdataurl` is not part of a chat card.
    assert_eq!(card.data_url, None);
    let low_only = parse_music_card(
        "<msg><appmsg><type>3</type><title>t</title>\
         <lowdataurl>https://example.invalid/lq.mp3</lowdataurl></appmsg></msg>",
    )
    .unwrap();
    assert_eq!(
        low_only.data_url.as_deref(),
        Some("https://example.invalid/lq.mp3")
    );
}

#[test]
fn reads_a_received_music_video_card() {
    let card = parse_music_card(RECEIVED_VIDEO).unwrap();
    assert_eq!(card.subtype, 76);
    assert_eq!(card.title.as_deref(), Some("MV"));
    assert_eq!(card.singer.as_deref(), Some("Singer"));
    assert_eq!(card.mid.as_deref(), Some("mid_mv"));
    assert_eq!(card.duration, Some(215));
    assert_eq!(card.mv_object_id.as_deref(), Some("obj_9"));
    assert_eq!(card.mv_nonce_id.as_deref(), Some("nonce_9"));
    assert_eq!(card.mv_maker_nickname.as_deref(), Some("Maker"));
    assert_eq!(card.mv_maker_username.as_deref(), Some("v2_maker@finder"));
    assert_eq!(
        card.mv_operation_url.as_deref(),
        Some("https://example.invalid/op")
    );
    // The music-video tags are not read from a song card.
    let song = parse_music_card(&RECEIVED_VIDEO.replace("<type>76</type>", "<type>3</type>"));
    let song = song.unwrap();
    assert_eq!(song.mid.as_deref(), Some("mid_mv"));
    assert_eq!(song.mv_object_id, None);
    assert_eq!(song.mv_operation_url, None);
}

#[test]
fn rejects_bad_drafts() {
    let bad = |f: fn(&mut MusicCardDraft)| {
        let mut d = draft();
        f(&mut d);
        assert!(music_card_xml("wxid_sender", &d).is_err());
    };
    bad(|d| d.subtype = 5);
    bad(|d| d.subtype = 0);
    bad(|d| d.title.clear());
    bad(|d| d.title = " padded ".into());
    bad(|d| d.url = "javascript:alert(1)".into());
    bad(|d| d.url = "https://user:pw@example.invalid/".into());
    bad(|d| d.data_url = Some("ftp://example.invalid/a.mp3".into()));
    bad(|d| d.cover_url = Some("not a url".into()));
    // The cover is also the thumbnail address, so it takes the link-thumbnail check.
    bad(|d| d.cover_url = Some("https://example.invalid:8443/c.jpg".into()));
    bad(|d| d.cover_url = Some("https://example.invalid/c.jpg#x".into()));
    bad(|d| d.cover_url = Some("http://127.0.0.1/c.jpg".into()));
    bad(|d| d.app_id = Some("bad id!".into()));
    bad(|d| d.singer = Some("line\u{0}break".into()));
    bad(|d| d.mv_object_id = Some("obj".into()));
    assert!(music_card_xml("", &draft()).is_err());
    let mut video = video_draft();
    video.mv_nonce_id = None;
    assert!(music_card_xml("wxid_sender", &video).is_err());
}

#[test]
fn ignores_other_subtypes_and_unsafe_addresses() {
    let link = "<msg><appmsg><title>t</title><type>5</type><url>https://example.invalid/</url></appmsg></msg>";
    assert!(parse_music_card(link).is_none());
    let unsafe_card = "<msg><appmsg><title>t</title><type>3</type><url>javascript:x</url>\
        <dataurl>file:///etc/passwd</dataurl></appmsg></msg>";
    let card = parse_music_card(unsafe_card).unwrap();
    assert_eq!(card.title.as_deref(), Some("t"));
    assert!(card.url.is_none() && card.data_url.is_none());
    assert!(parse_music_card("<msg><appmsg><type>3</type></appmsg></msg>").is_none());
    assert!(parse_music_card("not xml").is_none());
}

/// A link card goes out with AppMsg type 5 whatever its content: the send request does not read
/// the subtype from the XML. Music cards go through the app message request with their own type.
#[test]
fn link_card_requests_keep_app_msg_type_5() {
    let state = crate::AccountState {
        schema: 1,
        device: crate::DeviceProfile {
            device_id: vec![1; 16],
            device_type: "UnifiedPCLinux synthetic x86_64".into(),
            client_version: -227_271_398,
        },
        uin: 123,
        own_username: "wxid_sender".into(),
        cookie: vec![],
        session_key: vec![1; 16],
        request_key: vec![],
        response_key: vec![],
        auto_auth_key: vec![],
        key_info: vec![],
        database_password: vec![],
        auth_snapshot: Default::default(),
        long_host: "long.weixin.qq.com".into(),
        short_host: "short.weixin.qq.com".into(),
    };
    let app_type = |raw: Vec<u8>| {
        let outer = p::decode(&raw).unwrap();
        p::scalar(&p::decode(p::data(&outer, 2).unwrap()).unwrap(), 5).unwrap()
    };
    let song = music_card_xml("wxid_sender", &draft()).unwrap();
    let share = |content: &str| {
        crate::media_send::share_send_request(&state, "peer", "client", 1, content).unwrap()
    };
    assert_eq!(app_type(share(&song)), 5);
    let link =
        crate::media_send::share_xml("wxid_sender", "t", "https://example.invalid/", None, None)
            .unwrap();
    assert_eq!(app_type(share(&link)), 5);
    let params = crate::forward::AppMsgSendParams {
        destination: "peer".into(),
        client_id: "client".into(),
        created_at: 1,
        subtype: SUBTYPE_MUSIC,
        content_xml: song,
        md5: None,
        file_type: None,
        msg_forward_type: 2,
    };
    let music = crate::forward::app_msg_send_request(&state, &params).unwrap();
    assert_eq!(app_type(music), 3);
}
