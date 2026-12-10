use super::*;
use crate::engine::tests::login;
use wechat_protocol::favorites::{FavoriteTagBinding, FavoriteTagOperation, FavoriteTagRename};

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
