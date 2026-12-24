use super::*;
use crate::engine::tests::login;
use wechat_protocol::favorites::{
    FavoriteCdnFile, FavoriteFastUploadCheck, FavoriteFastUploadResult, FavoriteFileDigest,
    FavoriteFileType, FavoriteTagBinding, FavoriteTagOperation, FavoriteTagRename,
};

fn rpc<T: serde::de::DeserializeOwned>(
    engine: &Engine,
    session: &Session,
    request: FavoritesRpc,
) -> T {
    serde_json::from_value(
        engine
            .request(Request::Favorites {
                session: session.clone(),
                request,
            })
            .unwrap(),
    )
    .unwrap()
}

#[test]
fn seeded_favorites_sync_tags_items_details_and_quota() {
    let scratch = wechat_platform::private_tempdir("simulator-favorites-seed-").unwrap();
    let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
    let session = login(&engine, "personal");

    // Empty account starts with zero usage and empty sync streams.
    let before: FavoritesInfo = rpc(&engine, &session, FavoritesRpc::Info);
    assert_eq!(before.used_bytes, 0);
    assert_eq!(before.total_bytes, DEFAULT_TOTAL_BYTES);

    let seeded = engine
        .control(Control::SeedFavorites {
            account: "personal".into(),
            notify: true,
            include_media: false,
        })
        .unwrap();
    assert_eq!(seeded["itemIds"].as_array().unwrap().len(), 6);
    assert_eq!(seeded["tagIds"].as_array().unwrap().len(), 3);

    // Poll delivers a Favorites push notice once (after message notice is cleared).
    let first_poll: PollReply = serde_json::from_value(
        engine
            .request(Request::Poll {
                session: session.clone(),
                after: u64::MAX,
            })
            .unwrap(),
    )
    .unwrap();
    assert!(first_poll.favorites);
    let second_poll: PollReply = serde_json::from_value(
        engine
            .request(Request::Poll {
                session: session.clone(),
                after: u64::MAX,
            })
            .unwrap(),
    )
    .unwrap();
    assert!(!second_poll.favorites);

    let info: FavoritesInfo = rpc(&engine, &session, FavoritesRpc::Info);
    assert_eq!(info.used_bytes, SEEDED_USED_BYTES);

    let tags_page: FavoriteSyncPage = rpc(
        &engine,
        &session,
        FavoritesRpc::SyncPage {
            selector: FavoriteSyncSelector::Tags,
            key: vec![],
            scene: FavoriteSyncScene::Opened,
        },
    );
    assert_eq!(tags_page.tags.len(), 3);
    assert!(!tags_page.more);

    let items_page: FavoriteSyncPage = rpc(
        &engine,
        &session,
        FavoritesRpc::SyncPage {
            selector: FavoriteSyncSelector::Items,
            key: vec![],
            scene: FavoriteSyncScene::Opened,
        },
    );
    assert_eq!(items_page.items.len(), 6);
    let ids: Vec<u32> = items_page.items.iter().map(|i| i.id).collect();
    let batch: FavoriteBatch = rpc(&engine, &session, FavoritesRpc::BatchGet { ids });
    assert_eq!(batch.objects.len(), 6);
    assert!(batch.objects.iter().all(|o| o.xml.contains("<tagidlist>")));

    // Syncing again with the returned cursors yields empty pages.
    let empty_tags: FavoriteSyncPage = rpc(
        &engine,
        &session,
        FavoritesRpc::SyncPage {
            selector: FavoriteSyncSelector::Tags,
            key: tags_page.next_key,
            scene: FavoriteSyncScene::Opened,
        },
    );
    assert!(empty_tags.is_empty());
    let empty_items: FavoriteSyncPage = rpc(
        &engine,
        &session,
        FavoritesRpc::SyncPage {
            selector: FavoriteSyncSelector::Items,
            key: items_page.next_key,
            scene: FavoriteSyncScene::Opened,
        },
    );
    assert!(empty_items.is_empty());
}

#[test]
fn add_touch_tag_lifecycle_and_delete_roundtrip() {
    let scratch = wechat_platform::private_tempdir("simulator-favorites-ops-").unwrap();
    let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
    let session = login(&engine, "personal");

    // Upload + fast-upload check
    let digest = FavoriteFileDigest::of(b"<p>Hello note</p>").unwrap();
    let miss: Vec<FavoriteFastUploadResult> = rpc(
        &engine,
        &session,
        FavoritesRpc::CheckFastUpload {
            checks: vec![FavoriteFastUploadCheck {
                data_id: "d10".into(),
                digest: digest.clone(),
                source_type: 6,
                source_id: "src1".into(),
            }],
        },
    );
    assert!(!miss[0].found());

    let uploaded: FavoriteCdnFile = rpc(
        &engine,
        &session,
        FavoritesRpc::Upload {
            file_type: FavoriteFileType::Image,
            file_key: "0123456789abcdef0123456789abcdef".into(),
            aes_key_hex: "fedcba9876543210fedcba9876543210".into(),
            digest: digest.clone(),
        },
    );
    assert!(!uploaded.url.is_empty());

    let hit: Vec<FavoriteFastUploadResult> = rpc(
        &engine,
        &session,
        FavoritesRpc::CheckFastUpload {
            checks: vec![FavoriteFastUploadCheck {
                data_id: "d10".into(),
                digest: digest.clone(),
                source_type: 6,
                source_id: "src1".into(),
            }],
        },
    );
    assert!(hit[0].found());

    // Add item + idempotent repeat by client_id
    let req = FavoriteAddRequest {
        client_id: "local-1".into(),
        item_type: 1,
        source_type: 6,
        source_id: "src-text-1".into(),
        xml: "<favitem type=\"1\"><desc>Saved snippet</desc></favitem>".into(),
    };
    let added: FavoriteAddReply = rpc(
        &engine,
        &session,
        FavoritesRpc::Add {
            request: req.clone(),
        },
    );
    assert!(added.applied());
    let repeat: FavoriteAddReply = rpc(&engine, &session, FavoritesRpc::Add { request: req });
    assert_eq!(repeat.id, added.id);

    // Touch moves update_time
    let touched: FavoriteTouchReply = rpc(
        &engine,
        &session,
        FavoritesRpc::Touch {
            id: added.id,
            update_time: 1_700_000_999,
        },
    );
    assert_eq!(touched.ret, 0);
    assert_eq!(touched.update_time, 1_700_000_999);

    // Bind new tag, rename it, then unbind (auto-deletes orphan tag)
    let bound: FavoriteChangeReply = rpc(
        &engine,
        &session,
        FavoritesRpc::BindTags {
            bindings: vec![FavoriteTagBinding {
                item: added.id,
                tag: 0,
                name: "Reading".into(),
                operation: FavoriteTagOperation::Bind,
            }],
        },
    );
    assert_eq!(bound.tags.len(), 1);
    let tag_id = bound.tags[0].id;
    let renamed: FavoriteChangeReply = rpc(
        &engine,
        &session,
        FavoritesRpc::RenameTags {
            renames: vec![FavoriteTagRename {
                id: tag_id,
                name: "Read Later".into(),
            }],
        },
    );
    assert_eq!(renamed.results[0].ret, Some(0));
    assert_eq!(renamed.tags[0].name, "Read Later");

    let batch: FavoriteBatch = rpc(
        &engine,
        &session,
        FavoritesRpc::BatchGet {
            ids: vec![added.id],
        },
    );
    assert!(batch.objects[0]
        .xml
        .contains(&format!("<tagidlist><tagid>{tag_id}</tagid></tagidlist>")));

    for starred in [true, false] {
        let reply: FavoriteChangeReply = rpc(
            &engine,
            &session,
            FavoritesRpc::Star {
                id: added.id,
                starred,
            },
        );
        assert_eq!(reply.results[0].ret, Some(0));
        let after: FavoriteBatch = rpc(
            &engine,
            &session,
            FavoritesRpc::BatchGet {
                ids: vec![added.id],
            },
        );
        let expected = format!("<startype>{}</startype>", u8::from(starred));
        assert!(after.objects[0].xml.contains(&expected));
        assert!(after.objects[0].update_seq > batch.objects[0].update_seq);
    }

    let deleted_tag: FavoriteChangeReply = rpc(
        &engine,
        &session,
        FavoritesRpc::DeleteTags { ids: vec![tag_id] },
    );
    assert_eq!(deleted_tag.results[0].ret, Some(0));

    let deleted: FavoriteChangeReply = rpc(
        &engine,
        &session,
        FavoritesRpc::Delete {
            ids: vec![added.id],
        },
    );
    assert_eq!(deleted.results[0].ret, Some(0));
}

#[test]
fn edit_note_updates_stored_xml_version_tags_and_enforces_conflicts() {
    let scratch = wechat_platform::private_tempdir("simulator-favorites-edit-").unwrap();
    let engine = Engine::open(&scratch.path().join("remote.sqlite")).unwrap();
    let session = login(&engine, "personal");

    engine
        .control(Control::SeedFavorites {
            account: "personal".into(),
            notify: false,
            include_media: false,
        })
        .unwrap();
    let items_page: FavoriteSyncPage = rpc(
        &engine,
        &session,
        FavoritesRpc::SyncPage {
            selector: FavoriteSyncSelector::Items,
            key: vec![],
            scene: FavoriteSyncScene::Opened,
        },
    );
    let note_summary = items_page
        .items
        .iter()
        .find(|item| item.kind == 18)
        .expect("seeded note item");
    let batch: FavoriteBatch = rpc(
        &engine,
        &session,
        FavoritesRpc::BatchGet {
            ids: vec![note_summary.id],
        },
    );
    let stored = parse_favorite_note(&batch.objects[0].xml).unwrap();
    assert!(
        stored.is_plain_text(),
        "seeded note must be plain-text editable: {stored:?}"
    );
    assert_eq!(stored.version, 1);
    assert_eq!(stored.tags, vec!["Travel"]);

    let updated_text = "Kyoto autumn checklist\n• Pack compact travel tripod";
    let html = wechat_protocol::favorites::favorite_note_html(updated_text);
    let digest = wechat_protocol::favorites::favorite_note_body_digest(html.as_bytes()).unwrap();
    let mut edit = stored
        .edit(
            updated_text,
            "c2ltX2VkaXRfZGV2aWNlXzE=",
            "11111111111111111111111111111111",
            "22222222222222222222222222222222",
        )
        .unwrap();
    edit.item.body = Some(FavoriteCdnFile {
        url: "simfav_10001_body".into(),
        key: "00112233445566778899aabbccddeeff".into(),
        digest,
    });
    let edit_xml = edit.xml().unwrap();

    let reply: FavoriteEditReply = rpc(
        &engine,
        &session,
        FavoritesRpc::Edit {
            id: note_summary.id,
            xml: edit_xml.clone(),
        },
    );
    assert!(reply.applied());
    assert!(reply.update_seq > note_summary.update_seq);
    assert_eq!(reply.device_id, "c2ltX2VkaXRfZGV2aWNlXzE=");
    let replied = parse_favorite_note(&reply.xml).unwrap();
    assert_eq!(replied.version, 2);
    assert_eq!(replied.tags, vec!["Travel"]);
    assert!(reply.xml.contains("Pack compact travel tripod"));

    // Subsequent sync page and batch_get reflect the edited note.
    let next_page: FavoriteSyncPage = rpc(
        &engine,
        &session,
        FavoritesRpc::SyncPage {
            selector: FavoriteSyncSelector::Items,
            key: items_page.next_key,
            scene: FavoriteSyncScene::Notified,
        },
    );
    assert_eq!(next_page.items.len(), 1);
    assert_eq!(next_page.items[0].id, note_summary.id);
    assert_eq!(next_page.items[0].update_seq, reply.update_seq);

    let after: FavoriteBatch = rpc(
        &engine,
        &session,
        FavoritesRpc::BatchGet {
            ids: vec![note_summary.id],
        },
    );
    assert!(after.objects[0].xml.contains("Pack compact travel tripod"));
    assert_eq!(after.objects[0].edit_count, 2);

    // Repeating an edit with a stale version (<version>2</version>) triggers -435 conflict.
    let conflict: FavoriteEditReply = rpc(
        &engine,
        &session,
        FavoritesRpc::Edit {
            id: note_summary.id,
            xml: edit_xml,
        },
    );
    assert_eq!(conflict.ret, EDIT_VERSION_CONFLICT);
    assert_eq!(conflict.device_id, "c2ltX2VkaXRfZGV2aWNlXzE=");
    assert_eq!(parse_favorite_note(&conflict.xml).unwrap().version, 2);

    // Editing a missing item returns -430.
    let missing: FavoriteEditReply = rpc(
        &engine,
        &session,
        FavoritesRpc::Edit {
            id: 99_999,
            xml: "<favitem type=\"18\"/>".into(),
        },
    );
    assert_eq!(missing.ret, -430);
}
