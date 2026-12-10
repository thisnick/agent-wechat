//! Channels posts and live streams in the stored form. Each post is given as
//! server post XML and written by [`stage_moment`]. The expected
//! `<ContentObject>` of each is written by hand from the element layout the
//! official Linux 4.1.13.26 client stores in `SnsTimeLine.content` (its
//! serializer's child order and empty-element rules), not produced by our
//! writer. Values are synthetic.
use super::*;
use crate::{initialize_profile, ProfileReader, ReadOptions, WriteOptions};

fn stored(content: &str) -> String {
    stored_with(content, "")
}

/// The stored row of a post whose `<TimelineObject>` also holds `timeline`.
fn stored_with(content: &str, timeline: &str) -> String {
    let xml = format!(
        "<TimelineObject><id>1</id><username>wxid_author</username><createTime>5</createTime>\
         <contentDesc>text</contentDesc><ContentObject>{content}</ContentObject>{timeline}</TimelineObject>"
    );
    let object = MomentObject {
        id: 14_200_000_000_000_000_601,
        create_time: 5,
        object_desc: xml.into_bytes(),
        ..Default::default()
    };
    stage_moment(&object, true).unwrap().content.unwrap()
}

/// The stored `<ContentObject>` element of a row.
fn content_object(row: &str) -> &str {
    let start = row.find("<ContentObject>").unwrap();
    let end = row.find("</ContentObject>").unwrap() + "</ContentObject>".len();
    &row[start..end]
}

fn card(row: &str) -> MomentCard {
    MomentCard::parse(row).unwrap().unwrap()
}

/// A live stream the server sent as `<finderLive>`, with its children out of
/// order, an empty one, names the store does not keep and an invite-only
/// child.
const LIVE: &str = concat!(
    "<contentStyle>34</contentStyle><title>Live</title><finderLive><nickname>Host</nickname>",
    "<finderLiveID>14539281726354910283</finderLiveID><finderObjectID>14200000000000000777</finderObjectID>",
    "<finderUsername>v2_sample@finder</finderUsername><finderNonceID>9876543210_0_0_2_2_0</finderNonceID>",
    "<headUrl></headUrl><desc>Evening set &amp; chat</desc><liveStatus>1</liveStatus><extFlag>2</extFlag>",
    "<liveSourceTypeStr>3</liveSourceTypeStr><ecSource>shop</ecSource><authIconType>1</authIconType>",
    "<authIconTypeStr>1</authIconTypeStr><authIconUrl>https://finder.invalid/auth.png</authIconUrl>",
    "<liveMicId>mic_1</liveMicId><media><height>1280</height><width>720</width>",
    "<coverUrl>https://finder.invalid/cover.jpg</coverUrl></media></finderLive>",
);

/// `LIVE` as stored: the common children in the serializer's order, then
/// `<finderLive>`'s own (`liveStatus`, `authIconUrl`, `authIconTypeStr` and an
/// always-written `<media>` with the cover and both sizes). `<coverUrl>` and
/// `<media><coverUrl>` are written from one field.
const LIVE_STORED: &str = concat!(
    "<ContentObject><title>Live</title><type>34</type><contentSubStyle>0</contentSubStyle><mediaList/>",
    "<finderLive><finderLiveID>14539281726354910283</finderLiveID><finderUsername>v2_sample@finder</finderUsername>",
    "<finderObjectID>14200000000000000777</finderObjectID><finderNonceID>9876543210_0_0_2_2_0</finderNonceID>",
    "<coverUrl>https://finder.invalid/cover.jpg</coverUrl><nickname>Host</nickname>",
    "<desc>Evening set &amp; chat</desc><liveStatus>1</liveStatus>",
    "<authIconUrl>https://finder.invalid/auth.png</authIconUrl><authIconTypeStr>1</authIconTypeStr>",
    "<media><coverUrl>https://finder.invalid/cover.jpg</coverUrl><width>720</width><height>1280</height></media>",
    "</finderLive></ContentObject>",
);

#[test]
fn a_live_stream_sent_as_finder_live_keeps_that_form() {
    let row = stored(LIVE);
    assert_eq!(content_object(&row), LIVE_STORED);
    let card = card(&row);
    assert_eq!(card.kind, MomentCardKind::ChannelsLive);
    assert_eq!(
        (card.title.as_str(), card.source.as_str()),
        ("Evening set & chat", "Host")
    );
    assert_eq!(card.item_id, "14539281726354910283");
    assert_eq!(card.cover_url, "https://finder.invalid/cover.jpg");
    assert_eq!(card.live_status, "1");
    assert!(MomentPost::parse(&row).unwrap().finder_feed.is_none());
}

#[test]
fn finder_live_always_has_its_media_element() {
    let row = stored(
        "<contentStyle>34</contentStyle><finderLive><finderLiveID>1</finderLiveID>\
         <coverUrl>https://finder.invalid/c.jpg</coverUrl></finderLive>",
    );
    assert!(
        row.contains(
            "<mediaList/><finderLive><finderLiveID>1</finderLiveID>\
             <coverUrl>https://finder.invalid/c.jpg</coverUrl><media><coverUrl>https://finder.invalid/c.jpg</coverUrl>\
             <width>0</width><height>0</height></media></finderLive></ContentObject>"
        ),
        "{row}"
    );
    let row = stored("<contentStyle>34</contentStyle><finderLive/>");
    assert!(
        row.contains("<finderLive><media><width>0</width><height>0</height></media></finderLive>"),
        "{row}"
    );
    // No live ID: no card.
    assert_eq!(MomentCard::parse(&row).unwrap(), None);
}

#[test]
fn a_media_cover_replaces_the_direct_cover_whenever_it_is_there() {
    let live = |inner: &str| {
        stored(&format!(
            "<contentStyle>34</contentStyle><finderLive><finderLiveID>1</finderLiveID>\
             <coverUrl>https://finder.invalid/direct.jpg</coverUrl>{inner}</finderLive>"
        ))
    };
    // Both given: `<media><coverUrl>` fills the one stored field. Sizes are
    // read as signed numbers and written as unsigned ones.
    let row = live(
        "<media><coverUrl>https://finder.invalid/media.jpg</coverUrl>\
         <width>-1</width><height>1280</height></media>",
    );
    assert!(
        row.contains(
            "<finderLive><finderLiveID>1</finderLiveID><coverUrl>https://finder.invalid/media.jpg</coverUrl>\
             <media><coverUrl>https://finder.invalid/media.jpg</coverUrl><width>4294967295</width>\
             <height>1280</height></media></finderLive>"
        ),
        "{row}"
    );
    assert_eq!(card(&row).cover_url, "https://finder.invalid/media.jpg");
    // An empty `<media><coverUrl>`, in either spelling, still replaces it,
    // leaving no cover.
    for empty in ["<coverUrl/>", "<coverUrl></coverUrl>"] {
        let row = live(&format!("<media>{empty}</media>"));
        assert!(
            row.contains(
                "<finderLive><finderLiveID>1</finderLiveID>\
                 <media><width>0</width><height>0</height></media></finderLive>"
            ),
            "{row}"
        );
        assert_eq!(card(&row).cover_url, "");
    }
    // `<media>` without a cover leaves the direct one.
    let row = live("<media><width>720</width></media>");
    assert!(
        row.contains(
            "<coverUrl>https://finder.invalid/direct.jpg</coverUrl><media>\
             <coverUrl>https://finder.invalid/direct.jpg</coverUrl><width>720</width><height>0</height></media>"
        ),
        "{row}"
    );
}

#[test]
fn a_live_stream_sent_as_an_invite_keeps_that_form() {
    let content = concat!(
        "<contentStyle>34</contentStyle><finderLiveInvite><finderLiveID>14539281726354910283</finderLiveID>",
        "<finderUsername>v2_sample@finder</finderUsername><finderObjectID>14200000000000000777</finderObjectID>",
        "<finderNonceID>n</finderNonceID><coverUrl>https://finder.invalid/cover.jpg</coverUrl>",
        "<nickname>Host</nickname><headUrl>https://finder.invalid/head.jpg</headUrl><desc>Live now</desc>",
        "<liveStatus>1</liveStatus><authIconUrl>https://finder.invalid/auth.png</authIconUrl>",
        "<authIconTypeStr>1</authIconTypeStr><media><coverUrl>https://finder.invalid/other.jpg</coverUrl>",
        "<width>720</width><height>1280</height></media>",
        "<liveMicSdkUserId>sdk_user</liveMicSdkUserId><liveMicId>mic_1</liveMicId></finderLiveInvite>",
    );
    // The common children, then the invite's own (`liveMicId`,
    // `liveMicSdkUserId`); `<finderLive>`'s are not written here, and an
    // invite's `<media>` is not read, so its cover stays the direct one.
    let expected = concat!(
        "<ContentObject><type>34</type><contentSubStyle>0</contentSubStyle><mediaList/>",
        "<finderLiveInvite><finderLiveID>14539281726354910283</finderLiveID>",
        "<finderUsername>v2_sample@finder</finderUsername><finderObjectID>14200000000000000777</finderObjectID>",
        "<finderNonceID>n</finderNonceID><coverUrl>https://finder.invalid/cover.jpg</coverUrl>",
        "<nickname>Host</nickname><headUrl>https://finder.invalid/head.jpg</headUrl><desc>Live now</desc>",
        "<liveMicId>mic_1</liveMicId><liveMicSdkUserId>sdk_user</liveMicSdkUserId></finderLiveInvite>",
        "</ContentObject>",
    );
    let row = stored(content);
    assert_eq!(content_object(&row), expected);
    let card = card(&row);
    assert_eq!(
        (card.kind, card.title.as_str(), card.item_id.as_str()),
        (
            MomentCardKind::ChannelsLive,
            "Live now",
            "14539281726354910283"
        )
    );
    assert_eq!(card.cover_url, "https://finder.invalid/cover.jpg");
}

#[test]
fn an_invite_with_no_child_is_written_self_closing() {
    // Every invite child is optional, and pugixml writes an element without
    // children as `<tag/>`; `<finderLive>` always has its `<media>`.
    for invite in [
        "<finderLiveInvite/>",
        "<finderLiveInvite><liveStatus>1</liveStatus><media><width>1</width></media></finderLiveInvite>",
    ] {
        let row = stored(&format!("<contentStyle>34</contentStyle>{invite}"));
        assert!(
            row.contains("<mediaList/><finderLiveInvite/></ContentObject>"),
            "{row}"
        );
        assert_eq!(MomentCard::parse(&row).unwrap(), None);
    }
}

#[test]
fn live_and_channels_authors_prefer_the_finder_feed() {
    let live = "<finderLive><finderLiveID>42</finderLiveID><nickname>Host</nickname></finderLive>";
    let feed = "<finderFeed><nickname>Author</nickname></finderFeed>";
    // Types 34 and 28 name `<finderFeed>`'s author when there is one, else
    // the live stream's.
    let row = stored(&format!("<contentStyle>34</contentStyle>{live}{feed}"));
    assert_eq!(card(&row).source, "Author");
    let row = stored(&format!("<contentStyle>34</contentStyle>{live}"));
    assert_eq!(card(&row).source, "Host");
    let row = stored(&format!("<contentStyle>28</contentStyle>{live}"));
    let author = MomentPost::parse(&row)
        .unwrap()
        .finder_feed
        .unwrap()
        .nickname;
    assert_eq!(author, "Host");
    let row = stored(&format!("<contentStyle>28</contentStyle>{live}{feed}"));
    let author = MomentPost::parse(&row)
        .unwrap()
        .finder_feed
        .unwrap()
        .nickname;
    assert_eq!(author, "Author");
    // The Channels author replaces the posting app's name; an empty
    // `<finderFeed>` author leaves it.
    let app = "<appInfo><appName>App</appName></appInfo>";
    let row = stored_with(&format!("<contentStyle>34</contentStyle>{live}{feed}"), app);
    assert_eq!(card(&row).source, "Author");
    let empty = "<finderFeed><desc>D</desc></finderFeed>";
    let row = stored_with(
        &format!("<contentStyle>34</contentStyle>{live}{empty}"),
        app,
    );
    assert_eq!(card(&row).source, "App");
}

#[test]
fn an_invite_replaces_finder_live_in_its_place() {
    // The live stream comes after the Channels parts and before the Ting
    // ones, whatever the server's order; an invite replaces `<finderLive>`.
    let row = stored(
        "<contentStyle>34</contentStyle><tingListenItem><type>1</type></tingListenItem>\
         <finderLiveInvite><finderLiveID>2</finderLiveID></finderLiveInvite>\
         <finderLive><finderLiveID>1</finderLiveID><nickname>A</nickname></finderLive>\
         <finderMegaVideo><objectId>3</objectId></finderMegaVideo>",
    );
    assert_eq!(
        content_object(&row),
        "<ContentObject><type>34</type><contentSubStyle>0</contentSubStyle><mediaList/>\
         <finderMegaVideo><objectId>3</objectId><mediaList/></finderMegaVideo>\
         <finderLiveInvite><finderLiveID>2</finderLiveID></finderLiveInvite>\
         <tingListenItem><type>1</type></tingListenItem></ContentObject>"
    );
    assert_eq!(card(&row).item_id, "2");
}

#[test]
fn channels_posts_are_stored_and_read_by_type() {
    let post = concat!(
        "<contentStyle>28</contentStyle><contentUrl>https://channels.invalid/p</contentUrl><finderFeed>",
        "<desc>Clip &amp; title</desc><nickname>Publisher</nickname>",
        "<objectNonceId>12345678901234567890_0_38_12_4</objectNonceId><objectId>14200000000000000888</objectId>",
        "<feedType>4</feedType><avatar>https://finder.invalid/avatar.jpg</avatar><mediaCount>1</mediaCount>",
        "<username>v2_publisher@finder</username><bizUsername></bizUsername><authIconType>1</authIconType>",
        "<authIconUrl>https://finder.invalid/auth.png</authIconUrl><unknownTag>x</unknownTag><mediaList><media>",
        "<videoPlayDuration>96</videoPlayDuration><coverUrl>https://finder.invalid/cover.jpg</coverUrl>",
        "<thumbUrl>https://finder.invalid/thumb.jpg</thumbUrl><url>https://finder.invalid/video</url>",
        "<mediaType>4</mediaType><width>1080</width><height>1920</height></media></mediaList></finderFeed>",
    );
    let expected = concat!(
        "<ContentObject><contentUrl>https://channels.invalid/p</contentUrl><type>28</type>",
        "<contentSubStyle>0</contentSubStyle><mediaList/><finderFeed><objectId>14200000000000000888</objectId>",
        "<objectNonceId>12345678901234567890_0_38_12_4</objectNonceId><feedType>4</feedType>",
        "<nickname>Publisher</nickname><avatar>https://finder.invalid/avatar.jpg</avatar>",
        "<desc>Clip &amp; title</desc><mediaCount>1</mediaCount><username>v2_publisher@finder</username>",
        "<authIconType>1</authIconType><authIconUrl>https://finder.invalid/auth.png</authIconUrl>",
        "<mediaList><media><mediaType>4</mediaType><url>https://finder.invalid/video</url>",
        "<thumbUrl>https://finder.invalid/thumb.jpg</thumbUrl><width>1080</width><height>1920</height>",
        "<coverUrl>https://finder.invalid/cover.jpg</coverUrl><videoPlayDuration>96</videoPlayDuration>",
        "</media></mediaList></finderFeed></ContentObject>",
    );
    let row = stored(post);
    assert_eq!(content_object(&row), expected);
    let feed = MomentPost::parse(&row).unwrap().finder_feed.unwrap();
    assert_eq!(
        (feed.nickname.as_str(), feed.desc.as_str()),
        ("Publisher", "Clip & title")
    );
    assert_eq!(MomentCard::parse(&row).unwrap(), None);

    let long = concat!(
        "<contentStyle>36</contentStyle><finderMegaVideo><username>v2_publisher@finder</username>",
        "<objectId>14200000000000000889</objectId><desc>Long</desc><mediaList><media>",
        "<thumbUrl>https://finder.invalid/t2.jpg</thumbUrl><videoPlayDuration>3600</videoPlayDuration></media>",
        "</mediaList><finder_info><objectNonceId>m_n</objectNonceId></finder_info></finderMegaVideo>",
        "<finderFeed><objectId>14200000000000000888</objectId><nickname>Publisher</nickname><desc>Long video</desc>",
        "<megaVideo><objectNonceId>m_n</objectNonceId><objectId>14200000000000000889</objectId></megaVideo>",
        "</finderFeed>",
    );
    // `<authIconType>` and `<mediaList>` are always written.
    let expected = concat!(
        "<ContentObject><type>36</type><contentSubStyle>0</contentSubStyle><mediaList/>",
        "<finderFeed><objectId>14200000000000000888</objectId><nickname>Publisher</nickname><desc>Long video</desc>",
        "<authIconType>0</authIconType><mediaList/><megaVideo><objectId>14200000000000000889</objectId>",
        "<objectNonceId>m_n</objectNonceId></megaVideo></finderFeed><finderMegaVideo>",
        "<objectId>14200000000000000889</objectId><desc>Long</desc><username>v2_publisher@finder</username>",
        "<mediaList><media><thumbUrl>https://finder.invalid/t2.jpg</thumbUrl>",
        "<videoPlayDuration>3600</videoPlayDuration></media></mediaList>",
        "<finder_info><objectNonceId>m_n</objectNonceId></finder_info></finderMegaVideo></ContentObject>",
    );
    let row = stored(long);
    assert_eq!(content_object(&row), expected);
    let feed = MomentPost::parse(&row).unwrap().finder_feed.unwrap();
    assert_eq!(
        (feed.nickname.as_str(), feed.desc.as_str()),
        ("Publisher", "Long video")
    );

    // A Channels post without `<finderFeed>` is still one.
    let row = stored("<contentStyle>28</contentStyle><title>T</title>");
    let feed = MomentPost::parse(&row).unwrap().finder_feed;
    assert!(feed == Some(MomentFinderFeed::default()));
}

#[test]
fn a_finder_feed_does_not_make_other_types_channels_posts() {
    let feed = "<finderFeed><nickname>N</nickname><desc>D</desc></finderFeed>";
    for content_type in [1, 2, 3, 15, 34] {
        let row = stored(&format!(
            "<contentStyle>{content_type}</contentStyle><title>T</title>{feed}"
        ));
        // The store keeps the element; the type decides what the post is.
        assert!(row.contains("<finderFeed><nickname>N</nickname>"), "{row}");
        let post = MomentPost::parse(&row).unwrap();
        assert_eq!(post.content_type, content_type);
        assert!(post.finder_feed.is_none(), "{content_type}");
        assert_eq!(
            MomentChannelsPost::parse(&row).unwrap(),
            None,
            "{content_type}"
        );
    }
}

/// Independently hand-written `<SnsDataItem>` XML (not produced by
/// `stage_moment`) shaped like a stored type-28 single-video Channels post.
const HAND_WRITTEN_CHANNELS_VIDEO: &str = concat!(
    "<SnsDataItem><TimelineObject><id>14200000000000000901</id><username>wxid_friend</username>",
    "<createTime>1790000100</createTime><contentDesc>watch this</contentDesc><ContentObject>",
    "<type>28</type><contentSubStyle>0</contentSubStyle><mediaList/><finderFeed>",
    "<objectId>18446744073709551000</objectId>",
    "<objectNonceId>12345678901234567890_0_38_12_4_secret-token</objectNonceId>",
    "<feedType>4</feedType><nickname>Studio</nickname><desc>Harbor dusk</desc><mediaCount>1</mediaCount>",
    "<mediaList><media><mediaType>4</mediaType><thumbUrl>https://finder.invalid/secret-thumb.jpg</thumbUrl>",
    "<width>1080</width><height>1920</height><coverUrl>https://finder.invalid/secret-cover.jpg</coverUrl>",
    "<videoPlayDuration>96</videoPlayDuration></media></mediaList></finderFeed>",
    "</ContentObject></TimelineObject><LocalExtraInfo/></SnsDataItem>",
);

#[test]
fn moment_channels_post_parses_single_video_and_redacts_debug() {
    let parsed = MomentChannelsPost::parse(HAND_WRITTEN_CHANNELS_VIDEO)
        .unwrap()
        .unwrap();
    assert_eq!(parsed.cover_url, "https://finder.invalid/secret-cover.jpg");
    assert_eq!((parsed.width, parsed.height), (1080, 1920));
    assert_eq!(parsed.duration_seconds, 96);
    let video = parsed.video.as_ref().unwrap();
    assert_eq!(video.object_id, 18_446_744_073_709_551_000);
    assert_eq!(
        video.object_nonce_id,
        "12345678901234567890_0_38_12_4_secret-token"
    );

    let printed = format!("{parsed:?}");
    assert!(!printed.contains("secret-cover"), "{printed}");
    assert!(!printed.contains("secret-token"), "{printed}");
    assert!(!printed.contains("18446744073709551000"), "{printed}");
    assert!(printed.contains("[redacted]"), "{printed}");
    assert!(
        printed.contains("MomentChannelsVideo(<redacted>)"),
        "{printed}"
    );

    // Falls back to `<thumbUrl>` when `<coverUrl>` is absent or blank.
    let without_cover = HAND_WRITTEN_CHANNELS_VIDEO.replace(
        "<coverUrl>https://finder.invalid/secret-cover.jpg</coverUrl>",
        "<coverUrl>   </coverUrl>",
    );
    let fallback = MomentChannelsPost::parse(&without_cover).unwrap().unwrap();
    assert_eq!(
        fallback.cover_url,
        "https://finder.invalid/secret-thumb.jpg"
    );
    assert_eq!(fallback.duration_seconds, 96);
    assert!(fallback.video.is_some());
}

#[test]
fn moment_channels_post_rejects_non_playable_shapes_while_keeping_cover_and_duration() {
    let long_nonce = format!("12345_{}", "x".repeat(260));
    let two_media = concat!(
        "<media><mediaType>4</mediaType><width>1080</width><height>1920</height>",
        "<coverUrl>https://finder.invalid/secret-cover.jpg</coverUrl>",
        "<videoPlayDuration>96</videoPlayDuration></media>",
        "<media><mediaType>4</mediaType><coverUrl>https://finder.invalid/second.jpg</coverUrl></media>",
    );
    let original_media = concat!(
        "<media><mediaType>4</mediaType><thumbUrl>https://finder.invalid/secret-thumb.jpg</thumbUrl>",
        "<width>1080</width><height>1920</height><coverUrl>https://finder.invalid/secret-cover.jpg</coverUrl>",
        "<videoPlayDuration>96</videoPlayDuration></media>",
    );
    let cases = [
        HAND_WRITTEN_CHANNELS_VIDEO.replace("<feedType>4</feedType>", "<feedType>2</feedType>"),
        HAND_WRITTEN_CHANNELS_VIDEO
            .replace("<mediaCount>1</mediaCount>", "<mediaCount>2</mediaCount>"),
        HAND_WRITTEN_CHANNELS_VIDEO.replace("<mediaType>4</mediaType>", "<mediaType>2</mediaType>"),
        HAND_WRITTEN_CHANNELS_VIDEO.replace(original_media, two_media),
        HAND_WRITTEN_CHANNELS_VIDEO.replace("18446744073709551000", "0"),
        HAND_WRITTEN_CHANNELS_VIDEO.replace("18446744073709551000", "018446744073709551000"),
        HAND_WRITTEN_CHANNELS_VIDEO.replace("12345678901234567890_", "abc_"),
        HAND_WRITTEN_CHANNELS_VIDEO
            .replace("12345678901234567890_0_38_12_4_secret-token", &long_nonce),
        HAND_WRITTEN_CHANNELS_VIDEO.replace(
            "12345678901234567890_0_38_12_4_secret-token",
            "12345_bad&#x7f;nonce",
        ),
        HAND_WRITTEN_CHANNELS_VIDEO.replace(
            "12345678901234567890_0_38_12_4_secret-token",
            "12345_bad\u{0085}nonce",
        ),
        HAND_WRITTEN_CHANNELS_VIDEO.replace(
            "12345678901234567890_0_38_12_4_secret-token",
            "999999999999999999999_0",
        ),
    ];
    for xml in cases {
        let parsed = MomentChannelsPost::parse(&xml).unwrap().unwrap();
        assert!(parsed.video.is_none(), "{xml}");
        assert_eq!(parsed.cover_url, "https://finder.invalid/secret-cover.jpg");
        assert_eq!((parsed.width, parsed.height), (1080, 1920));
        assert_eq!(parsed.duration_seconds, 96);
    }

    // Ambiguous duplicate `<finderFeed>` is never playable.
    let duplicated = HAND_WRITTEN_CHANNELS_VIDEO.replace(
        "</finderFeed>",
        "</finderFeed><finderFeed><objectId>9</objectId></finderFeed>",
    );
    let parsed = MomentChannelsPost::parse(&duplicated).unwrap().unwrap();
    assert!(parsed.video.is_none());

    // Non-Channels type with `<finderFeed>` is ignored.
    let other_type = HAND_WRITTEN_CHANNELS_VIDEO.replace("<type>28</type>", "<type>3</type>");
    assert_eq!(MomentChannelsPost::parse(&other_type).unwrap(), None);
}

#[test]
fn moment_channels_post_extracts_type_36_mega_video_cover_and_duration() {
    let mega_xml = concat!(
        "<SnsDataItem><TimelineObject><id>14200000000000000902</id><username>wxid_friend</username>",
        "<createTime>1790000200</createTime><ContentObject><type>36</type><contentSubStyle>0</contentSubStyle>",
        "<mediaList/><finderFeed><objectId>14200000000000000888</objectId><nickname>Publisher</nickname>",
        "<desc>Long film</desc><mediaList/></finderFeed><finderMegaVideo>",
        "<objectId>14200000000000000889</objectId><mediaList><media>",
        "<thumbUrl>https://finder.invalid/mega-thumb.jpg</thumbUrl>",
        "<width>1920</width><height>1080</height><videoPlayDuration>3600</videoPlayDuration>",
        "</media></mediaList></finderMegaVideo></ContentObject></TimelineObject>",
        "<LocalExtraInfo/></SnsDataItem>",
    );
    let parsed = MomentChannelsPost::parse(mega_xml).unwrap().unwrap();
    assert_eq!(parsed.cover_url, "https://finder.invalid/mega-thumb.jpg");
    assert_eq!((parsed.width, parsed.height), (1920, 1080));
    assert_eq!(parsed.duration_seconds, 3600);
    assert!(parsed.video.is_none());

    // Prefer `<coverUrl>` over `<thumbUrl>` on `<finderMegaVideo>` too.
    let with_cover = mega_xml.replace(
        "<thumbUrl>https://finder.invalid/mega-thumb.jpg</thumbUrl>",
        "<coverUrl>https://finder.invalid/mega-cover.jpg</coverUrl><thumbUrl>https://finder.invalid/mega-thumb.jpg</thumbUrl>",
    );
    let parsed = MomentChannelsPost::parse(&with_cover).unwrap().unwrap();
    assert_eq!(parsed.cover_url, "https://finder.invalid/mega-cover.jpg");
}

#[test]
fn finder_live_status_is_read_into_moment_card() {
    let ended_xml = concat!(
        "<SnsDataItem><TimelineObject><id>14200000000000000903</id><username>wxid_friend</username>",
        "<createTime>1790000300</createTime><ContentObject><type>34</type><mediaList/><finderLive>",
        "<finderLiveID>14539281726354910284</finderLiveID><nickname>Host</nickname>",
        "<desc>Recap stream</desc><liveStatus>2</liveStatus>",
        "<media><width>720</width><height>1280</height></media></finderLive>",
        "</ContentObject></TimelineObject><LocalExtraInfo/></SnsDataItem>",
    );
    let ended = MomentCard::parse(ended_xml).unwrap().unwrap();
    assert_eq!(ended.kind, MomentCardKind::ChannelsLive);
    assert_eq!(ended.live_status, "2");

    // `<finderLiveInvite>` has no `<liveStatus>`.
    let invite_xml = concat!(
        "<SnsDataItem><TimelineObject><id>14200000000000000904</id><username>wxid_friend</username>",
        "<createTime>1790000400</createTime><ContentObject><type>34</type><mediaList/><finderLiveInvite>",
        "<finderLiveID>14539281726354910285</finderLiveID><nickname>Host</nickname>",
        "<desc>Invite</desc></finderLiveInvite></ContentObject></TimelineObject>",
        "<LocalExtraInfo/></SnsDataItem>",
    );
    let invite = MomentCard::parse(invite_xml).unwrap().unwrap();
    assert_eq!(invite.kind, MomentCardKind::ChannelsLive);
    assert_eq!(invite.live_status, "");
}

#[test]
fn profile_reader_moment_channels_posts_reads_stored_rows() {
    let temp = tempfile::tempdir().unwrap();
    let (location, keys, _) = initialize_profile(temp.path(), &[7; 32]).unwrap();
    let options = WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "channels-reader-test".into(),
    };
    let playable_id = 14_200_000_000_000_000_910;
    let text_id = 14_200_000_000_000_000_911;
    let playable_row = StagedMoment {
        tid: playable_id,
        user_name: "wxid_friend".into(),
        content: Some(HAND_WRITTEN_CHANNELS_VIDEO.to_owned()),
    };
    let text_row = stage_moment(
        &MomentObject {
            id: text_id,
            create_time: 1_790_000_101,
            object_desc: b"<TimelineObject><username>wxid_friend</username><ContentObject><contentStyle>2</contentStyle></ContentObject></TimelineObject>".to_vec(),
            ..Default::default()
        },
        true,
    )
    .unwrap();
    apply_moments_page(
        &location,
        &keys,
        &MomentTimeline::Feed,
        0,
        &[playable_row, text_row],
        &options,
    )
    .unwrap();

    let reader = ProfileReader::open(
        location,
        keys,
        ReadOptions {
            stopped_or_consistent_snapshot: true,
            ..Default::default()
        },
    )
    .unwrap();
    let found = reader
        .moment_channels_posts(&[playable_id, text_id, 999])
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].0, playable_id);
    assert_eq!(
        found[0].1.cover_url,
        "https://finder.invalid/secret-cover.jpg"
    );
    assert_eq!(
        found[0].1.video.as_ref().unwrap().object_id,
        18_446_744_073_709_551_000
    );
}

/// Hand-written `<favitem type="20">` XML modeled on official WeChat Linux
/// 4.1.13.26 `favorite.db` storage, not produced by our own encoder. All IDs,
/// names, nonces, and URLs are synthetic.
const OFFICIAL_STYLE_FAVORITE_CHANNELS_VIDEO: &str = concat!(
    "<favitem type=\"20\"><title>Harbor Studio's video</title>",
    "<source sourcetype=\"1\" sourceid=\"wxid_peer#4000000000000000099\">",
    "<fromusr>wxid_peer</fromusr><createtime>1790000500</createtime></source>",
    "<finderFeed><objectId>14200000000000000888</objectId>",
    "<objectNonceId>9876543210_0_38_12_4_secret-fav-nonce</objectNonceId>",
    "<feedType>4</feedType><nickname>Harbor Studio</nickname>",
    "<desc>Dusk ferry crossing</desc><mediaCount>1</mediaCount>",
    "<mediaList><media><mediaType>4</mediaType>",
    "<url>https://finder.invalid/fav-video.mp4</url>",
    "<thumbUrl>https://finder.invalid/secret-fav-thumb.jpg</thumbUrl>",
    "<width>720</width><height>1280</height>",
    "<coverUrl>https://finder.invalid/secret-fav-cover.jpg</coverUrl>",
    "<videoPlayDuration>84</videoPlayDuration></media></mediaList></finderFeed>",
    "<taglist/><tagidlist/></favitem>",
);

#[test]
fn favorite_channels_parses_official_style_video_and_redacts_debug() {
    let parsed = FavoriteChannelsData::parse(OFFICIAL_STYLE_FAVORITE_CHANNELS_VIDEO)
        .unwrap()
        .unwrap();
    assert_eq!(parsed.kind, FavoriteChannelsKind::Video);
    assert_eq!(parsed.object_id, Some(14_200_000_000_000_000_888));
    assert_eq!(parsed.author, "Harbor Studio");
    assert_eq!(parsed.description, "Dusk ferry crossing");
    assert_eq!(
        parsed.cover_url,
        "https://finder.invalid/secret-fav-cover.jpg"
    );
    assert_eq!((parsed.width, parsed.height), (720, 1280));
    assert_eq!(parsed.duration_seconds, 84);
    assert_eq!(parsed.live_status, "");
    let video = parsed.video.as_ref().unwrap();
    assert_eq!(video.object_id, 14_200_000_000_000_000_888);
    assert_eq!(
        video.object_nonce_id,
        "9876543210_0_38_12_4_secret-fav-nonce"
    );

    let printed = format!("{parsed:?}");
    assert!(!printed.contains("14200000000000000888"), "{printed}");
    assert!(!printed.contains("secret-fav-cover"), "{printed}");
    assert!(!printed.contains("secret-fav-nonce"), "{printed}");
    assert!(printed.contains("[redacted]"), "{printed}");
    assert!(
        printed.contains("MomentChannelsVideo(<redacted>)"),
        "{printed}"
    );

    // Non-single-video feedType stays parsed for metadata/cover, but is not playable.
    let multi_photo = OFFICIAL_STYLE_FAVORITE_CHANNELS_VIDEO
        .replace("<feedType>4</feedType>", "<feedType>2</feedType>");
    let parsed = FavoriteChannelsData::parse(&multi_photo).unwrap().unwrap();
    assert_eq!(parsed.kind, FavoriteChannelsKind::Video);
    assert_eq!(parsed.author, "Harbor Studio");
    assert_eq!(
        parsed.cover_url,
        "https://finder.invalid/secret-fav-cover.jpg"
    );
    assert!(parsed.video.is_none());
}

#[test]
fn favorite_channels_parses_live_mega_video_datalist_and_ignores_non_channels() {
    let live_xml = concat!(
        "<favitem type=\"20\"><title>Evening set</title><finderLive>",
        "<finderLiveID>14539281726354990001</finderLiveID>",
        "<finderObjectID>14200000000000000889</finderObjectID>",
        "<nickname>Acoustic Host</nickname><desc>Evening set</desc>",
        "<liveStatus>1</liveStatus>",
        "<media><coverUrl>https://finder.invalid/live-media-cover.jpg</coverUrl>",
        "<width>720</width><height>1280</height></media></finderLive></favitem>",
    );
    let live = FavoriteChannelsData::parse(live_xml).unwrap().unwrap();
    assert_eq!(live.kind, FavoriteChannelsKind::Live);
    assert_eq!(live.object_id, Some(14_200_000_000_000_000_889));
    assert_eq!(live.author, "Acoustic Host");
    assert_eq!(live.description, "Evening set");
    assert_eq!(live.live_status, "1");
    assert_eq!(
        live.cover_url,
        "https://finder.invalid/live-media-cover.jpg"
    );
    assert_eq!((live.width, live.height), (720, 1280));
    assert!(live.video.is_none());

    let ended_xml = live_xml
        .replace("<liveStatus>1</liveStatus>", "<liveStatus>2</liveStatus>")
        .replace("finderObjectID", "finderObjectId")
        .replace(
            "<media>",
            "<coverUrl>https://finder.invalid/live-direct.jpg</coverUrl><media>",
        );
    let ended = FavoriteChannelsData::parse(&ended_xml).unwrap().unwrap();
    assert_eq!(ended.object_id, Some(14_200_000_000_000_000_889));
    assert_eq!(ended.live_status, "2");
    assert_eq!(ended.cover_url, "https://finder.invalid/live-direct.jpg");

    let datalist_xml = concat!(
        "<favitem type=\"20\"><datalist><dataitem datatype=\"22\"><finderFeed>",
        "<objectId>14200000000000000890</objectId><objectNonceId>12345_n</objectNonceId>",
        "<feedType>4</feedType><nickname>Nested Creator</nickname><desc>Wrapped</desc>",
        "<mediaCount>1</mediaCount><mediaList><media><mediaType>4</mediaType>",
        "<thumbUrl>https://finder.invalid/nested-thumb.jpg</thumbUrl>",
        "<width>1080</width><height>1920</height><videoPlayDuration>45</videoPlayDuration>",
        "</media></mediaList></finderFeed></dataitem></datalist></favitem>",
    );
    let nested = FavoriteChannelsData::parse(datalist_xml).unwrap().unwrap();
    assert_eq!(nested.kind, FavoriteChannelsKind::Video);
    assert_eq!(nested.author, "Nested Creator");
    assert_eq!(nested.cover_url, "https://finder.invalid/nested-thumb.jpg");
    assert!(nested.video.is_some());

    // Non-Channels favorites and multi-item datalist favorites return Ok(None).
    assert_eq!(
        FavoriteChannelsData::parse("<favitem type=\"1\"><desc>plain text</desc></favitem>")
            .unwrap(),
        None
    );
    assert_eq!(
        FavoriteChannelsData::parse(
            "<favitem type=\"14\"><datalist><dataitem datatype=\"1\"><datadesc>hi</datadesc>\
             </dataitem><dataitem datatype=\"22\"><finderFeed><nickname>A</nickname></finderFeed>\
             </dataitem></datalist></favitem>"
        )
        .unwrap(),
        None
    );
}
