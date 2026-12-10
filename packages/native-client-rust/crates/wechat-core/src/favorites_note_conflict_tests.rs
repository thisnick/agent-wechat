//! Conflict-copy tests for Favorites note editing: true `-435` copy creation,
//! CDN body reuse, tag preservation, sidecar dedup checked before CGI 426 when
//! the server advances to v2, pending copy resend with the same `ClientId`,
//! lost CGI 401 reply recovery, `-399` refresh on retry, cross-day dedup,
//! deleted-copy recovery, editing with different text, and cross-note
//! isolation. All data is synthetic.
use super::*;
use chrono::Datelike;

fn conflict_answer() -> Answer {
    Answer::Refused(
        EDIT_VERSION_CONFLICT,
        stored_note(2, OTHER_DEVICE, ""),
        OTHER_DEVICE.into(),
    )
}

fn body_md5(text: &str) -> String {
    favorite_note_body_digest(favorite_note_html(text).as_bytes())
        .unwrap()
        .full_md5
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn true_conflict_creates_one_copy_with_official_title_tags_and_reused_body() {
    let tagged = with_tag(&stored_note(3, OTHER_DEVICE, ""), 11, "Work");
    let conflict = Answer::Refused(
        EDIT_VERSION_CONFLICT,
        with_tag(&stored_note(4, OTHER_DEVICE, ""), 11, "Work"),
        OTHER_DEVICE.into(),
    );
    let (_temporary, core, server) = fixture(18, tagged, vec![conflict]).await;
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

    // The conflict copy row is stored in favorite.db with server ID 42, and
    // the operational dedup record points to it.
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
    let record = core
        .store
        .favorite_note_conflict("one", NOTE_ID, &body_md5(text))
        .unwrap()
        .unwrap();
    assert_eq!(record.local_id, saved_copy.local_id);
    assert_eq!(record.source_id, add.source_id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repeating_the_same_edit_returns_the_existing_copy_without_overwriting_original() {
    // Only ONE -435 answer: the scripted server advances NOTE_ID to v2 when it
    // answers -435, as a real server does. Without the pre-426 sidecar check,
    // the repeat's 402 refresh would move NOTE_ID to v2 and send a 426 that
    // succeeds and overwrites the other device's edit.
    let (_temporary, core, server) = fixture(
        18,
        stored_note(1, OTHER_DEVICE, ""),
        vec![conflict_answer()],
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
    assert_eq!(server.edits().len(), 1);
    assert_eq!(server.adds().len(), 1);

    let second = core
        .edit_favorite_note("one", NOTE_ID, "same text")
        .await
        .unwrap();
    assert_eq!(
        (second.outcome, second.conflict_copy_id, second.service_code),
        (FavoriteNoteChangeOutcome::ConflictCopy, Some(42), None)
    );
    // Neither a second CGI 426 nor a second CGI 401 was sent; the original note
    // keeps the other device's v2 edit (refreshed by 402), not overwritten.
    assert_eq!(server.edits().len(), 1);
    assert_eq!(server.adds().len(), 1);
    assert_eq!(stored(&core).content, stored_note(2, OTHER_DEVICE, ""));
    // Once the synced copy has been returned on a repeat, the dedup record is
    // removed.
    assert_eq!(
        core.store
            .favorite_note_conflict("one", NOTE_ID, &body_md5("same text"))
            .unwrap(),
        None
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pending_conflict_copy_is_resent_with_the_same_client_id() {
    // Only ONE -435 answer: server.details[NOTE_ID] advances to v2 on -435.
    let (_temporary, core, server) = fixture(
        18,
        stored_note(1, OTHER_DEVICE, ""),
        vec![conflict_answer()],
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

    // Repeating the same edit checks the sidecar before CGI 426 and resends
    // CGI 401 with the exact same ClientId and source_id without inserting a
    // second row, uploading again, or overwriting the original note.
    let second = core
        .edit_favorite_note("one", NOTE_ID, "retry me")
        .await
        .unwrap();
    assert_eq!(
        (second.outcome, second.conflict_copy_id, second.service_code),
        (FavoriteNoteChangeOutcome::ConflictCopy, Some(42), None)
    );
    assert_eq!(server.edits().len(), 1);
    assert_eq!(
        server
            .sent()
            .iter()
            .filter(|sent| matches!(sent, Sent::Upload(_)))
            .count(),
        1
    );
    assert_eq!(stored(&core).content, stored_note(2, OTHER_DEVICE, ""));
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
    let source_id = server.adds()[0].source_id.clone();
    let rows = core
        .profile_reader("one")
        .unwrap()
        .favorite_source_rows(&source_id)
        .unwrap();
    // Sync replaced the pending row so only the synced server ID 88 remains.
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, 88);

    // Repeating after a lost HTTP response finds the synced copy by source_id,
    // returns it without sending 426 or 401, and drops the dedup record.
    let repeat = core
        .edit_favorite_note("one", NOTE_ID, "lost but saved")
        .await
        .unwrap();
    assert_eq!(
        (repeat.outcome, repeat.conflict_copy_id),
        (FavoriteNoteChangeOutcome::ConflictCopy, Some(88))
    );
    assert_eq!(server.edits().len(), 1);
    assert_eq!(server.adds().len(), 1);
    assert_eq!(
        core.store
            .favorite_note_conflict("one", NOTE_ID, &body_md5("lost but saved"))
            .unwrap(),
        None
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pending_copy_delivered_by_later_sync_is_returned_on_repeat() {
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
        .push_back(AddAnswer::Lost);
    let first = core
        .edit_favorite_note("one", NOTE_ID, "synced later")
        .await
        .unwrap();
    assert_eq!(first.outcome, FavoriteNoteChangeOutcome::Unconfirmed);
    let first_add = server.adds()[0].clone();

    // A later sync delivers the conflict copy with server ID 89.
    let seq = server.take_seq();
    server.items.lock().unwrap().push(FavoriteItemChange {
        id: 89,
        kind: 18,
        flag: 0,
        update_time: seq,
        update_seq: seq,
    });
    server.set_detail(89, server_copy(&first_add.xml), seq);
    let fence = core.session_fence("one").unwrap();
    core.sync_favorites("one", fence, FavoriteSyncScene::Notified)
        .await
        .unwrap();

    // Repeating the edit finds the synced copy 89, sends no 426 or 401, and
    // drops the dedup record.
    let second = core
        .edit_favorite_note("one", NOTE_ID, "synced later")
        .await
        .unwrap();
    assert_eq!(
        (second.outcome, second.conflict_copy_id),
        (FavoriteNoteChangeOutcome::ConflictCopy, Some(89))
    );
    assert_eq!(server.edits().len(), 1);
    assert_eq!(server.adds().len(), 1);
    assert_eq!(stored(&core).content, stored_note(2, OTHER_DEVICE, ""));
    assert_eq!(
        core.store
            .favorite_note_conflict("one", NOTE_ID, &body_md5("synced later"))
            .unwrap(),
        None
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn conflict_copy_refused_with_missing_files_refreshes_xml_and_keeps_client_id_on_retry() {
    // Only ONE -435 answer: server.details[NOTE_ID] advances to v2 on -435.
    // Even if the other device's v2 edit added a picture to the original note,
    // retrying the pending -399 conflict copy still succeeds from the pending
    // copy's own stored fields.
    let picture = "<dataitem datatype=\"2\" dataid=\"33333333333333333333333333333333\" \
                   datasourceid=\"x\" htmlid=\"WeNote_1\"><datafmt>jpg</datafmt></dataitem>";
    let v2_with_picture = stored_note(2, OTHER_DEVICE, picture);
    let conflict = Answer::Refused(
        EDIT_VERSION_CONFLICT,
        v2_with_picture.clone(),
        OTHER_DEVICE.into(),
    );
    let (_temporary, core, server) =
        fixture(18, stored_note(1, OTHER_DEVICE, ""), vec![conflict]).await;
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
    assert_eq!(server.edits().len(), 1);
    assert_eq!(stored(&core).content, v2_with_picture);
    let second_add = server.adds()[1].clone();
    assert_eq!(second_add.client_id, first_add.client_id);
    assert_eq!(second_add.source_id, first_add.source_id);
    // Refreshed XML uses a freshly uploaded body data ID and preserves the
    // pending copy's rolled-back version (1).
    let first_parsed = parse_favorite_note(&first_add.xml).unwrap();
    let second_parsed = parse_favorite_note(&second_add.xml).unwrap();
    assert_ne!(first_parsed.body_data_id, second_parsed.body_data_id);
    assert_eq!(second_parsed.version, 1);
    assert_eq!(second_parsed.title, first_parsed.title);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dedup_recognizes_a_conflict_copy_from_an_earlier_day() {
    // The server already moved NOTE_ID to v2. The earlier-day conflict copy
    // (server ID 77) is recorded in the sidecar and stored in favorite.db.
    let (_temporary, core, server) = fixture(18, stored_note(2, OTHER_DEVICE, ""), vec![]).await;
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
    core.store
        .put_favorite_note_conflict(
            "one",
            NOTE_ID,
            &digest.full_md5,
            &wechat_store::FavoriteNoteConflictRecord {
                local_id: local,
                source_id: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
            },
        )
        .unwrap();

    let change = core.edit_favorite_note("one", NOTE_ID, text).await.unwrap();
    assert_eq!(
        (change.outcome, change.conflict_copy_id),
        (FavoriteNoteChangeOutcome::ConflictCopy, Some(77))
    );
    assert!(server.edits().is_empty());
    assert!(server.adds().is_empty());
    assert_eq!(
        core.store
            .favorite_note_conflict("one", NOTE_ID, &digest.full_md5)
            .unwrap(),
        None
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn not_sent_and_idless_conflict_copy_replies_preserve_pending_row_and_sync() {
    // Only ONE -435 answer: server.details[NOTE_ID] advances to v2 on -435.
    let (_temporary, core, server) = fixture(
        18,
        stored_note(1, OTHER_DEVICE, ""),
        vec![conflict_answer()],
    )
    .await;
    // When 401 fails before reaching transport (NotSent), the error is
    // NativeRequestNotSubmitted, the pending row and sidecar record stay for
    // retry with the same ClientId, and a subsequent 401 accepted without an
    // ID runs one Favorites sync to check.
    server
        .add_answers
        .lock()
        .unwrap()
        .push_back(AddAnswer::NotSent);
    let error = core
        .edit_favorite_note("one", NOTE_ID, "unsent copy")
        .await
        .unwrap_err();
    assert!(
        error.is::<wechat_protocol::NativeRequestNotSubmitted>(),
        "{error:#}"
    );
    let first_add = server.adds()[0].clone();
    let sent_before_retry = server.sent().len();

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
    // No second 426 was sent; the original stays at v2.
    assert_eq!(server.edits().len(), 1);
    assert_eq!(stored(&core).content, stored_note(2, OTHER_DEVICE, ""));
    let second_add = server.adds()[1].clone();
    assert_eq!(second_add.client_id, first_add.client_id);
    assert_eq!(second_add.source_id, first_add.source_id);

    // Assert that a Favorites sync actually ran after the idless 401.
    let retry_sent = &server.sent()[sent_before_retry..];
    let add_pos = retry_sent
        .iter()
        .position(|sent| matches!(sent, Sent::Add(_)))
        .expect("retry sent CGI 401");
    assert!(
        retry_sent[add_pos + 1..]
            .iter()
            .any(|sent| matches!(sent, Sent::Sync(FavoriteSyncSelector::Items))),
        "expected a Favorites sync after idless 401: {retry_sent:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleted_conflict_copy_drops_record_and_edits_normally() {
    let (_temporary, core, server) = fixture(
        18,
        stored_note(1, OTHER_DEVICE, ""),
        vec![conflict_answer()],
    )
    .await;
    let text = "copy then deleted";
    let first = core.edit_favorite_note("one", NOTE_ID, text).await.unwrap();
    assert_eq!(
        (first.outcome, first.conflict_copy_id),
        (FavoriteNoteChangeOutcome::ConflictCopy, Some(42))
    );
    assert!(core
        .store
        .favorite_note_conflict("one", NOTE_ID, &body_md5(text))
        .unwrap()
        .is_some());

    // Owner deletes the conflict copy from favorite.db.
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "test").unwrap();
    wechat_profile::apply_favorite_deletions(&location, &keys, &[42], &options).unwrap();

    // Repeating the same text drops the stale dedup record and edits the
    // original note normally (building v3 on top of the refreshed v2).
    let second = core.edit_favorite_note("one", NOTE_ID, text).await.unwrap();
    assert_eq!(
        (second.outcome, second.conflict_copy_id),
        (FavoriteNoteChangeOutcome::Applied, None)
    );
    assert_eq!(server.edits().len(), 2);
    assert_eq!(server.adds().len(), 1);
    assert_eq!(parse_favorite_note(&server.edits()[1]).unwrap().version, 3);
    assert_eq!(
        core.store
            .favorite_note_conflict("one", NOTE_ID, &body_md5(text))
            .unwrap(),
        None
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn editing_original_with_different_text_after_conflict_works_normally() {
    let (_temporary, core, server) = fixture(
        18,
        stored_note(1, OTHER_DEVICE, ""),
        vec![conflict_answer()],
    )
    .await;
    let first = core
        .edit_favorite_note("one", NOTE_ID, "conflicting draft")
        .await
        .unwrap();
    assert_eq!(
        (first.outcome, first.conflict_copy_id),
        (FavoriteNoteChangeOutcome::ConflictCopy, Some(42))
    );

    // Editing the original note with different text does not match the earlier
    // conflict record and applies normally on top of v2.
    let second = core
        .edit_favorite_note("one", NOTE_ID, "merged text")
        .await
        .unwrap();
    assert_eq!(
        (second.outcome, second.conflict_copy_id),
        (FavoriteNoteChangeOutcome::Applied, None)
    );
    assert_eq!(server.edits().len(), 2);
    assert_eq!(parse_favorite_note(&server.edits()[1]).unwrap().version, 3);
    assert!(stored(&core).content.contains("merged text"));
    // The earlier conflict record stays intact until repeated or expired.
    assert!(core
        .store
        .favorite_note_conflict("one", NOTE_ID, &body_md5("conflicting draft"))
        .unwrap()
        .is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn conflict_copy_dedup_does_not_collide_across_notes() {
    const SECOND_NOTE_ID: u32 = 8;
    const SECOND_SOURCE: &str = "77777777777777777777777777777777";
    let (_temporary, core, server) = fixture(
        18,
        stored_note(1, OTHER_DEVICE, ""),
        vec![conflict_answer()],
    )
    .await;
    // Install a second note with the exact same createtime (1800000000) and
    // empty title as NOTE_ID.
    let second_note = stored_note(1, OTHER_DEVICE, "").replace(SOURCE, SECOND_SOURCE);
    server.items.lock().unwrap().push(FavoriteItemChange {
        id: SECOND_NOTE_ID,
        kind: 18,
        flag: 0,
        update_time: 21,
        update_seq: 21,
    });
    server.set_detail(SECOND_NOTE_ID, second_note, 21);
    let fence = core.session_fence("one").unwrap();
    core.sync_favorites("one", fence, FavoriteSyncScene::Notified)
        .await
        .unwrap();
    server.sent.lock().unwrap().clear();

    let text = "identical body text";
    // Note 7 hits a conflict and saves conflict copy 42.
    let first = core.edit_favorite_note("one", NOTE_ID, text).await.unwrap();
    assert_eq!(
        (first.outcome, first.conflict_copy_id),
        (FavoriteNoteChangeOutcome::ConflictCopy, Some(42))
    );

    // Editing note 8 with the exact same text must NOT collide with note 7's
    // conflict copy: it edits note 8 normally and applies v2.
    let second = core
        .edit_favorite_note("one", SECOND_NOTE_ID, text)
        .await
        .unwrap();
    assert_eq!(
        (second.outcome, second.conflict_copy_id),
        (FavoriteNoteChangeOutcome::Applied, None)
    );
    assert_eq!(server.edits().len(), 2);
    assert_eq!(server.adds().len(), 1);

    // And if note 8 itself later hits -435 with the same text, it creates its
    // own conflict copy 43 instead of returning note 7's copy 42.
    let note8_v3 = stored_note(3, OTHER_DEVICE, "").replace(SOURCE, SECOND_SOURCE);
    server.answers.lock().unwrap().push_back(Answer::Refused(
        EDIT_VERSION_CONFLICT,
        note8_v3,
        OTHER_DEVICE.into(),
    ));
    let third = core
        .edit_favorite_note("one", SECOND_NOTE_ID, text)
        .await
        .unwrap();
    assert_eq!(
        (third.outcome, third.conflict_copy_id),
        (FavoriteNoteChangeOutcome::ConflictCopy, Some(43))
    );
    assert_eq!(server.adds().len(), 2);
}
