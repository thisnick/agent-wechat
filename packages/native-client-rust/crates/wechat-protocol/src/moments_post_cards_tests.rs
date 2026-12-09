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
