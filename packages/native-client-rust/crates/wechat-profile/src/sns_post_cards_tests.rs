//! Share cards read from rows in the stored form. Each post is given as server
//! post XML (`<contentStyle>`) and written by [`stage_moment`] first, so the
//! card is read from what the store keeps: the element names and order the
//! official Linux 4.1.13.26 client writes into `SnsTimeLine.content`, with
//! `<type>` in place of `<contentStyle>` and unknown elements dropped.
use super::*;

/// The stored row for a server post whose `<ContentObject>` holds `content`
/// and whose `<TimelineObject>` also holds `timeline`.
fn stored(content: &str, timeline: &str) -> String {
    let xml = format!(
        "<TimelineObject><id>1</id><username>wxid_author</username><createTime>5</createTime>\
         <contentDesc>text</contentDesc><ContentObject>{content}</ContentObject>{timeline}\
         </TimelineObject>"
    );
    let object = MomentObject {
        id: 14_200_000_000_000_000_501,
        create_time: 5,
        object_desc: xml.into_bytes(),
        ..Default::default()
    };
    stage_moment(&object, true).unwrap().content.unwrap()
}

fn read_card(content: &str, timeline: &str) -> Option<MomentCard> {
    let row = stored(content, timeline);
    assert!(row.contains("<type>"), "{row}");
    MomentCard::parse(&row).unwrap()
}

/// Empty sub-objects the server sends on ordinary posts.
const EMPTY_PARTS: &str = "<appInfo/><actionInfo/><musicInfo/><weappInfo/><streamvideo/><liteApp/>";

#[test]
fn a_link_with_empty_card_elements_has_no_card() {
    let content = "<contentStyle>3</contentStyle><title>T</title>\
                   <contentUrl>https://example.invalid/p</contentUrl>";
    let row = stored(content, EMPTY_PARTS);
    // The store keeps the empty elements, with liteApp's three fields;
    // `<musicInfo>`, whose children are all optional, has none.
    assert!(row.contains("<musicInfo/>"), "{row}");
    assert!(row.contains("<liteApp><appId></appId><path></path><query></query></liteApp>"));
    assert!(row.contains("<weappInfo>"));
    assert_eq!(MomentCard::parse(&row).unwrap(), None);
    assert_eq!(MomentPost::parse(&row).unwrap().content_type, 3);
}

#[test]
fn a_link_sent_as_url_is_stored_as_content_url() {
    let link = |inner: &str| {
        let row = stored(&format!("<contentStyle>3</contentStyle>{inner}"), "");
        let start = row.find("<ContentObject>").unwrap();
        let end = row.find("<type>").unwrap();
        (
            row[start..end].to_owned(),
            MomentPost::parse(&row).unwrap().content_url,
        )
    };
    // The official reader takes `<url>`, then `<contentUrl>` whenever that
    // element exists, even empty; the store always names it `<contentUrl>`.
    let (written, url) = link("<url>https://example.invalid/u</url>");
    assert_eq!(
        written,
        "<ContentObject><contentUrl>https://example.invalid/u</contentUrl>"
    );
    assert_eq!(url, "https://example.invalid/u");
    let (written, _) = link(
        "<contentUrl>https://example.invalid/c</contentUrl><url>https://example.invalid/u</url>",
    );
    assert_eq!(
        written,
        "<ContentObject><contentUrl>https://example.invalid/c</contentUrl>"
    );
    let (written, url) = link("<url>https://example.invalid/u</url><contentUrl/>");
    assert_eq!((written.as_str(), url.as_str()), ("<ContentObject>", ""));
}

#[test]
fn a_chat_history_with_no_child_is_written_self_closing() {
    // Every `<chatbothistory>` child is optional (texts when not empty,
    // numbers when not zero), and pugixml writes an element without children
    // as `<tag/>`.
    for history in [
        "<chatbothistory/>",
        "<chatbothistory><filetype>0</filetype><md5></md5></chatbothistory>",
    ] {
        let row = stored(&format!("<contentStyle>60</contentStyle>{history}"), "");
        assert!(
            row.contains("<mediaList/><chatbothistory/></ContentObject>"),
            "{row}"
        );
    }
    let row = stored(
        "<contentStyle>60</contentStyle><chatbothistory><apptype>2</apptype></chatbothistory>",
        "",
    );
    assert!(
        row.contains("<chatbothistory><apptype>2</apptype></chatbothistory>"),
        "{row}"
    );
}

#[test]
fn text_photo_and_video_rows_have_no_card() {
    for row in [
        super::tests::fixtures::TEXT_POST,
        super::tests::fixtures::PHOTO_POST,
        super::tests::fixtures::VIDEO_POST,
    ] {
        assert_eq!(MomentCard::parse(row).unwrap(), None);
    }
}

/// A first media item whose addresses are Moments CDN addresses, which a card
/// never uses as its cover.
const CDN_MEDIA: &str = "<mediaList><media><id>9</id><type>5</type><title>Media title</title>\
     <thumb type=\"1\" key=\"5\" enc_idx=\"1\" token=\"t\">http://mmsns.invalid/thumb/150</thumb>\
     <url type=\"1\" key=\"5\" enc_idx=\"1\">http://mmsns.invalid/url/0</url>\
     <songalbumurl type=\"1\" key=\"5\" enc_idx=\"1\">http://mmsns.invalid/album</songalbumurl>\
     </media></mediaList>";

#[test]
fn songs_read_the_stored_music_fields() {
    for content_type in [4, 42] {
        let content = format!(
            "<contentStyle>{content_type}</contentStyle><title>Post title</title>\
             <contentUrl>https://music.invalid/song</contentUrl>{CDN_MEDIA}\
             <musicShareItem><mvSingerName>Other singer</mvSingerName><mvAlbumName>Album</mvAlbumName>\
             <musicDuration>180</musicDuration></musicShareItem>"
        );
        let timeline = "<appInfo><id>wx_app</id><appName>Player</appName></appInfo>\
             <musicInfo><title>Song</title><singer>Singer</singer>\
             <webUrl>https://music.invalid/web</webUrl><dataUrl>https://music.invalid/a.mp3</dataUrl>\
             <lowBandUrl>https://music.invalid/low.mp3</lowBandUrl><appId>wx_music</appId>\
             <nsCoverImg>https://music.invalid/c.jpg</nsCoverImg></musicInfo>";
        let card = read_card(&content, timeline).unwrap();
        assert_eq!(card.kind, MomentCardKind::Music);
        // The official card's title is the first media item's.
        assert_eq!(card.title, "Media title");
        assert_eq!(card.subtitle, "Singer");
        assert_eq!(card.album, "Album");
        assert_eq!(card.source, "Player");
        assert_eq!(card.url, "https://music.invalid/song");
        assert_eq!(card.audio_url, "https://music.invalid/a.mp3");
        assert_eq!(card.low_audio_url, "https://music.invalid/low.mp3");
        assert_eq!(card.cover_url, "https://music.invalid/c.jpg");
        assert_eq!(card.app_id, "wx_music");
    }
    // Without its own cover the card has none: media addresses are not used.
    let content = format!(
        "<contentStyle>4</contentStyle><title>T</title>\
         <contentUrl>https://music.invalid/song</contentUrl>{CDN_MEDIA}"
    );
    let card = read_card(&content, "").unwrap();
    assert_eq!((card.cover_url.as_str(), card.audio_url.as_str()), ("", ""));
    // Nothing to show: no card.
    assert_eq!(
        read_card("<contentStyle>4</contentStyle>", "<musicInfo/>"),
        None
    );
}

#[test]
fn ting_cards_need_their_ids() {
    let content =
        "<contentStyle>47</contentStyle><title>Episode</title><description>Author</description>\
                   <contentUrl>https://ting.invalid/e</contentUrl>\
                   <tingListenItem><type>1</type><listenId>listen_1</listenId>\
                   <listenItem>CgRvcGFxdWU=</listenItem></tingListenItem>";
    let card = read_card(content, "<appInfo><appName>App</appName></appInfo>").unwrap();
    assert_eq!(card.kind, MomentCardKind::TingListen);
    assert_eq!(
        (card.title.as_str(), card.subtitle.as_str()),
        ("Episode", "Author")
    );
    assert_eq!(card.item_id, "listen_1");
    // Ting cards name no app and open by ID; their covers are inside the
    // encoded item, which is not read.
    assert_eq!((card.source.as_str(), card.url.as_str()), ("", ""));
    assert_eq!(card.cover_url, "");
    let content = "<contentStyle>48</contentStyle><title>List</title>\
                   <tingCategoryItem><type>5</type><categoryId>cat_1</categoryId></tingCategoryItem>";
    let card = read_card(content, "").unwrap();
    assert_eq!(
        (card.kind, card.item_id.as_str()),
        (MomentCardKind::TingCategory, "cat_1")
    );
    let empty = "<contentStyle>47</contentStyle><title>T</title><tingListenItem><type>1</type></tingListenItem>";
    assert_eq!(read_card(empty, ""), None);
}

#[test]
fn live_streams_read_the_stored_live_id() {
    let content = format!(
        "<contentStyle>34</contentStyle>{CDN_MEDIA}<finderLiveInvite><finderLiveID>1234567890</finderLiveID>\
         <finderUsername>v2_live@finder</finderUsername><finderObjectID>99</finderObjectID>\
         <finderNonceID>n</finderNonceID><coverUrl>https://finder.invalid/cover.jpg</coverUrl>\
         <nickname>Host</nickname><headUrl>https://finder.invalid/head.jpg</headUrl><desc>Live now</desc>\
         <media><coverUrl>https://finder.invalid/cover.jpg</coverUrl><width>720</width><height>1280</height></media>\
         </finderLiveInvite>"
    );
    let row = stored(&content, "");
    assert!(
        row.contains("<finderLiveID>1234567890</finderLiveID>"),
        "{row}"
    );
    let card = MomentCard::parse(&row).unwrap().unwrap();
    assert_eq!(card.kind, MomentCardKind::ChannelsLive);
    assert_eq!(
        (card.title.as_str(), card.source.as_str()),
        ("Live now", "Host")
    );
    assert_eq!(card.item_id, "1234567890");
    // The cover is the stream's, not the host's avatar or a media address.
    assert_eq!(card.cover_url, "https://finder.invalid/cover.jpg");
    assert_eq!(card.url, "");
    // Names the store does not keep are not read.
    let unstored = "<contentStyle>34</contentStyle><finderLiveInvite><liveId>1</liveId>\
                    <nickname>Host</nickname></finderLiveInvite>";
    assert_eq!(read_card(unstored, ""), None);
}

#[test]
fn mini_programs_and_lite_apps_need_their_app_ids() {
    let content =
        "<contentStyle>30</contentStyle><title>Shop</title><description>Deals</description>\
                   <contentUrl>https://mp.invalid/page</contentUrl>";
    let weapp = "<appInfo><appName>App</appName></appInfo>\
                 <weappInfo><appUserName>gh_sample@app</appUserName><pagePath>pages/index</pagePath></weappInfo>";
    let card = read_card(content, weapp).unwrap();
    assert_eq!(card.kind, MomentCardKind::MiniProgram);
    assert_eq!(
        (card.title.as_str(), card.subtitle.as_str()),
        ("Shop", "Deals")
    );
    assert_eq!(card.app_id, "gh_sample@app");
    // The official client names the Mini Program instead of the app, by a
    // name that is not stored.
    assert_eq!(card.source, "");
    assert_eq!(card.url, "https://mp.invalid/page");
    assert_eq!(read_card(content, EMPTY_PARTS), None);

    let content = "<contentStyle>41</contentStyle><title>Lite</title>";
    let lite = "<appInfo><appName>App</appName></appInfo>\
                <liteApp><appId>wxalite_sample</appId><path>pages/main</path></liteApp>";
    let card = read_card(content, lite).unwrap();
    assert_eq!(
        (card.kind, card.app_id.as_str()),
        (MomentCardKind::LiteApp, "wxalite_sample")
    );
    assert_eq!(card.source, "App");
    assert_eq!(read_card(content, EMPTY_PARTS), None);
}

#[test]
fn notes_read_the_title_or_description() {
    let content = "<contentStyle>26</contentStyle><description>Note text</description>\
                   <noteinfo><noteauthor>wxid_writer</noteauthor><edittime>1</edittime>\
                   <datalist count=\"0\"/></noteinfo>";
    let card = read_card(content, "").unwrap();
    assert_eq!(card.kind, MomentCardKind::Note);
    assert_eq!(
        (card.title.as_str(), card.source.as_str()),
        ("Note text", "wxid_writer")
    );
    assert_eq!(card.url, "");
    assert_eq!(read_card("<contentStyle>26</contentStyle>", ""), None);
}

#[test]
fn other_types_have_no_card_whatever_they_hold() {
    let parts = "<tingListenItem><listenId>l</listenId></tingListenItem>\
                 <finderLiveInvite><finderLiveID>1</finderLiveID></finderLiveInvite>\
                 <finderMegaVideo><objectId>1</objectId></finderMegaVideo>";
    let timeline =
        "<musicInfo><title>S</title><dataUrl>https://music.invalid/a</dataUrl></musicInfo>\
                    <weappInfo><appUserName>gh_x@app</appUserName></weappInfo>\
                    <liteApp><appId>wxalite</appId></liteApp>";
    // Link, video link, generic card, Channels post and long video, the types
    // the official Linux client does not support, and one it does not know.
    for content_type in [1, 2, 3, 5, 6, 15, 28, 32, 33, 35, 36, 99] {
        let content = format!("<contentStyle>{content_type}</contentStyle><title>T</title>{parts}");
        assert_eq!(read_card(&content, timeline), None, "{content_type}");
    }
}
