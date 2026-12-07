use super::*;

/// The record item and preview for one application message (type 49) with this `<appmsg>` body.
fn app(body: &str) -> (RecordDataItem, String) {
    let mut item = RecordDataItem::default();
    let preview = app_item(&mut item, &format!("<msg><appmsg>{body}</appmsg></msg>")).unwrap();
    (item, preview)
}

#[test]
fn app_subtypes_map_to_their_record_items() {
    let (item, preview) = app("<title>hello</title><des>ignored</des><type>1</type>");
    assert_eq!(
        (item.datatype, item.data_desc.as_deref()),
        (1, Some("hello"))
    );
    assert_eq!(preview, "hello");

    let (item, preview) =
        app("<title>Song</title><des>Artist</des><type>3</type><url>https://music.example/s</url>");
    assert_eq!(item.datatype, 7);
    assert_eq!(item.data_title.as_deref(), Some("Song"));
    assert_eq!(item.data_desc.as_deref(), Some("Artist"));
    assert_eq!(item.link.as_deref(), Some("https://music.example/s"));
    assert_eq!(preview, app_session_summary(3, Some("Song")));

    let (item, preview) = app(
        "<title>Page</title><des>About</des><type>5</type><url>https://example.com/p</url>\
         <thumburl>https://example.com/t.jpg</thumburl>",
    );
    assert_eq!(item.datatype, 5);
    assert_eq!(item.link.as_deref(), Some("https://example.com/p"));
    let web = item.web_url.expect("weburlitem");
    assert_eq!(
        (
            web.page_title.as_str(),
            web.page_desc.as_str(),
            web.clean_url.as_str()
        ),
        ("Page", "About", "https://example.com/p")
    );
    assert_eq!(
        web.page_thumb_url.as_deref(),
        Some("https://example.com/t.jpg")
    );
    assert_eq!(preview, app_session_summary(5, Some("Page")));

    let (item, preview) = app("<title>Note</title><des>two lines</des><type>24</type>");
    assert_eq!(
        (item.datatype, item.data_title.as_deref()),
        (21, Some("Note"))
    );
    assert_eq!(item.data_desc.as_deref(), Some("two lines"));
    assert_eq!(preview, app_session_summary(24, Some("Note")));
}

#[test]
fn app_subtypes_keep_their_special_child_verbatim() {
    for (subtype, datatype, child) in [
        (33, 19, "<weappinfo><username>gh_1</username></weappinfo>"),
        (36, 19, "<weappinfo><pagepath>p</pagepath></weappinfo>"),
        (51, 22, "<finderFeed><objectId>1</objectId></finderFeed>"),
        (
            63,
            23,
            "<finderLive><finderLiveID>2</finderLiveID></finderLive>",
        ),
    ] {
        let (item, preview) = app(&format!(
            "<title>Card</title><des>d</des><type>{subtype}</type>{child}"
        ));
        assert_eq!(item.datatype, datatype, "subtype {subtype}");
        assert_eq!(item.data_title.as_deref(), Some("Card"));
        assert_eq!(item.data_desc.as_deref(), Some("d"));
        assert_eq!(item.preserved_child_xml.as_deref(), Some(child));
        assert_eq!(preview, app_session_summary(subtype, Some("Card")));
    }
}

#[test]
fn quotes_files_stickers_and_histories_map_to_their_record_items() {
    let (item, preview) = app(
        "<title>reply</title><type>57</type><refermsg><type>1</type><svrid>99</svrid>\
         <displayname>Ann</displayname><content>original</content></refermsg>",
    );
    assert_eq!(
        (item.datatype, item.data_desc.as_deref()),
        (1, Some("reply"))
    );
    let refer = item.refer_msg.expect("refermsgitem");
    assert_eq!(
        (
            refer.svrid.as_str(),
            refer.display_name.as_str(),
            refer.content.as_str(),
            refer.msg_type
        ),
        ("99", "Ann", "original", 1)
    );
    assert_eq!(preview, "reply");

    let (item, preview) = app(
        "<title>a.pdf</title><type>6</type><md5>0123456789ABCDEF0123456789ABCDEF</md5>\
         <appattach><totallen>10</totallen><fileext>pdf</fileext><cdnattachurl>file-id</cdnattachurl>\
         <aeskey>key</aeskey></appattach>",
    );
    assert_eq!(
        (item.datatype, item.data_title.as_deref()),
        (8, Some("a.pdf"))
    );
    assert_eq!(
        (
            item.data_fmt.as_deref(),
            item.cdn_data_url.as_deref(),
            item.cdn_data_key.as_deref()
        ),
        (Some("pdf"), Some("file-id"), Some("key"))
    );
    assert_eq!((item.data_size, item.cdn_encry_ver), (Some(10), Some(1)));
    assert_eq!(
        item.full_md5.as_deref(),
        Some("0123456789abcdef0123456789abcdef")
    );
    assert_eq!(preview, app_session_summary(6, Some("a.pdf")));

    let (item, preview) = app(
        "<type>8</type><appattach><cdnattachurl>s-id</cdnattachurl><aeskey>k</aeskey>\
         <cdnthumburl>t-id</cdnthumburl><totallen>5</totallen>\
         <emoticonmd5>0123456789abcdef0123456789abcdef</emoticonmd5></appattach>",
    );
    assert_eq!(
        (item.datatype, item.data_desc.as_deref()),
        (37, Some("[Sticker]"))
    );
    assert_eq!(item.cdn_thumb_key.as_deref(), Some("k"));
    assert_eq!(preview, "[Sticker]");

    let (item, preview) =
        app("<type>19</type><recorditem><recordinfo><datalist/></recordinfo></recorditem>");
    assert_eq!(
        (item.datatype, item.data_title.as_deref()),
        (17, Some("Chat History"))
    );
    assert_eq!(
        item.nested_record_xml.as_deref(),
        Some("<recordinfo><datalist/></recordinfo>")
    );
    assert_eq!(preview, app_session_summary(19, None));
}

#[test]
fn other_app_subtypes_become_links_or_text() {
    let (item, _) = app("<title>Game</title><type>82</type><url>https://example.com/g</url>");
    assert_eq!(
        (item.datatype, item.link.as_deref()),
        (5, Some("https://example.com/g"))
    );
    let (item, preview) = app("<des>only a description</des><type>82</type>");
    assert_eq!(
        (item.datatype, item.data_desc.as_deref()),
        (1, Some("only a description"))
    );
    assert_eq!(preview, app_session_summary(82, None));
}

#[test]
fn forward_disabled_app_messages_are_refused() {
    let mut item = RecordDataItem::default();
    let error = app_item(
        &mut item,
        "<msg><appmsg><title>x</title><type>5</type><url>https://e.com</url>\
         <disableforward>1</disableforward></appmsg></msg>",
    )
    .unwrap_err();
    assert!(codes::FORWARD_DISABLED.is(&error), "{error:#}");
}

#[test]
fn an_image_item_takes_the_standard_cdn_copy_and_its_thumbnail() {
    let xml = "<msg><img aeskey=\"0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a\" cdnmidimgurl=\"mid-id\" \
               cdnbigimgurl=\"big-id\" length=\"300\" hdlength=\"900\" cdnthumburl=\"thumb-id\" \
               cdnthumblength=\"40\" md5=\"0123456789ABCDEF0123456789ABCDEF\"/></msg>";
    let mut item = RecordDataItem::default();
    assert_eq!(image_item(&mut item, xml).unwrap(), "[Image]");
    assert_eq!((item.datatype, item.data_fmt.as_deref()), (2, Some("jpg")));
    assert_eq!(item.cdn_encry_ver, Some(1));
    assert_eq!(item.cdn_data_url.as_deref(), Some("mid-id"));
    assert_eq!(item.cdn_thumb_url.as_deref(), Some("thumb-id"));
    // Without `cdnthumbaeskey` the thumbnail uses the image's key.
    assert_eq!(item.cdn_data_key, item.cdn_thumb_key);
    assert_eq!((item.data_size, item.thumb_size), (Some(300), Some(40)));
    assert_eq!(
        item.full_md5.as_deref(),
        Some("0123456789abcdef0123456789abcdef")
    );

    // Only an original: its URL and size are used.
    let xml = "<msg><img aeskey=\"0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a\" cdnbigimgurl=\"big-id\" \
               hdlength=\"900\"/></msg>";
    let mut item = RecordDataItem::default();
    image_item(&mut item, xml).unwrap();
    assert_eq!(
        (item.cdn_data_url.as_deref(), item.data_size),
        (Some("big-id"), Some(900))
    );

    let error = image_item(&mut RecordDataItem::default(), "<msg><img/></msg>").unwrap_err();
    assert!(
        codes::UNSUPPORTED_COMBINE_MESSAGE_TYPE.is(&error),
        "{error:#}"
    );
}

#[test]
fn a_video_item_takes_the_cdn_video_and_its_thumbnail() {
    let xml =
        "<msg><videomsg aeskey=\"0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b\" cdnvideourl=\"video-id\" \
               length=\"9000\" playlength=\"4\" cdnthumburl=\"thumb-id\" cdnthumblength=\"70\" \
               cdnthumbaeskey=\"0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c\"/></msg>";
    let mut item = RecordDataItem::default();
    assert_eq!(video_item(&mut item, xml).unwrap(), "[Video]");
    assert_eq!((item.datatype, item.data_fmt.as_deref()), (4, Some("mp4")));
    assert_eq!(
        (item.cdn_data_url.as_deref(), item.cdn_data_key.as_deref()),
        (Some("video-id"), Some("0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b"))
    );
    assert_eq!(
        item.cdn_thumb_key.as_deref(),
        Some("0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c")
    );
    assert_eq!(
        (item.data_size, item.thumb_size, item.duration),
        (Some(9000), Some(70), Some(4))
    );

    let error = video_item(&mut RecordDataItem::default(), "<msg><videomsg/></msg>").unwrap_err();
    assert!(
        codes::UNSUPPORTED_COMBINE_MESSAGE_TYPE.is(&error),
        "{error:#}"
    );
}

#[test]
fn a_sticker_item_keeps_its_md5_and_url() {
    let xml = "<msg><emoji md5=\"0123456789abcdef0123456789abcdef\" type=\"2\" len=\"5721\" \
               cdnurl=\"http://snsvideo.c2c.wechat.com/s\" aeskey=\"0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d0d\"/>\
               <gameext type=\"0\" content=\"0\"/></msg>";
    let mut item = RecordDataItem::default();
    assert_eq!(sticker_item(&mut item, xml).unwrap(), "[Sticker]");
    assert_eq!(
        (item.datatype, item.data_desc.as_deref()),
        (37, Some("[Sticker]"))
    );
    assert_eq!(
        item.full_md5.as_deref(),
        Some("0123456789abcdef0123456789abcdef")
    );
    assert_eq!(
        item.cdn_data_url.as_deref(),
        Some("http://snsvideo.c2c.wechat.com/s")
    );
    assert_eq!(item.data_size, Some(5721));

    let error = sticker_item(
        &mut RecordDataItem::default(),
        "<msg><emoji type=\"2\"/></msg>",
    )
    .unwrap_err();
    assert!(
        codes::UNSUPPORTED_COMBINE_MESSAGE_TYPE.is(&error),
        "{error:#}"
    );
    // A dice or rock-paper-scissors sticker can't be forwarded.
    let game = "<msg><emoji md5=\"0123456789abcdef0123456789abcdef\" type=\"2\"/>\
                <gameext type=\"2\" content=\"4\"/></msg>";
    let error = sticker_item(&mut RecordDataItem::default(), game).unwrap_err();
    assert!(
        codes::UNSUPPORTED_FORWARD_MESSAGE_TYPE.is(&error),
        "{error:#}"
    );
}

#[test]
fn a_location_item_keeps_the_pin() {
    let xml = "<msg><location x=\"37.7749\" y=\"-122.4194\" scale=\"15\" label=\"Market St\" \
               poiname=\"Ferry Building\" poiid=\"poi-1\"/></msg>";
    let mut item = RecordDataItem::default();
    assert_eq!(
        location_item(&mut item, xml).unwrap(),
        "[Location] Ferry Building"
    );
    assert_eq!(item.datatype, 6);
    assert_eq!(item.data_title.as_deref(), Some("Ferry Building"));
    assert_eq!(item.data_desc.as_deref(), Some("Market St"));
    let pin = item.location.expect("locitem");
    assert_eq!(
        (pin.lat.as_str(), pin.lng.as_str()),
        ("37.7749", "-122.4194")
    );
    assert_eq!(pin.scale, Some(15));
    assert_eq!(
        (
            pin.label.as_deref(),
            pin.poiname.as_deref(),
            pin.poiid.as_deref()
        ),
        (Some("Market St"), Some("Ferry Building"), Some("poi-1"))
    );

    let error =
        location_item(&mut RecordDataItem::default(), "<msg><location/></msg>").unwrap_err();
    assert!(
        codes::UNSUPPORTED_FORWARD_MESSAGE_TYPE.is(&error),
        "{error:#}"
    );
}
