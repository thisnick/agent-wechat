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
