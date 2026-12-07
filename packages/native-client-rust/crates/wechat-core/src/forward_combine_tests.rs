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
    // Like a sticker message: an `<emojiitem>` with only the MD5, the size, and no CDN fields.
    assert_eq!(
        item.preserved_child_xml.as_deref(),
        Some(
            "<emojiitem><md5>0123456789abcdef0123456789abcdef</md5><uiemoticontype>0</uiemoticontype>\
             <uigametype>0</uigametype><uigamecontent>0</uigamecontent><showrewardtips>0</showrewardtips>\
             <uiemoticonwidth>0</uiemoticonwidth><uiemoticonheight>0</uiemoticonheight></emojiitem>"
        )
    );
    assert_eq!(item.data_size, Some(5));
    assert_eq!(
        (item.cdn_data_url, item.cdn_thumb_url, item.full_md5),
        (None, None, None)
    );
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
fn game_stickers_are_refused() {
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
// A sticker as the server delivers it: spaced attributes, every field, `<gameext>` beside
// `<emoji>`. Shape follows received type-47 messages; values are synthetic.
const SERVER_STICKER: &str = "<msg><emoji fromusername = \"wxid_a\" tousername = \"wxid_b\" type=\"2\" \
    idbuffer=\"media:0_0\" md5=\"0123456789ABCDEF0123456789ABCDEF\" len = \"27288\" productid=\"\" \
    cdnurl = \"http://snsvideo.c2c.wechat.com/s?m=1&amp;f=2\" designerid = \"\" thumburl = \"\" \
    encrypturl = \"http://snsvideo.c2c.wechat.com/e?m=1&amp;f=2\" \
    aeskey= \"fedcba9876543210fedcba9876543210\" externurl = \"\" externmd5 = \"\" width= \"220\" \
    height= \"150\" tpurl= \"\" tpauthkey= \"\" ></emoji> <gameext type=\"0\" content=\"0\" ></gameext> </msg>";

/// The `<emojiitem>` values a sticker message gets; also checks `sticker_item` writes exactly them.
fn sticker_emoji(content: &str) -> EmojiItem {
    let doc = parse_xml_bounded(content.trim(), 128 * 1024).expect("sticker XML");
    let emoji = emoji_item(doc.root_element()).expect("emojiitem");
    let mut item = RecordDataItem::default();
    assert_eq!(sticker_item(&mut item, content).unwrap(), "[Sticker]");
    assert_eq!(item.preserved_child_xml, Some(emoji.to_xml()));
    emoji
}

#[test]
fn a_sticker_is_described_by_an_emojiitem() {
    assert_eq!(
        sticker_emoji(SERVER_STICKER),
        EmojiItem {
            md5: "0123456789abcdef0123456789abcdef".into(),
            emoticon_type: 2,
            cdn_url: Some("http://snsvideo.c2c.wechat.com/s?m=1&f=2".into()),
            encrypt_url: Some("http://snsvideo.c2c.wechat.com/e?m=1&f=2".into()),
            aes_key: Some("fedcba9876543210fedcba9876543210".into()),
            width: 220,
            height: 150,
            ..Default::default()
        }
    );
    let mut item = RecordDataItem::default();
    sticker_item(&mut item, SERVER_STICKER).unwrap();
    assert_eq!(
        (item.datatype, item.data_desc.as_deref()),
        (37, Some("[Sticker]"))
    );
    // The official client writes no file fields for a sticker; the `<emojiitem>` replaces them.
    assert_eq!((item.cdn_data_url, item.cdn_data_key), (None, None));
    assert_eq!((item.data_size, item.full_md5), (None, None));
}

#[test]
fn a_sticker_stored_with_only_its_md5_keeps_an_emojiitem_without_urls() {
    // How a sticker this account sent is stored, by the official client and by us.
    let own = "<?xml version=\"1.0\"?><msg><emoji md5=\"0123456789abcdef0123456789abcdef\" type=\"2\" \
               len=\"5721\" width=\"121\" height=\"140\"/><gameext type=\"0\" content=\"0\"/></msg>";
    let emoji = sticker_emoji(own);
    assert_eq!(emoji.md5, "0123456789abcdef0123456789abcdef");
    assert_eq!(
        (emoji.emoticon_type, emoji.width, emoji.height),
        (2, 121, 140)
    );
    assert_eq!(
        (emoji.cdn_url, emoji.encrypt_url, emoji.aes_key),
        (None, None, None)
    );
}

#[test]
fn sticker_urls_off_the_sticker_hosts_are_left_out_and_an_md5_is_required() {
    let elsewhere = SERVER_STICKER.replace("snsvideo.c2c.wechat.com", "files.example.com");
    let emoji = sticker_emoji(&elsewhere);
    // Without its URL the key is not sent either.
    assert_eq!(
        (emoji.cdn_url, emoji.encrypt_url, emoji.aes_key),
        (None, None, None)
    );

    // A key that is not 32 hex digits drops the encrypted URL with it; the plain URL stays.
    let bad_key = SERVER_STICKER.replace("fedcba9876543210fedcba9876543210", "not-a-key");
    let emoji = sticker_emoji(&bad_key);
    assert_eq!((emoji.encrypt_url, emoji.aes_key), (None, None));
    assert!(emoji.cdn_url.is_some());

    let no_md5 = SERVER_STICKER.replace("md5=\"0123456789ABCDEF0123456789ABCDEF\"", "");
    let error = sticker_item(&mut RecordDataItem::default(), &no_md5).unwrap_err();
    assert!(
        codes::UNSUPPORTED_COMBINE_MESSAGE_TYPE.is(&error),
        "{error:#}"
    );
}

#[test]
fn a_store_sticker_keeps_every_field_the_official_client_copies() {
    // A sticker-store sticker as received: pack ID, extern URL and digest, thumbnail, description.
    let xml = "<msg><emoji fromusername = \"wxid_a\" type=\"2\" md5=\"0123456789abcdef0123456789abcdef\" \
               len = \"135912\" productid=\"com.tencent.xin.emoticon.pack\" \
               cdnurl = \"http://snsvideo.c2c.wechat.com/s\" designerid = \"d1\" \
               thumburl = \"http://snsvideo.c2c.wechat.com/t\" encrypturl = \"http://snsvideo.c2c.wechat.com/e\" \
               aeskey= \"fedcba9876543210fedcba9876543210\" externurl = \"http://snsvideo.c2c.wechat.com/x\" \
               externmd5 = \"00112233445566778899aabbccddeeff\" width= \"240\" height= \"240\" tpurl= \"\" \
               tpauthkey= \"\" attachedtext= \"\" lensid= \"\" linkid= \"\" desc= \"Cg4KB2RlZmF1bHQ=\" ></emoji></msg>";
    let emoji = sticker_emoji(xml);
    assert_eq!(
        emoji.product_id.as_deref(),
        Some("com.tencent.xin.emoticon.pack")
    );
    assert_eq!(emoji.designer_id.as_deref(), Some("d1"));
    assert_eq!(
        emoji.thumb_url.as_deref(),
        Some("http://snsvideo.c2c.wechat.com/t")
    );
    assert_eq!(
        (emoji.extern_url.as_deref(), emoji.extern_md5.as_deref()),
        (
            Some("http://snsvideo.c2c.wechat.com/x"),
            Some("00112233445566778899aabbccddeeff")
        )
    );
    assert_eq!(emoji.server_desc.as_deref(), Some("Cg4KB2RlZmF1bHQ="));
    assert_eq!((emoji.width, emoji.height, emoji.game_type), (240, 240, 0));
    assert_eq!(
        (emoji.tp_url, emoji.auth_key, emoji.lens_id),
        (None, None, None)
    );

    // An extern URL without a valid digest is dropped with it.
    let no_digest = xml.replace("00112233445566778899aabbccddeeff", "");
    let emoji = sticker_emoji(&no_digest);
    assert_eq!((emoji.extern_url, emoji.extern_md5), (None, None));

    // Without its key, neither the encrypted URL nor the extern URL is sent; the plain URL is.
    let no_key = xml.replace("fedcba9876543210fedcba9876543210", "");
    let emoji = sticker_emoji(&no_key);
    assert_eq!(
        (emoji.encrypt_url, emoji.extern_url, emoji.aes_key),
        (None, None, None)
    );
    assert!(emoji.cdn_url.is_some());

    // A value over its limit is left out, not shortened.
    let long_pack = xml.replace("com.tencent.xin.emoticon.pack", &"p".repeat(300));
    assert_eq!(sticker_emoji(&long_pack).product_id, None);
}

#[test]
fn a_wecom_sticker_keeps_its_https_address_and_auth_key() {
    let xml = "<msg><emoji len=\"2048\" md5=\"0123456789abcdef0123456789abcdef\" \
               aeskey=\"04040404040404040404040404040404\" \
               tpurl=\"https://wwfile.work.weixin.qq.com/cgi-bin/download?f=e&amp;p=19\" \
               tpauthkey=\"3044020100043d\"/></msg>";
    let emoji = sticker_emoji(xml);
    assert_eq!(
        emoji.tp_url.as_deref(),
        Some("https://wwfile.work.weixin.qq.com/cgi-bin/download?f=e&p=19")
    );
    assert_eq!(emoji.auth_key.as_deref(), Some("3044020100043d"));
    assert_eq!(emoji.cdn_url, None);

    // Off the WeCom host, or without an auth key, neither is sent.
    for bad in [
        xml.replace("wwfile.work.weixin.qq.com", "files.example.com"),
        xml.replace("tpauthkey=\"3044020100043d\"", ""),
    ] {
        let emoji = sticker_emoji(&bad);
        assert_eq!((emoji.tp_url, emoji.auth_key), (None, None));
    }
}

#[test]
fn a_shared_sticker_falls_back_to_the_message_md5() {
    let (item, _) = app("<type>8</type><md5>00112233445566778899aabbccddeeff</md5>\
         <appattach><emoticonmd5>not-a-digest</emoticonmd5><totallen>5</totallen></appattach>");
    assert!(item
        .preserved_child_xml
        .expect("emojiitem")
        .starts_with("<emojiitem><md5>00112233445566778899aabbccddeeff</md5>"));
}

#[test]
fn a_shared_sticker_needs_an_md5() {
    let mut item = RecordDataItem::default();
    let error = app_item(
        &mut item,
        "<msg><appmsg><type>8</type><appattach><cdnattachurl>s-id</cdnattachurl></appattach></appmsg></msg>",
    )
    .unwrap_err();
    assert!(
        codes::UNSUPPORTED_COMBINE_MESSAGE_TYPE.is(&error),
        "{error:#}"
    );
}

#[test]
fn the_emojiitem_follows_the_official_element_order() {
    let md5 = "0123456789abcdef0123456789abcdef";
    let key = "fedcba9876543210fedcba9876543210";
    // Hand-written in the element order of an official combine-forward capture (values replaced):
    // a sticker with its URLs and key, and one stored with only its MD5 and size.
    let full = EmojiItem {
        md5: md5.into(),
        emoticon_type: 2,
        cdn_url: Some("http://snsvideo.c2c.wechat.com/s?m=1&f=2".into()),
        encrypt_url: Some("http://snsvideo.c2c.wechat.com/e?m=1&f=2".into()),
        aes_key: Some(key.into()),
        width: 220,
        height: 150,
        ..Default::default()
    };
    assert_eq!(
        full.to_xml(),
        format!(
            "<emojiitem><md5>{md5}</md5><uiemoticontype>2</uiemoticontype><uigametype>0</uigametype>\
             <uigamecontent>0</uigamecontent>\
             <cdnurlstring>http://snsvideo.c2c.wechat.com/s?m=1&amp;f=2</cdnurlstring>\
             <encrypturlstring>http://snsvideo.c2c.wechat.com/e?m=1&amp;f=2</encrypturlstring>\
             <aeskey>{key}</aeskey><showrewardtips>0</showrewardtips>\
             <uiemoticonwidth>220</uiemoticonwidth><uiemoticonheight>150</uiemoticonheight></emojiitem>"
        )
    );
    let bare = EmojiItem {
        md5: md5.into(),
        emoticon_type: 2,
        width: 121,
        height: 140,
        ..Default::default()
    };
    assert_eq!(
        bare.to_xml(),
        format!(
            "<emojiitem><md5>{md5}</md5><uiemoticontype>2</uiemoticontype><uigametype>0</uigametype>\
             <uigamecontent>0</uigamecontent><showrewardtips>0</showrewardtips>\
             <uiemoticonwidth>121</uiemoticonwidth><uiemoticonheight>140</uiemoticonheight></emojiitem>"
        )
    );
    // Every optional child, in the order the official serializer writes them.
    let every = EmojiItem {
        md5: md5.into(),
        emoticon_type: 2,
        product_id: Some("com.tencent.xin.emoticon.pack".into()),
        aes_key: Some(key.into()),
        extern_url: Some("http://snsvideo.c2c.wechat.com/x".into()),
        extern_md5: Some(md5.into()),
        designer_id: Some("designer".into()),
        activity_id: Some("activity".into()),
        link_id: Some("link".into()),
        thumb_url: Some("http://snsvideo.c2c.wechat.com/t".into()),
        width: 240,
        height: 240,
        tp_url: Some("https://wwfile.work.weixin.qq.com/s".into()),
        auth_key: Some("3044020100043d".into()),
        attached_text: Some("hi".into()),
        attached_text_color: Some("ffffff".into()),
        lens_id: Some("lens".into()),
        server_desc: Some("Cg4KB2RlZmF1bHQ=".into()),
        ..Default::default()
    };
    assert_eq!(
        every.to_xml(),
        format!(
            "<emojiitem><md5>{md5}</md5><uiemoticontype>2</uiemoticontype><uigametype>0</uigametype>\
             <uigamecontent>0</uigamecontent><productid>com.tencent.xin.emoticon.pack</productid>\
             <aeskey>{key}</aeskey><externurl>http://snsvideo.c2c.wechat.com/x</externurl>\
             <externmd5>{md5}</externmd5><designerid>designer</designerid><activityid>activity</activityid>\
             <linkid>link</linkid><thumbimgurl>http://snsvideo.c2c.wechat.com/t</thumbimgurl>\
             <showrewardtips>0</showrewardtips><uiemoticonwidth>240</uiemoticonwidth>\
             <uiemoticonheight>240</uiemoticonheight>\
             <tpurlstring>https://wwfile.work.weixin.qq.com/s</tpurlstring><authkey>3044020100043d</authkey>\
             <attachedtext>hi</attachedtext><attachedtextcolor>ffffff</attachedtextcolor><lensid>lens</lensid>\
             <emoticonsvrdescstr>Cg4KB2RlZmF1bHQ=</emoticonsvrdescstr></emojiitem>"
        )
    );
}

#[test]
fn a_combined_record_carries_the_sticker_emojiitem_unchanged() {
    let mut item = RecordDataItem {
        data_id: "s1".into(),
        source_name: "Ann".into(),
        source_time: "2026-12-01 10:00:00".into(),
        ..Default::default()
    };
    sticker_item(&mut item, SERVER_STICKER).unwrap();
    let emojiitem = item.preserved_child_xml.clone().expect("emojiitem");
    let payload = wechat_protocol::forward::CombineRecordPayload {
        title: "Chat History".into(),
        description: "Ann: [Sticker]".into(),
        is_chat_room: false,
        fav_create_time: 1_700_000_000,
        items: vec![item],
    };
    let wire = wechat_protocol::forward::combine_record_xml("wxid_sender", &payload).unwrap();
    let wrapped = format!("<msg>{wire}</msg>");
    let doc = roxmltree::Document::parse(&wrapped).unwrap();
    let recorditem = doc
        .descendants()
        .find(|n| n.has_tag_name("recorditem"))
        .and_then(|n| n.text())
        .expect("recorditem")
        .to_owned();
    assert!(
        recorditem.contains("<dataitem datatype=\"37\""),
        "{recorditem}"
    );
    assert!(recorditem.contains(&emojiitem), "{recorditem}");
    for absent in ["<cdndataurl>", "<cdndatakey>", "<datasize>", "<fullmd5>"] {
        assert!(!recorditem.contains(absent), "{absent} in {recorditem}");
    }
}

/// A synthetic WeCom file-host address. Messages from WeCom senders carry such HTTPS addresses
/// and a `tpauthkey` instead of WeChat CDN references.
const WECOM_URL: &str = "https://wwfile.work.weixin.qq.com/cgi-bin/download?f=0a&amp;t=0b&amp;p=2";

#[test]
fn wecom_media_items_are_built_without_cdn_references_and_marked_for_upload() {
    // Hand-written in the shape of a received WeCom image (empty CDN attributes, `tp*` copies);
    // values are synthetic.
    let image = format!(
        "<msg><img aeskey=\"0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a\" encryver=\"0\" cdnthumbaeskey=\"\" \
         cdnthumburl=\"\" cdnthumblength=\"0\" cdnmidimgurl=\"\" length=\"0\" \
         tpthumburl=\"{WECOM_URL}\" tpthumblength=\"5420\" tpthumbaeskey=\"0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a\" \
         tpurl=\"{WECOM_URL}\" tplength=\"24013\" tpauthkey=\"0A2B3C\" \
         md5=\"0123456789abcdef0123456789abcdef\"/></msg>"
    );
    let mut item = RecordDataItem::default();
    assert_eq!(image_item(&mut item, &image).unwrap(), "[Image]");
    assert_eq!(take_wecom_media(&mut item), Some(MediaKind::Image));
    assert_eq!((item.datatype, item.data_fmt.as_deref()), (2, Some("jpg")));
    assert_eq!((&item.cdn_data_url, &item.cdn_thumb_url), (&None, &None));
    // The WeCom key is not carried into the record.
    assert_eq!((&item.cdn_data_key, &item.cdn_thumb_key), (&None, &None));

    let video = format!(
        "<msg><videomsg aeskey=\"0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b\" cdnvideourl=\"\" length=\"9000\" \
         playlength=\"4\" tpvideourl=\"{WECOM_URL}\" tpthumburl=\"{WECOM_URL}\" tpauthkey=\"0A2B3C\"/></msg>"
    );
    let mut item = RecordDataItem::default();
    assert_eq!(video_item(&mut item, &video).unwrap(), "[Video]");
    assert_eq!(take_wecom_media(&mut item), Some(MediaKind::Video));
    assert_eq!(
        (item.duration, item.cdn_data_key.as_deref()),
        (Some(4), None)
    );

    let mut item = RecordDataItem::default();
    let file = app_file_item_from(&format!(
        "<title>a.xlsx</title><type>6</type><md5>0123456789abcdef0123456789abcdef</md5>\
         <appattach><totallen>65124</totallen><attachid/><fileext>xlsx</fileext><cdnattachurl/>\
         <aeskey>0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c0c</aeskey><tpurl>{WECOM_URL}</tpurl>\
         <tpauthkey>0A2B3C</tpauthkey></appattach>"
    ));
    assert_eq!(
        app_item(&mut item, &file).unwrap(),
        app_session_summary(6, Some("a.xlsx"))
    );
    assert_eq!(take_wecom_media(&mut item), Some(MediaKind::File));
    assert_eq!(
        (
            item.datatype,
            item.data_title.as_deref(),
            item.cdn_data_key.as_deref()
        ),
        (8, Some("a.xlsx"), None)
    );

    // An item with CDN references is left as it is.
    let mut cdn = RecordDataItem::default();
    image_item(
        &mut cdn,
        "<msg><img aeskey=\"0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a\" cdnmidimgurl=\"mid-id\" \
         tpurl=\"https://wwfile.work.weixin.qq.com/x\"/></msg>",
    )
    .unwrap();
    assert_eq!(take_wecom_media(&mut cdn), None);
    assert_eq!(cdn.cdn_data_url.as_deref(), Some("mid-id"));
    assert!(cdn.cdn_data_key.is_some());
    // Text and stickers have no media to copy.
    let mut text = RecordDataItem::default();
    text_item(&mut text, "hi").unwrap();
    assert_eq!(take_wecom_media(&mut text), None);
}

fn app_file_item_from(body: &str) -> String {
    format!("<msg><appmsg>{body}</appmsg></msg>")
}
