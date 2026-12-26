//! Unit tests for `favorite_items_batch` and `favorite_storage_status`.
use super::*;
use crate::{
    apply_favorite_details, apply_favorite_item_page, apply_favorite_tag_page, initialize_profile,
    FavoriteDetail, FavoriteItemChange, FavoriteTagChange, ReadOptions, WriteOptions,
};

fn write_opts() -> WriteOptions {
    WriteOptions {
        exclusive_ownership_confirmed: true,
        allow_plaintext: false,
        durable_intent_id: "fav-batch-test".into(),
    }
}

#[test]
fn favorite_items_batch_and_storage_status_read_newest_first_with_tags_and_pending_counts() {
    let temp = tempfile::tempdir().unwrap();
    let (location, keys, _) = initialize_profile(temp.path(), &[11; 32]).unwrap();
    let open = || {
        ProfileReader::open(
            location.clone(),
            keys.clone(),
            ReadOptions {
                stopped_or_consistent_snapshot: true,
                ..Default::default()
            },
        )
        .unwrap()
    };

    // Before first sync, fav_sync_key is absent -> synced=false, pending=0.
    let before = open().favorite_storage_status().unwrap();
    assert!(!before.synced);
    assert_eq!(before.pending_details_count, 0);

    apply_favorite_tag_page(
        &location,
        &keys,
        &[
            FavoriteTagChange {
                id: 3,
                name: "Work".into(),
                deleted: false,
                seq: 1,
            },
            FavoriteTagChange {
                id: 4,
                name: "Receipts".into(),
                deleted: false,
                seq: 2,
            },
        ],
        b"t1",
        &write_opts(),
    )
    .unwrap();
    apply_favorite_item_page(
        &location,
        &keys,
        &[
            FavoriteItemChange {
                id: 1,
                item_type: 1,
                flag: 0,
                update_time: 100,
                update_seq: 1,
            },
            FavoriteItemChange {
                id: 2,
                item_type: 1,
                flag: 0,
                update_time: 200,
                update_seq: 2,
            },
            FavoriteItemChange {
                id: 3,
                item_type: 5,
                flag: 0,
                update_time: 200,
                update_seq: 3,
            },
        ],
        b"i1",
        &write_opts(),
    )
    .unwrap();
    apply_favorite_details(
        &location,
        &keys,
        &[FavoriteDetail {
            id: 2,
            flag: 0,
            update_time: 200,
            update_seq: 2,
            edit_count: 1,
            xml: "<favitem type=\"1\"><desc>two</desc>\
                  <tagidlist><tagid>3</tagid><tagid>4</tagid></tagidlist></favitem>"
                .into(),
        }],
        &write_opts(),
    )
    .unwrap();

    let r = open();
    let status = r.favorite_storage_status().unwrap();
    assert!(status.synced);
    // Items 1 and 3 are still NoDetail (sync_status=1), item 2 is Complete (sync_status=3).
    assert_eq!(status.pending_details_count, 2);

    // Batch 1 (limit 2): newest update_time=200, higher local_id (item 3) before item 2.
    let b1 = r.favorite_items_batch(None, None, None, 2).unwrap();
    assert_eq!(b1.len(), 2);
    assert_eq!((b1[0].id, b1[1].id), (3, 2));
    assert_eq!(b1[1].tag_ids, [3, 4]);

    // Batch 2 resumes strictly after last row of b1 -> returns item 1.
    let last = b1.last().unwrap();
    let b2 = r
        .favorite_items_batch(None, None, Some((last.update_time, last.local_id)), 2)
        .unwrap();
    assert_eq!(b2.len(), 1);
    assert_eq!(b2[0].id, 1);

    // Tag filter and type filter narrow the batch in SQL.
    let tagged = r.favorite_items_batch(None, Some(4), None, 10).unwrap();
    assert_eq!(tagged.iter().map(|i| i.id).collect::<Vec<_>>(), [2]);
    let links = r.favorite_items_batch(Some(5), None, None, 10).unwrap();
    assert_eq!(links.iter().map(|i| i.id).collect::<Vec<_>>(), [3]);
}
