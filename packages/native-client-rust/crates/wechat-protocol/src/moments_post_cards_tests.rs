//! Shared post kinds. Every expected XML string below was written by hand
//! from the official Linux 4.1.13.26 client's post serializer tables for
//! shared links, articles, Channels posts and live streams, LiteApp pages and
//! Favorites notes, with synthetic values; none was produced by this crate.
use super::*;
use crate::protobuf as p;

/// The elements every shared post starts with, up to the attribution.
const HEAD: &str = concat!(
    "<TimelineObject><id>0</id><username>wxid_example</username>",
    "<createTime>1796800001</createTime><contentDesc>Check this out</contentDesc>",
    "<contentDescShowType>0</contentDescShowType><contentDescScene>3</contentDescScene>",
    "<private>0</private>",
);
const NO_SOURCE: &str = concat!(
    "<sourceUserName></sourceUserName><sourceNickName></sourceNickName>",
    "<publicPhotoAccountUserName></publicPhotoAccountUserName>",
    "<publicPhotoAccountNickName></publicPhotoAccountNickName>",
);
const FLAGS: &str = "<sightFolded>0</sightFolded><showFlag>0</showFlag>";
const COVER_XML: &str = concat!(
    "<media><id>0</id><type>2</type><title></title><description></description>",
    "<private>0</private><userData></userData><subType>0</subType>",
    "<videoSize width=\"300\" height=\"300\"/>",
    "<url type=\"1\">https://mmsns.example.qpic.cn/mmsns/cover/0</url>",
    "<thumb type=\"1\">https://mmsns.example.qpic.cn/mmsns/cover/150</thumb>",
    "<size width=\"300\" height=\"300\" totalSize=\"18432\"/></media>",
);

fn cover() -> PostMedia {
    PostMedia::new(
        "https://mmsns.example.qpic.cn/mmsns/cover/0".into(),
        "https://mmsns.example.qpic.cn/mmsns/cover/150".into(),
        "00112233445566778899aabbccddeeff".into(),
        (300, 300),
        18_432,
    )
}

fn object(content: PostContent) -> PostObject {
    PostObject::new(
        "wxid_example".into(),
        1_796_800_001,
        "Check this out".into(),
        content,
    )
}

fn xml(content: PostContent) -> String {
    post_timeline_object(&object(content), &PostVisibility::Everyone).unwrap()
}

fn web_link() -> PostLink {
    let mut link = PostLink::new("Example Page".into(), "https://example.com/post/1".into());
    link.cover = Some(cover());
    link
}

#[test]
fn a_link_has_its_title_address_and_uploaded_cover() {
    let expected = [
        HEAD,
        NO_SOURCE,
        FLAGS,
        "<ContentObject><contentStyle>3</contentStyle><title>Example Page</title>",
        "<description></description><contentUrl>https://example.com/post/1</contentUrl>",
        "<mediaList>",
        COVER_XML,
        "</mediaList></ContentObject></TimelineObject>",
    ]
    .concat();
    assert_eq!(xml(PostContent::Link(web_link())), expected);
    // Without a cover the media list is empty; with an app ID, `<appInfo>`
    // follows the content.
    let mut bare = web_link();
    bare.cover = None;
    bare.app_id = "wx1234567890abcdef".into();
    let expected = [
        HEAD,
        NO_SOURCE,
        FLAGS,
        "<ContentObject><contentStyle>3</contentStyle><title>Example Page</title>",
        "<description></description><contentUrl>https://example.com/post/1</contentUrl>",
        "<mediaList/></ContentObject>",
        "<appInfo><id>wx1234567890abcdef</id><isForceUpdate>0</isForceUpdate>",
        "<clickable>0</clickable></appInfo></TimelineObject>",
    ]
    .concat();
    assert_eq!(xml(PostContent::Link(bare)), expected);
}

#[test]
fn an_article_names_its_account_and_brand_type() {
    let mut link = web_link();
    link.title = "Official Account Article".into();
    link.url = "https://mp.weixin.qq.com/s/example_article".into();
    link.source_username = "gh_example123456".into();
    link.source_nickname = "Example & Co".into();
    link.brand_contact_type = 1;
    let expected = [
        HEAD,
        "<sourceUserName>gh_example123456</sourceUserName>",
        "<sourceNickName>Example &amp; Co</sourceNickName>",
        "<publicPhotoAccountUserName></publicPhotoAccountUserName>",
        "<publicPhotoAccountNickName></publicPhotoAccountNickName>",
        FLAGS,
        "<publicBrandContactType>1</publicBrandContactType>",
        "<ContentObject><contentStyle>3</contentStyle><title>Official Account Article</title>",
        "<description></description>",
        "<contentUrl>https://mp.weixin.qq.com/s/example_article</contentUrl>",
        "<mediaList>",
        COVER_XML,
        "</mediaList></ContentObject></TimelineObject>",
    ]
    .concat();
    assert_eq!(xml(PostContent::Link(link)), expected);
}

fn photo_article(brand: u32) -> PostPhotoArticle {
    let mut link = web_link();
    link.title = "Photo Set Title".into();
    link.url = "https://mp.weixin.qq.com/s/example_greenimage".into();
    link.source_username = "gh_examplephoto".into();
    link.source_nickname = "Example Photo OA".into();
    link.brand_contact_type = brand;
    let photo_cover = PostMedia::new(
        "https://mmsns.example.qpic.cn/mmsns/set/0".into(),
        "https://mmsns.example.qpic.cn/mmsns/set/150".into(),
        String::new(),
        (1080, 1440),
        98_400,
    );
    PostPhotoArticle::new(link, photo_cover, 5)
}

const PHOTO_SET_CONTENT: &str = concat!(
    "<ContentObject><contentStyle>3</contentStyle><title>Photo Set Title</title>",
    "<description></description>",
    "<contentUrl>https://mp.weixin.qq.com/s/example_greenimage</contentUrl><mediaList>",
    "<media><id>0</id><type>2</type><title></title><description></description>",
    "<private>0</private><userData></userData><subType>0</subType>",
    "<videoSize width=\"300\" height=\"300\"/>",
    "<url type=\"1\">https://mmsns.example.qpic.cn/mmsns/cover/0</url>",
    "<thumb type=\"1\">https://mmsns.example.qpic.cn/mmsns/cover/150</thumb>",
    "<size width=\"300\" height=\"300\" totalSize=\"18432\"/></media>",
    "<media><id>0</id><type>2</type><title></title><description></description>",
    "<private>0</private><userData></userData><subType>0</subType>",
    "<videoSize width=\"1080\" height=\"1440\"/>",
    "<url type=\"1\">https://mmsns.example.qpic.cn/mmsns/set/0</url>",
    "<thumb type=\"1\">https://mmsns.example.qpic.cn/mmsns/set/150</thumb>",
    "<size width=\"1080\" height=\"1440\" totalSize=\"98400\"/></media></mediaList>",
    "<mmreadershare><itemshowtype>8</itemshowtype><nativepage>0</nativepage>",
    "<duration>0</duration><width>0</width><height>0</height><funcflag>0</funcflag>",
    "<cover_pic_image_url></cover_pic_image_url>",
    "<cover_pic_image_local_path></cover_pic_image_local_path><piccount>5</piccount>",
    "<cover_pic_width>0</cover_pic_width><cover_pic_height>0</cover_pic_height>",
    "<ispaysubscribe>0</ispaysubscribe></mmreadershare></ContentObject></TimelineObject>",
);

#[test]
fn a_photo_set_article_carries_both_covers_and_its_reader_share() {
    // A public photo account (brand 6) is named in the photo-account elements.
    let expected = [
        HEAD,
        "<sourceUserName></sourceUserName><sourceNickName></sourceNickName>",
        "<publicPhotoAccountUserName>gh_examplephoto</publicPhotoAccountUserName>",
        "<publicPhotoAccountNickName>Example Photo OA</publicPhotoAccountNickName>",
        FLAGS,
        "<publicBrandContactType>6</publicBrandContactType>",
        PHOTO_SET_CONTENT,
    ]
    .concat();
    assert_eq!(xml(PostContent::PhotoArticle(photo_article(6))), expected);
    // Any other account is named in the source elements.
    let expected = [
        HEAD,
        "<sourceUserName>gh_examplephoto</sourceUserName>",
        "<sourceNickName>Example Photo OA</sourceNickName>",
        "<publicPhotoAccountUserName></publicPhotoAccountUserName>",
        "<publicPhotoAccountNickName></publicPhotoAccountNickName>",
        FLAGS,
        PHOTO_SET_CONTENT,
    ]
    .concat();
    assert_eq!(xml(PostContent::PhotoArticle(photo_article(0))), expected);
}

#[test]
fn shared_kinds_have_their_composer_types_and_content_styles() {
    let link = PostContent::Link(web_link());
    let article = PostContent::PhotoArticle(photo_article(0));
    let feed = PostContent::ChannelsVideo(PostChannelsVideo::new("1".into(), "n".into()));
    let live = PostContent::ChannelsLive(PostChannelsLive::new(
        "1".into(),
        "u".into(),
        "2".into(),
        "n".into(),
    ));
    let lite = PostContent::LiteApp(PostLiteApp::new("t".into(), "wxa".into()));
    let note = PostContent::Note(PostNote::new("t".into(), 1, vec![]));
    let got: Vec<(u32, u32)> = [link, article, feed, live, lite, note]
        .iter()
        .map(|c| (c.content_style(), c.ui_type()))
        .collect();
    assert_eq!(got, [(3, 2), (3, 5), (28, 3), (34, 4), (41, 2), (26, 2)]);
    // md5("publish_1796800001_2"), worked out independently.
    assert_eq!(
        post_client_id(1_796_800_001, &PostContent::Link(web_link())),
        hex::encode(crate::crypto::md5(b"publish_1796800001_2"))
    );
}

/// Field numbers of a message's top-level fields, in order.
fn field_numbers(message: &[u8]) -> Vec<u64> {
    let mut numbers = vec![];
    let mut offset = 0;
    while offset < message.len() {
        let key = p::read_varint(message, &mut offset).unwrap();
        numbers.push(key >> 3);
        match key & 7 {
            0 => {
                p::read_varint(message, &mut offset).unwrap();
            }
            2 => {
                let len = p::read_varint(message, &mut offset).unwrap() as usize;
                offset += len;
            }
            other => panic!("unexpected wire type {other}"),
        }
    }
    numbers
}

#[test]
fn a_shared_post_request_sets_the_same_fields_as_a_text_post() {
    let state = state();
    let client_id = post_client_id(1_796_800_001, &PostContent::Link(web_link()));
    let request = PostRequest::new(
        object(PostContent::Link(web_link())),
        client_id.clone(),
        PostVisibility::Everyone,
        vec![],
    );
    let bytes = post_request(&state, &request).unwrap();
    // 1 BaseRequest, 2 ObjectDesc, 5 Privacy, 6 SyncFlag, 7 ClientId, 9 0;
    // never 11, 12, 22, 26, 28 or 32 to 35.
    assert_eq!(field_numbers(&bytes), [1, 2, 5, 6, 7, 9]);
    let expected_xml = xml(PostContent::Link(web_link()));
    let mut tail = p::bytes(2, &p::buffer(expected_xml.as_bytes()));
    tail.extend(p::uint(5, 0));
    tail.extend(p::uint(6, 0));
    tail.extend(p::bytes(7, client_id.as_bytes()));
    tail.extend(p::uint(9, 0));
    assert!(bytes.ends_with(&tail));
}

#[test]
fn shared_kinds_with_missing_or_invalid_parts_are_refused() {
    let refused = |content: PostContent| {
        post_timeline_object(&object(content), &PostVisibility::Everyone).is_err()
    };
    let mut untitled = web_link();
    untitled.title.clear();
    assert!(refused(PostContent::Link(untitled)));
    let mut not_web = web_link();
    not_web.url = "javascript:alert(1)".into();
    assert!(refused(PostContent::Link(not_web)));
    for url in ["https://", "https://a b/", "https://user:pw@example.com/"] {
        let mut bad = web_link();
        bad.url = url.into();
        assert!(refused(PostContent::Link(bad)), "{url}");
    }
    let mut no_thumb = web_link();
    no_thumb.cover.as_mut().unwrap().thumb_url.clear();
    assert!(refused(PostContent::Link(no_thumb)));
    assert!(refused(PostContent::PhotoArticle(PostPhotoArticle::new(
        web_link(),
        cover(),
        0
    ))));
    assert!(refused(PostContent::ChannelsVideo(PostChannelsVideo::new(
        String::new(),
        "n".into()
    ))));
    assert!(refused(PostContent::ChannelsLive(PostChannelsLive::new(
        "1".into(),
        String::new(),
        "2".into(),
        "n".into()
    ))));
    assert!(refused(PostContent::LiteApp(PostLiteApp::new(
        "t".into(),
        String::new()
    ))));
    let mut item = PostNoteItem::new(1);
    item.fields = vec![("dataitemsource".into(), "<x/>".into())];
    assert!(refused(PostContent::Note(PostNote::new(
        "t".into(),
        1,
        vec![item]
    ))));
    let mut twice = PostNoteItem::new(1);
    twice.fields = vec![
        ("datadesc".into(), "a".into()),
        ("datadesc".into(), "b".into()),
    ];
    assert!(refused(PostContent::Note(PostNote::new(
        "t".into(),
        1,
        vec![twice]
    ))));
    // A shared post may have no text.
    let mut silent = object(PostContent::Link(web_link()));
    silent.text.clear();
    assert!(post_timeline_object(&silent, &PostVisibility::Everyone).is_ok());
}

/// The content of a Channels post or live stream after its subtree.
const CHANNELS_TAIL: &str = concat!(
    "<title>当前微信版本不支持展示该内容，请升级至最新版本。</title><description></description>",
    "<contentUrl>https://support.weixin.qq.com/security/readtemplate?",
    "t=w_security_center_website/upgrade</contentUrl><mediaList/></ContentObject></TimelineObject>",
);

#[test]
fn a_channels_post_writes_its_feed_before_the_content_style_and_uploads_nothing() {
    let mut feed =
        PostChannelsVideo::new("14000000000000000001".into(), "1234567890_0_0_0_0".into());
    feed.feed_type = "4".into();
    feed.nickname = "Example Channel".into();
    feed.avatar = "https://wx.qlogo.cn/finderhead/example/0".into();
    feed.desc = "Sample video description".into();
    feed.media_count = "1".into();
    feed.username = "v2_example@finder".into();
    let mut media = PostChannelsMedia::new();
    media.media_type = "4".into();
    media.url = "https://finder.video.qq.com/example/video?a=1&b=2".into();
    media.thumb_url = "https://finder.video.qq.com/example/thumb".into();
    media.width = "720".into();
    media.height = "1280".into();
    media.cover_url = "https://finder.video.qq.com/example/cover".into();
    media.video_play_duration = "15".into();
    feed.media = vec![media];
    let expected = [
        HEAD,
        NO_SOURCE,
        FLAGS,
        "<ContentObject><finderFeed><objectId>14000000000000000001</objectId>",
        "<objectNonceId>1234567890_0_0_0_0</objectNonceId><feedType>4</feedType>",
        "<nickname>Example Channel</nickname>",
        "<avatar>https://wx.qlogo.cn/finderhead/example/0</avatar>",
        "<desc>Sample video description</desc><mediaCount>1</mediaCount>",
        "<username>v2_example@finder</username><authIconType>0</authIconType>",
        "<mediaList><media><mediaType>4</mediaType>",
        "<url>https://finder.video.qq.com/example/video?a=1&amp;b=2</url>",
        "<thumbUrl>https://finder.video.qq.com/example/thumb</thumbUrl>",
        "<width>720</width><height>1280</height>",
        "<coverUrl>https://finder.video.qq.com/example/cover</coverUrl>",
        "<videoPlayDuration>15</videoPlayDuration></media></mediaList></finderFeed>",
        "<contentStyle>28</contentStyle>",
        CHANNELS_TAIL,
    ]
    .concat();
    assert_eq!(xml(PostContent::ChannelsVideo(feed)), expected);
}

#[test]
fn a_channels_live_stream_writes_its_cover_twice_and_its_size() {
    let mut live = PostChannelsLive::new(
        "9000000000000000001".into(),
        "v2_example@finder".into(),
        "14000000000000000002".into(),
        "9876543210_0_0_0_0".into(),
    );
    live.cover_url = "https://finder.video.qq.com/example/live_cover".into();
    live.nickname = "Example Streamer".into();
    live.head_url = "https://wx.qlogo.cn/finderhead/example/0".into();
    live.desc = "Live stream title".into();
    live.live_status = "1".into();
    live.width = 720;
    live.height = 1280;
    let expected = [
        HEAD,
        NO_SOURCE,
        FLAGS,
        "<ContentObject><finderLive><finderLiveID>9000000000000000001</finderLiveID>",
        "<finderUsername>v2_example@finder</finderUsername>",
        "<finderObjectID>14000000000000000002</finderObjectID>",
        "<finderNonceID>9876543210_0_0_0_0</finderNonceID>",
        "<coverUrl>https://finder.video.qq.com/example/live_cover</coverUrl>",
        "<nickname>Example Streamer</nickname>",
        "<headUrl>https://wx.qlogo.cn/finderhead/example/0</headUrl>",
        "<desc>Live stream title</desc><liveStatus>1</liveStatus>",
        "<media><coverUrl>https://finder.video.qq.com/example/live_cover</coverUrl>",
        "<width>720</width><height>1280</height></media></finderLive>",
        "<contentStyle>34</contentStyle>",
        CHANNELS_TAIL,
    ]
    .concat();
    assert_eq!(xml(PostContent::ChannelsLive(live)), expected);
}

#[test]
fn a_lite_app_page_writes_its_app_info_and_lite_app_after_the_content() {
    let mut lite = PostLiteApp::new(
        "Example Lite App Card".into(),
        "wxalite1234567890abcdef".into(),
    );
    lite.url = "https://example.com/fallback".into();
    lite.app_id = "wx1234567890abcdef".into();
    lite.path = "pages/detail".into();
    lite.query = "id=42&x=<1>".into();
    lite.source = "1".into();
    lite.min_version = "1.0.0".into();
    lite.cover = Some(cover());
    let expected = [
        HEAD,
        NO_SOURCE,
        FLAGS,
        "<ContentObject><contentStyle>41</contentStyle><title>Example Lite App Card</title>",
        "<description></description><contentUrl>https://example.com/fallback</contentUrl>",
        "<mediaList>",
        COVER_XML,
        "</mediaList></ContentObject>",
        "<appInfo><id>wx1234567890abcdef</id><isForceUpdate>0</isForceUpdate>",
        "<clickable>0</clickable></appInfo>",
        "<liteApp><appId>wxalite1234567890abcdef</appId><path>pages/detail</path>",
        "<query>id=42&amp;x=&lt;1&gt;</query><source>1</source><minversion>1.0.0</minversion>",
        "</liteApp></TimelineObject>",
    ]
    .concat();
    assert_eq!(xml(PostContent::LiteApp(lite)), expected);
    // Path and query are written even when empty; no app ID, no `<appInfo>`.
    let bare = PostLiteApp::new("T".into(), "wxa".into());
    let written = xml(PostContent::LiteApp(bare));
    assert!(written.ends_with(concat!(
        "<mediaList/></ContentObject><liteApp><appId>wxa</appId><path></path>",
        "<query></query></liteApp></TimelineObject>"
    )));
}

#[test]
fn a_note_writes_its_items_in_the_serializer_order_with_no_address() {
    let mut text = PostNoteItem::new(1);
    text.data_id = "note_item_1".into();
    text.html_id = "WeNote_0".into();
    text.fields = vec![("datadesc".into(), "Trip checklist".into())];
    let mut image = PostNoteItem::new(2);
    image.data_id = "note_item_2".into();
    image.html_id = "WeNote_1".into();
    // Given out of order; written in the serializer's order, empty ones left out.
    image.fields = vec![
        ("datasize".into(), "52480".into()),
        ("fullmd5".into(), "d41d8cd98f00b204e9800998ecf8427e".into()),
        (
            "cdnthumbkey".into(),
            "fedcba9876543210fedcba9876543210".into(),
        ),
        (
            "cdnthumburl".into(),
            "3057020100044b30490201000204aa".into(),
        ),
        (
            "cdndatakey".into(),
            "0123456789abcdef0123456789abcdef".into(),
        ),
        ("cdndataurl".into(), "3057020100044b30490201000204bb".into()),
        ("datafmt".into(), "jpg".into()),
        ("datatitle".into(), String::new()),
    ];
    let mut note = PostNote::new("Trip checklist".into(), 1024, vec![text, image]);
    note.author = "wxid_example".into();
    note.editor = "wxid_example".into();
    note.edit_time = 1_796_799_900;
    note.edit_user = "wxid_example".into();
    let mut cover = cover();
    cover.width = 0;
    cover.height = 0;
    note.cover = Some(cover);
    let expected = [
        HEAD,
        NO_SOURCE,
        FLAGS,
        "<ContentObject><contentStyle>26</contentStyle><title>Trip checklist</title>",
        "<description></description><mediaList><media><id>0</id><type>2</type>",
        "<title></title><description></description><private>0</private>",
        "<userData></userData><subType>0</subType><videoSize width=\"0\" height=\"0\"/>",
        "<url type=\"1\">https://mmsns.example.qpic.cn/mmsns/cover/0</url>",
        "<thumb type=\"1\">https://mmsns.example.qpic.cn/mmsns/cover/150</thumb></media>",
        "</mediaList><noteinfo><noteauthor>wxid_example</noteauthor>",
        "<noteeditor>wxid_example</noteeditor><edittime>1796799900</edittime>",
        "<editusr>wxid_example</editusr><favlocalid>1024</favlocalid>",
        "<datalist count=\"2\">",
        "<dataitem datatype=\"1\" dataid=\"note_item_1\" htmlid=\"WeNote_0\">",
        "<datadesc>Trip checklist</datadesc></dataitem>",
        "<dataitem datatype=\"2\" dataid=\"note_item_2\" htmlid=\"WeNote_1\">",
        "<datafmt>jpg</datafmt><cdndataurl>3057020100044b30490201000204bb</cdndataurl>",
        "<cdndatakey>0123456789abcdef0123456789abcdef</cdndatakey>",
        "<cdnthumburl>3057020100044b30490201000204aa</cdnthumburl>",
        "<cdnthumbkey>fedcba9876543210fedcba9876543210</cdnthumbkey>",
        "<fullmd5>d41d8cd98f00b204e9800998ecf8427e</fullmd5><datasize>52480</datasize>",
        "</dataitem></datalist></noteinfo></ContentObject></TimelineObject>",
    ]
    .concat();
    assert_eq!(xml(PostContent::Note(note)), expected);
    // An item with no fields, and a note with no items.
    let empty = PostNote::new("T".into(), 7, vec![PostNoteItem::new(1)]);
    assert!(xml(PostContent::Note(empty)).contains(
        "<favlocalid>7</favlocalid><datalist count=\"1\"><dataitem datatype=\"1\"/></datalist>"
    ));
    let none = PostNote::new("T".into(), 7, vec![]);
    assert!(xml(PostContent::Note(none)).contains("<datalist count=\"0\"/></noteinfo>"));
}

#[test]
fn free_text_keeps_line_breaks_and_tabs_but_ids_and_addresses_refuse_them() {
    let mut feed = PostChannelsVideo::new("1".into(), "n".into());
    feed.desc = "First line\nSecond line\r\n\tindented".into();
    feed.nickname = "Two\nlines".into();
    let written = xml(PostContent::ChannelsVideo(feed));
    assert!(written.contains(
        "<nickname>Two\nlines</nickname><desc>First line\nSecond line\r\n\tindented</desc>"
    ));
    let mut item = PostNoteItem::new(1);
    item.fields = vec![("datadesc".into(), "Paragraph one.\n\nParagraph two.".into())];
    let written = xml(PostContent::Note(PostNote::new(
        "Trip\nnotes".into(),
        1,
        vec![item],
    )));
    assert!(written.contains("<title>Trip\nnotes</title>"));
    assert!(written.contains("<datadesc>Paragraph one.\n\nParagraph two.</datadesc>"));
    let refused = |content: PostContent| {
        post_timeline_object(&object(content), &PostVisibility::Everyone).is_err()
    };
    // Other control characters stay refused in free text.
    let mut bell = PostChannelsVideo::new("1".into(), "n".into());
    bell.desc = "ring\u{7}".into();
    assert!(refused(PostContent::ChannelsVideo(bell)));
    // IDs and addresses refuse every control character.
    assert!(refused(PostContent::ChannelsVideo(PostChannelsVideo::new(
        "1\n".into(),
        "n".into()
    ))));
    let mut live = PostChannelsLive::new("1".into(), "u".into(), "2".into(), "n".into());
    live.cover_url = "https://example.com/c\n".into();
    assert!(refused(PostContent::ChannelsLive(live)));
    let mut link = web_link();
    link.url = "https://example.com/\t".into();
    assert!(refused(PostContent::Link(link)));
}
