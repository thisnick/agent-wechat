//! Making a Favorites note with pictures, video and files against the scripted
//! server: staged uploads, chat messages, batched 8756 hit vs miss, thumbnail
//! uploads, video duration, and official limits. All data is synthetic.
use super::*;
use wechat_protocol::favorites::{
    favorite_note_body_digest, favorite_note_size_desc, FavoriteFileDigest, FavoriteFileType,
    NOTE_FILE_SIZE_LIMIT, NOTE_MEDIA_LIMIT,
};

fn tiny_jpeg(width: u32, height: u32) -> Vec<u8> {
    let img = image::RgbImage::from_pixel(width, height, image::Rgb([30, 120, 200]));
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 80)
        .encode_image(&img)
        .unwrap();
    out
}

fn tiny_mp4() -> Vec<u8> {
    let dir = wechat_platform::private_tempdir("wechat-fav-note-video-").unwrap();
    let path = dir.path().join("clip.mp4");
    assert!(std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-f", "lavfi", "-i"])
        .arg("testsrc=size=160x120:rate=15:duration=2")
        .args(["-c:v", "libx264", "-pix_fmt", "yuv420p"])
        .arg(&path)
        .status()
        .unwrap()
        .success());
    std::fs::read(&path).unwrap()
}

fn data_items(xml: &str) -> Vec<(String, String, String)> {
    let doc = roxmltree::Document::parse(xml).unwrap();
    doc.descendants()
        .filter(|node| node.is_element() && node.has_tag_name("dataitem"))
        .map(|node| {
            (
                node.attribute("datatype").unwrap_or_default().to_owned(),
                node.attribute("dataid").unwrap_or_default().to_owned(),
                node.attribute("htmlid").unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn staged_image_video_and_file_note_checks_in_one_batch_and_uploads_all_misses() {
    let (_temporary, core, server) = fixture(vec![]);
    server.miss_all.store(true, Ordering::Release);
    let jpeg = tiny_jpeg(32, 24);
    let mp4 = tiny_mp4();
    let file_bytes = vec![0x42u8; 4082];
    let img_src = core
        .upload_source("one", "photo.JPG", "image/jpeg", &jpeg)
        .unwrap();
    let vid_src = core
        .upload_source("one", "clip.mp4", "video/mp4", &mp4)
        .unwrap();
    let file_src = core
        .upload_source("one", "notes.bin", "application/octet-stream", &file_bytes)
        .unwrap();

    let added = core
        .add_favorite_note_input(
            "one",
            &FavoriteNoteInput {
                text: None,
                blocks: Some(vec![
                    FavoriteNoteBlock::Text {
                        text: "intro line".into(),
                    },
                    FavoriteNoteBlock::Image {
                        source_id: img_src.id,
                    },
                    FavoriteNoteBlock::Video {
                        source_id: vid_src.id,
                    },
                    FavoriteNoteBlock::File {
                        source_id: file_src.id,
                    },
                ]),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        (added.id, added.outcome),
        (Some(5), FavoriteChangeOutcome::Applied)
    );

    let request = &server.adds()[0];
    assert_eq!((request.item_type, request.source_type), (18, 6));
    let items = data_items(&request.xml);
    assert_eq!(items.len(), 5);
    assert_eq!(
        items
            .iter()
            .map(|(dt, _, htmlid)| (dt.as_str(), htmlid.as_str()))
            .collect::<Vec<_>>(),
        vec![
            ("8", "WeNoteHtmlFile"),
            ("1", "-1"),
            ("2", "WeNote_1"),
            ("4", "WeNote_2"),
            ("8", "WeNote_3"),
        ]
    );

    // Body + image (data + thumb) + video (data + thumb) + file = 6 files in ONE 8756 batch.
    let sent = server.sent();
    let checks: Vec<_> = sent
        .iter()
        .filter_map(|s| match s {
            Sent::Check(ids) => Some(ids.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(checks.len(), 1);
    assert_eq!(
        checks[0],
        vec![
            format!("{}0", items[0].1),
            format!("{}0", items[2].1),
            format!("{}1", items[2].1),
            format!("{}0", items[3].1),
            format!("{}1", items[3].1),
            format!("{}0", items[4].1),
        ]
    );

    // Every miss is uploaded with its official CDN file type:
    // 10001 (Image) for body, image data, image thumb, file;
    // 10002 (Video) for video data and video thumb.
    let uploads: Vec<_> = sent
        .iter()
        .filter_map(|s| match s {
            Sent::Upload(ft, _, size) => Some((*ft, *size)),
            _ => None,
        })
        .collect();
    assert_eq!(uploads.len(), 6);
    assert_eq!(uploads[0].0, FavoriteFileType::Image); // body .htm
    assert_eq!(uploads[1], (FavoriteFileType::Image, jpeg.len() as u32));
    assert_eq!(uploads[2].0, FavoriteFileType::Image); // generated image thumb
    assert!(uploads[2].1 > 0);
    assert_eq!(uploads[3], (FavoriteFileType::Video, mp4.len() as u32));
    assert_eq!(uploads[4].0, FavoriteFileType::Video); // generated video thumb
    assert!(uploads[4].1 > 0);
    assert_eq!(
        uploads[5],
        (FavoriteFileType::Image, file_bytes.len() as u32)
    );

    // Verify capture XML shapes: datafmt without dot, datatitle, datadesc, video duration,
    // no `<dataitemsource/>` on newly added items, and no thumb fields on the file item.
    let img_digest = FavoriteFileDigest::of(&jpeg).unwrap();
    let file_digest = FavoriteFileDigest::of(&file_bytes).unwrap();
    assert!(request.xml.contains(&format!(
        "<datafmt>jpg</datafmt><datatitle>photo.JPG</datatitle><datadesc>{}</datadesc>",
        favorite_note_size_desc(jpeg.len() as u64)
    )));
    assert!(request
        .xml
        .contains(&format!("<fullmd5>{}</fullmd5>", img_digest.full_md5)));
    assert!(request
        .xml
        .contains("<datafmt>mp4</datafmt><datatitle>clip.mp4</datatitle>"));
    assert!(request.xml.contains("<duration>2</duration>"));
    assert!(request.xml.contains(
        "<datafmt>bin</datafmt><datatitle>notes.bin</datatitle><datadesc>3.99KB</datadesc>\
         <cdn_dataurl>uploaded-data</cdn_dataurl>"
    ));
    assert!(request
        .xml
        .contains(&format!("<fullmd5>{}</fullmd5>", file_digest.full_md5)));
    assert!(!request.xml.contains("<dataitemsource"));

    // GET /favorites/{id} exposes each data item's dataId.
    let favorite = added.favorite.unwrap();
    let exposed_ids: Vec<_> = favorite
        .data_items
        .iter()
        .filter_map(|item| item.data_id.as_deref())
        .collect();
    assert_eq!(
        exposed_ids,
        items
            .iter()
            .map(|(_, id, _)| id.as_str())
            .collect::<Vec<_>>()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn image_only_note_omits_text_abstract_and_skips_uploads_on_8756_hit() {
    let (_temporary, core, server) = fixture(vec![]);
    server.find_all.store(true, Ordering::Release);
    let jpeg = tiny_jpeg(20, 20);
    let img_src = core
        .upload_source("one", "only.jpg", "image/jpeg", &jpeg)
        .unwrap();

    let added = core
        .add_favorite_note_input(
            "one",
            &FavoriteNoteInput {
                text: None,
                blocks: Some(vec![FavoriteNoteBlock::Image {
                    source_id: img_src.id,
                }]),
            },
        )
        .await
        .unwrap();
    assert_eq!(added.outcome, FavoriteChangeOutcome::Applied);

    let sent = server.sent();
    assert!(
        !sent.iter().any(|s| matches!(s, Sent::Upload(..))),
        "8756 hits must not upload: {sent:?}"
    );
    let request = &server.adds()[0];
    let items = data_items(&request.xml);
    assert_eq!(
        items
            .iter()
            .map(|(dt, _, htmlid)| (dt.as_str(), htmlid.as_str()))
            .collect::<Vec<_>>(),
        vec![("8", "WeNoteHtmlFile"), ("2", "WeNote_1")]
    );
    // Exact 96-byte body with trailing `<br/>` and unpadded head256md5.
    let expected_body = r#"<div><object data-type="2" id="WeNote_1" name="WeNote_1" class="item item-"></object></div><br/>"#;
    assert_eq!(expected_body.len(), 96);
    let digest = favorite_note_body_digest(expected_body.as_bytes()).unwrap();
    assert!(request.xml.contains(&format!(
        "<datadesc>96B</datadesc><cdn_dataurl>found-thumb</cdn_dataurl><cdn_datakey>found-key</cdn_datakey>\
         <head256md5>{}</head256md5><fullmd5>{}</fullmd5><fullsize>96</fullsize>",
        digest.head256md5, digest.full_md5
    )));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chat_image_video_and_file_messages_can_be_added_to_a_note() {
    let (_temporary, core, server) = fixture(vec![]);
    let img_msg = cached_picture(&core, 801);
    let vid_msg = message(
        &core,
        43,
        "peer",
        OWN,
        "<msg><videomsg aeskey='09090909090909090909090909090909' cdnvideourl='synthetic-video' \
         length='5000' playlength='12' cdnthumburl='synthetic-vthumb' \
         cdnthumbaeskey='09090909090909090909090909090909' cdnthumblength='250'/></msg>",
        802,
    );
    for asset in core.media_assets("one", &vid_msg).unwrap() {
        let (bytes, content_type) = if asset.variant == MediaVariant::Thumbnail {
            (vec![3u8; 250], "image/jpeg")
        } else {
            (vec![4u8; 5000], "video/mp4")
        };
        let _ = core.cache_asset(
            "one",
            &asset.id,
            &bytes,
            content_type,
            Some(asset.variant),
            None,
        );
    }
    let file_msg = message(
        &core,
        49,
        "peer",
        OWN,
        "<msg><appmsg appid='' sdkver='0'><title>report.pdf</title><type>6</type>\
         <appattach><totallen>6000</totallen><attachid>att1</attachid><fileext>pdf</fileext>\
         <cdnattachurl>synthetic-file</cdnattachurl><aeskey>09090909090909090909090909090909</aeskey>\
         </appattach></appmsg></msg>",
        803,
    );
    for asset in core.media_assets("one", &file_msg).unwrap() {
        let _ = core.cache_asset(
            "one",
            &asset.id,
            &vec![5u8; 6000],
            "application/pdf",
            Some(asset.variant),
            None,
        );
    }

    let added = core
        .add_favorite_note_input(
            "one",
            &FavoriteNoteInput {
                text: None,
                blocks: Some(vec![
                    FavoriteNoteBlock::Message {
                        message_id: img_msg,
                    },
                    FavoriteNoteBlock::Message {
                        message_id: vid_msg,
                    },
                    FavoriteNoteBlock::Message {
                        message_id: file_msg,
                    },
                    FavoriteNoteBlock::Text {
                        text: "summary".into(),
                    },
                ]),
            },
        )
        .await
        .unwrap();
    assert_eq!(added.outcome, FavoriteChangeOutcome::Applied);

    let request = &server.adds()[0];
    let items = data_items(&request.xml);
    assert_eq!(
        items
            .iter()
            .map(|(dt, _, htmlid)| (dt.as_str(), htmlid.as_str()))
            .collect::<Vec<_>>(),
        vec![
            ("8", "WeNoteHtmlFile"),
            ("1", "-1"),
            ("2", "WeNote_1"),
            ("4", "WeNote_2"),
            ("8", "WeNote_3"),
        ]
    );
    assert!(request.xml.contains("<duration>12</duration>"));
    assert!(request
        .xml
        .contains("<datafmt>pdf</datafmt><datatitle>report.pdf</datatitle>"));
    // Default server hits thumbnails (`*1`) and misses data (`*0`): 4 uploads (body + img + vid + file).
    let uploads: Vec<_> = server
        .sent()
        .into_iter()
        .filter_map(|s| match s {
            Sent::Upload(ft, _, size) => Some((ft, size)),
            _ => None,
        })
        .collect();
    assert_eq!(uploads.len(), 4);
    assert_eq!(uploads[0].0, FavoriteFileType::Image); // body
    assert_eq!(uploads[1], (FavoriteFileType::Image, 4000));
    assert_eq!(uploads[2], (FavoriteFileType::Video, 5000));
    assert_eq!(uploads[3], (FavoriteFileType::Image, 6000));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn note_media_limits_and_invalid_inputs_are_refused_before_sending() {
    let (_temporary, core, server) = fixture(vec![]);

    // 31 attachments exceeds the official 30-attachment limit.
    let too_many: Vec<_> = (0..=NOTE_MEDIA_LIMIT)
        .map(|i| FavoriteNoteBlock::File {
            source_id: format!("src-{i}"),
        })
        .collect();
    let error = core
        .add_favorite_note_input(
            "one",
            &FavoriteNoteInput {
                text: None,
                blocks: Some(too_many),
            },
        )
        .await
        .unwrap_err();
    assert!(codes::FAVORITE_NOTE_MEDIA_LIMIT.is(&error), "{error:#}");

    // > 200 MiB (NOTE_FILE_SIZE_LIMIT) is refused as too large (413) before reading.
    core.store
        .create_media_source(
            "one",
            "over-200m",
            "huge.bin",
            "application/octet-stream",
            NOTE_FILE_SIZE_LIMIT + 1,
            &"b".repeat(64),
            &[1],
        )
        .unwrap();
    let error = core
        .add_favorite_note_input(
            "one",
            &FavoriteNoteInput {
                text: None,
                blocks: Some(vec![FavoriteNoteBlock::File {
                    source_id: "over-200m".into(),
                }]),
            },
        )
        .await
        .unwrap_err();
    assert!(codes::FAVORITE_MEDIA_TOO_LARGE.is(&error), "{error:#}");

    // 0-byte size check is refused.
    let empty_err = super::super::note_media::check_note_file_size(0, codes::INVALID_FAVORITE_NOTE)
        .unwrap_err();
    assert!(codes::INVALID_FAVORITE_NOTE.is(&empty_err));

    // Non-image bytes staged for an `image` block are refused.
    let bad_img = core
        .upload_source("one", "not-image.jpg", "image/jpeg", b"plain text bytes")
        .unwrap();
    let error = core
        .add_favorite_note_input(
            "one",
            &FavoriteNoteInput {
                text: None,
                blocks: Some(vec![FavoriteNoteBlock::Image {
                    source_id: bad_img.id,
                }]),
            },
        )
        .await
        .unwrap_err();
    assert!(codes::INVALID_FAVORITE_NOTE.is(&error), "{error:#}");

    // A chat text message is not a media attachment block.
    let text_msg = message(&core, 1, "peer", OWN, "just text", 809);
    let error = core
        .add_favorite_note_input(
            "one",
            &FavoriteNoteInput {
                text: None,
                blocks: Some(vec![FavoriteNoteBlock::Message {
                    message_id: text_msg,
                }]),
            },
        )
        .await
        .unwrap_err();
    assert!(
        codes::UNSUPPORTED_FAVORITE_MESSAGE_TYPE.is(&error),
        "{error:#}"
    );

    // `existing` block is refused on create.
    let error = core
        .add_favorite_note_input(
            "one",
            &FavoriteNoteInput {
                text: None,
                blocks: Some(vec![FavoriteNoteBlock::Existing {
                    data_id: "d1".into(),
                }]),
            },
        )
        .await
        .unwrap_err();
    assert!(codes::INVALID_FAVORITE_NOTE.is(&error), "{error:#}");

    assert!(server.sent().is_empty());
}

fn synthetic_wxgf_fixture() -> Vec<u8> {
    std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../wechat-media/tests/fixtures/static.wxgf"
    ))
    .unwrap()
}

fn cached_wxgf_picture(
    core: &Core,
    server_id: u64,
    main_bytes: &[u8],
    thumb_bytes: &[u8],
) -> String {
    let id = message(
        core,
        3,
        "peer",
        OWN,
        &format!(
            "<msg><img aeskey='09090909090909090909090909090909' cdnmidimgurl='synthetic-wxgf' \
             length='{}' cdnthumburl='synthetic-wxgf-thumb' \
             cdnthumbaeskey='09090909090909090909090909090909' cdnthumblength='{}'/></msg>",
            main_bytes.len(),
            thumb_bytes.len(),
        ),
        server_id,
    );
    for asset in core.media_assets("one", &id).unwrap() {
        let bytes = if asset.variant == MediaVariant::Thumbnail {
            thumb_bytes
        } else {
            main_bytes
        };
        let _ = core.cache_asset(
            "one",
            &asset.id,
            bytes,
            "image/x-wxgf",
            Some(asset.variant),
            None,
        );
    }
    id
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chat_wxgf_image_and_thumb_decode_to_jpeg_and_update_format_and_title() {
    let (_temporary, core, server) = fixture(vec![]);
    server.miss_all.store(true, Ordering::Release);
    let wxgf = synthetic_wxgf_fixture();
    let expected_preview = wechat_media::wxgf_preview(&wxgf).unwrap().bytes;
    let expected_digest = FavoriteFileDigest::of(&expected_preview).unwrap();
    let raw_digest = FavoriteFileDigest::of(&wxgf).unwrap();
    assert_ne!(expected_digest.full_md5, raw_digest.full_md5);

    let msg_id = cached_wxgf_picture(&core, 851, &wxgf, &wxgf);
    let added = core
        .add_favorite_note_input(
            "one",
            &FavoriteNoteInput {
                text: None,
                blocks: Some(vec![FavoriteNoteBlock::Message { message_id: msg_id }]),
            },
        )
        .await
        .unwrap();
    assert_eq!(added.outcome, FavoriteChangeOutcome::Applied);

    let xml = &server.adds()[0].xml;
    let doc = roxmltree::Document::parse(xml).unwrap();
    let img = doc
        .descendants()
        .find(|n| n.has_tag_name("dataitem") && n.attribute("datatype") == Some("2"))
        .unwrap();
    let leaf = |name: &str| {
        img.children()
            .find(|c| c.has_tag_name(name))
            .and_then(|c| c.text())
            .unwrap_or_default()
            .to_owned()
    };
    assert_eq!(leaf("datafmt"), "jpg");
    assert!(
        leaf("datatitle").ends_with(".jpg") && !leaf("datatitle").contains(".wxgf"),
        "converted WXGF title should replace .wxgf with .jpg, got {:?}",
        leaf("datatitle")
    );
    assert_eq!(leaf("fullmd5"), expected_digest.full_md5);
    assert_eq!(leaf("thumbfullmd5"), expected_digest.full_md5);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chat_wxgf_corrupt_thumb_falls_back_to_generated_jpeg_thumbnail() {
    let (_temporary, core, server) = fixture(vec![]);
    server.miss_all.store(true, Ordering::Release);
    let wxgf = synthetic_wxgf_fixture();
    let corrupt_thumb = b"wxgf\x00not-a-valid-wxgf-thumbnail";
    let corrupt_digest = FavoriteFileDigest::of(corrupt_thumb).unwrap();

    let msg_id = cached_wxgf_picture(&core, 852, &wxgf, corrupt_thumb);
    let added = core
        .add_favorite_note_input(
            "one",
            &FavoriteNoteInput {
                text: None,
                blocks: Some(vec![FavoriteNoteBlock::Message { message_id: msg_id }]),
            },
        )
        .await
        .unwrap();
    assert_eq!(added.outcome, FavoriteChangeOutcome::Applied);

    let xml = &server.adds()[0].xml;
    let doc = roxmltree::Document::parse(xml).unwrap();
    let img = doc
        .descendants()
        .find(|n| n.has_tag_name("dataitem") && n.attribute("datatype") == Some("2"))
        .unwrap();
    let leaf = |name: &str| {
        img.children()
            .find(|c| c.has_tag_name(name))
            .and_then(|c| c.text())
            .unwrap_or_default()
            .to_owned()
    };
    assert_eq!(leaf("datafmt"), "jpg");
    assert!(!leaf("thumbfullmd5").is_empty());
    assert_ne!(
        leaf("thumbfullmd5"),
        corrupt_digest.full_md5,
        "corrupt WXGF thumbnail must not be uploaded raw"
    );
    assert!(!leaf("cdn_thumburl").is_empty());
}

#[test]
fn divider_accepts_only_its_kind() {
    let valid = serde_json::from_str::<FavoriteNoteBlock>(r#"{"kind":"divider"}"#).unwrap();
    assert_eq!(valid, FavoriteNoteBlock::Divider {});
    assert!(
        serde_json::from_str::<FavoriteNoteBlock>(r#"{"kind":"divider","text":"lost"}"#).is_err()
    );
}

#[test]
fn creation_only_objects_and_formatted_input_are_checked_before_upload() {
    use super::super::note_media::check_note_blocks;
    use crate::FavoriteNoteBlock::*;
    let objects = [
        Location {
            latitude_e6: -33800000,
            longitude_e6: 151000000,
            label: "Pier".into(),
        },
        Recording {
            source_id: "source".into(),
            duration_ms: 1000,
        },
    ];
    assert!(check_note_blocks(&objects, false).is_ok());
    for object in objects {
        assert!(check_note_blocks(&[object], true).is_err());
    }
    for invalid in [
        Location {
            latitude_e6: 90_000_001,
            longitude_e6: 0,
            label: "".into(),
        },
        Recording {
            source_id: "source".into(),
            duration_ms: 0,
        },
        Todo {
            text: "a\nb".into(),
            checked: true,
        },
        Bold {
            text: "a".repeat(10_001),
        },
        Divider {},
    ] {
        assert!(check_note_blocks(&[invalid], false).is_err());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn structured_note_pin_does_not_consume_a_recording_upload() {
    let (_temporary, core, server) = fixture(vec![]);
    server.miss_all.store(true, Ordering::Release);
    let input = |source_id, duration_ms| FavoriteNoteInput {
        text: None,
        blocks: Some(vec![
            FavoriteNoteBlock::Bold {
                text: "A & B".into(),
            },
            FavoriteNoteBlock::Location {
                latitude_e6: 40_000_000,
                longitude_e6: -70_000_000,
                label: "Pier".into(),
            },
            FavoriteNoteBlock::Recording {
                source_id,
                duration_ms,
            },
        ]),
    };
    let bad = core
        .upload_source("one", "bad.speex", "audio/x-speex", &tiny_jpeg(16, 16))
        .unwrap();
    assert!(core
        .add_favorite_note_input("one", &input(bad.id, 1400))
        .await
        .is_err());
    assert!(server.adds().is_empty());
    let short = core
        .upload_source(
            "one",
            "short.speex",
            "audio/x-speex",
            &super::super::note_media::recording::silence(),
        )
        .unwrap();
    assert!(core
        .add_favorite_note_input("one", &input(short.id, 40))
        .await
        .is_err());
    assert!(server.adds().is_empty());
    let audio = core
        .upload_source(
            "one",
            "voice.speex",
            "audio/x-speex",
            &super::super::note_media::recording::silence().repeat(70),
        )
        .unwrap();
    let added = core
        .add_favorite_note_input("one", &input(audio.id, 1399))
        .await
        .unwrap();
    assert_eq!(added.outcome, FavoriteChangeOutcome::Applied);
    let request = &server.adds()[0];
    let items = data_items(&request.xml);
    assert_eq!(
        items
            .iter()
            .map(|(kind, _, anchor)| (kind.as_str(), anchor.as_str()))
            .collect::<Vec<_>>(),
        [
            ("8", "WeNoteHtmlFile"),
            ("1", "-1"),
            ("6", "WeNote_1"),
            ("3", "WeNote_2")
        ]
    );
    assert!(request.xml.contains("<duration>1400</duration>"));
    assert!(request.xml.contains("<datatitle>voice.speex</datatitle>"));
    let uploads = server
        .sent()
        .iter()
        .filter_map(|s| match s {
            Sent::Upload(_, _, size) => Some(*size),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(uploads.len(), 2);
    assert_eq!(uploads[1], 4200);
}
