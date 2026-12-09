//! Conflict-copy tests for Favorites note editing: true `-435` copy creation,
//! CDN body reuse, tag preservation, dedup against existing synced copies,
//! pending copy resend with the same `ClientId`, lost CGI 401 reply recovery,
//! `-399` refresh on retry, and cross-day dedup. All data is synthetic.
use super::*;
use chrono::Datelike;

fn conflict_answer() -> Answer {
    Answer::Refused(
        EDIT_VERSION_CONFLICT,
        stored_note(2, OTHER_DEVICE, ""),
        OTHER_DEVICE.into(),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn true_conflict_creates_one_copy_with_official_title_tags_and_reused_body() {
    let tagged = with_tag(&stored_note(3, OTHER_DEVICE, ""), 11, "Work");
    let (_temporary, core, server) = fixture(18, tagged, vec![conflict_answer()]).await;
    // Register tag 11 so pre-edit 402 sees it as known.
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "test").unwrap();
    wechat_profile::apply_favorite_tag_page(
        &location,
        &keys,
        &[wechat_profile::FavoriteTagChange {
            id: 11,
            name: "Work".into(),
            deleted: false,
            seq: 1,
        }],
        b"tk",
        &options,
    )
    .unwrap();
    let before = stored(&core);
    hold_sync(&core);

    let text = "conflict line 1\nconflict line 2";
    let change = core.edit_favorite_note("one", NOTE_ID, text).await.unwrap();
    assert_eq!(
        change,
        FavoriteNoteChange {
            id: NOTE_ID,
            outcome: FavoriteNoteChangeOutcome::ConflictCopy,
            conflict_copy_id: Some(42),
            service_code: None,
            profile_error: None,
        }
    );

    // Original note row is untouched; a background sync was queued.
    assert_eq!(stored(&core).content, before.content);
    assert_eq!(queued_sync(&core), Some(FavoriteSyncScene::Notified));

    // Exactly one 402, one 8756, one CDN upload (reused by 401), one 426, one 401.
    let checks = server
        .sent()
        .iter()
        .filter(|sent| matches!(sent, Sent::Check(_)))
        .count();
    let uploads = server
        .sent()
        .iter()
        .filter(|sent| matches!(sent, Sent::Upload(_)))
        .count();
    assert_eq!((checks, uploads), (1, 1));
    assert_eq!(server.edits().len(), 1);
    let adds = server.adds();
    assert_eq!(adds.len(), 1);
    let add = &adds[0];
    assert_eq!((add.item_type, add.source_type), (18, 6));
    assert_ne!(add.source_id, SOURCE);
    assert_eq!(add.source_id.len(), 32);

    // Verify conflict copy XML shape: official title with today's local
    // unpadded date, rolled-back version (3), kept creation time and tags,
    // fresh source ID, and the edit's uploaded CDN body.
    let today = chrono::Local::now().date_naive();
    let expected_title = format!(
        "Conflicting edit({}-{}-{})",
        today.year(),
        today.month(),
        today.day()
    );
    let sent_edit = parse_favorite_note(&server.edits()[0]).unwrap();
    let parsed_copy = parse_favorite_note(&add.xml).unwrap();
    assert_eq!(parsed_copy.title, expected_title);
    assert_eq!(parsed_copy.version, 3);
    assert_eq!(parsed_copy.source_id, add.source_id);
    assert_eq!(parsed_copy.device_id, own_device());
    assert_eq!(parsed_copy.created_at, 1_800_000_000);
    assert_eq!(parsed_copy.body_data_id, sent_edit.body_data_id);
    assert_eq!(parsed_copy.body_full_md5, sent_edit.body_full_md5);
    assert_eq!(parsed_copy.tags, ["Work"]);
    assert_eq!(parsed_copy.tag_ids, [11]);
    assert!(add.xml.contains("<cdn_dataurl>uploaded-data</cdn_dataurl>"));

    // The conflict copy row is stored in favorite.db with server ID 42.
    let saved_copy = core
        .profile_reader("one")
        .unwrap()
        .favorite_item(42)
        .unwrap()
        .unwrap();
    assert_eq!(saved_copy.source_id, add.source_id);
    assert_eq!(
        saved_copy.upload_status,
        Some(wechat_profile::FavoriteUploadStatus::Uploaded)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repeating_the_same_edit_returns_the_existing_copy_without_a_second_401() {
    let (_temporary, core, server) = fixture(
        18,
        stored_note(1, OTHER_DEVICE, ""),
        vec![conflict_answer(), conflict_answer()],
    )
    .await;
    let first = core
        .edit_favorite_note("one", NOTE_ID, "same text")
        .await
        .unwrap();
    assert_eq!(
        (first.outcome, first.conflict_copy_id),
        (FavoriteNoteChangeOutcome::ConflictCopy, Some(42))
    );
    assert_eq!(server.adds().len(), 1);

    let second = core
        .edit_favorite_note("one", NOTE_ID, "same text")
        .await
        .unwrap();
    assert_eq!(
        (second.outcome, second.conflict_copy_id, second.service_code),
        (FavoriteNoteChangeOutcome::ConflictCopy, Some(42), None)
    );
    // No second CGI 401 was sent.
    assert_eq!(server.adds().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pending_conflict_copy_is_resent_with_the_same_client_id() {
    let (_temporary, core, server) = fixture(
        18,
        stored_note(1, OTHER_DEVICE, ""),
        vec![conflict_answer(), conflict_answer()],
    )
    .await;
    // First 401 reply is lost and sync does not return it -> unconfirmed with
    // pending row left in favorite.db.
    server
        .add_answers
        .lock()
        .unwrap()
        .push_back(AddAnswer::Lost);
    let first = core
        .edit_favorite_note("one", NOTE_ID, "retry me")
        .await
        .unwrap();
    assert_eq!(
        (first.outcome, first.conflict_copy_id, first.service_code),
        (FavoriteNoteChangeOutcome::Unconfirmed, None, None)
    );
    let first_add = server.adds()[0].clone();
    let pending = core
        .profile_reader("one")
        .unwrap()
        .favorite_source_rows(&first_add.source_id)
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, 0);
    assert_eq!(
        first_add.client_id,
        format!("{}{}", pending[0].local_id, pending[0].update_time)
    );

    // Repeating the same edit resends 401 with the exact same ClientId and
    // source_id without inserting a second row.
    let second = core
        .edit_favorite_note("one", NOTE_ID, "retry me")
        .await
        .unwrap();
    assert_eq!(
        (second.outcome, second.conflict_copy_id, second.service_code),
        (FavoriteNoteChangeOutcome::ConflictCopy, Some(42), None)
    );
    let adds = server.adds();
    assert_eq!(adds.len(), 2);
    assert_eq!(adds[1].client_id, first_add.client_id);
    assert_eq!(adds[1].source_id, first_add.source_id);
    assert_eq!(adds[1].xml, first_add.xml);

    let after = core
        .profile_reader("one")
        .unwrap()
        .favorite_source_rows(&first_add.source_id)
        .unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!((after[0].local_id, after[0].id), (pending[0].local_id, 42));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lost_conflict_copy_reply_that_arrived_by_sync_returns_conflict_copy() {
    let (_temporary, core, server) = fixture(
        18,
        stored_note(1, OTHER_DEVICE, ""),
        vec![conflict_answer()],
    )
    .await;
    server
        .add_answers
        .lock()
        .unwrap()
        .push_back(AddAnswer::LostAfterStoring(88));
    let change = core
        .edit_favorite_note("one", NOTE_ID, "lost but saved")
        .await
        .unwrap();
    assert_eq!(
        (change.outcome, change.conflict_copy_id, change.service_code),
        (FavoriteNoteChangeOutcome::ConflictCopy, Some(88), None)
    );
    assert_eq!(server.adds().len(), 1);
    let source_id = &server.adds()[0].source_id;
    let rows = core
        .profile_reader("one")
        .unwrap()
        .favorite_source_rows(source_id)
        .unwrap();
    // Sync replaced the pending row so only the synced server ID 88 remains.
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, 88);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn conflict_copy_refused_with_missing_files_refreshes_xml_and_keeps_client_id_on_retry() {
    let (_temporary, core, server) = fixture(
        18,
        stored_note(1, OTHER_DEVICE, ""),
        vec![conflict_answer(), conflict_answer()],
    )
    .await;
    server
        .add_answers
        .lock()
        .unwrap()
        .push_back(AddAnswer::Refused(ADD_MISSING_FILES, 0));
    let first = core
        .edit_favorite_note("one", NOTE_ID, "needs reupload")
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
    let second = core
        .edit_favorite_note("one", NOTE_ID, "needs reupload")
        .await
        .unwrap();
    assert_eq!(
        (second.outcome, second.conflict_copy_id, second.service_code),
        (FavoriteNoteChangeOutcome::ConflictCopy, Some(42), None)
    );
    let second_add = server.adds()[1].clone();
    assert_eq!(second_add.client_id, first_add.client_id);
    assert_eq!(second_add.source_id, first_add.source_id);
    // Refreshed XML uses the new edit's freshly uploaded body data ID.
    let first_body = parse_favorite_note(&first_add.xml).unwrap().body_data_id;
    let second_body = parse_favorite_note(&second_add.xml).unwrap().body_data_id;
    assert_ne!(first_body, second_body);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dedup_recognizes_a_conflict_copy_from_an_earlier_day() {
    let (_temporary, core, server) = fixture(
        18,
        stored_note(1, OTHER_DEVICE, ""),
        vec![conflict_answer()],
    )
    .await;
    let text = "cross midnight body";
    let html = favorite_note_html(text);
    let digest = favorite_note_body_digest(html.as_bytes()).unwrap();
    let earlier_xml = format!(
        "<favitem type=\"18\"><ctrlflag>127</ctrlflag><version>1</version>\
         <title>Conflicting edit(2026-1-5)</title>\
         <deviceid>{}</deviceid>\
         <source sourcetype=\"6\" sourceid=\"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\">\
         <fromusr>synthetic_self</fromusr><createtime>1800000000</createtime></source>\
         <datalist><dataitem datatype=\"8\" dataid=\"cccccccccccccccccccccccccccccccc\" \
         datasourceid=\"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\" htmlid=\"WeNoteHtmlFile\">\
         <datafmt>.htm</datafmt><datatitle>cccccccccccccccccccccccccccccccc.htm</datatitle>\
         <datadesc>{}B</datadesc><cdn_dataurl>old-copy</cdn_dataurl>\
         <cdn_datakey>00112233445566778899aabbccddeeff</cdn_datakey>\
         <head256md5>{}</head256md5><fullmd5>{}</fullmd5>\
         <fullsize>{}</fullsize></dataitem></datalist></favitem>",
        own_device(),
        html.len(),
        digest.head256md5,
        digest.full_md5,
        html.len()
    );
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "test").unwrap();
    let local = wechat_profile::apply_favorite_new_item(
        &location,
        &keys,
        &wechat_profile::FavoriteNewItem {
            item_type: 18,
            source_id: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
            from_user: "synthetic_self".into(),
            real_chat_name: String::new(),
            xml: earlier_xml,
            update_time: 1_800_000_050,
        },
        &options,
    )
    .unwrap();
    wechat_profile::apply_favorite_upload_result(
        &location,
        &keys,
        local,
        &wechat_profile::FavoriteUploadResult::Added {
            id: 77,
            update_seq: 90,
            version: 1,
            update_time: 1_800_000_051,
        },
        &options,
    )
    .unwrap();

    let change = core.edit_favorite_note("one", NOTE_ID, text).await.unwrap();
    assert_eq!(
        (change.outcome, change.conflict_copy_id),
        (FavoriteNoteChangeOutcome::ConflictCopy, Some(77))
    );
    assert!(server.adds().is_empty());
    assert!(is_favorite_note_conflict_title(
        "Conflicting edit(2026-1-5)",
        ""
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn not_sent_and_idless_conflict_copy_replies_preserve_pending_row_and_sync() {
    let (_temporary, core, server) = fixture(
        18,
        stored_note(1, OTHER_DEVICE, ""),
        vec![conflict_answer(), conflict_answer()],
    )
    .await;
    // When 401 fails before reaching transport (NotSent), the error is
    // returned, the pending row stays for retry with the same ClientId, and
    // a subsequent 401 accepted without an ID runs one sync to check.
    server
        .add_answers
        .lock()
        .unwrap()
        .push_back(AddAnswer::NotSent);
    assert!(core
        .edit_favorite_note("one", NOTE_ID, "unsent copy")
        .await
        .is_err());
    let first_add = server.adds()[0].clone();

    server
        .add_answers
        .lock()
        .unwrap()
        .push_back(AddAnswer::AcceptedWithoutId);
    let second = core
        .edit_favorite_note("one", NOTE_ID, "unsent copy")
        .await
        .unwrap();
    assert_eq!(
        (second.outcome, second.conflict_copy_id, second.service_code),
        (FavoriteNoteChangeOutcome::Unconfirmed, None, None)
    );
    let second_add = server.adds()[1].clone();
    assert_eq!(second_add.client_id, first_add.client_id);
    assert_eq!(second_add.source_id, first_add.source_id);
}
