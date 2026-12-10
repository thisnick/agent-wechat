//! Conflict-copy tests for Favorites note editing: true `-435` copy creation,
//! CDN body reuse, tag preservation, temporary sidecar dedup checked before
//! CGI 426 when the server advances to v2, pending copy resend with the same
//! `ClientId`, lost CGI 401 reply recovery, `-399` refresh on retry, permanent
//! refusal deletion, cross-day dedup, deleted-copy recovery, editing with
//! different text, cross-note isolation, and count-based expiry/cap tests with
//! an injectable clock (1h confirmed retry window, 24h pending cap, start-up
//! sweep, sync-end sweep, edit-start sweep, and 64-record per-account cap).
//! All data is synthetic.
use super::conflict::record::{
    self, FavoriteNoteConflictRecord, FAVORITE_NOTE_CONFLICT_CONFIRMED_TTL_SECS,
    FAVORITE_NOTE_CONFLICT_MAX_TTL_SECS, MAX_FAVORITE_NOTE_CONFLICTS,
};
use super::*;
use chrono::Datelike;

const HOUR: i64 = FAVORITE_NOTE_CONFLICT_CONFIRMED_TTL_SECS;
const DAY: i64 = FAVORITE_NOTE_CONFLICT_MAX_TTL_SECS;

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
    let (temporary, core, server, clock) = fixture_with_clock(18, tagged, vec![conflict]).await;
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
    // the temporary dedup record holds only operational IDs and 1-hour expiry.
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
    let now = clock.load(Ordering::SeqCst);
    let stored_record = record::get(&core.store, "one", NOTE_ID, &body_md5(text), now)
        .unwrap()
        .unwrap();
    assert_eq!(stored_record.local_id, saved_copy.local_id);
    assert_eq!(stored_record.client_id, add.client_id);
    assert_eq!(stored_record.source_id, add.source_id);
    assert_eq!(stored_record.copy_id, Some(42));
    assert_eq!(stored_record.created_at, now);
    assert_eq!(stored_record.expires_at, now + HOUR);
    // Stored under the registered runtime key with no note text, and recognized
    // by `audit_runtime` with zero unknown/malformed/oversized rows.
    let raw_key = record::key(NOTE_ID, &body_md5(text)).unwrap();
    let raw_value = core.store.runtime("one", &raw_key).unwrap().unwrap();
    let raw_text = std::str::from_utf8(&raw_value).unwrap();
    assert!(!raw_text.contains("conflict line"));
    let db = rusqlite::Connection::open(
        temporary
            .path()
            .join("data/accounts/one/agent/control.sqlite"),
    )
    .unwrap();
    let audit = wechat_store::audit_runtime(&db).unwrap();
    assert_eq!(
        (
            audit.unknown_rows,
            audit.malformed_rows,
            audit.oversized_rows
        ),
        (0, 0, 0)
    );
    assert_eq!(record::count(&core.store, "one").unwrap(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repeating_the_same_edit_within_one_hour_returns_existing_copy_without_overwriting() {
    // Only ONE -435 answer: the scripted server advances NOTE_ID to v2 when it
    // answers -435, as a real server does.
    let (_temporary, core, server, clock) = fixture_with_clock(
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
    assert_eq!(record::count(&core.store, "one").unwrap(), 1);

    // Repeat 30 minutes later (within the 1-hour retry window): returns the
    // existing copy without sending 426 or 401 and keeps the original at v2.
    clock.fetch_add(1_800, Ordering::SeqCst);
    let second = core
        .edit_favorite_note("one", NOTE_ID, "same text")
        .await
        .unwrap();
    assert_eq!(
        (second.outcome, second.conflict_copy_id, second.service_code),
        (FavoriteNoteChangeOutcome::ConflictCopy, Some(42), None)
    );
    assert_eq!(server.edits().len(), 1);
    assert_eq!(server.adds().len(), 1);
    assert_eq!(stored(&core).content, stored_note(2, OTHER_DEVICE, ""));
    assert_eq!(record::count(&core.store, "one").unwrap(), 1);

    // Still alive 1 second before the 1-hour mark (repeating did not extend expiry).
    clock.store(START_TIME + HOUR - 1, Ordering::SeqCst);
    let third = core
        .edit_favorite_note("one", NOTE_ID, "same text")
        .await
        .unwrap();
    assert_eq!(
        (third.outcome, third.conflict_copy_id),
        (FavoriteNoteChangeOutcome::ConflictCopy, Some(42))
    );
    assert_eq!(server.edits().len(), 1);
    assert_eq!(record::count(&core.store, "one").unwrap(), 1);

    // At exactly 1 hour after confirmation, the start-of-edit sweep removes
    // the expired record and the edit proceeds normally against v2 -> v3.
    clock.store(START_TIME + HOUR, Ordering::SeqCst);
    let fourth = core
        .edit_favorite_note("one", NOTE_ID, "same text")
        .await
        .unwrap();
    assert_eq!(
        (fourth.outcome, fourth.conflict_copy_id),
        (FavoriteNoteChangeOutcome::Applied, None)
    );
    assert_eq!(server.edits().len(), 2);
    assert_eq!(record::count(&core.store, "one").unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn confirmed_record_is_removed_one_hour_after_confirmation_by_sync_sweep() {
    let (_temporary, core, _server, clock) = fixture_with_clock(
        18,
        stored_note(1, OTHER_DEVICE, ""),
        vec![conflict_answer()],
    )
    .await;
    let change = core
        .edit_favorite_note("one", NOTE_ID, "confirmed copy")
        .await
        .unwrap();
    assert_eq!(
        (change.outcome, change.conflict_copy_id),
        (FavoriteNoteChangeOutcome::ConflictCopy, Some(42))
    );
    assert_eq!(record::count(&core.store, "one").unwrap(), 1);

    // 1 second before 1 hour: end-of-sync sweep keeps the record.
    clock.store(START_TIME + HOUR - 1, Ordering::SeqCst);
    let fence = core.session_fence("one").unwrap();
    core.sync_favorites("one", fence, FavoriteSyncScene::Notified)
        .await
        .unwrap();
    assert_eq!(record::count(&core.store, "one").unwrap(), 1);

    // At exactly 1 hour after confirmation: end-of-sync sweep removes it.
    clock.store(START_TIME + HOUR, Ordering::SeqCst);
    let fence = core.session_fence("one").unwrap();
    core.sync_favorites("one", fence, FavoriteSyncScene::Notified)
        .await
        .unwrap();
    assert_eq!(record::count(&core.store, "one").unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pending_record_is_removed_at_24_hour_cap() {
    let (_temporary, core, server, clock) = fixture_with_clock(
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
    let change = core
        .edit_favorite_note("one", NOTE_ID, "pending 24h")
        .await
        .unwrap();
    assert_eq!(change.outcome, FavoriteNoteChangeOutcome::Unconfirmed);
    assert_eq!(record::count(&core.store, "one").unwrap(), 1);

    // Still kept at 23h59m59s across a Favorites sync.
    clock.store(START_TIME + DAY - 1, Ordering::SeqCst);
    let fence = core.session_fence("one").unwrap();
    core.sync_favorites("one", fence, FavoriteSyncScene::Notified)
        .await
        .unwrap();
    assert_eq!(record::count(&core.store, "one").unwrap(), 1);

    // Removed at the 24-hour cap by the end-of-sync sweep even while still pending.
    clock.store(START_TIME + DAY, Ordering::SeqCst);
    let fence = core.session_fence("one").unwrap();
    core.sync_favorites("one", fence, FavoriteSyncScene::Notified)
        .await
        .unwrap();
    assert_eq!(record::count(&core.store, "one").unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pending_conflict_copy_is_resent_with_the_same_client_id() {
    // Only ONE -435 answer: server.details[NOTE_ID] advances to v2 on -435.
    let (_temporary, core, server, clock) = fixture_with_clock(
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

    // Repeating the same edit 5 minutes later resends CGI 401 with the exact
    // same ClientId and source_id, and sets the 1-hour expiry from confirmation.
    let confirmed_at = START_TIME + 300;
    clock.store(confirmed_at, Ordering::SeqCst);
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

    let entry = record::get(
        &core.store,
        "one",
        NOTE_ID,
        &body_md5("retry me"),
        confirmed_at,
    )
    .unwrap()
    .unwrap();
    assert_eq!(entry.copy_id, Some(42));
    assert_eq!(entry.expires_at, confirmed_at + HOUR);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lost_conflict_copy_reply_that_arrived_by_sync_returns_conflict_copy() {
    let (_temporary, core, server, clock) = fixture_with_clock(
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

    // Confirmation recorded copy_id = 88 with 1-hour expiry.
    let entry = record::get(
        &core.store,
        "one",
        NOTE_ID,
        &body_md5("lost but saved"),
        START_TIME,
    )
    .unwrap()
    .unwrap();
    assert_eq!(entry.copy_id, Some(88));
    assert_eq!(entry.expires_at, START_TIME + HOUR);

    // Repeating within 1 hour returns 88 without sending 426 or 401.
    clock.store(START_TIME + 60, Ordering::SeqCst);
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
    assert_eq!(record::count(&core.store, "one").unwrap(), 1);

    // After 1 hour, sync sweep removes the record.
    clock.store(START_TIME + HOUR, Ordering::SeqCst);
    let fence = core.session_fence("one").unwrap();
    core.sync_favorites("one", fence, FavoriteSyncScene::Notified)
        .await
        .unwrap();
    assert_eq!(record::count(&core.store, "one").unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pending_copy_delivered_by_later_sync_is_confirmed_and_returned_on_repeat() {
    let (_temporary, core, server, clock) = fixture_with_clock(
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

    // A later sync at START_TIME + 600 delivers the conflict copy (server ID 89)
    // and sets the record's copy_id and 1-hour expiry from confirmation.
    let synced_at = START_TIME + 600;
    clock.store(synced_at, Ordering::SeqCst);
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

    let entry = record::get(
        &core.store,
        "one",
        NOTE_ID,
        &body_md5("synced later"),
        synced_at,
    )
    .unwrap()
    .unwrap();
    assert_eq!(entry.copy_id, Some(89));
    assert_eq!(entry.expires_at, synced_at + HOUR);

    // Repeating the edit within the 1-hour retry window returns 89 with no 426 or 401.
    clock.store(synced_at + 120, Ordering::SeqCst);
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

    // Swept 1 hour after confirmation.
    clock.store(synced_at + HOUR, Ordering::SeqCst);
    let fence = core.session_fence("one").unwrap();
    core.sync_favorites("one", fence, FavoriteSyncScene::Notified)
        .await
        .unwrap();
    assert_eq!(record::count(&core.store, "one").unwrap(), 0);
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
    // Retryable -399 keeps the dedup record so the retry can reuse ClientId.
    assert_eq!(record::count(&core.store, "one").unwrap(), 1);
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
async fn permanent_refusal_removes_conflict_record_immediately() {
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
        .push_back(AddAnswer::Refused(-100, 0));
    let change = core
        .edit_favorite_note("one", NOTE_ID, "refused permanently")
        .await
        .unwrap();
    assert_eq!(
        (change.outcome, change.conflict_copy_id, change.service_code),
        (FavoriteNoteChangeOutcome::Refused, None, Some(-100))
    );
    // WeChat refused the copy for good: dedup record is removed immediately.
    assert_eq!(record::count(&core.store, "one").unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dedup_recognizes_a_conflict_copy_from_an_earlier_day() {
    // The server already moved NOTE_ID to v2. The earlier-day conflict copy
    // (server ID 77) is stored in favorite.db with a live dedup record.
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
    let entry = FavoriteNoteConflictRecord::pending(
        local,
        format!("{local}1800000050"),
        "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        START_TIME - 600,
    );
    record::put(
        &core.store,
        "one",
        NOTE_ID,
        &digest.full_md5,
        &entry,
        START_TIME,
    )
    .unwrap();
    record::confirm(
        &core.store,
        "one",
        NOTE_ID,
        &digest.full_md5,
        77,
        START_TIME - 300,
    )
    .unwrap();

    let change = core.edit_favorite_note("one", NOTE_ID, text).await.unwrap();
    assert_eq!(
        (change.outcome, change.conflict_copy_id),
        (FavoriteNoteChangeOutcome::ConflictCopy, Some(77))
    );
    assert!(server.edits().is_empty());
    assert!(server.adds().is_empty());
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
async fn deleted_conflict_copy_removes_record_immediately_and_edits_normally() {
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
    assert_eq!(record::count(&core.store, "one").unwrap(), 1);

    // Owner deletes the conflict copy from favorite.db.
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "test").unwrap();
    wechat_profile::apply_favorite_deletions(&location, &keys, &[42], &options).unwrap();

    // Repeating the same text removes the stale dedup record immediately and
    // edits the original note normally (building v3 on top of the refreshed v2).
    let second = core.edit_favorite_note("one", NOTE_ID, text).await.unwrap();
    assert_eq!(
        (second.outcome, second.conflict_copy_id),
        (FavoriteNoteChangeOutcome::Applied, None)
    );
    assert_eq!(server.edits().len(), 2);
    assert_eq!(server.adds().len(), 1);
    assert_eq!(parse_favorite_note(&server.edits()[1]).unwrap().version, 3);
    assert_eq!(record::count(&core.store, "one").unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn startup_sweep_removes_expired_records_and_keeps_live_ones() {
    let (_temporary, core, server, clock) = fixture_with_clock(
        18,
        stored_note(1, OTHER_DEVICE, ""),
        vec![
            conflict_answer(),
            Answer::Refused(
                EDIT_VERSION_CONFLICT,
                stored_note(3, OTHER_DEVICE, ""),
                OTHER_DEVICE.into(),
            ),
        ],
    )
    .await;
    // Create one confirmed record (expires at START_TIME + 1h) and one pending
    // record (expires at START_TIME + 24h).
    let first = core
        .edit_favorite_note("one", NOTE_ID, "confirmed before restart")
        .await
        .unwrap();
    assert_eq!(first.outcome, FavoriteNoteChangeOutcome::ConflictCopy);
    server
        .add_answers
        .lock()
        .unwrap()
        .push_back(AddAnswer::Lost);
    let second = core
        .edit_favorite_note("one", NOTE_ID, "pending before restart")
        .await
        .unwrap();
    assert_eq!(second.outcome, FavoriteNoteChangeOutcome::Unconfirmed);
    assert_eq!(record::count(&core.store, "one").unwrap(), 2);

    // Simulate daemon restart 1 hour later: start-up sweep drops the expired
    // confirmed record while keeping the pending record.
    let store = core.store.clone();
    drop(core);
    clock.store(START_TIME + HOUR, Ordering::SeqCst);
    let clock_fn = clock.clone();
    let restarted = Core::with_upstream_and_clock(
        store.clone(),
        None,
        server.clone(),
        Arc::new(move || clock_fn.load(Ordering::SeqCst)),
    )
    .unwrap();
    assert_eq!(record::count(&store, "one").unwrap(), 1);

    // Simulate another restart at the 24-hour cap: start-up sweep removes the
    // pending record too.
    drop(restarted);
    clock.store(START_TIME + DAY, Ordering::SeqCst);
    let clock_fn = clock.clone();
    let _restarted_again = Core::with_upstream_and_clock(
        store.clone(),
        None,
        server,
        Arc::new(move || clock_fn.load(Ordering::SeqCst)),
    )
    .unwrap();
    assert_eq!(record::count(&store, "one").unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn per_account_cap_of_64_holds_when_creating_conflict_copies() {
    let (_temporary, core, _server, clock) = fixture_with_clock(
        18,
        stored_note(1, OTHER_DEVICE, ""),
        vec![conflict_answer()],
    )
    .await;
    // Fill the account to the 64-record cap with older timestamps.
    for index in 1..=(MAX_FAVORITE_NOTE_CONFLICTS as u32) {
        let created = START_TIME + i64::from(index);
        let entry = FavoriteNoteConflictRecord::pending(
            i64::from(index) + 100,
            format!("client-{index}"),
            format!("source_{index:025}"),
            created,
        );
        record::put(
            &core.store,
            "one",
            NOTE_ID,
            &format!("{index:032x}"),
            &entry,
            created,
        )
        .unwrap();
    }
    assert_eq!(
        record::count(&core.store, "one").unwrap(),
        MAX_FAVORITE_NOTE_CONFLICTS
    );

    // Creating a 65th conflict copy evicts the oldest record (#1) and holds the
    // account at exactly 64 records.
    let now = START_TIME + 1_000;
    clock.store(now, Ordering::SeqCst);
    let change = core
        .edit_favorite_note("one", NOTE_ID, "sixty-fifth conflict")
        .await
        .unwrap();
    assert_eq!(
        (change.outcome, change.conflict_copy_id),
        (FavoriteNoteChangeOutcome::ConflictCopy, Some(42))
    );
    assert_eq!(
        record::count(&core.store, "one").unwrap(),
        MAX_FAVORITE_NOTE_CONFLICTS
    );
    assert_eq!(
        record::get(&core.store, "one", NOTE_ID, &format!("{:032x}", 1u32), now).unwrap(),
        None
    );
    assert!(record::get(
        &core.store,
        "one",
        NOTE_ID,
        &body_md5("sixty-fifth conflict"),
        now
    )
    .unwrap()
    .is_some());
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
    // An applied edit ends the earlier conflict: its record is gone.
    assert_eq!(record::count(&core.store, "one").unwrap(), 0);

    // Editing back to the text that once conflicted changes the note (X -> Y
    // -> X) instead of returning the old copy.
    let third = core
        .edit_favorite_note("one", NOTE_ID, "conflicting draft")
        .await
        .unwrap();
    assert_eq!(
        (third.outcome, third.conflict_copy_id),
        (FavoriteNoteChangeOutcome::Applied, None)
    );
    assert_eq!(server.edits().len(), 3);
    assert!(stored(&core).content.contains("conflicting draft"));
}

/// The X -> Y -> X case when the reply to the edit to Y is lost: the edit
/// is confirmed by the sync that follows, and that too ends the earlier
/// conflict, so editing back to X changes the note.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_confirmed_edit_after_a_lost_reply_ends_the_earlier_conflict() {
    let (_temporary, core, server) = fixture(
        18,
        stored_note(1, OTHER_DEVICE, ""),
        vec![conflict_answer(), Answer::LostAfterStoring],
    )
    .await;
    let first = core
        .edit_favorite_note("one", NOTE_ID, "conflicting draft")
        .await
        .unwrap();
    assert_eq!(first.outcome, FavoriteNoteChangeOutcome::ConflictCopy);
    let second = core
        .edit_favorite_note("one", NOTE_ID, "merged text")
        .await
        .unwrap();
    assert_eq!(second.outcome, FavoriteNoteChangeOutcome::Applied);
    assert_eq!(record::count(&core.store, "one").unwrap(), 0);
    let third = core
        .edit_favorite_note("one", NOTE_ID, "conflicting draft")
        .await
        .unwrap();
    assert_eq!(
        (third.outcome, third.conflict_copy_id),
        (FavoriteNoteChangeOutcome::Applied, None)
    );
    assert_eq!(server.edits().len(), 3);
    assert!(stored(&core).content.contains("conflicting draft"));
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_profile_write_after_accepted_conflict_copy_keeps_record_and_resumes() {
    let (_temporary, core, server, clock) = fixture_with_clock(
        18,
        stored_note(1, OTHER_DEVICE, ""),
        vec![conflict_answer()],
    )
    .await;
    hold_sync(&core);
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let fav_db = location
        .root()
        .join("db_storage")
        .join(wechat_profile::FAVORITE_DATABASE);
    let backup = fav_db.with_extension("db.bak");
    let move_src = fav_db.clone();
    let move_dst = backup.clone();
    *server.on_add.lock().unwrap() = Some(Box::new(move || {
        std::fs::rename(&move_src, &move_dst).unwrap();
    }));

    let text = "accepted but profile write failed";
    let first = core.edit_favorite_note("one", NOTE_ID, text).await.unwrap();
    assert_eq!(first.outcome, FavoriteNoteChangeOutcome::ConflictCopy);
    assert_eq!(first.conflict_copy_id, Some(42));
    assert!(
        first.profile_error.is_some(),
        "expected apply_favorite_upload_result failure: {first:?}"
    );
    // Restore favorite.db: the pending copy row is still present with id=0,
    // while server ID 42 is not in favorite.db yet.
    std::fs::rename(&backup, &fav_db).unwrap();
    let reader = core.profile_reader("one").unwrap();
    assert!(reader.favorite_item(42).unwrap().is_none());
    let stored_record = record::get(&core.store, "one", NOTE_ID, &body_md5(text), START_TIME)
        .unwrap()
        .unwrap();
    assert_eq!(stored_record.copy_id, Some(42));
    assert_eq!(stored_record.expires_at, START_TIME + HOUR);
    let source_rows = reader
        .favorite_source_rows(&stored_record.source_id)
        .unwrap();
    assert_eq!(source_rows.len(), 1);
    assert_eq!(
        (source_rows[0].local_id, source_rows[0].id),
        (stored_record.local_id, 0)
    );

    // Sync runs before 42 arrives: pending row exists so finish_favorite_conflict_sync
    // must keep the confirmed record.
    let fence = core.session_fence("one").unwrap();
    core.sync_favorites("one", fence, FavoriteSyncScene::Notified)
        .await
        .unwrap();
    assert_eq!(record::count(&core.store, "one").unwrap(), 1);

    // Repeating the edit returns conflict_copy(42) with no CGI 426 or 401 and
    // leaves the refreshed original at v2.
    clock.store(START_TIME + 60, Ordering::SeqCst);
    let repeat = core.edit_favorite_note("one", NOTE_ID, text).await.unwrap();
    assert_eq!(
        (
            repeat.outcome,
            repeat.conflict_copy_id,
            repeat.service_code,
            repeat.profile_error
        ),
        (
            FavoriteNoteChangeOutcome::ConflictCopy,
            Some(42),
            None,
            None
        )
    );
    assert_eq!(server.edits().len(), 1);
    assert_eq!(server.adds().len(), 1);
    assert_eq!(stored(&core).content, stored_note(2, OTHER_DEVICE, ""));
    assert_eq!(record::count(&core.store, "one").unwrap(), 1);

    // Once the pending row is gone too (and copy 42 is absent), both sync
    // maintenance and resume clear the record so editing proceeds normally.
    let options = core.write_options("one", "test").unwrap();
    assert!(wechat_profile::apply_favorite_unsent_removed(
        &location,
        &keys,
        stored_record.local_id,
        &options,
    )
    .unwrap());
    core.finish_favorite_conflict_sync("one").unwrap();
    assert_eq!(record::count(&core.store, "one").unwrap(), 0);

    // Re-seed the same orphaned confirmed record and verify resume clears it
    // and edits v2 -> v3 normally.
    let now = START_TIME + 60;
    record::put(
        &core.store,
        "one",
        NOTE_ID,
        &body_md5(text),
        &stored_record,
        now,
    )
    .unwrap();
    let after_delete = core.edit_favorite_note("one", NOTE_ID, text).await.unwrap();
    assert_eq!(
        (after_delete.outcome, after_delete.conflict_copy_id),
        (FavoriteNoteChangeOutcome::Applied, None)
    );
    assert_eq!(server.edits().len(), 2);
    assert_eq!(parse_favorite_note(&server.edits()[1]).unwrap().version, 3);
    assert_eq!(record::count(&core.store, "one").unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refused_conflict_copy_with_server_id_confirms_record_and_reports_conflict_copy() {
    let (_temporary, core, server, clock) = fixture_with_clock(
        18,
        stored_note(1, OTHER_DEVICE, ""),
        vec![conflict_answer()],
    )
    .await;
    // Non-zero ret with a non-zero server ID (e.g. duplicate ClientId returning
    // the existing copy) means the copy exists on WeChat.
    server
        .add_answers
        .lock()
        .unwrap()
        .push_back(AddAnswer::Refused(-100, 91));
    let text = "duplicate client id copy";
    let first = core.edit_favorite_note("one", NOTE_ID, text).await.unwrap();
    assert_eq!(
        first,
        FavoriteNoteChange {
            id: NOTE_ID,
            outcome: FavoriteNoteChangeOutcome::ConflictCopy,
            conflict_copy_id: Some(91),
            service_code: None,
            profile_error: None,
        }
    );
    // Record stays confirmed with copy_id = 91 and a 1-hour expiry.
    let entry = record::get(&core.store, "one", NOTE_ID, &body_md5(text), START_TIME)
        .unwrap()
        .unwrap();
    assert_eq!(entry.copy_id, Some(91));
    assert_eq!(entry.expires_at, START_TIME + HOUR);
    assert!(core
        .profile_reader("one")
        .unwrap()
        .favorite_item(91)
        .unwrap()
        .is_some());

    // Repeating within 1 hour returns conflict_copy(91) without sending 426 or 401.
    clock.store(START_TIME + 300, Ordering::SeqCst);
    let repeat = core.edit_favorite_note("one", NOTE_ID, text).await.unwrap();
    assert_eq!(
        (repeat.outcome, repeat.conflict_copy_id, repeat.service_code),
        (FavoriteNoteChangeOutcome::ConflictCopy, Some(91), None)
    );
    assert_eq!(server.edits().len(), 1);
    assert_eq!(server.adds().len(), 1);
    assert_eq!(stored(&core).content, stored_note(2, OTHER_DEVICE, ""));

    // Swept at 1 hour after confirmation.
    clock.store(START_TIME + HOUR, Ordering::SeqCst);
    let fence = core.session_fence("one").unwrap();
    core.sync_favorites("one", fence, FavoriteSyncScene::Notified)
        .await
        .unwrap();
    assert_eq!(record::count(&core.store, "one").unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bad_parsed_records_do_not_break_sync_or_edits() {
    let (_temporary, core, _server, _clock) =
        fixture_with_clock(18, stored_note(1, OTHER_DEVICE, ""), vec![]).await;
    let text = "edit succeeds despite bad record";
    let bad_copy_id_key = record::key(NOTE_ID, &body_md5(text)).unwrap();
    let bad_copy_id = FavoriteNoteConflictRecord {
        local_id: 1,
        client_id: "11800000000".into(),
        source_id: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
        copy_id: Some(0),
        created_at: START_TIME,
        expires_at: START_TIME + HOUR,
    };
    let bad_source_key = record::key(NOTE_ID, &"99".repeat(16)).unwrap();
    let bad_source = FavoriteNoteConflictRecord {
        local_id: 2,
        client_id: "21800000000".into(),
        source_id: String::new(),
        copy_id: None,
        created_at: START_TIME,
        expires_at: START_TIME + DAY,
    };
    core.store
        .put_runtime(
            "one",
            &bad_copy_id_key,
            &serde_json::to_vec(&bad_copy_id).unwrap(),
        )
        .unwrap();
    core.store
        .put_runtime(
            "one",
            &bad_source_key,
            &serde_json::to_vec(&bad_source).unwrap(),
        )
        .unwrap();
    assert_eq!(record::count(&core.store, "one").unwrap(), 2);

    // Favorites sync must succeed and delete both parsed-but-invalid records.
    let fence = core.session_fence("one").unwrap();
    core.sync_favorites("one", fence, FavoriteSyncScene::Notified)
        .await
        .unwrap();
    assert_eq!(record::count(&core.store, "one").unwrap(), 0);

    // Re-insert the copyId=0 record right under the edit's key: editing must
    // ignore and remove it rather than failing with InvalidQuery.
    core.store
        .put_runtime(
            "one",
            &bad_copy_id_key,
            &serde_json::to_vec(&bad_copy_id).unwrap(),
        )
        .unwrap();
    let change = core.edit_favorite_note("one", NOTE_ID, text).await.unwrap();
    assert_eq!(change.outcome, FavoriteNoteChangeOutcome::Applied);
    assert_eq!(record::count(&core.store, "one").unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finish_favorite_conflict_sync_scans_runtime_prefix_once() {
    let (_temporary, core, _server, _clock) = fixture_with_clock(
        18,
        stored_note(1, OTHER_DEVICE, ""),
        vec![conflict_answer()],
    )
    .await;

    // Empty account: a single prefix scan statement and zero write transactions.
    let before = core.store.counts();
    core.finish_favorite_conflict_sync("one").unwrap();
    let empty_work = core.store.counts().since(&before);
    assert_eq!(empty_work.write_transaction_count(), 0);
    assert_eq!(
        empty_work.statement_count(),
        1,
        "expected a single runtime_prefix scan when empty: {}",
        empty_work.describe()
    );

    // With one live confirmed copy: still only one runtime_prefix scan beyond
    // opening the profile reader, and zero write transactions.
    let change = core
        .edit_favorite_note("one", NOTE_ID, "single scan")
        .await
        .unwrap();
    assert_eq!(change.outcome, FavoriteNoteChangeOutcome::ConflictCopy);
    let before_reader = core.store.counts();
    let _reader = core.profile_reader("one").unwrap();
    let reader_statements = core.store.counts().since(&before_reader).statement_count();

    let before_sync = core.store.counts();
    core.finish_favorite_conflict_sync("one").unwrap();
    let sync_work = core.store.counts().since(&before_sync);
    assert_eq!(sync_work.write_transaction_count(), 0);
    assert_eq!(
        sync_work.statement_count(),
        reader_statements + 1,
        "expected a single runtime_prefix scan with live record: {}",
        sync_work.describe()
    );
}

/// When the copy can't be saved at all (here the dedup record's write fails,
/// after its pending row was stored), the edit fails with
/// `favorite_note_conflict_unsaved`, sends no 401, leaves no record and leaves
/// the original note untouched.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conflict_copy_that_cannot_be_saved_reports_conflict_unsaved() {
    let (temporary, core, server) = fixture(
        18,
        stored_note(1, OTHER_DEVICE, ""),
        vec![conflict_answer()],
    )
    .await;
    let before = stored(&core);
    // Refuse every write of a conflict-copy dedup note in the sidecar.
    let db = rusqlite::Connection::open(
        temporary
            .path()
            .join("data/accounts/one/agent/control.sqlite"),
    )
    .unwrap();
    db.execute_batch(
        "CREATE TRIGGER refuse_conflict_note BEFORE INSERT ON runtime \
         WHEN NEW.key LIKE 'favorite-note-conflict:%' \
         BEGIN SELECT RAISE(ABORT, 'synthetic sidecar refusal'); END;",
    )
    .unwrap();
    let error = core
        .edit_favorite_note("one", NOTE_ID, "conflicting draft")
        .await
        .unwrap_err();
    assert!(
        codes::FAVORITE_NOTE_CONFLICT_UNSAVED.is_in(&error),
        "{error:#}"
    );
    assert!(server.adds().is_empty());
    assert_eq!(record::count(&core.store, "one").unwrap(), 0);
    assert_eq!(stored(&core).content, before.content);
}
