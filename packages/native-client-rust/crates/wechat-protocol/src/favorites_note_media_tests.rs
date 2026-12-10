use super::*;
use crate::favorites::{
    favorite_note_body_digest, FavoriteCdnFile, FavoriteFileDigest, FavoriteFileType,
};

fn cdn_file(url: &str, key: &str, head: &str, full: &str, size: u32) -> FavoriteCdnFile {
    FavoriteCdnFile {
        url: url.into(),
        key: key.into(),
        digest: FavoriteFileDigest {
            head256md5: head.into(),
            full_md5: full.into(),
            size,
        },
    }
}

fn sample_image(html_id: &str, carried_over: bool) -> FavoriteNoteMediaItem {
    FavoriteNoteMediaItem {
        kind: FavoriteNoteMediaKind::Image,
        data_id: "img00000000000000000000000000001".into(),
        html_id: html_id.into(),
        data_source_id: "src00000000000000000000000000001".into(),
        format: "jpg".into(),
        title: "sample.jpg".into(),
        desc: String::new(),
        duration: 0,
        data: Some(cdn_file(
            "cdn-img-data-1",
            "11111111111111111111111111111111",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            4082,
        )),
        thumb: Some(cdn_file(
            "cdn-img-thumb-1",
            "22222222222222222222222222222222",
            "cccccccccccccccccccccccccccccccc",
            "dddddddddddddddddddddddddddddddd",
            1234,
        )),
        carried_over,
    }
}

fn sample_file(html_id: &str, carried_over: bool) -> FavoriteNoteMediaItem {
    FavoriteNoteMediaItem {
        kind: FavoriteNoteMediaKind::File,
        data_id: "fil00000000000000000000000000002".into(),
        html_id: html_id.into(),
        data_source_id: "src00000000000000000000000000001".into(),
        format: "bin".into(),
        title: "sample.bin".into(),
        desc: String::new(),
        duration: 0,
        data: Some(cdn_file(
            "cdn-file-data-2",
            "33333333333333333333333333333333",
            "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
            "ffffffffffffffffffffffffffffffff",
            20000,
        )),
        thumb: None,
        carried_over,
    }
}

fn sample_video(html_id: &str) -> FavoriteNoteMediaItem {
    FavoriteNoteMediaItem {
        kind: FavoriteNoteMediaKind::Video,
        data_id: "vid00000000000000000000000000003".into(),
        html_id: html_id.into(),
        data_source_id: "src00000000000000000000000000001".into(),
        format: "mp4".into(),
        title: "clip.mp4".into(),
        desc: String::new(),
        duration: 12,
        data: Some(cdn_file(
            "cdn-vid-data-3",
            "44444444444444444444444444444444",
            "12121212121212121212121212121212",
            "34343434343434343434343434343434",
            1_572_864,
        )),
        thumb: Some(cdn_file(
            "cdn-vid-thumb-3",
            "55555555555555555555555555555555",
            "56565656565656565656565656565656",
            "78787878787878787878787878787878",
            4321,
        )),
        carried_over: false,
    }
}

#[test]
fn size_desc_matches_official_units_and_rounding() {
    assert_eq!(favorite_note_size_desc(0), "0B");
    assert_eq!(favorite_note_size_desc(122), "122B");
    assert_eq!(favorite_note_size_desc(1023), "1023B");
    assert_eq!(favorite_note_size_desc(1024), "1.00KB");
    assert_eq!(favorite_note_size_desc(4082), "3.99KB");
    assert_eq!(favorite_note_size_desc(20000), "19.53KB");
    assert_eq!(favorite_note_size_desc(1_572_864), "1.50MB");
    assert_eq!(favorite_note_size_desc(1024 * 1024 * 1024), "1.00GB");
}

#[test]
fn media_kinds_map_to_official_data_types_and_cdn_file_types() {
    assert_eq!(FavoriteNoteMediaKind::Image.data_type(), 2);
    assert_eq!(FavoriteNoteMediaKind::Video.data_type(), 4);
    assert_eq!(FavoriteNoteMediaKind::File.data_type(), 8);
    assert_eq!(
        FavoriteNoteMediaKind::Image.file_type(),
        FavoriteFileType::Image
    );
    assert_eq!(
        FavoriteNoteMediaKind::File.file_type(),
        FavoriteFileType::Image
    );
    assert_eq!(
        FavoriteNoteMediaKind::Video.file_type(),
        FavoriteFileType::Video
    );
    assert_eq!(
        FavoriteNoteMediaKind::from_data_type(2),
        Some(FavoriteNoteMediaKind::Image)
    );
    assert_eq!(
        FavoriteNoteMediaKind::from_data_type(4),
        Some(FavoriteNoteMediaKind::Video)
    );
    assert_eq!(
        FavoriteNoteMediaKind::from_data_type(8),
        Some(FavoriteNoteMediaKind::File)
    );
    assert_eq!(FavoriteNoteMediaKind::from_data_type(3), None);
}

#[test]
fn html_id_allocation_starts_at_wenote_1_and_skips_used_ids() {
    assert_eq!(next_favorite_note_html_id(std::iter::empty()), "WeNote_1");
    assert_eq!(next_favorite_note_html_id(["WeNote_0"]), "WeNote_1");
    assert_eq!(
        next_favorite_note_html_id(["WeNote_1", "WeNote_2"]),
        "WeNote_3"
    );
    assert_eq!(
        next_favorite_note_html_id(["WeNote_4", "custom"]),
        "WeNote_5"
    );
}

#[test]
fn html_body_matches_official_capture_shapes() {
    // Image-only note: 96 bytes, ends with `<br/>`.
    let image_only = favorite_note_parts_html(&[FavoriteNotePart::Media(Box::new(sample_image(
        "WeNote_1", false,
    )))])
    .unwrap();
    assert_eq!(
        image_only,
        r#"<div><object data-type="2" id="WeNote_1" name="WeNote_1" class="item item-"></object></div><br/>"#
    );
    assert_eq!(image_only.len(), 96);

    // One line of text followed by an image: ends with `<br/>`.
    let text_and_image = favorite_note_parts_html(&[
        FavoriteNotePart::Text("sample media note line".into()),
        FavoriteNotePart::Media(Box::new(sample_image("WeNote_1", false))),
    ])
    .unwrap();
    assert_eq!(
        text_and_image,
        concat!(
            r#"<p>sample media note line</p>"#,
            r#"<div><object data-type="2" id="WeNote_1" name="WeNote_1" class="item item-"></object></div>"#,
            r#"<br/>"#
        )
    );

    // Text, image and file: numbered from WeNote_1, ends with `<br/>`.
    let text_image_file = favorite_note_parts_html(&[
        FavoriteNotePart::Text("first\n\nsecond".into()),
        FavoriteNotePart::Media(Box::new(sample_image("WeNote_1", false))),
        FavoriteNotePart::Media(Box::new(sample_file("WeNote_2", false))),
    ])
    .unwrap();
    assert_eq!(
        text_image_file,
        concat!(
            r#"<p>first</p><br/><p>second</p>"#,
            r#"<div><object data-type="2" id="WeNote_1" name="WeNote_1" class="item item-"></object></div>"#,
            r#"<div><object data-type="8" id="WeNote_2" name="WeNote_2" class="item item-"></object></div>"#,
            r#"<br/>"#
        )
    );

    // Media followed by text: no extra trailing `<br/>`.
    let media_then_text = favorite_note_parts_html(&[
        FavoriteNotePart::Media(Box::new(sample_image("WeNote_1", false))),
        FavoriteNotePart::Text("caption & <tag>".into()),
    ])
    .unwrap();
    assert_eq!(
        media_then_text,
        concat!(
            r#"<div><object data-type="2" id="WeNote_1" name="WeNote_1" class="item item-"></object></div>"#,
            r#"<p>caption &amp; &lt;tag&gt;</p>"#
        )
    );
}

#[test]
fn image_only_note_xml_omits_text_abstract_and_matches_official_order() {
    let parts = vec![FavoriteNotePart::Media(Box::new(sample_image(
        "WeNote_1", false,
    )))];
    let html = favorite_note_parts_html(&parts).unwrap();
    let digest = favorite_note_body_digest(html.as_bytes()).unwrap();
    let item = FavoriteRichNoteItem {
        parts,
        own_username: "wxid_example".into(),
        device_id: "AQIDBAUGBwgJCgsMDQ4PEA==".into(),
        source_id: "src00000000000000000000000000001".into(),
        created_at: 1_760_000_000,
        version: 1,
        body_data_id: "body0000000000000000000000000001".into(),
        body: Some(FavoriteCdnFile {
            url: "cdn-body-1".into(),
            key: "00000000000000000000000000000001".into(),
            digest: digest.clone(),
        }),
        text_data_id: String::new(),
    };
    let expected = format!(
        concat!(
            r#"<favitem type="18">"#,
            r#"<ctrlflag>127</ctrlflag>"#,
            r#"<version>1</version>"#,
            r#"<deviceid>AQIDBAUGBwgJCgsMDQ4PEA==</deviceid>"#,
            r#"<source sourcetype="6" sourceid="src00000000000000000000000000001">"#,
            r#"<fromusr>wxid_example</fromusr>"#,
            r#"<createtime>1760000000</createtime>"#,
            r#"</source>"#,
            r#"<datalist>"#,
            r#"<dataitem datatype="8" dataid="body0000000000000000000000000001" datasourceid="src00000000000000000000000000001" htmlid="WeNoteHtmlFile">"#,
            r#"<datafmt>.htm</datafmt>"#,
            r#"<datatitle>body0000000000000000000000000001.htm</datatitle>"#,
            r#"<datadesc>96B</datadesc>"#,
            r#"<cdn_dataurl>cdn-body-1</cdn_dataurl>"#,
            r#"<cdn_datakey>00000000000000000000000000000001</cdn_datakey>"#,
            r#"<head256md5>{head}</head256md5>"#,
            r#"<fullmd5>{full}</fullmd5>"#,
            r#"<fullsize>96</fullsize>"#,
            r#"</dataitem>"#,
            r#"<dataitem datatype="2" dataid="img00000000000000000000000000001" datasourceid="src00000000000000000000000000001" htmlid="WeNote_1">"#,
            r#"<datafmt>jpg</datafmt>"#,
            r#"<datatitle>sample.jpg</datatitle>"#,
            r#"<datadesc>3.99KB</datadesc>"#,
            r#"<thumbfullsize>1234</thumbfullsize>"#,
            r#"<cdn_dataurl>cdn-img-data-1</cdn_dataurl>"#,
            r#"<cdn_datakey>11111111111111111111111111111111</cdn_datakey>"#,
            r#"<cdn_thumburl>cdn-img-thumb-1</cdn_thumburl>"#,
            r#"<cdn_thumbkey>22222222222222222222222222222222</cdn_thumbkey>"#,
            r#"<head256md5>aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa</head256md5>"#,
            r#"<fullmd5>bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb</fullmd5>"#,
            r#"<thumbhead256md5>cccccccccccccccccccccccccccccccc</thumbhead256md5>"#,
            r#"<thumbfullmd5>dddddddddddddddddddddddddddddddd</thumbfullmd5>"#,
            r#"<fullsize>4082</fullsize>"#,
            r#"</dataitem>"#,
            r#"</datalist>"#,
            r#"</favitem>"#,
        ),
        head = digest.head256md5,
        full = digest.full_md5,
    );
    assert_eq!(item.xml().unwrap(), expected);
}

#[test]
fn rich_note_xml_orders_body_abstract_then_media_with_carried_over_and_video_duration() {
    let mut carried_image = sample_image("WeNote_1", true);
    carried_image.desc = "3.99KB".into();
    let parts = vec![
        FavoriteNotePart::Text("first line".into()),
        FavoriteNotePart::Media(Box::new(carried_image)),
        FavoriteNotePart::Text("second line".into()),
        FavoriteNotePart::Media(Box::new(sample_video("WeNote_2"))),
        FavoriteNotePart::Media(Box::new(sample_file("WeNote_3", false))),
    ];
    let html = favorite_note_parts_html(&parts).unwrap();
    let digest = favorite_note_body_digest(html.as_bytes()).unwrap();
    let item = FavoriteRichNoteItem {
        parts,
        own_username: "wxid_example".into(),
        device_id: String::new(),
        source_id: "src00000000000000000000000000001".into(),
        created_at: 1_760_000_000,
        version: 2,
        body_data_id: "body0000000000000000000000000002".into(),
        body: Some(FavoriteCdnFile {
            url: "cdn-body-2".into(),
            key: "00000000000000000000000000000002".into(),
            digest: digest.clone(),
        }),
        text_data_id: "txt00000000000000000000000000002".into(),
    };
    let expected = format!(
        concat!(
            r#"<favitem type="18">"#,
            r#"<ctrlflag>127</ctrlflag>"#,
            r#"<version>2</version>"#,
            r#"<source sourcetype="6" sourceid="src00000000000000000000000000001">"#,
            r#"<fromusr>wxid_example</fromusr>"#,
            r#"<createtime>1760000000</createtime>"#,
            r#"</source>"#,
            r#"<datalist>"#,
            r#"<dataitem datatype="8" dataid="body0000000000000000000000000002" datasourceid="src00000000000000000000000000001" htmlid="WeNoteHtmlFile">"#,
            r#"<datafmt>.htm</datafmt>"#,
            r#"<datatitle>body0000000000000000000000000002.htm</datatitle>"#,
            r#"<datadesc>{body_size}B</datadesc>"#,
            r#"<cdn_dataurl>cdn-body-2</cdn_dataurl>"#,
            r#"<cdn_datakey>00000000000000000000000000000002</cdn_datakey>"#,
            r#"<head256md5>{head}</head256md5>"#,
            r#"<fullmd5>{full}</fullmd5>"#,
            r#"<fullsize>{body_size}</fullsize>"#,
            r#"</dataitem>"#,
            r#"<dataitem datatype="1" dataid="txt00000000000000000000000000002" htmlid="-1">"#,
            "<datadesc>first line\nsecond line\n</datadesc>",
            r#"</dataitem>"#,
            r#"<dataitem datatype="2" dataid="img00000000000000000000000000001" datasourceid="src00000000000000000000000000001" htmlid="WeNote_1">"#,
            r#"<datafmt>jpg</datafmt>"#,
            r#"<datatitle>sample.jpg</datatitle>"#,
            r#"<datadesc>3.99KB</datadesc>"#,
            r#"<thumbfullsize>1234</thumbfullsize>"#,
            r#"<cdn_dataurl>cdn-img-data-1</cdn_dataurl>"#,
            r#"<cdn_datakey>11111111111111111111111111111111</cdn_datakey>"#,
            r#"<cdn_thumburl>cdn-img-thumb-1</cdn_thumburl>"#,
            r#"<cdn_thumbkey>22222222222222222222222222222222</cdn_thumbkey>"#,
            r#"<head256md5>aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa</head256md5>"#,
            r#"<fullmd5>bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb</fullmd5>"#,
            r#"<thumbhead256md5>cccccccccccccccccccccccccccccccc</thumbhead256md5>"#,
            r#"<thumbfullmd5>dddddddddddddddddddddddddddddddd</thumbfullmd5>"#,
            r#"<fullsize>4082</fullsize>"#,
            r#"<dataitemsource/>"#,
            r#"</dataitem>"#,
            r#"<dataitem datatype="4" dataid="vid00000000000000000000000000003" datasourceid="src00000000000000000000000000001" htmlid="WeNote_2">"#,
            r#"<datafmt>mp4</datafmt>"#,
            r#"<datatitle>clip.mp4</datatitle>"#,
            r#"<datadesc>1.50MB</datadesc>"#,
            r#"<thumbfullsize>4321</thumbfullsize>"#,
            r#"<cdn_dataurl>cdn-vid-data-3</cdn_dataurl>"#,
            r#"<cdn_datakey>44444444444444444444444444444444</cdn_datakey>"#,
            r#"<cdn_thumburl>cdn-vid-thumb-3</cdn_thumburl>"#,
            r#"<cdn_thumbkey>55555555555555555555555555555555</cdn_thumbkey>"#,
            r#"<head256md5>12121212121212121212121212121212</head256md5>"#,
            r#"<fullmd5>34343434343434343434343434343434</fullmd5>"#,
            r#"<thumbhead256md5>56565656565656565656565656565656</thumbhead256md5>"#,
            r#"<thumbfullmd5>78787878787878787878787878787878</thumbfullmd5>"#,
            r#"<fullsize>1572864</fullsize>"#,
            r#"<duration>12</duration>"#,
            r#"</dataitem>"#,
            r#"<dataitem datatype="8" dataid="fil00000000000000000000000000002" datasourceid="src00000000000000000000000000001" htmlid="WeNote_3">"#,
            r#"<datafmt>bin</datafmt>"#,
            r#"<datatitle>sample.bin</datatitle>"#,
            r#"<datadesc>19.53KB</datadesc>"#,
            r#"<cdn_dataurl>cdn-file-data-2</cdn_dataurl>"#,
            r#"<cdn_datakey>33333333333333333333333333333333</cdn_datakey>"#,
            r#"<head256md5>eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee</head256md5>"#,
            r#"<fullmd5>ffffffffffffffffffffffffffffffff</fullmd5>"#,
            r#"<fullsize>20000</fullsize>"#,
            r#"</dataitem>"#,
            r#"</datalist>"#,
            r#"</favitem>"#,
        ),
        body_size = digest.size,
        head = digest.head256md5,
        full = digest.full_md5,
    );
    assert_eq!(item.xml().unwrap(), expected);
}

#[test]
fn rich_note_validation_enforces_attachment_limit_and_uniqueness() {
    let mut parts = Vec::new();
    for i in 1..=(NOTE_MEDIA_LIMIT + 1) {
        let mut media = sample_file(&format!("WeNote_{i}"), false);
        media.data_id = format!("fil{i:029}");
        parts.push(FavoriteNotePart::Media(Box::new(media)));
    }
    let html = favorite_note_parts_html(&parts).unwrap();
    let digest = favorite_note_body_digest(html.as_bytes()).unwrap();
    let over_limit = FavoriteRichNoteItem {
        parts,
        own_username: "wxid_example".into(),
        device_id: String::new(),
        source_id: "src1".into(),
        created_at: 1,
        version: 1,
        body_data_id: "body1".into(),
        body: Some(FavoriteCdnFile {
            url: "cdn-body".into(),
            key: "key-body".into(),
            digest,
        }),
        text_data_id: String::new(),
    };
    assert!(over_limit.xml().is_err());

    // Duplicate htmlid is refused.
    let mut second = sample_file("WeNote_1", false);
    second.data_id = "fil-second".into();
    let dup_parts = vec![
        FavoriteNotePart::Media(Box::new(sample_image("WeNote_1", false))),
        FavoriteNotePart::Media(Box::new(second)),
    ];
    let html = favorite_note_parts_html(&dup_parts).unwrap();
    let dup = FavoriteRichNoteItem {
        parts: dup_parts,
        body: Some(FavoriteCdnFile {
            url: "cdn-body".into(),
            key: "key-body".into(),
            digest: favorite_note_body_digest(html.as_bytes()).unwrap(),
        }),
        ..over_limit.clone()
    };
    assert!(dup.xml().is_err());

    // File with a thumbnail is refused.
    let mut bad_file = sample_file("WeNote_1", false);
    bad_file.thumb = sample_image("WeNote_1", false).thumb;
    let bad_parts = vec![FavoriteNotePart::Media(Box::new(bad_file))];
    let html = favorite_note_parts_html(&bad_parts).unwrap();
    let with_thumb = FavoriteRichNoteItem {
        parts: bad_parts,
        body: Some(FavoriteCdnFile {
            url: "cdn-body".into(),
            key: "key-body".into(),
            digest: favorite_note_body_digest(html.as_bytes()).unwrap(),
        }),
        ..over_limit
    };
    assert!(with_thumb.xml().is_err());
}
