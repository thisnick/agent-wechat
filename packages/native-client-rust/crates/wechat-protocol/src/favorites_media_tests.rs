use super::*;

/// Hex with spaces for readability.
fn hex(text: &str) -> Vec<u8> {
    hex::decode(text.split_whitespace().collect::<String>()).unwrap()
}

// The byte strings passed to `hex(...)` are written by hand from the official
// client's field layout. The miss reply has the shape the official client was
// seen receiving (synthetic values). MD5 values come from Python's hashlib and
// the ciphertext from the OpenSSL command line, not from this crate.

const BASE: [u8; 2] = [0x10, 0x2a];

fn check(data_id: &str) -> FavoriteFastUploadCheck {
    FavoriteFastUploadCheck {
        data_id: data_id.into(),
        digest: FavoriteFileDigest {
            head256md5: "h".into(),
            full_md5: "f".into(),
            size: 300,
        },
        source_type: 21,
        source_id: "700".into(),
    }
}

#[test]
fn check_request_names_each_file_with_its_digests_and_source() {
    assert_eq!(
        check_body(BASE.to_vec(), &[check("abc0")]).unwrap(),
        hex("0a02 102a
             1218 0a04 61626330 120168 1a0166 20ac02 2a07 1015 1a03 373030")
    );
    let many: Vec<_> = (0..=CHECK_LIMIT).map(|n| check(&n.to_string())).collect();
    assert!(check_body(vec![], &many).is_err());
    assert!(check_body(vec![], &[]).is_err());
    assert!(check_body(vec![], &[check("")]).is_err());
}

#[test]
fn check_reply_tells_a_miss_from_a_found_copy() {
    let raw = hex("0a06 0800 1202 0a00
         120f 0a04 61626330 120168 1a0166 20ac02
         121d 0a04 61626331 120168 1a0166 20ac02 2a0a 0a03 666964 1203 6b6579 3000");
    let results = decode_check(&raw).unwrap();
    assert_eq!(results.len(), 2);
    assert_eq!(
        (results[0].data_id.as_str(), results[0].found()),
        ("abc0", false)
    );
    assert_eq!(
        (
            results[1].data_id.as_str(),
            results[1].file_id.as_str(),
            results[1].aes_key.as_str(),
            results[1].found()
        ),
        ("abc1", "fid", "key", true)
    );
    let refused = hex("0a02 0801");
    assert!(decode_check(&refused).is_err());
}

#[test]
fn digests_pad_the_head_to_256_bytes() {
    let short = FavoriteFileDigest::of(b"abc").unwrap();
    assert_eq!(short.head256md5, "1a821a17504fe5b6180e653902fc80bc");
    assert_eq!(short.full_md5, "900150983cd24fb0d6963f7d28e17f72");
    assert_eq!(short.size, 3);
    let mut long: Vec<u8> = (0..=255).collect();
    long.extend([b'x'; 44]);
    let long = FavoriteFileDigest::of(&long).unwrap();
    assert_eq!(long.head256md5, "e2c865db4162bed963bfaa9ef6ac18f0");
    assert_eq!(long.full_md5, "0ad4174662d22f3fde58177d1fa47738");
    assert!(FavoriteFileDigest::of(b"").is_err());
}

#[test]
fn file_keys_name_the_data_or_the_thumbnail() {
    let id = "0123456789abcdef0123456789abcdef";
    let md5 = "900150983cd24fb0d6963f7d28e17f72";
    assert_eq!(
        favorite_file_key(id, md5, false),
        "92fe57a8231d2332214361e206afa6ec"
    );
    assert_eq!(
        favorite_file_key(id, md5, true),
        "36f5bc1461da84e65455b79de208634c"
    );
}

#[test]
fn uploads_are_aes_ecb_with_padding() {
    let key: Vec<u8> = (0..16).collect();
    let prepared = PreparedFavoriteUpload::with_key(
        b"abc",
        FavoriteFileType::Video,
        "92fe57a8231d2332214361e206afa6ec",
        &key,
    )
    .unwrap();
    assert_eq!(prepared.encrypted, hex("b08b1f809a035064420d1d754022ab55"));
    assert_eq!(prepared.key_hex(), "000102030405060708090a0b0c0d0e0f");
    assert_eq!(prepared.file_type.code(), 10002);
    assert!(prepared.validate().is_ok());
    assert!(
        PreparedFavoriteUpload::with_key(b"abc", FavoriteFileType::Image, "short", &key).is_err()
    );
}

#[test]
fn a_stored_picture_reads_back_and_drops_refused_files() {
    use crate::favorites::{
        FavoriteChatItem, FavoriteMediaContent, FavoriteMessageContent, FavoriteMessageSource,
    };
    let digest = |name: &str, size| FavoriteFileDigest {
        head256md5: format!("{name}-head"),
        full_md5: format!("{name}-full"),
        size,
    };
    let media = FavoriteMediaContent {
        data_id: "d".into(),
        format: String::new(),
        duration: 0,
        data: Some(FavoriteCdnFile {
            url: "data-id".into(),
            key: "k1".into(),
            digest: digest("data", 3000),
        }),
        thumb: Some(FavoriteCdnFile {
            url: "thumb-id".into(),
            key: "k2".into(),
            digest: digest("thumb", 200),
        }),
    };
    let item = FavoriteChatItem {
        source: FavoriteMessageSource {
            from_user: "wxid_peer".into(),
            to_user: "wxid_self".into(),
            real_sender: String::new(),
            server_id: 1,
            own_username: "wxid_self".into(),
        },
        content: FavoriteMessageContent::Image(media.clone()),
        created_at: 1_800_000_000,
    };
    let stored = stored_favorite_media(&item.xml().unwrap()).unwrap();
    assert_eq!(stored.created_at, 1_800_000_000);
    assert_eq!(stored.content, FavoriteMessageContent::Image(media.clone()));
    assert!(stored_favorite_media("<favitem type=\"1\"><desc>x</desc></favitem>").is_none());

    let mut only_thumb = media.clone();
    only_thumb.clear_files(&["thumb-id".into()]);
    assert!(only_thumb.data.is_some() && only_thumb.thumb.is_none());
    let mut all = media;
    all.clear_files(&[]);
    assert!(all.data.is_none() && all.thumb.is_none());
}

// Written by hand, not by our encoder: a video favorite as a server copy may
// hold it, with its children in another order, an element this parser does
// not read, server-added tag lists and an escaped key.
#[test]
fn stored_media_reads_a_hand_written_video_item() {
    let xml = "<favitem type=\"4\"><version>2</version><ctrlflag>0</ctrlflag>\
        <source sourcetype=\"21\" sourceid=\"9\"><createtime>1800000123</createtime>\
        <fromusr>wxid_peer</fromusr></source><datalist count=\"1\">\
        <dataitem dataid=\"d1\" datatype=\"4\" datasourceid=\"9\"><duration>7</duration>\
        <fullsize>2048</fullsize><fullmd5>ffff</fullmd5><cdn_datakey>k&amp;1</cdn_datakey>\
        <cdn_dataurl>file-a</cdn_dataurl><head256md5>eeee</head256md5>\
        <unknownfield>x</unknownfield><thumbfullsize>12</thumbfullsize>\
        <cdn_thumburl>thumb-a</cdn_thumburl><cdn_thumbkey>tk</cdn_thumbkey>\
        <thumbfullmd5>bbbb</thumbfullmd5><thumbhead256md5>aaaa</thumbhead256md5>\
        </dataitem></datalist><taglist/><tagidlist/></favitem>";
    let stored = stored_favorite_media(xml).unwrap();
    assert_eq!(stored.created_at, 1_800_000_123);
    let crate::favorites::FavoriteMessageContent::Video(media) = stored.content else {
        panic!("not a video");
    };
    assert_eq!((media.data_id.as_str(), media.duration), ("d1", 7));
    let data = media.data.unwrap();
    assert_eq!((data.url.as_str(), data.key.as_str()), ("file-a", "k&1"));
    assert_eq!(
        (
            data.digest.head256md5.as_str(),
            data.digest.full_md5.as_str(),
            data.digest.size
        ),
        ("eeee", "ffff", 2048)
    );
    let thumb = media.thumb.unwrap();
    assert_eq!((thumb.url.as_str(), thumb.key.as_str()), ("thumb-a", "tk"));
    assert_eq!(
        (
            thumb.digest.head256md5.as_str(),
            thumb.digest.full_md5.as_str(),
            thumb.digest.size
        ),
        ("aaaa", "bbbb", 12)
    );
}
