//! Editing a Favorites note that holds pictures, video and files against the
//! scripted server: keeping stored media with `<dataitemsource/>`, mixing
//! `existing` and newly uploaded blocks, refusing unrebuildable notes, and
//! handling `-435` conflict copies with dedup on media notes. All data is
//! synthetic.
use super::*;
use wechat_protocol::favorites::favorite_note_body_digest;

const IMG_DATA_ID: &str = "33333333333333333333333333333331";
const FILE_DATA_ID: &str = "44444444444444444444444444444442";

fn stored_media_items() -> String {
    format!(
        concat!(
            r#"<dataitem datatype="2" dataid="{img_id}" datasourceid="{src}" htmlid="WeNote_1">"#,
            r#"<datafmt>jpg</datafmt><datatitle>pic.jpg</datatitle><datadesc>3.99KB</datadesc>"#,
            r#"<thumbfullsize>300</thumbfullsize>"#,
            r#"<cdn_dataurl>stored-img-url</cdn_dataurl>"#,
            r#"<cdn_datakey>11111111111111111111111111111111</cdn_datakey>"#,
            r#"<cdn_thumburl>stored-img-thumb</cdn_thumburl>"#,
            r#"<cdn_thumbkey>22222222222222222222222222222222</cdn_thumbkey>"#,
            r#"<head256md5>aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa</head256md5>"#,
            r#"<fullmd5>bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb</fullmd5>"#,
            r#"<thumbhead256md5>cccccccccccccccccccccccccccccccc</thumbhead256md5>"#,
            r#"<thumbfullmd5>dddddddddddddddddddddddddddddddd</thumbfullmd5>"#,
            r#"<fullsize>4082</fullsize></dataitem>"#,
            r#"<dataitem datatype="8" dataid="{file_id}" datasourceid="{src}" htmlid="WeNote_2">"#,
            r#"<datafmt>bin</datafmt><datatitle>doc.bin</datatitle><datadesc>19.53KB</datadesc>"#,
            r#"<cdn_dataurl>stored-file-url</cdn_dataurl>"#,
            r#"<cdn_datakey>33333333333333333333333333333333</cdn_datakey>"#,
            r#"<head256md5>eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee</head256md5>"#,
            r#"<fullmd5>ffffffffffffffffffffffffffffffff</fullmd5>"#,
            r#"<fullsize>20000</fullsize></dataitem>"#,
        ),
        img_id = IMG_DATA_ID,
        file_id = FILE_DATA_ID,
        src = SOURCE,
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn text_edit_on_media_note_keeps_stored_media_with_dataitemsource_without_reuploading() {
    let (_temp, core, server) = fixture(
        18,
        stored_note(2, OTHER_DEVICE, &stored_media_items()),
        vec![],
    )
    .await;
    let changed = core
        .edit_favorite_note("one", NOTE_ID, "revised text")
        .await
        .unwrap();
    assert_eq!(changed.outcome, FavoriteNoteChangeOutcome::Applied);

    // Only the new body `.htm` was checked and uploaded (neither stored media item).
    let checks: Vec<_> = server
        .sent()
        .into_iter()
        .filter_map(|s| match s {
            Sent::Check(ids) => Some(ids),
            _ => None,
        })
        .collect();
    let uploads: Vec<_> = server
        .sent()
        .into_iter()
        .filter_map(|s| match s {
            Sent::Upload(size) => Some(size),
            _ => None,
        })
        .collect();
    assert_eq!(checks.len(), 1);
    assert_eq!(checks[0].len(), 1);
    assert_eq!(uploads.len(), 1);

    let xml = &server.edits()[0];
    let expected_body = concat!(
        r#"<p>revised text</p>"#,
        r#"<div><object data-type="2" id="WeNote_1" name="WeNote_1" class="item item-"></object></div>"#,
        r#"<div><object data-type="8" id="WeNote_2" name="WeNote_2" class="item item-"></object></div>"#,
        r#"<br/>"#
    );
    let body_digest = favorite_note_body_digest(expected_body.as_bytes()).unwrap();
    assert_eq!(uploads[0], body_digest.size);
    assert!(xml.contains("<version>3</version>"));
    assert!(xml.contains(&format!("<fullmd5>{}</fullmd5>", body_digest.full_md5)));
    assert!(xml.contains(&format!(
        r#"<dataitem datatype="2" dataid="{IMG_DATA_ID}" datasourceid="{SOURCE}" htmlid="WeNote_1">"#
    )));
    assert!(xml.contains("<cdn_dataurl>stored-img-url</cdn_dataurl>"));
    assert!(xml.contains("<cdn_dataurl>stored-file-url</cdn_dataurl>"));
    assert_eq!(xml.matches("<dataitemsource/>").count(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn blocks_edit_keeps_selected_existing_media_drops_others_and_adds_new_media() {
    let (_temp, core, server) = fixture(
        18,
        stored_note(2, OTHER_DEVICE, &stored_media_items()),
        vec![],
    )
    .await;
    let added_file = core
        .upload_source("one", "extra.txt", "text/plain", b"hello attachment")
        .unwrap();

    let changed = core
        .edit_favorite_note_input(
            "one",
            NOTE_ID,
            &FavoriteNoteInput {
                text: None,
                blocks: Some(vec![
                    FavoriteNoteBlock::Existing {
                        data_id: FILE_DATA_ID.into(),
                    },
                    FavoriteNoteBlock::Text {
                        text: "middle caption".into(),
                    },
                    FavoriteNoteBlock::File {
                        source_id: added_file.id,
                    },
                ]),
            },
        )
        .await
        .unwrap();
    assert_eq!(changed.outcome, FavoriteNoteChangeOutcome::Applied);

    // Body `.htm` + new file checked together in ONE 8756 batch; carried-over file not re-uploaded.
    let checks: Vec<_> = server
        .sent()
        .into_iter()
        .filter_map(|s| match s {
            Sent::Check(ids) => Some(ids),
            _ => None,
        })
        .collect();
    assert_eq!(checks.len(), 1);
    assert_eq!(checks[0].len(), 2);

    let xml = &server.edits()[0];
    // Original WeNote_1 (image) was dropped; WeNote_2 (file) kept with `<dataitemsource/>`;
    // new file got `WeNote_3` (above highest existing `WeNote_2`) without `<dataitemsource/>`.
    assert!(!xml.contains(IMG_DATA_ID));
    assert!(xml.contains(&format!(
        r#"<dataitem datatype="8" dataid="{FILE_DATA_ID}" datasourceid="{SOURCE}" htmlid="WeNote_2">"#
    )));
    assert!(
        xml.contains(r#"htmlid="WeNote_3"><datafmt>txt</datafmt><datatitle>extra.txt</datatitle>"#)
    );
    assert_eq!(xml.matches("<dataitemsource/>").count(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn conflict_copy_on_media_note_reuses_uploaded_media_and_deduplicates_repeats() {
    let server_v3 = stored_note(3, OTHER_DEVICE, &stored_media_items());
    let (_temp, core, server) = fixture(
        18,
        stored_note(2, OTHER_DEVICE, &stored_media_items()),
        vec![Answer::Refused(
            EDIT_VERSION_CONFLICT,
            server_v3,
            OTHER_DEVICE.into(),
        )],
    )
    .await;
    let file_a = core
        .upload_source(
            "one",
            "draft.bin",
            "application/octet-stream",
            b"version A bytes",
        )
        .unwrap();
    let input_a = FavoriteNoteInput {
        text: None,
        blocks: Some(vec![
            FavoriteNoteBlock::Text {
                text: "conflicting note".into(),
            },
            FavoriteNoteBlock::Existing {
                data_id: IMG_DATA_ID.into(),
            },
            FavoriteNoteBlock::File {
                source_id: file_a.id,
            },
        ]),
    };

    let first = core
        .edit_favorite_note_input("one", NOTE_ID, &input_a)
        .await
        .unwrap();
    assert_eq!(first.outcome, FavoriteNoteChangeOutcome::ConflictCopy);
    let copy_id = first.conflict_copy_id.unwrap();

    // Conflict copy XML preserves both the carried-over image (`<dataitemsource/>`)
    // and the newly uploaded file without uploading a second time, and sets
    // the copy's source ID on the body and every newly added item.
    let adds = server.adds();
    assert_eq!(adds.len(), 1);
    assert_copy_new_items_use_copy_source_id(&adds[0]);
    assert!(adds[0].xml.contains("<title>Conflicting edit("));
    assert!(adds[0]
        .xml
        .contains("<cdn_dataurl>stored-img-url</cdn_dataurl>"));
    assert!(adds[0].xml.contains("<datatitle>draft.bin</datatitle>"));
    assert_eq!(adds[0].xml.matches("<dataitemsource/>").count(), 1);
    let uploads_before = server
        .sent()
        .iter()
        .filter(|s| matches!(s, Sent::Upload(_)))
        .count();
    assert_eq!(uploads_before, 2); // body + draft.bin only

    // Repeating the exact same edit returns the same conflict copy without uploading or sending 426/401.
    server.sent.lock().unwrap().clear();
    let repeat = core
        .edit_favorite_note_input("one", NOTE_ID, &input_a)
        .await
        .unwrap();
    assert_eq!(repeat.outcome, FavoriteNoteChangeOutcome::ConflictCopy);
    assert_eq!(repeat.conflict_copy_id, Some(copy_id));
    assert!(
        server.sent().iter().all(|s| matches!(s, Sent::Details(_))),
        "repeat should only refresh 402 and return deduped copy: {:?}",
        server.sent()
    );

    // Editing with DIFFERENT file bytes (same HTML skeleton!) must NOT hit the dedup record,
    // and once applied clears the note's earlier conflict record (PR 2 behavior).
    let file_b = core
        .upload_source(
            "one",
            "draft.bin",
            "application/octet-stream",
            b"version B bytes",
        )
        .unwrap();
    let input_b = FavoriteNoteInput {
        text: None,
        blocks: Some(vec![
            FavoriteNoteBlock::Text {
                text: "conflicting note".into(),
            },
            FavoriteNoteBlock::Existing {
                data_id: IMG_DATA_ID.into(),
            },
            FavoriteNoteBlock::File {
                source_id: file_b.id,
            },
        ]),
    };
    let different = core
        .edit_favorite_note_input("one", NOTE_ID, &input_b)
        .await
        .unwrap();
    assert_eq!(different.outcome, FavoriteNoteChangeOutcome::Applied);
    assert_eq!(conflict::record::count(&core.store, "one").unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unrebuildable_notes_and_missing_existing_items_are_refused() {
    // Voice attachment is refused as `unsupported_favorite_note`.
    let voice = r#"<dataitem datatype="3" dataid="v1" datasourceid="x" htmlid="WeNote_1"><cdn_dataurl>u</cdn_dataurl><cdn_datakey>k</cdn_datakey><fullsize>100</fullsize></dataitem>"#;
    let (_temp, core, server) = fixture(18, stored_note(1, OTHER_DEVICE, voice), vec![]).await;
    let err = core
        .edit_favorite_note("one", NOTE_ID, "updated")
        .await
        .unwrap_err();
    assert!(codes::UNSUPPORTED_FAVORITE_NOTE.is(&err), "{err:#}");
    assert!(server.edits().is_empty());

    // Markdown body (`.md`) is refused as `unsupported_favorite_note`.
    let md_note = stored_note(1, OTHER_DEVICE, "")
        .replace("<datafmt>.htm</datafmt>", "<datafmt>.md</datafmt>");
    let (_temp2, core2, server2) = fixture(18, md_note, vec![]).await;
    let err = core2
        .edit_favorite_note("one", NOTE_ID, "updated")
        .await
        .unwrap_err();
    assert!(codes::UNSUPPORTED_FAVORITE_NOTE.is(&err), "{err:#}");
    assert!(server2.edits().is_empty());

    // `existing` block naming an unknown `dataId` is refused with `favorite_note_item_not_found`.
    let (_temp3, core3, server3) = fixture(
        18,
        stored_note(1, OTHER_DEVICE, &stored_media_items()),
        vec![],
    )
    .await;
    let err = core3
        .edit_favorite_note_input(
            "one",
            NOTE_ID,
            &FavoriteNoteInput {
                text: None,
                blocks: Some(vec![FavoriteNoteBlock::Existing {
                    data_id: "nonexistent-data-id".into(),
                }]),
            },
        )
        .await
        .unwrap_err();
    assert!(codes::FAVORITE_NOTE_ITEM_NOT_FOUND.is(&err), "{err:#}");
    assert!(server3.edits().is_empty());
}

fn assert_copy_new_items_use_copy_source_id(add: &FavoriteAddRequest) {
    assert_ne!(add.source_id, SOURCE);
    let doc = roxmltree::Document::parse(&add.xml).unwrap();
    let mut saw_new_media = false;
    for node in doc
        .descendants()
        .filter(|n| n.is_element() && n.has_tag_name("dataitem"))
    {
        let html_id = node.attribute("htmlid").unwrap_or_default();
        if html_id == "-1" {
            continue;
        }
        let carried_over = node.children().any(|c| c.has_tag_name("dataitemsource"));
        let data_source_id = node.attribute("datasourceid");
        if html_id == "WeNoteHtmlFile" || !carried_over {
            assert_eq!(
                data_source_id,
                Some(add.source_id.as_str()),
                "item {html_id} must carry the conflict copy's sourceid"
            );
            if html_id != "WeNoteHtmlFile" {
                saw_new_media = true;
            }
        } else {
            assert_eq!(
                data_source_id,
                Some(SOURCE),
                "carried-over item {html_id} must keep original datasourceid"
            );
        }
    }
    assert!(
        saw_new_media,
        "expected at least one newly added media item"
    );
}

fn other_device_media_and_voice() -> String {
    format!(
        concat!(
            r#"<dataitem datatype="2" dataid="55555555555555555555555555555555" datasourceid="{src}" htmlid="WeNote_1">"#,
            r#"<datafmt>jpg</datafmt><datatitle>other.jpg</datatitle><datadesc>1.00KB</datadesc>"#,
            r#"<cdn_dataurl>other-img-url</cdn_dataurl>"#,
            r#"<cdn_datakey>55555555555555555555555555555555</cdn_datakey>"#,
            r#"<fullsize>1024</fullsize></dataitem>"#,
            r#"<dataitem datatype="3" dataid="66666666666666666666666666666666" datasourceid="{src}" htmlid="WeNote_2">"#,
            r#"<cdn_dataurl>voice-url</cdn_dataurl><cdn_datakey>66666666666666666666666666666666</cdn_datakey>"#,
            r#"<fullsize>512</fullsize></dataitem>"#,
        ),
        src = SOURCE,
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn conflict_dedup_on_text_edit_succeeds_when_other_device_changes_media() {
    // Original note starts with IMG_DATA_ID + FILE_DATA_ID; other device replaces
    // both with another image and an unsupported voice item.
    let server_v3 = stored_note(3, OTHER_DEVICE, &other_device_media_and_voice());
    let (_temp, core, server) = fixture(
        18,
        stored_note(2, OTHER_DEVICE, &stored_media_items()),
        vec![Answer::Refused(
            EDIT_VERSION_CONFLICT,
            server_v3,
            OTHER_DEVICE.into(),
        )],
    )
    .await;

    let first = core
        .edit_favorite_note("one", NOTE_ID, "revised draft")
        .await
        .unwrap();
    assert_eq!(first.outcome, FavoriteNoteChangeOutcome::ConflictCopy);
    let copy_id = first.conflict_copy_id.unwrap();

    // Retry with the same text must hit dedup before inspecting the refreshed v3
    // note (which now has different media and an unsupported voice item).
    server.sent.lock().unwrap().clear();
    let retry = core
        .edit_favorite_note("one", NOTE_ID, "revised draft")
        .await
        .unwrap();
    assert_eq!(
        (retry.outcome, retry.conflict_copy_id),
        (FavoriteNoteChangeOutcome::ConflictCopy, Some(copy_id))
    );
    assert!(
        server.sent().iter().all(|s| matches!(s, Sent::Details(_))),
        "retry should only refresh 402 and return deduped copy: {:?}",
        server.sent()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn conflict_dedup_on_blocks_edit_succeeds_when_other_device_removes_kept_media() {
    // Original note starts with IMG_DATA_ID + FILE_DATA_ID; other device removes
    // IMG_DATA_ID and adds a different image and an unsupported voice item.
    let server_v3 = stored_note(3, OTHER_DEVICE, &other_device_media_and_voice());
    let (_temp, core, server) = fixture(
        18,
        stored_note(2, OTHER_DEVICE, &stored_media_items()),
        vec![Answer::Refused(
            EDIT_VERSION_CONFLICT,
            server_v3,
            OTHER_DEVICE.into(),
        )],
    )
    .await;
    let file_first = core
        .upload_source(
            "one",
            "notes.bin",
            "application/octet-stream",
            b"same bytes",
        )
        .unwrap();
    let first = core
        .edit_favorite_note_input(
            "one",
            NOTE_ID,
            &FavoriteNoteInput {
                text: None,
                blocks: Some(vec![
                    FavoriteNoteBlock::Text {
                        text: "my blocks".into(),
                    },
                    FavoriteNoteBlock::Existing {
                        data_id: IMG_DATA_ID.into(),
                    },
                    FavoriteNoteBlock::File {
                        source_id: file_first.id,
                    },
                ]),
            },
        )
        .await
        .unwrap();
    assert_eq!(first.outcome, FavoriteNoteChangeOutcome::ConflictCopy);
    let copy_id = first.conflict_copy_id.unwrap();
    assert_copy_new_items_use_copy_source_id(&server.adds()[0]);

    // Retry stages a fresh upload with the same bytes and names IMG_DATA_ID
    // (which no longer exists on refreshed v3!). Dedup must still hit before
    // `stored_editable_note` or `build_rich_edit`.
    let file_retry = core
        .upload_source(
            "one",
            "notes.bin",
            "application/octet-stream",
            b"same bytes",
        )
        .unwrap();
    server.sent.lock().unwrap().clear();
    let retry = core
        .edit_favorite_note_input(
            "one",
            NOTE_ID,
            &FavoriteNoteInput {
                text: None,
                blocks: Some(vec![
                    FavoriteNoteBlock::Text {
                        text: "my blocks".into(),
                    },
                    FavoriteNoteBlock::Existing {
                        data_id: IMG_DATA_ID.into(),
                    },
                    FavoriteNoteBlock::File {
                        source_id: file_retry.id,
                    },
                ]),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        (retry.outcome, retry.conflict_copy_id),
        (FavoriteNoteChangeOutcome::ConflictCopy, Some(copy_id))
    );
    assert!(
        server.sent().iter().all(|s| matches!(s, Sent::Details(_))),
        "retry should only refresh 402 and return deduped copy: {:?}",
        server.sent()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_files_399_rebuild_on_blocks_copy_uses_pending_copy_when_original_media_changed() {
    let server_v3 = stored_note(3, OTHER_DEVICE, &other_device_media_and_voice());
    let (_temp, core, server) = fixture(
        18,
        stored_note(2, OTHER_DEVICE, &stored_media_items()),
        vec![Answer::Refused(
            EDIT_VERSION_CONFLICT,
            server_v3,
            OTHER_DEVICE.into(),
        )],
    )
    .await;
    server
        .add_answers
        .lock()
        .unwrap()
        .push_back(AddAnswer::Refused(ADD_MISSING_FILES, 0));

    let file_first = core
        .upload_source(
            "one",
            "report.bin",
            "application/octet-stream",
            b"rebuildable payload",
        )
        .unwrap();
    let first = core
        .edit_favorite_note_input(
            "one",
            NOTE_ID,
            &FavoriteNoteInput {
                text: None,
                blocks: Some(vec![
                    FavoriteNoteBlock::Text {
                        text: "blocks 399".into(),
                    },
                    FavoriteNoteBlock::Existing {
                        data_id: IMG_DATA_ID.into(),
                    },
                    FavoriteNoteBlock::File {
                        source_id: file_first.id,
                    },
                ]),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        (first.outcome, first.conflict_copy_id, first.service_code),
        (
            FavoriteNoteChangeOutcome::Refused,
            None,
            Some(ADD_MISSING_FILES)
        )
    );
    let first_add = server.adds()[0].clone();
    assert_copy_new_items_use_copy_source_id(&first_add);

    // Retry after -399: refreshed original v3 removed IMG_DATA_ID and added a
    // voice item, yet the rebuild succeeds from the pending copy's stored
    // content plus the caller's media bytes.
    let file_retry = core
        .upload_source(
            "one",
            "report.bin",
            "application/octet-stream",
            b"rebuildable payload",
        )
        .unwrap();
    server.sent.lock().unwrap().clear();
    let second = core
        .edit_favorite_note_input(
            "one",
            NOTE_ID,
            &FavoriteNoteInput {
                text: None,
                blocks: Some(vec![
                    FavoriteNoteBlock::Text {
                        text: "blocks 399".into(),
                    },
                    FavoriteNoteBlock::Existing {
                        data_id: IMG_DATA_ID.into(),
                    },
                    FavoriteNoteBlock::File {
                        source_id: file_retry.id,
                    },
                ]),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        (second.outcome, second.conflict_copy_id, second.service_code),
        (FavoriteNoteChangeOutcome::ConflictCopy, Some(42), None)
    );
    assert!(server.edits().is_empty());
    let second_add = server.adds()[0].clone();
    assert_eq!(second_add.client_id, first_add.client_id);
    assert_eq!(second_add.source_id, first_add.source_id);
    assert_ne!(
        parse_favorite_note(&first_add.xml).unwrap().body_data_id,
        parse_favorite_note(&second_add.xml).unwrap().body_data_id
    );
    assert_copy_new_items_use_copy_source_id(&second_add);
    assert!(second_add
        .xml
        .contains("<cdn_dataurl>stored-img-url</cdn_dataurl>"));
    assert!(second_add.xml.contains("<datatitle>report.bin</datatitle>"));
    assert!(!second_add.xml.contains("other-img-url"));
    assert_eq!(second_add.xml.matches("<dataitemsource/>").count(), 1);
    // Body + new file re-uploaded; carried-over image NOT re-uploaded.
    let uploads: Vec<_> = server
        .sent()
        .into_iter()
        .filter_map(|s| match s {
            Sent::Upload(size) => Some(size),
            _ => None,
        })
        .collect();
    assert_eq!(uploads.len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_files_399_rebuild_on_text_edit_keeps_pending_copy_media_when_original_changed() {
    let server_v3 = stored_note(3, OTHER_DEVICE, &other_device_media_and_voice());
    let (_temp, core, server) = fixture(
        18,
        stored_note(2, OTHER_DEVICE, &stored_media_items()),
        vec![Answer::Refused(
            EDIT_VERSION_CONFLICT,
            server_v3,
            OTHER_DEVICE.into(),
        )],
    )
    .await;
    server
        .add_answers
        .lock()
        .unwrap()
        .push_back(AddAnswer::Refused(ADD_MISSING_FILES, 0));

    let first = core
        .edit_favorite_note("one", NOTE_ID, "text 399 draft")
        .await
        .unwrap();
    assert_eq!(
        (first.outcome, first.service_code),
        (FavoriteNoteChangeOutcome::Refused, Some(ADD_MISSING_FILES))
    );
    let first_add = server.adds()[0].clone();

    server.sent.lock().unwrap().clear();
    let second = core
        .edit_favorite_note("one", NOTE_ID, "text 399 draft")
        .await
        .unwrap();
    assert_eq!(
        (second.outcome, second.conflict_copy_id),
        (FavoriteNoteChangeOutcome::ConflictCopy, Some(42))
    );
    assert!(server.edits().is_empty());
    let second_add = server.adds()[0].clone();
    assert_eq!(second_add.client_id, first_add.client_id);
    assert_eq!(second_add.source_id, first_add.source_id);
    assert!(second_add
        .xml
        .contains("<cdn_dataurl>stored-img-url</cdn_dataurl>"));
    assert!(second_add
        .xml
        .contains("<cdn_dataurl>stored-file-url</cdn_dataurl>"));
    assert!(!second_add.xml.contains("other-img-url"));
    assert_eq!(second_add.xml.matches("<dataitemsource/>").count(), 2);
    // Only body `.htm` re-uploaded; both carried-over items kept as-is.
    let uploads: Vec<_> = server
        .sent()
        .into_iter()
        .filter_map(|s| match s {
            Sent::Upload(size) => Some(size),
            _ => None,
        })
        .collect();
    assert_eq!(uploads.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn confirmed_lost_reply_on_blocks_edit_clears_earlier_conflict_record() {
    let server_v3 = stored_note(3, OTHER_DEVICE, &stored_media_items());
    let (_temp, core, server) = fixture(
        18,
        stored_note(2, OTHER_DEVICE, &stored_media_items()),
        vec![
            Answer::Refused(EDIT_VERSION_CONFLICT, server_v3, OTHER_DEVICE.into()),
            Answer::LostAfterStoring,
        ],
    )
    .await;
    let file_a = core
        .upload_source("one", "a.bin", "application/octet-stream", b"draft A")
        .unwrap();
    let input_a = FavoriteNoteInput {
        text: None,
        blocks: Some(vec![
            FavoriteNoteBlock::Text {
                text: "draft A".into(),
            },
            FavoriteNoteBlock::File {
                source_id: file_a.id,
            },
        ]),
    };
    let first = core
        .edit_favorite_note_input("one", NOTE_ID, &input_a)
        .await
        .unwrap();
    assert_eq!(first.outcome, FavoriteNoteChangeOutcome::ConflictCopy);
    assert_eq!(conflict::record::count(&core.store, "one").unwrap(), 1);

    let file_b = core
        .upload_source("one", "b.bin", "application/octet-stream", b"draft B")
        .unwrap();
    let second = core
        .edit_favorite_note_input(
            "one",
            NOTE_ID,
            &FavoriteNoteInput {
                text: None,
                blocks: Some(vec![
                    FavoriteNoteBlock::Text {
                        text: "draft B".into(),
                    },
                    FavoriteNoteBlock::File {
                        source_id: file_b.id,
                    },
                ]),
            },
        )
        .await
        .unwrap();
    assert_eq!(second.outcome, FavoriteNoteChangeOutcome::Applied);
    assert_eq!(conflict::record::count(&core.store, "one").unwrap(), 0);
    assert_eq!(server.edits().len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn edit_succeeds_after_402_adds_empty_recommendtaglist_and_blanks_picture_metadata() {
    let (_temp, core, server) = fixture(
        18,
        stored_note(1, OTHER_DEVICE, &stored_media_items()),
        vec![],
    )
    .await;
    // Simulate the live 402 response shape: `<recommendtaglist></recommendtaglist>`
    // after `</datalist>` and blank `<datatitle></datatitle><datadesc></datadesc>`
    // on the stored picture item.
    let blanked_pic = stored_media_items().replace(
        "<datatitle>pic.jpg</datatitle><datadesc>3.99KB</datadesc>",
        "<datatitle></datatitle><datadesc></datadesc>",
    );
    let server_402_xml = stored_note(1, OTHER_DEVICE, &blanked_pic);
    assert!(server_402_xml.contains("</datalist><recommendtaglist></recommendtaglist>"));
    server.set_detail(NOTE_ID, server_402_xml, 35);

    let changed = core
        .edit_favorite_note_input(
            "one",
            NOTE_ID,
            &FavoriteNoteInput {
                text: None,
                blocks: Some(vec![
                    FavoriteNoteBlock::Text {
                        text: "above picture".into(),
                    },
                    FavoriteNoteBlock::Existing {
                        data_id: IMG_DATA_ID.into(),
                    },
                    FavoriteNoteBlock::Text {
                        text: "below picture".into(),
                    },
                ]),
            },
        )
        .await
        .unwrap();
    assert_eq!(changed.outcome, FavoriteNoteChangeOutcome::Applied);
    let sent_xml = server.edits().remove(0);
    assert!(!sent_xml.contains("recommendtaglist"), "{sent_xml}");
    assert!(sent_xml.contains(&format!(
        r#"<dataitem datatype="2" dataid="{IMG_DATA_ID}" datasourceid="{SOURCE}" htmlid="WeNote_1"><datafmt>jpg</datafmt><thumbfullsize>300</thumbfullsize>"#
    )));
    assert!(sent_xml.contains("<dataitemsource/>"));

    // Non-empty `<recommendtaglist>` from 402 is also skipped and dropped on
    // rebuild without copying its entries into `<taglist>`.
    let with_rec = stored_note(2, OTHER_DEVICE, &blanked_pic).replace(
        "<recommendtaglist></recommendtaglist>",
        "<recommendtaglist><tag>Suggested</tag></recommendtaglist>",
    );
    server.set_detail(NOTE_ID, with_rec, 50);
    let second = core
        .edit_favorite_note_input(
            "one",
            NOTE_ID,
            &FavoriteNoteInput {
                text: None,
                blocks: Some(vec![
                    FavoriteNoteBlock::Text {
                        text: "second pass".into(),
                    },
                    FavoriteNoteBlock::Existing {
                        data_id: IMG_DATA_ID.into(),
                    },
                ]),
            },
        )
        .await
        .unwrap();
    assert_eq!(second.outcome, FavoriteNoteChangeOutcome::Applied);
    let second_xml = server.edits().pop().unwrap();
    assert!(!second_xml.contains("recommendtaglist"), "{second_xml}");
    assert!(!second_xml.contains("<taglist>"), "{second_xml}");
    assert!(!second_xml.contains("Suggested"), "{second_xml}");
    assert!(second_xml.contains(&format!(
        r#"<dataitem datatype="2" dataid="{IMG_DATA_ID}" datasourceid="{SOURCE}" htmlid="WeNote_1"><datafmt>jpg</datafmt><thumbfullsize>300</thumbfullsize>"#
    )));
}

fn extra_file_item(idx: u32) -> String {
    format!(
        concat!(
            r#"<dataitem datatype="8" dataid="555555555555555555555555555555{idx:02}" "#,
            r#"datasourceid="{src}" htmlid="WeNote_{idx}">"#,
            r#"<datafmt>bin</datafmt><datatitle>extra_{idx}.bin</datatitle><datadesc>12B</datadesc>"#,
            r#"<cdn_dataurl>extra-url-{idx}</cdn_dataurl>"#,
            r#"<cdn_datakey>66666666666666666666666666666666</cdn_datakey>"#,
            r#"<head256md5>77777777777777777777777777777777</head256md5>"#,
            r#"<fullmd5>88888888888888888888888888888888</fullmd5>"#,
            r#"<fullsize>12</fullsize></dataitem>"#,
        ),
        idx = idx,
        src = SOURCE,
    )
}

fn seed_profile_tag(core: &Core, id: u32, name: &str) {
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "test").unwrap();
    wechat_profile::apply_favorite_tags(
        &location,
        &keys,
        &[wechat_profile::FavoriteTagChange {
            id,
            name: name.into(),
            deleted: false,
            seq: 1,
        }],
        &options,
    )
    .unwrap();
}

fn write_profile_note_detail(core: &Core, seq: u32, edit_count: u32, xml: String) {
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "test").unwrap();
    wechat_profile::apply_favorite_details(
        &location,
        &keys,
        &[wechat_profile::FavoriteDetail {
            id: NOTE_ID,
            flag: 0,
            update_time: 1_800_000_000 + seq,
            update_seq: seq,
            edit_count,
            xml,
        }],
        &options,
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn post_upload_refresh_rebuilds_for_keep_body_tag_change_and_body_reupload_churn() {
    // 1. `keep_body = true`: tag added during initial media-note upload rebuilds
    // without re-uploading the body or new file.
    let (_temp1, core, server) = fixture(
        18,
        stored_note(2, OTHER_DEVICE, &stored_media_items()),
        vec![],
    )
    .await;
    seed_profile_tag(&core, 5, "Work");
    let added = core
        .upload_source("one", "note.txt", "text/plain", b"new file bytes")
        .unwrap();
    let core_hook = core.clone();
    server
        .on_uploads
        .lock()
        .unwrap()
        .push_back(Box::new(move || {
            let tagged = with_tag(
                &stored_note(3, OTHER_DEVICE, &stored_media_items()),
                5,
                "Work",
            );
            write_profile_note_detail(&core_hook, 70, 3, tagged);
        }));
    let applied = core
        .edit_favorite_note_input(
            "one",
            NOTE_ID,
            &FavoriteNoteInput {
                text: None,
                blocks: Some(vec![
                    FavoriteNoteBlock::Existing {
                        data_id: IMG_DATA_ID.into(),
                    },
                    FavoriteNoteBlock::File {
                        source_id: added.id,
                    },
                ]),
            },
        )
        .await
        .unwrap();
    assert_eq!(applied.outcome, FavoriteNoteChangeOutcome::Applied);
    let upload_count = server
        .sent()
        .iter()
        .filter(|s| matches!(s, Sent::Upload(_)))
        .count();
    assert_eq!(upload_count, 2, "only initial body + new file uploaded");
    let sent_xml = server.edits().remove(0);
    let parsed = parse_favorite_note(&sent_xml).unwrap();
    assert_eq!(parsed.version, 4);
    assert_eq!(parsed.tags, ["Work"]);
    assert_eq!(parsed.tag_ids, [5]);

    // 2. `keep_body = false` followed by a tag change during the body re-upload:
    // the second lock release must re-read the row so the new tag & version are
    // carried into CGI 426 without a third upload.
    let (_temp2, core, server) = fixture(
        18,
        stored_note(2, OTHER_DEVICE, &stored_media_items()),
        vec![],
    )
    .await;
    seed_profile_tag(&core, 8, "Urgent");
    let media_with_third = format!("{}{}", stored_media_items(), extra_file_item(3));
    let core_hook1 = core.clone();
    let media_for_hook1 = media_with_third.clone();
    server
        .on_uploads
        .lock()
        .unwrap()
        .push_back(Box::new(move || {
            let v3 = stored_note(3, OTHER_DEVICE, &media_for_hook1);
            write_profile_note_detail(&core_hook1, 70, 3, v3);
        }));
    let core_hook2 = core.clone();
    let media_for_hook2 = media_with_third.clone();
    server
        .on_uploads
        .lock()
        .unwrap()
        .push_back(Box::new(move || {
            let v4_tagged = with_tag(&stored_note(4, OTHER_DEVICE, &media_for_hook2), 8, "Urgent");
            write_profile_note_detail(&core_hook2, 75, 4, v4_tagged);
        }));
    let applied = core
        .edit_favorite_note("one", NOTE_ID, "revised with fresh media and tag")
        .await
        .unwrap();
    assert_eq!(applied.outcome, FavoriteNoteChangeOutcome::Applied);
    let upload_count = server
        .sent()
        .iter()
        .filter(|s| matches!(s, Sent::Upload(_)))
        .count();
    assert_eq!(upload_count, 2, "initial body + 1 rebuilt body upload");
    let sent_xml = server.edits().remove(0);
    let parsed = parse_favorite_note(&sent_xml).unwrap();
    assert_eq!(parsed.version, 5);
    assert_eq!(parsed.tags, ["Urgent"]);
    assert_eq!(parsed.tag_ids, [8]);
    assert_eq!(parsed.media.len(), 3);
    assert!(sent_xml.contains("extra-url-3"));

    // 3. Persistent media churn across all 3 post-upload passes fails cleanly
    // with FAVORITE_NOTE_CHANGED and sends no CGI 426.
    let (_temp3, core, server) = fixture(
        18,
        stored_note(2, OTHER_DEVICE, &stored_media_items()),
        vec![],
    )
    .await;
    let mut cumulative_media = stored_media_items();
    for pass in 0..4u32 {
        cumulative_media.push_str(&extra_file_item(3 + pass));
        let xml = stored_note(3 + pass, OTHER_DEVICE, &cumulative_media);
        let core_hook = core.clone();
        server
            .on_uploads
            .lock()
            .unwrap()
            .push_back(Box::new(move || {
                write_profile_note_detail(&core_hook, 70 + pass, 3 + pass, xml);
            }));
    }
    let err = core
        .edit_favorite_note("one", NOTE_ID, "churning note")
        .await
        .unwrap_err();
    assert!(codes::FAVORITE_NOTE_CHANGED.is(&err), "{err:#}");
    assert!(server.edits().is_empty());
    let upload_count = server
        .sent()
        .iter()
        .filter(|s| matches!(s, Sent::Upload(_)))
        .count();
    assert_eq!(
        upload_count, 4,
        "1 initial upload + 3 bounded rebuild passes"
    );
}

#[test]
fn message_media_dedup_key_names_the_message_not_the_cached_copy() {
    use crate::runtime::favorites::note_media::push_new_media_key;
    use wechat_protocol::favorites::FavoriteNoteMediaKind;
    let key = |source: Option<&str>, md5: &str, title: &str| {
        let mut material = Vec::new();
        push_new_media_key(
            &mut material,
            FavoriteNoteMediaKind::Image,
            source,
            md5,
            "jpg",
            title,
            0,
        )
        .unwrap();
        material
    };
    let standard = "11111111111111111111111111111111";
    let original = "22222222222222222222222222222222";
    // The same chat message gives the same key whichever cached copy is used.
    assert_eq!(
        key(Some("msg-1"), standard, "standard.jpg"),
        key(Some("msg-1"), original, "original.jpg")
    );
    assert_ne!(
        key(Some("msg-1"), standard, "a.jpg"),
        key(Some("msg-2"), standard, "a.jpg")
    );
    // Staged media is still keyed by its bytes.
    assert_ne!(key(None, standard, "a.jpg"), key(None, original, "a.jpg"));
    assert_ne!(
        key(Some("msg-1"), standard, "a.jpg"),
        key(None, standard, "a.jpg")
    );
}

#[test]
fn a_rebuilt_conflict_copy_describes_new_media_by_the_retry_file() {
    // A -399 retry can upload a different cached copy of the same chat message
    // than the pending copy recorded: its name, format and size must follow
    // the uploaded file, not the stored XML.
    let stored = parse_favorite_note(&stored_note(2, OTHER_DEVICE, &stored_media_items())).unwrap();
    let mut media = stored.media[0].clone();
    assert_eq!(
        (media.title.as_str(), media.desc.as_str()),
        ("pic.jpg", "3.99KB")
    );
    super::conflict::describe_rebuilt_media(&mut media, "original.png", "png", 0);
    assert_eq!(
        (
            media.title.as_str(),
            media.format.as_str(),
            media.desc.as_str(),
            media.carried_over,
            media.data.is_none(),
            media.thumb.is_none()
        ),
        ("original.png", "png", "", false, true, true)
    );
}
