//! Channels posts and live streams in the stored form. Each post is given as
//! server post XML and written by [`stage_moment`]. The expected
//! `<ContentObject>` of each is written by hand from the element layout the
//! official Linux 4.1.13.26 client stores in `SnsTimeLine.content` (its
//! serializer's child order and empty-element rules), not produced by our
//! writer. Values are synthetic.
use super::*;

fn stored(content: &str) -> String {
    let xml = format!(
        "<TimelineObject><id>1</id><username>wxid_author</username><createTime>5</createTime>\
         <contentDesc>text</contentDesc><ContentObject>{content}</ContentObject></TimelineObject>"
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
fn a_live_stream_sent_as_an_invite_keeps_that_form() {
    let content = concat!(
        "<contentStyle>34</contentStyle><finderLiveInvite><finderLiveID>14539281726354910283</finderLiveID>",
        "<finderUsername>v2_sample@finder</finderUsername><finderObjectID>14200000000000000777</finderObjectID>",
        "<finderNonceID>n</finderNonceID><coverUrl>https://finder.invalid/cover.jpg</coverUrl>",
        "<nickname>Host</nickname><headUrl>https://finder.invalid/head.jpg</headUrl><desc>Live now</desc>",
        "<liveStatus>1</liveStatus><authIconUrl>https://finder.invalid/auth.png</authIconUrl>",
        "<authIconTypeStr>1</authIconTypeStr><media><width>720</width><height>1280</height></media>",
        "<liveMicSdkUserId>sdk_user</liveMicSdkUserId><liveMicId>mic_1</liveMicId></finderLiveInvite>",
    );
    // The common children, then the invite's own (`liveMicId`,
    // `liveMicSdkUserId`); `<finderLive>`'s are not written here.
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
