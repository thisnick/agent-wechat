use super::*;
use crate::pagination::catalog_query_hash;
use md5::Digest;
use std::sync::Arc;

const PASSWORD: [u8; 32] = [42u8; 32];
const MSG_COLS: &str = "local_id,server_id,local_type,sort_seq,create_time,real_sender_id,\
                        message_content,source,WCDB_CT_message_content,WCDB_CT_source";

fn open_encrypted(path: &std::path::Path) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(path).unwrap();
    assert_eq!(
        unsafe { rusqlite::ffi::sqlite3_key(db.handle(), PASSWORD.as_ptr().cast(), 32) },
        0
    );
    db.execute_batch(
        "PRAGMA cipher_compatibility=4;PRAGMA cipher_page_size=4096;PRAGMA kdf_iter=256000;",
    )
    .unwrap();
    db
}

const CONVERSATION_LAYOUT_SQL: &str =
    include_str!("../../wechat-profile/src/layout/conversation.sql");

fn create_msg_table(db: &rusqlite::Connection, peer: &str) -> String {
    let table = format!("Msg_{:x}", md5::Md5::digest(peer.as_bytes()));
    db.execute_batch(&CONVERSATION_LAYOUT_SQL.replace("__MESSAGE_TABLE__", &table))
        .unwrap();
    table
}

fn setup_profile() -> (tempfile::TempDir, std::path::PathBuf, Arc<Core>) {
    let temp = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let profile = temp.path().join("profile");
    let (_, keys, _) = wechat_profile::initialize_profile(&profile, &PASSWORD).unwrap();
    let store = Arc::new(wechat_store::Store::open(&temp.path().join("data")).unwrap());
    store.attach("a", &profile, true).unwrap();
    let key_path = temp.path().join("keys.json");
    keys.write_new(&key_path).unwrap();
    store.set_keys_file("a", &key_path).unwrap();
    let core = Core::new(store, None).unwrap();
    core.create_account("b").unwrap();
    (temp, profile, core)
}

fn zstd_blob(text: &str) -> Vec<u8> {
    zstd::bulk::compress(text.as_bytes(), 3).unwrap()
}

fn query_hash_for(subject: Option<&str>, q: &CatalogQuery) -> String {
    catalog_query_hash("messages", subject, q, "friend").unwrap()
}

#[test]
fn large_profile_exceeding_32_mib_streams_recent_and_older_matches_without_capacity_failure() {
    let (_temp, profile, core) = setup_profile();
    let mut db = open_encrypted(&profile.join("db_storage/message/message_0.db"));
    let peers = ["peer_0", "peer_1", "peer_2", "peer_3", "peer_4"];
    let mut tables = Vec::new();
    for (idx, peer) in peers.iter().enumerate() {
        db.execute(
            "INSERT INTO Name2Id(rowid,user_name,is_session) VALUES(?1,?2,1)",
            rusqlite::params![(idx + 1) as i64, peer],
        )
        .unwrap();
        tables.push(create_msg_table(&db, peer));
    }

    // 9,000 messages × ~4,000 bytes decoded text ≈ 36 MB raw (~39 MiB serialized JSON),
    // exceeding the old 32 MiB serialized-JSON cap in `catalog_rows`.
    let total_rows = 9_000usize;
    let filler_tail = "payload-block-".repeat(280); // 3,920 bytes
    let filler_blob = zstd_blob(&format!("filler {filler_tail}"));
    let recent_hits = [8_999usize, 8_996, 8_992];
    let older_hits = [4_500usize, 5];

    let tx = db.transaction().unwrap();
    let mut local_ids = [0i64; 5];
    for seq in 1..=total_rows {
        let chat_idx = seq % peers.len();
        local_ids[chat_idx] += 1;
        let local_id = local_ids[chat_idx];
        let create_time = 1_700_000_000i64 + seq as i64;
        let sort_seq = create_time * 1000;
        let table = &tables[chat_idx];
        let (blob, compressed_flag) = if recent_hits.contains(&seq) {
            (
                zstd_blob(&format!("needle-recent seq={seq} {filler_tail}")),
                4i64,
            )
        } else if older_hits.contains(&seq) {
            (
                zstd_blob(&format!("needle-older seq={seq} {filler_tail}")),
                4i64,
            )
        } else {
            (filler_blob.clone(), 4i64)
        };
        tx.execute(
            &format!("INSERT INTO {table}({MSG_COLS}) VALUES(?1,?2,1,?3,?4,?5,?6,'',?7,0)"),
            rusqlite::params![
                local_id,
                seq as i64,
                sort_seq,
                create_time,
                (chat_idx + 1) as i64,
                blob,
                compressed_flag,
            ],
        )
        .unwrap();
    }
    tx.commit().unwrap();
    drop(db);

    // BEFORE: old full-catalog load fails with `pagination_capacity_exceeded` past 32 MiB.
    let reader = core.profile_reader_owned("a").unwrap();
    let old_err = core
        .catalog_rows("a", "messages", None, &reader, None)
        .unwrap_err();
    assert!(
        codes::PAGINATION_CAPACITY_EXCEEDED.is(&old_err),
        "expected old catalog_rows to hit 32 MiB cap, got: {old_err:?}"
    );
    drop(reader);

    // AFTER (recent query): finds 3 recent hits while scanning only O(matches) rows.
    let recent_q = CatalogQuery {
        limit: Some(3),
        search: Some("needle-recent".into()),
        ..Default::default()
    };
    let (recent_page, recent_stats) = core
        .search_messages_page_with_budget(
            "a",
            None,
            &recent_q,
            &query_hash_for(None, &recent_q),
            3,
            MAX_MESSAGE_SEARCH_SCAN_ROWS,
            MAX_MESSAGE_SEARCH_SCAN_BYTES,
        )
        .unwrap();
    let recent_ids: Vec<&str> = recent_page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["serverId"].as_str().unwrap())
        .collect();
    assert_eq!(recent_ids, vec!["8999", "8996", "8992"]);
    assert_eq!(recent_page["scanComplete"], false);
    assert!(recent_page["nextCursor"].is_string());
    assert!(
        recent_stats.scanned_rows <= 16,
        "expected O(matches) scanned rows, got {}",
        recent_stats.scanned_rows
    );
    assert_eq!(recent_stats.hydrated_rows, 3);
    assert!(!core.store.pagination_views_exist().unwrap());

    // AFTER (older query spanning the 32 MiB decoded-byte budget): pages cleanly to completion.
    let mut cursor = None;
    let mut older_found = Vec::new();
    let mut pages = 0usize;
    let mut total_scanned_rows = 0usize;
    let mut total_scanned_bytes = 0usize;
    let mut total_hydrated_rows = 0usize;
    loop {
        pages += 1;
        let q = CatalogQuery {
            limit: Some(10),
            cursor: cursor.clone(),
            search: Some("needle-older".into()),
            ..Default::default()
        };
        let (page, stats) = core
            .search_messages_page_with_budget(
                "a",
                None,
                &q,
                &query_hash_for(None, &q),
                10,
                MAX_MESSAGE_SEARCH_SCAN_ROWS,
                MAX_MESSAGE_SEARCH_SCAN_BYTES,
            )
            .unwrap();
        total_scanned_rows += stats.scanned_rows;
        total_scanned_bytes += stats.scanned_bytes;
        total_hydrated_rows += stats.hydrated_rows;
        for item in page["items"].as_array().unwrap() {
            older_found.push(item["serverId"].as_str().unwrap().to_owned());
        }
        if page["scanComplete"] == true {
            assert!(page["nextCursor"].is_null());
            break;
        }
        assert!(stats.budget_exhausted);
        cursor = Some(page["nextCursor"].as_str().unwrap().to_owned());
        assert!(pages < 5, "unexpected excessive pages");
    }
    assert_eq!(older_found, vec!["4500", "5"]);
    assert_eq!(pages, 2);
    assert_eq!(total_scanned_rows, total_rows);
    assert_eq!(total_hydrated_rows, 2);
    assert!(!core.store.pagination_views_exist().unwrap());

    eprintln!(
        "large_profile_measurement total_rows={total_rows} recent_scanned_rows={} \
         recent_scanned_bytes={} recent_hydrated={} older_pages={pages} \
         older_total_scanned_rows={total_scanned_rows} older_total_scanned_bytes={total_scanned_bytes} \
         older_total_hydrated={total_hydrated_rows}",
        recent_stats.scanned_rows, recent_stats.scanned_bytes, recent_stats.hydrated_rows
    );
}

#[test]
fn row_and_byte_budgets_cut_off_and_continue_without_duplicates_or_skips() {
    let (_temp, profile, core) = setup_profile();
    let mut db = open_encrypted(&profile.join("db_storage/message/message_0.db"));
    db.execute_batch(
        "INSERT INTO Name2Id(rowid,user_name,is_session) VALUES(1,'alice',1),(2,'bob',1);",
    )
    .unwrap();
    let t_alice = create_msg_table(&db, "alice");
    let t_bob = create_msg_table(&db, "bob");
    let pad = "x".repeat(550);
    // 50 rows newest-first (seq 50 down to 1); matches at positions 5 (seq 46),
    // 22 (seq 29), and 47 (seq 4).
    const MSG_COLS: &str = "local_id,server_id,local_type,sort_seq,create_time,real_sender_id,\
                        message_content,source,WCDB_CT_message_content,WCDB_CT_source";

    let tx = db.transaction().unwrap();
    let mut alice_id = 0i64;
    let mut bob_id = 0i64;
    for seq in 1..=50i64 {
        let is_alice = seq % 2 == 0;
        let (table, local, sender) = if is_alice {
            alice_id += 1;
            (&t_alice, alice_id, 1i64)
        } else {
            bob_id += 1;
            (&t_bob, bob_id, 2i64)
        };
        let body = if matches!(seq, 46 | 29 | 4) {
            format!("target-{seq:02} {pad}")
        } else {
            format!("noise-{seq:02} {pad}")
        };
        tx.execute(
            &format!("INSERT INTO {table}({MSG_COLS}) VALUES(?1,?2,1,?3,?4,?5,?6,'',0,0)"),
            rusqlite::params![local, seq, seq * 1000, 1000 + seq, sender, body],
        )
        .unwrap();
    }
    tx.commit().unwrap();
    drop(db);

    // 1. Row budget = 15: 4 pages (15, 15, 15 [0 matches!], 5).
    let mut cursor = None;
    let mut page_counts = Vec::new();
    let mut row_hits = Vec::new();
    let mut scanned_per_page = Vec::new();
    loop {
        let q = CatalogQuery {
            limit: Some(10),
            cursor: cursor.clone(),
            search: Some("target".into()),
            ..Default::default()
        };
        let (page, stats) = core
            .search_messages_page_with_budget(
                "a",
                None,
                &q,
                &query_hash_for(None, &q),
                10,
                15,
                1024 * 1024,
            )
            .unwrap();
        let items = page["items"].as_array().unwrap();
        page_counts.push(items.len());
        scanned_per_page.push(stats.scanned_rows);
        for item in items {
            row_hits.push(item["serverId"].as_str().unwrap().to_owned());
        }
        if page["scanComplete"] == true {
            assert!(page["nextCursor"].is_null());
            break;
        }
        cursor = Some(page["nextCursor"].as_str().unwrap().to_owned());
    }
    assert_eq!(row_hits, vec!["46", "29", "4"]);
    assert_eq!(page_counts, vec![1, 1, 0, 1]);
    assert_eq!(scanned_per_page, vec![15, 15, 15, 5]);

    // 2. Byte budget = 2,000 (~3-4 rows per window): seamless continuation.
    let mut cursor = None;
    let mut byte_hits = Vec::new();
    let mut byte_pages = 0usize;
    loop {
        byte_pages += 1;
        let q = CatalogQuery {
            limit: Some(10),
            cursor: cursor.clone(),
            search: Some("target".into()),
            ..Default::default()
        };
        let (page, stats) = core
            .search_messages_page_with_budget(
                "a",
                None,
                &q,
                &query_hash_for(None, &q),
                10,
                10_000,
                2_000,
            )
            .unwrap();
        assert!(stats.scanned_rows <= 4);
        for item in page["items"].as_array().unwrap() {
            byte_hits.push(item["serverId"].as_str().unwrap().to_owned());
        }
        if page["scanComplete"] == true {
            assert!(page["nextCursor"].is_null());
            break;
        }
        assert!(stats.budget_exhausted);
        cursor = Some(page["nextCursor"].as_str().unwrap().to_owned());
        assert!(byte_pages < 30);
    }
    assert_eq!(byte_hits, vec!["46", "29", "4"]);
    assert!(byte_pages >= 10);
}

#[test]
fn recalled_messages_never_match_original_text_and_preserve_replacement_metadata() {
    let (_temp, profile, core) = setup_profile();
    let db = open_encrypted(&profile.join("db_storage/message/message_0.db"));
    db.execute(
        "INSERT INTO Name2Id(rowid,user_name,is_session) VALUES(1,'alice',1)",
        [],
    )
    .unwrap();
    let table = create_msg_table(&db, "alice");
    // Row 1: sidecar-recalled message whose raw table still holds the original text.
    db.execute(
        &format!("INSERT INTO {table}({MSG_COLS}) VALUES(1,101,1,100000,100,1,'classified secret draft','',0,0)"),
        [],
    )
    .unwrap();
    // Row 2: official recall row (local_type = 10000) with replacement notice text.
    let official_xml = "<sysmsg type=\"revokemsg\"><revokemsg><session>alice</session>\
                        <newmsgid>102</newmsgid><content>Alice recalled a message</content>\
                        </revokemsg></sysmsg>";
    db.execute(
        &format!("INSERT INTO {table}({MSG_COLS}) VALUES(2,102,10000,200000,200,1,?1,'',0,0)"),
        [official_xml],
    )
    .unwrap();
    // Row 3: ordinary message that should still match.
    db.execute(
        &format!(
            "INSERT INTO {table}({MSG_COLS}) VALUES(3,103,1,300000,300,1,'public memo','',0,0)"
        ),
        [],
    )
    .unwrap();
    drop(db);

    core.store
        .record_recall("a", "alice", "101", None, Some(100), None, "live")
        .unwrap();

    // Original text of the sidecar-recalled message MUST NEVER match.
    for term in ["classified", "secret", "draft"] {
        let page = core
            .catalog_page(
                "a",
                "messages",
                None,
                &CatalogQuery {
                    search: Some(term.into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(
            page["items"].as_array().unwrap().is_empty(),
            "recalled original matched term {term:?}"
        );
        assert_eq!(page["scanComplete"], true);
    }

    // Searching "[Message recalled]" matches both recalled messages identically
    // to `normalize_recalled_batch`, preserving replacementText.
    let recalled_page = core
        .catalog_page(
            "a",
            "messages",
            None,
            &CatalogQuery {
                search: Some("Message recalled".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let items = recalled_page["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["serverId"], "102");
    assert_eq!(items[0]["body"], RECALLED_BODY);
    assert_eq!(
        items[0]["recall"]["replacementText"],
        "Alice recalled a message"
    );
    assert_eq!(items[1]["serverId"], "101");
    assert_eq!(items[1]["body"], RECALLED_BODY);
    assert!(items[1]["recall"].is_object());
    assert!(!recalled_page.to_string().contains("classified secret"));
}

#[test]
fn chinese_full_width_multi_term_entities_media_skip_and_official_account_pushes() {
    let (_temp, profile, core) = setup_profile();
    let db = open_encrypted(&profile.join("db_storage/message/message_0.db"));
    db.execute(
        "INSERT INTO Name2Id(rowid,user_name,is_session) VALUES(1,'alice',1)",
        [],
    )
    .unwrap();
    let t_alice = create_msg_table(&db, "alice");
    // Half-width text + Chinese.
    db.execute(
        &format!("INSERT INTO {t_alice}({MSG_COLS}) VALUES(1,1,1,1000,100,1,'请查收季度报告 PDF 123','',0,0)"),
        [],
    )
    .unwrap();
    // Full-width ASCII + ideographic space stored in message.
    db.execute(
        &format!("INSERT INTO {t_alice}({MSG_COLS}) VALUES(2,2,1,2000,101,1,'预算表　ＰＤＦ　４５６','',0,0)"),
        [],
    )
    .unwrap();
    // Type-49 link with XML entity `&amp;`.
    let link_xml = "<msg><appmsg><title>R&amp;D Roadmap</title><type>5</type>\
                    <url>https://example.com/rd</url></appmsg></msg>";
    db.execute(
        &format!("INSERT INTO {t_alice}({MSG_COLS}) VALUES(3,3,49,3000,102,1,?1,'',0,0)"),
        [link_xml],
    )
    .unwrap();
    // Media-only rows (image=3, voice=34, video=43, sticker=47).
    for (local, kind) in [(4i64, 3i64), (5, 34), (6, 43), (7, 47)] {
        db.execute(
            &format!(
                "INSERT INTO {t_alice}({MSG_COLS}) VALUES(?1,?1,?2,?3,?4,1,'<msg><media/></msg>','',0,0)"
            ),
            rusqlite::params![local, kind, local * 1000, 100 + local],
        )
        .unwrap();
    }
    drop(db);

    // Official Account multi-article push stored in `biz_message_0.db`.
    let biz = open_encrypted(&profile.join("db_storage/message/biz_message_0.db"));
    biz.execute(
        "INSERT INTO Name2Id(rowid,user_name,is_session) VALUES(1,'gh_daily_tech',1)",
        [],
    )
    .unwrap();
    let t_oa = create_msg_table(&biz, "gh_daily_tech");
    let oa_xml = r#"<msg><appmsg>
        <title>每周技术精选</title>
        <des>封面摘要</des>
        <type>5</type>
        <url>https://mp.weixin.qq.com/s?__biz=a&amp;mid=1&amp;idx=1&amp;sn=s1</url>
        <sourcedisplayname>Daily Tech</sourcedisplayname>
        <sourceusername>gh_daily_tech</sourceusername>
        <mmreader>
            <publisher><username>gh_daily_tech</username><nickname>Daily Tech</nickname></publisher>
            <category count="2">
                <item>
                    <title>每周技术精选</title>
                    <digest>封面摘要</digest>
                    <url>https://mp.weixin.qq.com/s?__biz=a&amp;mid=1&amp;idx=1&amp;sn=s1</url>
                </item>
                <item>
                    <title>Second Article Rust Guide</title>
                    <digest>深度解析流式搜索</digest>
                    <url>https://mp.weixin.qq.com/s?__biz=a&amp;mid=1&amp;idx=2&amp;sn=s2</url>
                </item>
            </category>
        </mmreader>
    </appmsg></msg>"#;
    biz.execute(
        &format!("INSERT INTO {t_oa}({MSG_COLS}) VALUES(1,9001,21474836529,9000,200,1,?1,'',4,0)"),
        [zstd_blob(oa_xml)],
    )
    .unwrap();
    drop(biz);

    let search_ids = |query: &str| -> Vec<String> {
        let page = core
            .catalog_page(
                "a",
                "messages",
                None,
                &CatalogQuery {
                    search: Some(query.into()),
                    ..Default::default()
                },
            )
            .unwrap();
        page["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["serverId"].as_str().unwrap().to_owned())
            .collect()
    };

    // Full-width query matches half-width body; half-width query matches full-width body.
    assert_eq!(search_ids("季度报告　ＰＤＦ　１２３"), vec!["1"]);
    assert_eq!(search_ids("预算表 pdf 456"), vec!["2"]);
    assert_eq!(search_ids("ＰＤＦ"), vec!["2", "1"]);
    // XML entity decoding (`R&amp;D` -> `R&D`).
    assert_eq!(search_ids("r&d roadmap"), vec!["3"]);
    // Official Account article push remains findable across all article items & Chinese digest.
    assert_eq!(search_ids("每周技术精选"), vec!["9001"]);
    assert_eq!(search_ids("Second Article 流式搜索"), vec!["9001"]);
    assert_eq!(search_ids("Daily Tech"), vec!["9001"]);
    assert_eq!(search_ids("Official Account"), vec!["9001"]);

    // Media-only rows (4 rows with timestamps 104..107) are not decoded when searching ordinary text.
    let miss_q = CatalogQuery {
        search: Some("nonexistent-word".into()),
        ..Default::default()
    };
    let (_, stats) = core
        .search_messages_page_with_budget(
            "a",
            Some("alice"),
            &miss_q,
            &query_hash_for(Some("alice"), &miss_q),
            10,
            100,
            1024 * 1024,
        )
        .unwrap();
    assert_eq!(stats.scanned_rows, 7);
    assert_eq!(stats.hydrated_rows, 0);
    // Only the 3 text/link rows decoded; the 4 media rows contributed 0 decoded bytes.
    let expected_decoded_bytes =
        "请查收季度报告 PDF 123".len() + "预算表　ＰＤＦ　４５６".len() + link_xml.len();
    assert_eq!(stats.scanned_bytes, expected_decoded_bytes);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn single_chat_sort_seq_order_thread_kind_filter_cursor_binding_and_parallel_read() {
    let (_temp, profile, core) = setup_profile();
    let db = open_encrypted(&profile.join("db_storage/message/message_0.db"));
    db.execute_batch(
        "INSERT INTO Name2Id(rowid,user_name,is_session) VALUES\
         (1,'alice',1),(2,'team@chatroom',1),(3,'filehelper',1);",
    )
    .unwrap();
    let t_alice = create_msg_table(&db, "alice");
    let t_team = create_msg_table(&db, "team@chatroom");
    let t_sys = create_msg_table(&db, "filehelper");
    // In alice's chat, sort_seq order (3000 -> 2000 -> 1000) differs from create_time.
    // Row 1 is a quote reply targeting row 2 (so parallel WAL read also exercises
    // `normalize_recalled_batch -> visit_messages_by_server_ids` without connection exhaustion).
    let quote_xml = "<msg><appmsg><type>57</type><title>needle first-by-sort</title>\
                     <refermsg><type>1</type><svrid>20</svrid><content>needle third-by-sort</content>\
                     </refermsg></appmsg></msg>";
    for (local, server, kind, sort, ts, text) in [
        (1i64, 10i64, 49i64, 3000i64, 100i64, quote_xml),
        (2, 20, 1, 1000, 300, "needle third-by-sort"),
        (3, 30, 1, 2000, 200, "needle second-by-sort"),
    ] {
        db.execute(
            &format!("INSERT INTO {t_alice}({MSG_COLS}) VALUES(?1,?2,?3,?4,?5,1,?6,'',0,0)"),
            rusqlite::params![local, server, kind, sort, ts, text],
        )
        .unwrap();
    }
    db.execute(
        &format!(
            "INSERT INTO {t_team}({MSG_COLS}) VALUES(1,40,1,4000,400,2,'needle in group','',0,0)"
        ),
        [],
    )
    .unwrap();
    db.execute(
        &format!("INSERT INTO {t_sys}({MSG_COLS}) VALUES(1,50,1,5000,500,3,'needle in filehelper','',0,0)"),
        [],
    )
    .unwrap();
    drop(db);

    // 1. Single-chat search uses sort_seq DESC across pages, including in parallel WAL read mode.
    let first = core
        .read("a", |view| {
            view.catalog_page(
                "a",
                "messages",
                Some("alice"),
                &CatalogQuery {
                    limit: Some(2),
                    search: Some("needle".into()),
                    ..Default::default()
                },
            )
        })
        .await
        .unwrap();
    assert_eq!(first["items"][0]["serverId"], "10");
    assert_eq!(first["items"][1]["serverId"], "30");
    assert_eq!(first["scanComplete"], false);
    let cursor = first["nextCursor"].as_str().unwrap().to_owned();

    let second = core
        .read("a", {
            let cursor = cursor.clone();
            move |view| {
                view.catalog_page(
                    "a",
                    "messages",
                    Some("alice"),
                    &CatalogQuery {
                        limit: Some(2),
                        cursor: Some(cursor),
                        search: Some("needle".into()),
                        ..Default::default()
                    },
                )
            }
        })
        .await
        .unwrap();
    assert_eq!(second["items"].as_array().unwrap().len(), 1);
    assert_eq!(second["items"][0]["serverId"], "20");
    assert_eq!(second["scanComplete"], true);
    assert!(second["nextCursor"].is_null());

    // 2. Account-wide `thread_kind` skips non-matching tables up front and uses `sort_seq DESC`.
    for (kind, expected_server, expected_scanned) in [
        ("group", "40", 1usize),
        ("system", "50", 1usize),
        ("direct", "10", 3usize),
    ] {
        let q = CatalogQuery {
            limit: Some(10),
            search: Some("needle".into()),
            thread_kind: Some(kind.into()),
            ..Default::default()
        };
        let (page, stats) = core
            .search_messages_page_with_budget(
                "a",
                None,
                &q,
                &query_hash_for(None, &q),
                10,
                100,
                1024 * 1024,
            )
            .unwrap();
        assert_eq!(stats.scanned_rows, expected_scanned, "kind={kind}");
        assert_eq!(page["items"][0]["serverId"], expected_server, "kind={kind}");
    }

    // 3. Sealed cursor rejects cross-scope, cross-query, cross-kind, cross-account, and tampered cursors.
    for (account, subject, search, kind) in [
        ("a", None, Some("needle"), None),
        ("a", Some("alice"), Some("other"), None),
        ("a", Some("alice"), Some("needle"), Some("group")),
        ("a", Some("alice"), None, None),
        ("b", Some("alice"), Some("needle"), None),
    ] {
        let err = core
            .catalog_page(
                account,
                "messages",
                subject,
                &CatalogQuery {
                    cursor: Some(cursor.clone()),
                    search: search.map(str::to_owned),
                    thread_kind: kind.map(str::to_owned),
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert!(
            codes::INVALID_CURSOR.is(&err),
            "expected invalid_cursor for ({account}, {subject:?}, {search:?}, {kind:?}), got {err:?}"
        );
    }
    assert!(!core.store.pagination_views_exist().unwrap());
}

#[test]
fn rich_xml_prefilter_preserves_double_escaped_entities_split_cdata_comments_and_synthetic_punct() {
    let (_temp, profile, core) = setup_profile();
    let db = open_encrypted(&profile.join("db_storage/message/message_0.db"));
    db.execute(
        "INSERT INTO Name2Id(rowid,user_name,is_session) VALUES(1,'alice',1)",
        [],
    )
    .unwrap();
    let table = create_msg_table(&db, "alice");
    let app_type = (19i64 << 32) | 49;
    let record_xml = concat!(
        "<msg><appmsg><title>Forwarded</title><type>19</type><recorditem>",
        "&lt;recordinfo&gt;&lt;datalist&gt;&lt;dataitem datatype=&quot;1&quot;&gt;",
        "&lt;sourcename&gt;Alice&lt;/sourcename&gt;",
        "&lt;datadesc&gt;&amp;#x4e2d;国计划&lt;/datadesc&gt;",
        "&lt;/dataitem&gt;&lt;/datalist&gt;&lt;/recordinfo&gt;",
        "</recorditem></appmsg></msg>"
    );
    let split_cdata_xml = concat!(
        "<msg><appmsg><title><![CDATA[alpha]]]]><![CDATA[>beta]]>",
        "<!--note-->gamma</title><type>5</type><url>https://example.invalid/a</url></appmsg></msg>"
    );
    let long_title = "q".repeat(600);
    let truncated_xml = format!(
        "<msg><appmsg><title>{long_title}</title><type>33</type>\
         <sourcedisplayname>Shop</sourcedisplayname>\
         <weappinfo><appid>wx123456</appid></weappinfo></appmsg></msg>"
    );
    for (local, local_type, xml) in [
        (1i64, app_type, record_xml),
        (2, (5i64 << 32) | 49, split_cdata_xml),
        (3, (33i64 << 32) | 49, truncated_xml.as_str()),
    ] {
        db.execute(
            &format!("INSERT INTO {table}({MSG_COLS}) VALUES(?1,?2,?3,?4,?5,1,?6,'',0,0)"),
            rusqlite::params![local, local * 10, local_type, local * 100, local * 100, xml],
        )
        .unwrap();
    }
    drop(db);

    for (query, expected_server) in [
        ("中国计划", "10"),
        ("Alice:", "10"),
        ("alpha]]>beta", "20"),
        ("betagamma", "20"),
        ("…", "30"),
    ] {
        let page = core
            .catalog_page(
                "a",
                "messages",
                None,
                &CatalogQuery {
                    search: Some(query.into()),
                    ..Default::default()
                },
            )
            .unwrap();
        let servers: Vec<&str> = page["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["serverId"].as_str().unwrap())
            .collect();
        assert!(
            servers.contains(&expected_server),
            "query={query:?} expected server {expected_server}, got {servers:?}"
        );
    }
}

#[test]
fn recalled_word_query_skips_unrecalled_media_and_exact_batch_end_sets_scan_complete() {
    let (_temp, profile, core) = setup_profile();
    let db = open_encrypted(&profile.join("db_storage/message/message_0.db"));
    db.execute(
        "INSERT INTO Name2Id(rowid,user_name,is_session) \
         VALUES(1,'alice',1),(2,'team@chatroom',1),(3,'bob',1)",
        [],
    )
    .unwrap();
    let alice = create_msg_table(&db, "alice");
    let group = create_msg_table(&db, "team@chatroom");
    let bob = create_msg_table(&db, "bob");
    for local in 1..=40i64 {
        db.execute(
            &format!("INSERT INTO {alice}({MSG_COLS}) VALUES(?1,?2,3,?3,?4,1,?5,'',0,0)"),
            rusqlite::params![local, local, local * 100, local * 100, "<msg><img/></msg>"],
        )
        .unwrap();
    }
    // Row 41: plain text containing "message", plus row 42: media recalled via sidecar marker.
    db.execute(
        &format!(
            "INSERT INTO {alice}({MSG_COLS}) VALUES(41,41,1,4100,4100,1,'plain message','',0,0)"
        ),
        [],
    )
    .unwrap();
    db.execute(
        &format!(
            "INSERT INTO {alice}({MSG_COLS}) VALUES(42,42,3,4200,4200,1,'<msg><img/></msg>','',0,0)"
        ),
        [],
    )
    .unwrap();
    db.execute(
        &format!(
            "INSERT INTO {group}({MSG_COLS}) VALUES(1,100,1,5000,5000,1,'alice:\nhello team','',0,0)"
        ),
        [],
    )
    .unwrap();
    for local in 1..=5i64 {
        db.execute(
            &format!("INSERT INTO {bob}({MSG_COLS}) VALUES(?1,?2,1,?3,?4,3,'noise','',0,0)"),
            rusqlite::params![local, 200 + local, local * 100, local * 100],
        )
        .unwrap();
    }
    db.execute(
        &format!("INSERT INTO {bob}({MSG_COLS}) VALUES(6,206,1,600,600,3,'only bob hit','',0,0)"),
        [],
    )
    .unwrap();
    drop(db);

    core.store
        .record_recall("a", "alice", "42", None, None, Some(4201), "sync")
        .unwrap();

    // Searching "message" (substring of "[message recalled]") must skip the 40 unrecalled image rows.
    let q = CatalogQuery {
        limit: Some(10),
        search: Some("message".into()),
        ..Default::default()
    };
    let (page, stats) = core
        .search_messages_page_with_budget(
            "a",
            None,
            &q,
            &query_hash_for(None, &q),
            10,
            200,
            1024 * 1024,
        )
        .unwrap();
    let servers: Vec<&str> = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["serverId"].as_str().unwrap())
        .collect();
    assert_eq!(servers, vec!["42", "41"]);
    assert_eq!(stats.hydrated_rows, 2);
    assert_eq!(page["scanComplete"], true);
    assert!(page["nextCursor"].is_null());

    // Account-wide kind=group without search streams matching group messages instead of returning [].
    let group_only = core
        .catalog_page(
            "a",
            "messages",
            None,
            &CatalogQuery {
                thread_kind: Some("group".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(group_only["items"].as_array().unwrap().len(), 1);
    assert_eq!(group_only["items"][0]["serverId"], "100");
    assert_eq!(group_only["scanComplete"], true);

    // Exact match filling limit=1 when all older rows in the batch were rejected sets scanComplete=true.
    let exact = core
        .catalog_page(
            "a",
            "messages",
            Some("bob"),
            &CatalogQuery {
                limit: Some(1),
                search: Some("only bob hit".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(exact["items"].as_array().unwrap().len(), 1);
    assert_eq!(exact["items"][0]["serverId"], "206");
    assert_eq!(exact["scanComplete"], true);
    assert!(exact["nextCursor"].is_null());
}

#[test]
#[ignore = "large-profile timing measurement; run explicitly with -- --ignored --nocapture"]
fn bench_single_chat_300k_rows_production_layout() {
    let (_temp, profile, core) = setup_profile();
    let mut db = open_encrypted(&profile.join("db_storage/message/message_0.db"));
    db.execute(
        "INSERT INTO Name2Id(rowid,user_name,is_session) VALUES(1,'big_chat',1)",
        [],
    )
    .unwrap();
    let table = create_msg_table(&db, "big_chat");
    let total = 300_000i64;
    let filler = zstd_blob("Routine daily chat update about schedules and logistics.");
    let recent_hit = zstd_blob("recent_beacon_alpha confirmed for Tuesday morning");
    let old_hit = zstd_blob("ancient_beacon_omega archived from two years ago");

    let tx = db.transaction().unwrap();
    {
        let mut stmt = tx
            .prepare(&format!(
                "INSERT INTO {table}({MSG_COLS}) VALUES(?1,?1,1,?2,?3,1,?4,'',4,0)"
            ))
            .unwrap();
        for seq in 1..=total {
            let create_time = 1_650_000_000 + seq;
            let sort_seq = create_time * 1000;
            let blob = if seq == total - 15 {
                &recent_hit
            } else if seq == 250_000 {
                &old_hit
            } else {
                &filler
            };
            stmt.execute(rusqlite::params![seq, sort_seq, create_time, blob])
                .unwrap();
        }
    }
    tx.commit().unwrap();
    drop(db);

    // Baseline comparison against main's `message_references(chat, 100_000)` cap.
    let reader = core.profile_reader_owned("a").unwrap();
    let baseline_start = std::time::Instant::now();
    let baseline_err = reader.message_references(Some("big_chat"), 100_000);
    let baseline_ms = baseline_start.elapsed().as_secs_f64() * 1000.0;
    assert!(baseline_err.is_err());
    eprintln!(
        "msg_bench_single_300k main_message_references_ms={baseline_ms:.2} err={:?}",
        baseline_err.unwrap_err()
    );
    drop(reader);

    let run_workload = |label: &str, query: &str, expect_hit_on_page: Option<usize>| {
        let q = CatalogQuery {
            limit: Some(20),
            search: Some(query.into()),
            ..Default::default()
        };
        let mut samples_ms = Vec::with_capacity(3);
        let mut last_pages = 0usize;
        let mut last_rows = 0usize;
        let mut last_hits = 0usize;
        for _ in 0..3 {
            let started = std::time::Instant::now();
            let mut cursor: Option<String> = None;
            let mut pages = 0usize;
            let mut rows = 0usize;
            let mut hits = 0usize;
            let max_pages = expect_hit_on_page.unwrap_or(1);
            loop {
                pages += 1;
                let mut page_q = q.clone();
                page_q.cursor = cursor.clone();
                let (page, stats) = core
                    .search_messages_page_with_budget(
                        "a",
                        Some("big_chat"),
                        &page_q,
                        &query_hash_for(Some("big_chat"), &page_q),
                        20,
                        MAX_MESSAGE_SEARCH_SCAN_ROWS,
                        MAX_MESSAGE_SEARCH_SCAN_BYTES,
                    )
                    .unwrap();
                rows += stats.scanned_rows;
                hits += page["items"].as_array().unwrap().len();
                cursor = page["nextCursor"].as_str().map(str::to_owned);
                if hits > 0 || cursor.is_none() || pages >= max_pages {
                    break;
                }
            }
            samples_ms.push(started.elapsed().as_secs_f64() * 1000.0);
            last_pages = pages;
            last_rows = rows;
            last_hits = hits;
        }
        samples_ms.sort_by(|a, b| a.total_cmp(b));
        eprintln!(
            "msg_bench_single_300k workload={label} median_ms={:.2} min_ms={:.2} max_ms={:.2} \
             pages={last_pages} scanned_rows={last_rows} hits={last_hits}",
            samples_ms[1], samples_ms[0], samples_ms[2]
        );
    };

    run_workload("recent_hit_1_of_20", "recent_beacon_alpha", Some(1));
    run_workload("old_hit_50k_back", "ancient_beacon_omega", Some(5));
    run_workload("no_hit_one_page_20k", "absent_query_zzz", Some(1));
    run_workload("no_hit_full_300k", "absent_query_zzz", Some(20));
}

#[test]
#[ignore = "large-profile timing measurement; run explicitly with -- --ignored --nocapture"]
fn bench_multi_chat_250_chats_250k_rows_production_layout() {
    let (_temp, profile, core) = setup_profile();
    let filler = zstd_blob("Short conversation line for multi-chat benchmark.");
    let recent_hit = zstd_blob("multi_recent_beacon_alpha across active chats");
    let old_hit = zstd_blob("multi_old_beacon_omega buried in older history");

    let base_shard = profile.join("db_storage/message/message_0.db");
    for shard_idx in 1..4usize {
        std::fs::copy(
            &base_shard,
            profile.join(format!("db_storage/message/message_{shard_idx}.db")),
        )
        .unwrap();
    }

    let mut global_seq = 0i64;
    for shard_idx in 0..4usize {
        let db_path = profile.join(format!("db_storage/message/message_{shard_idx}.db"));
        let mut db = open_encrypted(&db_path);
        let chats_in_shard = if shard_idx < 3 { 63 } else { 61 };
        let tx = db.transaction().unwrap();
        for c in 0..chats_in_shard {
            let chat_num = shard_idx * 63 + c;
            let peer = format!("peer_{chat_num:03}");
            tx.execute(
                "INSERT INTO Name2Id(rowid,user_name,is_session) VALUES(?1,?2,1)",
                rusqlite::params![(c + 1) as i64, peer],
            )
            .unwrap();
            let table = create_msg_table(&tx, &peer);
            let mut stmt = tx
                .prepare(&format!(
                    "INSERT INTO {table}({MSG_COLS}) VALUES(?1,?2,1,?3,?4,?5,?6,'',4,0)"
                ))
                .unwrap();
            for local in 1..=1_000i64 {
                global_seq += 1;
                // Interleave timestamps across all 250 chats so every chat spans the timeline.
                let create_time = 1_650_000_000 + local * 1000 + chat_num as i64;
                let sort_seq = create_time * 1000;
                let blob = if local == 999 && chat_num == 120 {
                    &recent_hit
                } else if local == 800 && chat_num == 42 {
                    &old_hit
                } else {
                    &filler
                };
                stmt.execute(rusqlite::params![
                    local,
                    global_seq,
                    sort_seq,
                    create_time,
                    (c + 1) as i64,
                    blob
                ])
                .unwrap();
            }
        }
        tx.commit().unwrap();
        drop(db);
    }

    // Register extra shard keys in keys.json (matching each copied shard's path and salt).
    let key_path = core.store.keys_file("a").unwrap().unwrap();
    let mut keys = wechat_profile::KeyFile::load(&key_path).unwrap();
    let base_key = keys.databases["message/message_0.db"].clone();
    for shard_idx in 1..4usize {
        let mut shard_key = base_key.clone();
        shard_key.relative_path = format!("message/message_{shard_idx}.db");
        keys.databases
            .insert(shard_key.relative_path.clone(), shard_key);
    }
    std::fs::remove_file(&key_path).unwrap();
    keys.write_new(&key_path).unwrap();

    let reader = core.profile_reader_owned("a").unwrap();
    let baseline_start = std::time::Instant::now();
    let baseline_err = reader.message_references(None, 100_000);
    let baseline_ms = baseline_start.elapsed().as_secs_f64() * 1000.0;
    assert!(baseline_err.is_err());
    eprintln!(
        "msg_bench_multi_250k main_message_references_ms={baseline_ms:.2} err={:?}",
        baseline_err.unwrap_err()
    );
    drop(reader);

    let run_workload = |label: &str, query: &str, max_pages: usize| {
        let q = CatalogQuery {
            limit: Some(20),
            search: Some(query.into()),
            ..Default::default()
        };
        let mut samples_ms = Vec::with_capacity(3);
        let mut last_pages = 0usize;
        let mut last_rows = 0usize;
        let mut last_hits = 0usize;
        for _ in 0..3 {
            let started = std::time::Instant::now();
            let mut cursor: Option<String> = None;
            let mut pages = 0usize;
            let mut rows = 0usize;
            let mut hits = 0usize;
            loop {
                pages += 1;
                let mut page_q = q.clone();
                page_q.cursor = cursor.clone();
                let (page, stats) = core
                    .search_messages_page_with_budget(
                        "a",
                        None,
                        &page_q,
                        &query_hash_for(None, &page_q),
                        20,
                        MAX_MESSAGE_SEARCH_SCAN_ROWS,
                        MAX_MESSAGE_SEARCH_SCAN_BYTES,
                    )
                    .unwrap();
                rows += stats.scanned_rows;
                hits += page["items"].as_array().unwrap().len();
                cursor = page["nextCursor"].as_str().map(str::to_owned);
                if hits > 0 || cursor.is_none() || pages >= max_pages {
                    break;
                }
            }
            samples_ms.push(started.elapsed().as_secs_f64() * 1000.0);
            last_pages = pages;
            last_rows = rows;
            last_hits = hits;
        }
        samples_ms.sort_by(|a, b| a.total_cmp(b));
        eprintln!(
            "msg_bench_multi_250k workload={label} median_ms={:.2} min_ms={:.2} max_ms={:.2} \
             pages={last_pages} scanned_rows={last_rows} hits={last_hits}",
            samples_ms[1], samples_ms[0], samples_ms[2]
        );
    };

    run_workload("recent_hit_1_of_20", "multi_recent_beacon_alpha", 1);
    run_workload("old_hit_50k_back", "multi_old_beacon_omega", 5);
    run_workload("no_hit_one_page_20k", "absent_query_zzz", 1);
    run_workload("no_hit_full_250k", "absent_query_zzz", 20);
}
