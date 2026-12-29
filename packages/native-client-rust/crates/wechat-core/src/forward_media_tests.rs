use super::super::source::assets_within;
use super::*;
use std::sync::Mutex as StdMutex;
use wechat_protocol::media::{
    DownloadedMedia, MediaDescriptor, PreparedImageUpload, PreparedVideoUpload, UploadedImage,
    UploadedVideo,
};

/// A CDN that records each object it is asked to upload: its file type and plaintext length.
/// With `refuse_thumbnails`, a thumbnail upload fails.
#[derive(Default)]
struct RecordingCdn {
    uploads: StdMutex<Vec<(u32, u32)>>,
    refuse_thumbnails: bool,
}

impl MediaTransport for RecordingCdn {
    fn download(&self, _: &MediaDescriptor, _: Progress<'_>) -> Result<DownloadedMedia> {
        unreachable!("record uploads download nothing")
    }
    fn upload(&self, prepared: &PreparedUpload, progress: Progress<'_>) -> Result<UploadedMedia> {
        progress(0, Some(u64::from(prepared.plaintext_bytes)))?;
        ensure!(
            !(self.refuse_thumbnails && prepared.file_name == "thumb.jpg"),
            "upload refused"
        );
        let mut uploads = self.uploads.lock().unwrap();
        uploads.push((prepared.kind.filetype(), prepared.plaintext_bytes));
        Ok(UploadedMedia {
            descriptor: MediaDescriptor {
                file_id: format!("3057020100044b{:02}", uploads.len()),
                aes_key: prepared.aes_key.clone(),
                quality: prepared.kind,
                expected_bytes: Some(u64::from(prepared.plaintext_bytes)),
                expected_md5: Some(prepared.md5.clone()),
                strict_size: true,
                expires_at: None,
            },
            plaintext_bytes: prepared.plaintext_bytes,
            md5: prepared.md5.clone(),
            sha256: prepared.sha256.clone(),
            file_name: prepared.file_name.clone(),
            width: None,
            height: None,
        })
    }
    fn upload_image(&self, _: &PreparedImageUpload, _: Progress<'_>) -> Result<UploadedImage> {
        unreachable!("a record item is uploaded as plain objects")
    }
    fn upload_standard_image(
        &self,
        _: &wechat_protocol::media::PreparedStandardImageUpload,
        _: Progress<'_>,
    ) -> Result<UploadedImage> {
        unreachable!("a record item is uploaded as plain objects")
    }
    fn upload_video(&self, _: &PreparedVideoUpload, _: Progress<'_>) -> Result<UploadedVideo> {
        unreachable!("a record item is uploaded as plain objects")
    }
}

fn wecom_item(datatype: u32) -> RecordDataItem {
    RecordDataItem {
        datatype,
        data_id: "0123456789abcdef0123456789abcdef".into(),
        source_name: "Wei".into(),
        source_time: "2026-11-25 09:15:00".into(),
        from_user: Some("25984984908147974@openim".into()),
        real_chat_name: Some("49582626113@chatroom".into()),
        src_msg_local_id: Some("19".into()),
        src_msg_create_time: 1_795_312_950,
        from_new_msg_id: Some("8037330910467112975".into()),
        data_title: (datatype == 8).then(|| "a.xlsx".into()),
        data_fmt: Some(if datatype == 8 { "xlsx" } else { "jpg" }.into()),
        data_size: Some(24_013),
        full_md5: Some("0123456789abcdef0123456789abcdef".into()),
        duration: (datatype == 4).then_some(4),
        cdn_encry_ver: Some(1),
        ..Default::default()
    }
}

/// The `<recordinfo>` text of a record holding `item`.
fn record_xml(item: RecordDataItem) -> String {
    let payload = CombineRecordPayload {
        title: "Chat History for Group Chats".into(),
        description: "Wei: [Image]".into(),
        is_chat_room: true,
        fav_create_time: 1_795_312_950,
        items: vec![item],
    };
    let wire = combine_record_xml("wxid_sender", &payload).unwrap();
    let wrapped = format!("<msg>{wire}</msg>");
    let doc = roxmltree::Document::parse(&wrapped).unwrap();
    let app = xml_child(doc.root_element(), "appmsg").unwrap();
    xml_text(xml_child(app, "recorditem").unwrap()).unwrap()
}

#[test]
fn each_kind_uploads_its_bytes_and_an_image_thumbnail_as_the_official_file_types() {
    let data = vec![7u8; 4000];
    let thumb = vec![9u8; 300];
    for (kind, thumb, expected) in [
        (
            MediaKind::Image,
            Some(&thumb[..]),
            vec![(1, 4000), (1, 300)],
        ),
        (
            MediaKind::Video,
            Some(&thumb[..]),
            vec![(4, 4000), (1, 300)],
        ),
        (MediaKind::File, None, vec![(5, 4000)]),
    ] {
        let uploads = prepare_record_uploads(kind, "a.bin", "wxid_dest", &data, thumb).unwrap();
        let cdn = RecordingCdn::default();
        let (copy, thumb_copy) = upload_record_copies(&cdn, &uploads, &|_, _| Ok(())).unwrap();
        assert_eq!(*cdn.uploads.lock().unwrap(), expected, "{kind:?}");
        assert_eq!(thumb_copy.is_some(), kind != MediaKind::File);
        // Each object has its own key.
        if let Some(thumb_copy) = thumb_copy {
            assert_ne!(copy.descriptor.aes_key, thumb_copy.descriptor.aes_key);
        }
    }
    // A file over the ordinary upload limit needs the large-file route, which isn't used here.
    let large = vec![0u8; MAX_NATIVE_UPLOAD_BYTES + 1];
    let error = prepare_record_uploads(MediaKind::File, "a.bin", "wxid_dest", &large, None)
        .err()
        .unwrap();
    assert!(codes::FORWARD_MEDIA_UNAVAILABLE.is(&error), "{error:#}");
    assert!(prepare_record_uploads(MediaKind::Voice, "a", "wxid_dest", &data, None).is_err());
    // A stopped forward ends the upload.
    let uploads =
        prepare_record_uploads(MediaKind::File, "a.bin", "wxid_dest", &data, None).unwrap();
    let stopped = |_: u64, _: Option<u64>| -> Result<()> { bail!(codes::CANCELLED) };
    let error = upload_record_copies(&RecordingCdn::default(), &uploads, &stopped)
        .err()
        .unwrap();
    assert!(codes::CANCELLED.is(&error));
}

#[test]
fn an_uploaded_image_item_carries_the_new_cdn_copies_and_no_wecom_fields() {
    let data = vec![7u8; 4000];
    let thumb = vec![9u8; 300];
    let uploads = prepare_record_uploads(
        MediaKind::Image,
        "image.jpg",
        "wxid_dest",
        &data,
        Some(&thumb),
    )
    .unwrap();
    let (copy, thumb_copy) =
        upload_record_copies(&RecordingCdn::default(), &uploads, &|_, _| Ok(())).unwrap();
    let mut item = wecom_item(2);
    item.data_fmt = Some("png".into());
    apply_record_upload(&mut item, MediaKind::Image, &copy, thumb_copy.as_ref());
    let thumb_copy = thumb_copy.unwrap();
    let key = crate::media::hex_string(&copy.descriptor.aes_key);
    let thumb_key = crate::media::hex_string(&thumb_copy.descriptor.aes_key);
    let record = record_xml(item);
    // The fields the official client overwrites after its upload (the new references, keys,
    // sizes and digest, `jpg`), in our writer's element order. Its `<filetype>`,
    // `<thumbfiletype>` and `<thumbfullmd5>` are left out; the thumbnail digest is unused.
    let expected = format!(
        "<datafmt>jpg</datafmt><cdndataurl>3057020100044b01</cdndataurl><cdndatakey>{key}</cdndatakey>\
         <cdnthumburl>3057020100044b02</cdnthumburl><cdnthumbkey>{thumb_key}</cdnthumbkey>\
         <datasize>4000</datasize><thumbsize>300</thumbsize><fullmd5>{}</fullmd5>\
         <cdnencryver>1</cdnencryver>",
        copy.md5
    );
    assert_ne!(thumb_copy.md5, copy.md5);
    assert!(record.contains(&expected), "{record}");
    for absent in [
        "<tpdataurl>",
        "<tpthumburl>",
        "<tpaeskey>",
        "<tpauthkey>",
        "<filetype>",
        "<thumbfiletype>",
        "wwfile",
    ] {
        assert!(!record.contains(absent), "{absent} in {record}");
    }
}

#[test]
fn uploaded_video_and_file_items_keep_their_format_and_details() {
    let data = vec![7u8; 4000];
    let thumb = vec![9u8; 300];
    let uploads = prepare_record_uploads(
        MediaKind::Video,
        "video.mp4",
        "wxid_dest",
        &data,
        Some(&thumb),
    )
    .unwrap();
    let (copy, thumb_copy) =
        upload_record_copies(&RecordingCdn::default(), &uploads, &|_, _| Ok(())).unwrap();
    let mut video = wecom_item(4);
    video.data_fmt = Some("mp4".into());
    apply_record_upload(&mut video, MediaKind::Video, &copy, thumb_copy.as_ref());
    assert_eq!(
        (
            video.cdn_data_url.as_deref(),
            video.cdn_thumb_url.as_deref()
        ),
        (Some("3057020100044b01"), Some("3057020100044b02"))
    );
    assert_eq!(
        (video.data_fmt.as_deref(), video.duration),
        (Some("mp4"), Some(4))
    );

    let uploads =
        prepare_record_uploads(MediaKind::File, "a.xlsx", "wxid_dest", &data, None).unwrap();
    let (copy, _) =
        upload_record_copies(&RecordingCdn::default(), &uploads, &|_, _| Ok(())).unwrap();
    let mut file = wecom_item(8);
    apply_record_upload(&mut file, MediaKind::File, &copy, None);
    assert_eq!(file.cdn_data_url.as_deref(), Some("3057020100044b01"));
    assert_eq!(
        (
            file.data_fmt.as_deref(),
            file.data_title.as_deref(),
            file.data_size
        ),
        (Some("xlsx"), Some("a.xlsx"), Some(4000))
    );
    assert!(file.cdn_thumb_url.is_none());
}

#[test]
fn an_item_whose_media_is_not_copied_becomes_its_text_placeholder() {
    for (datatype, kind, placeholder) in [
        (2, MediaKind::Image, "[Image]"),
        (4, MediaKind::Video, "[Video]"),
        (8, MediaKind::File, "[File]"),
    ] {
        let mut item = wecom_item(datatype);
        downgrade_record_item(&mut item, kind);
        let expected = RecordDataItem {
            datatype: 1,
            data_desc: Some(placeholder.into()),
            ..wecom_item(datatype)
        };
        // Who sent it and when stay; every media field goes.
        assert_eq!(item.data_id, expected.data_id);
        assert_eq!(
            (
                item.from_user,
                item.from_new_msg_id,
                item.src_msg_create_time
            ),
            (
                expected.from_user,
                expected.from_new_msg_id,
                expected.src_msg_create_time
            )
        );
        assert_eq!(
            (item.datatype, item.data_desc.as_deref()),
            (1, Some(placeholder))
        );
        assert_eq!(
            (
                item.data_fmt,
                item.data_size,
                item.full_md5,
                item.duration,
                item.data_title
            ),
            (None, None, None, None, None)
        );
        assert_eq!(item.cdn_encry_ver, None);
    }
    let mut item = wecom_item(2);
    downgrade_record_item(&mut item, MediaKind::Image);
    let record = record_xml(item);
    assert!(
        record.contains("<dataitem datatype=\"1\" dataid=\"0123456789abcdef0123456789abcdef\">"),
        "{record}"
    );
    assert!(record.contains("<datadesc>[Image]</datadesc>"), "{record}");
}

#[test]
fn an_image_thumbnail_is_a_small_jpeg_made_from_its_bytes() {
    let mut png = Vec::new();
    image::RgbImage::from_pixel(400, 300, image::Rgb([200, 30, 30]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let thumb = record_thumbnail(MediaKind::Image, &png, || Ok(()))
        .unwrap()
        .unwrap();
    assert_eq!(
        image::guess_format(&thumb).unwrap(),
        image::ImageFormat::Jpeg
    );
    let decoded = image::load_from_memory(&thumb).unwrap();
    assert!(decoded.width() <= 160 && decoded.height() <= 160);
    assert!(record_thumbnail(MediaKind::File, &png, || Ok(()))
        .unwrap()
        .is_none());
}

#[test]
fn stopping_a_record_marks_the_step_and_cancels_the_rest() {
    let queued = || ForwardReceipts {
        items: (0..2)
            .map(|_| ForwardStepReceipt {
                state: "queued".into(),
                ..Default::default()
            })
            .collect(),
    };
    let mut receipts = queued();
    let RecordReady::Stop { stop, code } =
        stop_record(&mut receipts, 0, RecordStop::Failed, "boom")
    else {
        panic!("expected a stop");
    };
    assert_eq!((stop, code.as_str()), (RecordStop::Failed, "boom"));
    assert_eq!(receipts.items[0].state, "failed");
    assert_eq!(receipts.items[0].error_code.as_deref(), Some("boom"));
    assert_eq!(receipts.items[1].state, "cancelled");

    let mut receipts = queued();
    stop_record(&mut receipts, 0, RecordStop::Cancelled, "cancelled");
    assert!(receipts.items.iter().all(|item| item.state == "cancelled"));
    assert_eq!(receipts.items[0].error_code, None);
}

#[test]
fn an_item_keeps_its_bytes_when_its_thumbnail_does_not_upload() {
    let data = vec![7u8; 4000];
    let thumb = vec![9u8; 300];
    let uploads =
        prepare_record_uploads(MediaKind::Image, "a.jpg", "wxid_dest", &data, Some(&thumb))
            .unwrap();
    let cdn = RecordingCdn {
        refuse_thumbnails: true,
        ..Default::default()
    };
    let (copy, thumb_copy) = upload_record_copies(&cdn, &uploads, &|_, _| Ok(())).unwrap();
    assert!(thumb_copy.is_none());
    let mut item = wecom_item(2);
    apply_record_upload(&mut item, MediaKind::Image, &copy, None);
    assert_eq!(item.cdn_data_url.as_deref(), Some("3057020100044b01"));
    assert_eq!((&item.cdn_thumb_url, &item.cdn_thumb_key), (&None, &None));
    // A thumbnail that can't even be prepared is left out too.
    let uploads =
        prepare_record_uploads(MediaKind::Image, "a.jpg", "wxid_dest", &data, Some(&[])).unwrap();
    let (_, thumb_copy) =
        upload_record_copies(&RecordingCdn::default(), &uploads, &|_, _| Ok(())).unwrap();
    assert!(thumb_copy.is_none());
    // A stopped forward still ends the upload while the thumbnail is sent.
    let stop_on_thumbnail = |_: u64, total: Option<u64>| -> Result<()> {
        ensure!(total.is_none_or(|n| n != 300), codes::CANCELLED);
        Ok(())
    };
    let uploads =
        prepare_record_uploads(MediaKind::Image, "a.jpg", "wxid_dest", &data, Some(&thumb))
            .unwrap();
    let error = upload_record_copies(&RecordingCdn::default(), &uploads, &stop_on_thumbnail)
        .err()
        .unwrap();
    assert!(codes::CANCELLED.is_in(&error));
}

#[test]
fn an_item_over_the_upload_limit_is_not_downloaded() {
    let limit = RECORD_UPLOAD_LIMIT;
    assert!(over_record_limit(Some(limit + 1)));
    assert!(!over_record_limit(Some(limit)));
    assert!(!over_record_limit(Some(0)));
    assert!(!over_record_limit(None));
    let asset = |id: &str, stored: Option<u64>, advertised: Option<u64>| crate::MediaAsset {
        id: id.into(),
        account_id: "one".into(),
        message_id: Some("m1".into()),
        favorite_id: None,
        item_id: None,
        kind: MediaKind::Image,
        variant: MediaVariant::Original,
        actual_variant: None,
        state: "pending".into(),
        content_type: None,
        byte_length: stored,
        advertised_byte_length: advertised,
        auto_download_allowed: None,
        sha256: None,
        filename: None,
        expires_at: None,
        reason: None,
        retryable: false,
        job_id: None,
        content_url: None,
        animation_frames: None,
        official_writeback: "unsupported".into(),
        preview: None,
    };
    let kept = assets_within(
        vec![
            asset("big", None, Some(limit + 1)),
            asset("small", None, Some(limit)),
            asset("stored-big", Some(limit + 1), Some(10)),
            asset("unknown", None, None),
        ],
        Some(limit),
    );
    let ids: Vec<_> = kept.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, ["small", "unknown"]);
    assert_eq!(
        assets_within(vec![asset("big", None, Some(limit + 1))], None).len(),
        1
    );
}

#[test]
fn upload_names_fall_back_when_the_source_name_is_unusable() {
    assert_eq!(upload_name(Some("a.xlsx".into()), "x"), "a.xlsx");
    for bad in ["", ".", "..", "a/b", "a\\b", "a\nb"] {
        assert_eq!(upload_name(Some(bad.into()), "x"), "x", "{bad:?}");
    }
    assert_eq!(upload_name(Some("n".repeat(256)), "x"), "x");
    assert_eq!(
        upload_name(None, fallback_upload_name(MediaKind::File)),
        "forwarded-file.bin"
    );
}

/// A combined record with a text item and a WeCom image item whose source can't be read: the
/// image becomes its placeholder, and the final XML is saved in the plan before the step is fenced.
#[tokio::test]
async fn a_record_saves_its_final_xml_before_submission() {
    let temp = tempfile::tempdir().unwrap();
    let store = Arc::new(crate::Store::open(&temp.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store.clone(), None).unwrap();
    let text = RecordDataItem {
        datatype: 1,
        data_desc: Some("hello".into()),
        ..wecom_item(1)
    };
    let mut image = wecom_item(2);
    image.data_id = "fedcba9876543210fedcba9876543210".into();
    let plan = ForwardPlan {
        request: MessageForwardRequest {
            destination: "wxid_dest".into(),
            message_ids: vec!["m0".into(), "m1".into()],
            source_thread_id: None,
            mode: MessageForwardMode::Combine,
            title: None,
            note: None,
        },
        resolved_source_thread: Some("49582626113@chatroom".into()),
        own: "wxid_me".into(),
        uin: 1,
        authorization: [0; 32],
        owner: core.ownership_generation.clone(),
        epoch: None,
        steps: vec![ForwardStepPlan {
            index: 0,
            kind: "combined_record".into(),
            source_message_ids: vec!["m0".into(), "m1".into()],
            client_id: "fwd_0".into(),
            payload: ForwardStepPayload::AppMsg {
                favorite: None,
                subtype: 19,
                wire_xml: String::new(),
                summary: "[Chat History]".into(),
                created_at: 1,
                pending: Some(PendingRecord {
                    record: CombineRecordPayload {
                        title: "Chat History for Group Chats".into(),
                        description: "Wei: hello\nWei: [Image]".into(),
                        is_chat_room: true,
                        fav_create_time: 1,
                        items: vec![text, image],
                    },
                    reuploads: vec![RecordReupload {
                        index: 1,
                        source_message_id: "m1".into(),
                        kind: MediaKind::Image,
                    }],
                }),
            },
        }],
    };
    let receipts = ForwardReceipts {
        items: vec![ForwardStepReceipt {
            state: "queued".into(),
            ..Default::default()
        }],
    };
    let op = Operation {
        id: "fwd-wecom".into(),
        account_id: "one".into(),
        kind: "message_forward".into(),
        state: "queued".into(),
        result: serde_json::to_value(build_result(&plan, &receipts, None, None)).unwrap(),
        created_at: now(),
        updated_at: now(),
    };
    let seal = |kind: &str, bytes: Vec<u8>| {
        core.vault
            .seal("one", &purpose("fwd-wecom", kind), &bytes)
            .unwrap()
    };
    store
        .create_message_forward(
            &op,
            "k-wecom",
            &"d".repeat(64),
            &seal("request", serde_json::to_vec(&plan).unwrap()),
            &seal("receipts", serde_json::to_vec(&receipts).unwrap()),
        )
        .unwrap();

    core.execute_forward("one", "fwd-wecom", Arc::new(AtomicBool::new(false)))
        .await
        .unwrap();

    // This account has no session, so the authorization fence fails the step: nothing is sent.
    let settled = store.operation("one", "fwd-wecom").unwrap();
    assert_eq!(settled.state, "failed");
    assert_eq!(settled.result["items"][0]["state"], "failed");
    let record = store.message_forward("one", "fwd-wecom").unwrap();
    let (saved, _) = core.load_forward_plan(&record).unwrap();
    let ForwardStepPayload::AppMsg {
        wire_xml, pending, ..
    } = &saved.steps[0].payload
    else {
        panic!("expected the record step");
    };
    assert!(pending.is_none());
    let wrapped = format!("<msg>{wire_xml}</msg>");
    let doc = roxmltree::Document::parse(&wrapped).unwrap();
    let app = xml_child(doc.root_element(), "appmsg").unwrap();
    let info = xml_text(xml_child(app, "recorditem").unwrap()).unwrap();
    assert!(
        info.contains("<dataitem datatype=\"1\" dataid=\"fedcba9876543210fedcba9876543210\">"),
        "{info}"
    );
    assert!(info.contains("<datadesc>[Image]</datadesc>"), "{info}");
    assert!(info.contains("<datadesc>hello</datadesc>"), "{info}");
    // Once the step has left `queued`, the plan can't be replaced.
    assert!(!store
        .update_forward_request("one", "fwd-wecom", 0, b"other")
        .unwrap());
}
