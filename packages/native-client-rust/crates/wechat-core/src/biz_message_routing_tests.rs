use crate::sync_projection::encrypted_roundtrip::{add, state};
use crate::{CatalogQuery, Core};
use md5::{Digest, Md5};
use rusqlite::{params, Connection};
use std::sync::Arc;
use wechat_profile::MessageSessionProjection;
use wechat_protocol::wire::SyncCommand;
use wechat_store::Store;

fn fixture() -> (tempfile::TempDir, Arc<Core>) {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&directory.path().join("data")).unwrap());
    store.create_account("one").unwrap();
    let core = Core::new(store, None).unwrap();
    core.test_managed_profile("one", &state()).unwrap();
    core.store
        .put_runtime("one", "desired", b"connected")
        .unwrap();
    (directory, core)
}

fn open_message_db(core: &Core, relative: &str) -> Connection {
    let (location, _) = core.profile_location_keys("one").unwrap();
    let c = Connection::open(location.root().join("db_storage").join(relative)).unwrap();
    let password = &state().database_password;
    assert_eq!(
        unsafe { rusqlite::ffi::sqlite3_key(c.handle(), password.as_ptr().cast(), 32) },
        0
    );
    c.execute_batch(
        "PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;",
    )
    .unwrap();
    c
}

#[expect(clippy::disallowed_methods)]
fn older_compressed_frame(bytes: &[u8]) -> Vec<u8> {
    zstd::stream::encode_all(bytes, 3).unwrap()
}

fn insert_legacy_biz_row_in_message_0(
    core: &Core,
    peer: &str,
    server_id: i64,
    time: i64,
    sort_seq: i64,
    text: &str,
) -> wechat_profile::SourceMessageId {
    let table = format!("Msg_{:x}", Md5::digest(peer.as_bytes()));
    let c = open_message_db(core, "message/message_0.db");
    let ddl = format!(
        "CREATE TABLE IF NOT EXISTS \"{table}\"(local_id INTEGER PRIMARY KEY AUTOINCREMENT,\
         server_id INTEGER,local_type INTEGER,sort_seq INTEGER,real_sender_id INTEGER,\
         create_time INTEGER,status INTEGER,upload_status INTEGER,download_status INTEGER,\
         server_seq INTEGER,origin_source INTEGER,source TEXT,message_content TEXT,\
         compress_content TEXT,packed_info_data BLOB,WCDB_CT_message_content INTEGER DEFAULT NULL,\
         WCDB_CT_source INTEGER DEFAULT NULL)"
    );
    c.execute_batch(&ddl).unwrap();
    c.execute(
        "INSERT OR IGNORE INTO Name2Id(user_name) VALUES(?1)",
        [peer],
    )
    .unwrap();
    let sender_id: i64 = c
        .query_row(
            "SELECT rowid FROM Name2Id WHERE user_name=?1",
            [peer],
            |r| r.get(0),
        )
        .unwrap();
    let compressed_source = older_compressed_frame(b"<msgsource/>");
    let compressed_content = older_compressed_frame(text.as_bytes());
    c.execute(
        &format!(
            "INSERT INTO \"{table}\"(server_id,local_type,sort_seq,real_sender_id,create_time,\
             status,upload_status,download_status,server_seq,origin_source,source,message_content,\
             compress_content,packed_info_data,WCDB_CT_message_content,WCDB_CT_source) \
             VALUES(?1,1,?2,?3,?4,3,0,0,10,2,?5,?6,'',x'5800',4,4)"
        ),
        params![
            server_id,
            sort_seq,
            sender_id,
            time,
            compressed_source,
            compressed_content
        ],
    )
    .unwrap();
    let local_id = c.last_insert_rowid().to_string();
    let source = wechat_profile::SourceMessageId {
        database: "message/message_0.db".into(),
        table,
        local_id,
    };
    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "legacy-session").unwrap();
    wechat_profile::apply_message_session_projection(
        &location,
        &keys,
        &MessageSessionProjection {
            source: source.clone(),
            peer: peer.into(),
            summary: text.into(),
            outgoing: false,
            unread: true,
            sender: Some(peer.into()),
            sender_display: None,
            created_by_this_intent: true,
        },
        &options,
    )
    .unwrap();
    source
}

fn revoke_command(peer: &str, target_sid: u64, revoke_sid: u64, time: u32) -> SyncCommand {
    let xml = format!(
        "<sysmsg type=\"revokemsg\"><revokemsg><session>{peer}</session>\
         <newmsgid>{target_sid}</newmsgid><replacemsg><![CDATA[Recalled]]></replacemsg>\
         </revokemsg></sysmsg>"
    );
    add(
        10002,
        peer,
        "synthetic_self",
        xml.as_bytes(),
        revoke_sid,
        time,
    )
}

#[test]
fn sync_to_older_profile_initializes_biz_message_db_and_routes_official_account() {
    let (_dir, core) = fixture();
    let (location, mut keys) = core.profile_location_keys("one").unwrap();
    let biz_path = location.root().join("db_storage/message/biz_message_0.db");
    assert!(biz_path.exists());

    // Simulate a profile created before biz_message_0.db existed.
    std::fs::remove_file(&biz_path).unwrap();
    keys.databases.remove(wechat_profile::BIZ_MESSAGE_DATABASE);
    let keys_path = core
        .store
        .root
        .join("accounts/one/agent/legacy-keys-without-biz.json");
    keys.write_new(&keys_path).unwrap();
    core.store.set_keys_file("one", &keys_path).unwrap();

    // Ordinary peer does not initialize biz_message_0.db and stays in message_0.db.
    let ordinary_cmd = add(
        1,
        "wxid_friend",
        "synthetic_self",
        b"Hello friend",
        1001,
        1_700_000_100,
    );
    core.apply_sync_command("one", &ordinary_cmd, "r-ordinary", "live")
        .unwrap();
    assert!(!biz_path.exists());
    let ordinary_page = core.messages("one", "wxid_friend", Some(10), None).unwrap();
    let ordinary_src =
        crate::source_message_id(ordinary_page["items"][0]["id"].as_str().unwrap()).unwrap();
    assert_eq!(ordinary_src.database, "message/message_0.db");

    // Official-account peer initializes biz_message_0.db, updates keys, and writes there.
    let oa_cmd = add(
        1,
        "gh_synthetic0000",
        "synthetic_self",
        b"Official push",
        1002,
        1_700_000_200,
    );
    core.apply_sync_command("one", &oa_cmd, "r-oa", "live")
        .unwrap();
    assert!(biz_path.exists());
    let (_, updated_keys) = core.profile_location_keys("one").unwrap();
    assert!(updated_keys
        .databases
        .contains_key(wechat_profile::BIZ_MESSAGE_DATABASE));
    let oa_page = core
        .messages("one", "gh_synthetic0000", Some(10), None)
        .unwrap();
    assert_eq!(oa_page["items"].as_array().unwrap().len(), 1);
    let oa_src = crate::source_message_id(oa_page["items"][0]["id"].as_str().unwrap()).unwrap();
    assert_eq!(oa_src.database, "message/biz_message_0.db");
}

#[test]
fn split_chat_pages_searches_recalls_and_repairs_across_both_databases() {
    let (_dir, core) = fixture();
    let peer = "gh_split_e2e";
    let t0 = 1_700_010_000i64;

    // 1. Pre-fix message already stored in message_0.db with pre-4.15.0 compressed frames.
    let legacy = insert_legacy_biz_row_in_message_0(
        &core,
        peer,
        2001,
        t0,
        t0 * 1000,
        "shared-needle from legacy shard",
    );
    assert_eq!(legacy.database, "message/message_0.db");

    // 2. Replay of the legacy message must not duplicate into biz_message_0.db.
    let replay_cmd = add(
        1,
        peer,
        "synthetic_self",
        b"shared-needle from legacy shard",
        2001,
        t0 as u32,
    );
    core.apply_sync_command("one", &replay_cmd, "r-replay", "live")
        .unwrap();

    // 3. New message arrives after the fix and routes into biz_message_0.db.
    let new_cmd = add(
        1,
        peer,
        "synthetic_self",
        b"shared-needle from biz shard",
        2002,
        (t0 + 10) as u32,
    );
    core.apply_sync_command("one", &new_cmd, "r-new", "live")
        .unwrap();

    // 4. Paging through catalog_page with limit=1 returns both rows in order, zero duplicates.
    let mut cursor = None;
    let mut paged = Vec::new();
    loop {
        let page = core
            .catalog_page(
                "one",
                "messages",
                Some(peer),
                &CatalogQuery {
                    limit: Some(1),
                    cursor: cursor.clone(),
                    ..Default::default()
                },
            )
            .unwrap();
        for item in page["items"].as_array().unwrap() {
            let src = crate::source_message_id(item["id"].as_str().unwrap()).unwrap();
            paged.push((
                item["serverId"].as_str().unwrap().to_owned(),
                src.database,
                item["body"].as_str().unwrap().to_owned(),
            ));
        }
        cursor = page["nextCursor"].as_str().map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(
        paged,
        vec![
            (
                "2002".into(),
                "message/biz_message_0.db".into(),
                "shared-needle from biz shard".into()
            ),
            (
                "2001".into(),
                "message/message_0.db".into(),
                "shared-needle from legacy shard".into()
            ),
        ]
    );

    // 5. Search hits both shards cleanly and in order.
    let both = core
        .catalog_page(
            "one",
            "messages",
            Some(peer),
            &CatalogQuery {
                search: Some("shared-needle".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let found_ids: Vec<&str> = both["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["serverId"].as_str().unwrap())
        .collect();
    assert_eq!(found_ids, vec!["2002", "2001"]);

    // 6. Threads unread count includes both the legacy and new rows.
    let threads = core
        .catalog_page("one", "threads", None, &CatalogQuery::default())
        .unwrap();
    let thread = threads["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"].as_str() == Some(peer))
        .unwrap();
    assert_eq!(thread["unreadCount"].as_i64(), Some(2));

    // 7. 4.15.0 compressed-field repair fixes older frames in both databases.
    let table = format!("Msg_{:x}", Md5::digest(peer.as_bytes()));
    let biz_conn = open_message_db(&core, "message/biz_message_0.db");
    biz_conn
        .execute(
            &format!("UPDATE \"{table}\" SET source=?1,WCDB_CT_source=4 WHERE server_id=2002"),
            [older_compressed_frame(b"<msgsource/>")],
        )
        .unwrap();
    drop(biz_conn);

    let (location, keys) = core.profile_location_keys("one").unwrap();
    let options = core.write_options("one", "repair-split").unwrap();
    let mut from = None;
    let mut total_repaired = 0;
    loop {
        let pass =
            wechat_profile::apply_compressed_field_sizes(&location, &keys, from.as_ref(), &options)
                .unwrap();
        assert_eq!(pass.unreadable, 0);
        total_repaired += pass.repaired;
        from = pass.next;
        if from.is_none() {
            break;
        }
    }
    // 2 older fields on legacy row in message_0.db + 1 older source field in biz_message_0.db.
    assert_eq!(total_repaired, 3);

    // 8. Incoming recalls work on both the legacy message_0.db row and the new biz_message_0.db row.
    let revoke_legacy = revoke_command(peer, 2001, 3001, (t0 + 20) as u32);
    core.apply_sync_command("one", &revoke_legacy, "r-revoke-legacy", "live")
        .unwrap();
    let revoke_new = revoke_command(peer, 2002, 3002, (t0 + 25) as u32);
    core.apply_sync_command("one", &revoke_new, "r-revoke-new", "live")
        .unwrap();

    let after = core.messages("one", peer, Some(10), None).unwrap();
    let items = after["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert!(items
        .iter()
        .all(|item| item["type"].as_i64() == Some(10000) && item["recall"].is_object()));
}

#[test]
fn redelivered_business_message_present_in_both_shards_reconciles_without_holding() {
    let (_dir, core) = fixture();
    let peer = "gh_dup_redelivery";
    let t0 = 1_700_020_000i64;

    // Official-client copy in biz_message_0.db created via normal sync projection.
    let cmd = add(
        1,
        peer,
        "synthetic_self",
        b"duplicate-body",
        4001,
        t0 as u32,
    );
    core.apply_sync_command("one", &cmd, "r-biz-orig", "live")
        .unwrap();

    // Older-daemon duplicate copy of the exact same server_id in message_0.db.
    insert_legacy_biz_row_in_message_0(&core, peer, 4001, t0, t0 * 1000, "duplicate-body");

    // Server redelivery after upgrade must succeed without holding the batch.
    core.apply_sync_command("one", &cmd, "r-biz-redeliver", "live")
        .unwrap();
}
