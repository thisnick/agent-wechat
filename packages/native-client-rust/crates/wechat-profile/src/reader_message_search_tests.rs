use super::*;
use crate::{KeyFile, ProfileLocation, ReadOptions};
use rusqlite::params;

/// Externally produced libzstd frame for `"synthetic message " * 20` (same
/// C-binding reference vector as `compression.rs::tests::REPEATED_FRAME`).
const EXTERNAL_ZSTD_FRAME_HEX: &str =
    "28b52ffd606800cd00009073796e746865746963206d657373616765200100a64a9d61";

fn open_reader(root: &std::path::Path) -> ProfileReader {
    ProfileReader::open(
        ProfileLocation::new(root).unwrap(),
        KeyFile::empty("account"),
        ReadOptions {
            allow_plaintext: true,
            stopped_or_consistent_snapshot: true,
            ..Default::default()
        },
    )
    .unwrap()
}

const CONVERSATION_LAYOUT_SQL: &str = include_str!("layout/conversation.sql");

fn create_msg_table(db: &Connection, peer: &str, with_sort_seq: bool) -> String {
    let table = format!("Msg_{:x}", Md5::digest(peer.as_bytes()));
    if with_sort_seq {
        db.execute_batch(&CONVERSATION_LAYOUT_SQL.replace("__MESSAGE_TABLE__", &table))
            .unwrap();
    } else {
        db.execute_batch(&format!(
            "CREATE TABLE {table}(\
             local_id INTEGER PRIMARY KEY,\
             server_id INTEGER,\
             local_type INTEGER,\
             create_time INTEGER,\
             real_sender_id INTEGER,\
             message_content BLOB,\
             source TEXT,\
             WCDB_CT_message_content INTEGER,\
             WCDB_CT_source INTEGER);"
        ))
        .unwrap();
    }
    table
}

#[test]
fn zstd_scratch_reuses_decoder_across_external_streaming_and_corrupt_frames() {
    let mut scratch = ZstdScratch::new().unwrap();
    // Externally compressed frame (not produced by our encoder).
    let external = hex::decode(EXTERNAL_ZSTD_FRAME_HEX).unwrap();
    let expected = "synthetic message ".repeat(20);
    assert_eq!(
        scratch.decompress(&external, 4096).0.unwrap(),
        expected.as_bytes()
    );

    // Streaming frame without content size in header.
    let no_size = crate::compression::tests::frame_without_size(b"no content size payload");
    assert_eq!(
        scratch.decompress(&no_size, 4096).0.unwrap(),
        b"no content size payload"
    );

    // Payload exceeding chunk size (16 KiB) tests multi-step output loop.
    let big = "hello world! ".repeat(2500);
    let big_zstd = zstd::bulk::compress(big.as_bytes(), 3).unwrap();
    assert_eq!(
        scratch.decompress(&big_zstd, 64 * 1024).0.unwrap(),
        big.as_bytes()
    );
    // Rejects when uncompressed payload exceeds max_bytes, charging expanded bytes.
    let (rejected, charged) = scratch.decompress(&big_zstd, 1024);
    assert!(rejected.is_none());
    assert!(charged > 1024);

    // Rejects truncated frame and trailing garbage.
    assert!(scratch
        .decompress(&external[..external.len() - 4], 4096)
        .0
        .is_none());
    let mut trailing = external.clone();
    trailing.extend_from_slice(b"junk");
    assert!(scratch.decompress(&trailing, 4096).0.is_none());

    // Still works cleanly after errors (reinit recovers state).
    assert_eq!(
        scratch.decompress(&external, 4096).0.unwrap(),
        expected.as_bytes()
    );
}

#[test]
fn account_wide_k_way_merge_matches_exact_order_and_respects_peer_filter() {
    let temp = tempfile::tempdir().unwrap();
    let msg_dir = temp.path().join("account/db_storage/message");
    std::fs::create_dir_all(&msg_dir).unwrap();

    // Shard 0: direct peer and group chat.
    let db0 = Connection::open(msg_dir.join("message_0.db")).unwrap();
    db0.execute_batch("CREATE TABLE Name2Id(user_name TEXT PRIMARY KEY, is_session INTEGER)")
        .unwrap();
    db0.execute(
        "INSERT INTO Name2Id(user_name,is_session) VALUES('alice', 1), ('team@chatroom', 1)",
        [],
    )
    .unwrap();
    let t_alice = create_msg_table(&db0, "alice", true);
    let t_team = create_msg_table(&db0, "team@chatroom", true);
    let cols = "local_id,server_id,local_type,sort_seq,create_time,real_sender_id,\
                message_content,source,WCDB_CT_message_content,WCDB_CT_source";
    // Interleaved timestamps, including an exact tie at create_time=200.
    for (local, ts, text) in [
        (1, 100, "alice-100"),
        (2, 200, "alice-200"),
        (3, 300, "alice-300"),
    ] {
        let compressed = zstd::bulk::compress(text.as_bytes(), 3).unwrap();
        db0.execute(
            &format!("INSERT INTO {t_alice}({cols}) VALUES(?1,?1,1,?2,?3,1,?4,'',4,0)"),
            params![local, ts * 1000, ts, compressed],
        )
        .unwrap();
    }
    for (local, ts, text) in [
        (1, 150, "team-150"),
        (2, 200, "team-200"),
        (3, 250, "team-250"),
    ] {
        db0.execute(
            &format!("INSERT INTO {t_team}({cols}) VALUES(?1,?1,1,?2,?3,2,?4,'',0,0)"),
            params![local, ts * 1000, ts, text],
        )
        .unwrap();
    }
    drop(db0);

    // Biz shard: Official Account peer.
    let biz = Connection::open(msg_dir.join("biz_message_0.db")).unwrap();
    biz.execute_batch("CREATE TABLE Name2Id(user_name TEXT PRIMARY KEY, is_session INTEGER)")
        .unwrap();
    biz.execute(
        "INSERT INTO Name2Id(user_name,is_session) VALUES('gh_news', 1)",
        [],
    )
    .unwrap();
    let t_oa = create_msg_table(&biz, "gh_news", true);
    biz.execute(
        &format!("INSERT INTO {t_oa}({cols}) VALUES(1,1,1,200000,200,1,'oa-200','',0,0)"),
        [],
    )
    .unwrap();
    drop(biz);

    let reader = open_reader(&temp.path().join("account"));
    // Expected order matches ProfileReader::messages across all shards.
    let expected: Vec<String> = reader
        .messages(&crate::MessageQuery {
            limit: Some(50),
            ..Default::default()
        })
        .unwrap()
        .items
        .into_iter()
        .map(|m| m.content.text.unwrap())
        .collect();
    assert_eq!(expected.len(), 7);

    // Scan with small row budget (3 rows per call) and verify exact parity.
    let mut got = Vec::new();
    let mut after = None;
    loop {
        let mut scanner = reader
            .message_scanner(
                &MessageScanQuery {
                    chat: None,
                    own_username: None,
                    after: after.clone(),
                    max_rows: 3,
                    max_bytes: 1024 * 1024,
                },
                |_| true,
            )
            .unwrap();
        let batch = scanner
            .next_batch(10, |row| {
                let _ = row.decode_content()?;
                Ok(true)
            })
            .unwrap();
        for (_, msg) in batch.candidates {
            got.push(msg.content.text.unwrap());
        }
        if !batch.has_more {
            assert!(!batch.budget_exhausted);
            break;
        }
        after = batch.last_position;
    }
    assert_eq!(got, expected);

    // Peer filter skips non-group tables up front: scanned_rows == 3 (only team@chatroom).
    let mut group_scanner = reader
        .message_scanner(
            &MessageScanQuery {
                chat: None,
                own_username: None,
                after: None,
                max_rows: 100,
                max_bytes: 1024 * 1024,
            },
            |peer| peer.is_some_and(|p| p.ends_with("@chatroom")),
        )
        .unwrap();
    let batch = group_scanner
        .next_batch(10, |row| {
            let _ = row.decode_content()?;
            Ok(true)
        })
        .unwrap();
    assert_eq!(batch.scanned_rows, 3);
    assert!(!batch.has_more);
    let group_texts: Vec<_> = batch
        .candidates
        .into_iter()
        .map(|(_, m)| m.content.text.unwrap())
        .collect();
    assert_eq!(group_texts, vec!["team-250", "team-200", "team-150"]);
}

#[test]
fn single_chat_scan_orders_by_sort_seq_and_stops_at_byte_budget() {
    let temp = tempfile::tempdir().unwrap();
    let msg_dir = temp.path().join("account/db_storage/message");
    std::fs::create_dir_all(&msg_dir).unwrap();
    let db = Connection::open(msg_dir.join("message_0.db")).unwrap();
    db.execute_batch("CREATE TABLE Name2Id(user_name TEXT PRIMARY KEY, is_session INTEGER)")
        .unwrap();
    db.execute(
        "INSERT INTO Name2Id(user_name,is_session) VALUES('peer', 1)",
        [],
    )
    .unwrap();
    let table = create_msg_table(&db, "peer", true);
    let cols = "local_id,server_id,local_type,sort_seq,create_time,real_sender_id,\
                message_content,source,WCDB_CT_message_content,WCDB_CT_source";
    // sort_seq order disagrees with local_id and create_time to verify sort_seq priority.
    let rows = [
        (1, 500_000i64, 100i64, format!("first-{}", "a".repeat(200))),
        (2, 100_000i64, 300i64, format!("third-{}", "b".repeat(200))),
        (3, 300_000i64, 200i64, format!("second-{}", "c".repeat(200))),
    ];
    for (local, sort_seq, ts, body) in &rows {
        db.execute(
            &format!("INSERT INTO {table}({cols}) VALUES(?1,?1,1,?2,?3,1,?4,'',0,0)"),
            params![local, sort_seq, ts, body],
        )
        .unwrap();
    }
    drop(db);

    let reader = open_reader(&temp.path().join("account"));
    // Budget smaller than a single row still makes forward progress (1 row per call).
    let mut visited = Vec::new();
    let mut after = None;
    let mut calls = 0usize;
    loop {
        calls += 1;
        let mut scanner = reader
            .message_scanner(
                &MessageScanQuery {
                    chat: Some("peer".into()),
                    own_username: None,
                    after: after.clone(),
                    max_rows: 100,
                    max_bytes: 50,
                },
                |_| true,
            )
            .unwrap();
        let batch = scanner
            .next_batch(10, |row| {
                let _ = row.decode_content()?;
                Ok(true)
            })
            .unwrap();
        assert_eq!(batch.scanned_rows, 1);
        assert!(batch.scanned_bytes > 200);
        visited.push(batch.candidates[0].1.content.text.clone().unwrap());
        if !batch.has_more {
            break;
        }
        assert!(batch.budget_exhausted);
        after = batch.last_position;
    }
    assert_eq!(calls, 3);
    assert!(visited[0].starts_with("first-"));
    assert!(visited[1].starts_with("second-"));
    assert!(visited[2].starts_with("third-"));
}

#[test]
fn mid_batch_candidate_cap_preserves_unvisited_rows_in_staged_queue() {
    let temp = tempfile::tempdir().unwrap();
    let msg_dir = temp.path().join("account/db_storage/message");
    std::fs::create_dir_all(&msg_dir).unwrap();
    let db = Connection::open(msg_dir.join("message_0.db")).unwrap();
    db.execute_batch("CREATE TABLE Name2Id(user_name TEXT PRIMARY KEY, is_session INTEGER)")
        .unwrap();
    db.execute(
        "INSERT INTO Name2Id(user_name,is_session) VALUES('peer', 1)",
        [],
    )
    .unwrap();
    let table = create_msg_table(&db, "peer", false);
    let cols = "local_id,server_id,local_type,create_time,real_sender_id,\
                message_content,source,WCDB_CT_message_content,WCDB_CT_source";
    for local in 1..=25i64 {
        db.execute(
            &format!("INSERT INTO {table}({cols}) VALUES(?1,?1,1,?1,1,?2,'',0,0)"),
            params![local, format!("msg-{local:02}")],
        )
        .unwrap();
    }
    drop(db);

    let reader = open_reader(&temp.path().join("account"));
    let mut scanner = reader
        .message_scanner(
            &MessageScanQuery {
                chat: Some("peer".into()),
                own_username: None,
                after: None,
                max_rows: 100,
                max_bytes: 1024 * 1024,
            },
            |_| true,
        )
        .unwrap();
    // Pull 2 candidates per next_batch call from the same scanner instance.
    let mut seen = Vec::new();
    while scanner.has_more() {
        let batch = scanner
            .next_batch(2, |row| {
                let _ = row.decode_content()?;
                Ok(true)
            })
            .unwrap();
        for (_, msg) in batch.candidates {
            seen.push(msg.id.local_id.parse::<i64>().unwrap());
        }
    }
    let expected: Vec<i64> = (1..=25).rev().collect();
    assert_eq!(seen, expected);
    assert_eq!(scanner.scanned_rows(), 25);
}

#[test]
fn zstd_expansion_over_blob_limit_charges_decompressed_bytes_and_exhausts_budget() {
    let temp = tempfile::tempdir().unwrap();
    let msg_dir = temp.path().join("account/db_storage/message");
    std::fs::create_dir_all(&msg_dir).unwrap();
    let db = Connection::open(msg_dir.join("message_0.db")).unwrap();
    db.execute_batch("CREATE TABLE Name2Id(user_name TEXT PRIMARY KEY, is_session INTEGER)")
        .unwrap();
    db.execute(
        "INSERT INTO Name2Id(user_name,is_session) VALUES('peer', 1)",
        [],
    )
    .unwrap();
    let table = create_msg_table(&db, "peer", false);
    let cols = "local_id,server_id,local_type,create_time,real_sender_id,\
                message_content,source,WCDB_CT_message_content,WCDB_CT_source";
    // Tiny compressed payload (~100 bytes) that expands to 256 KiB (> max_blob_bytes=64 KiB).
    let bomb = zstd::bulk::compress(&vec![b'A'; 256 * 1024], 3).unwrap();
    assert!(bomb.len() < 1024);
    for local in 1..=3i64 {
        db.execute(
            &format!("INSERT INTO {table}({cols}) VALUES(?1,?1,1,?1,1,?2,'',4,0)"),
            params![local, bomb],
        )
        .unwrap();
    }
    drop(db);

    let reader = ProfileReader::open(
        ProfileLocation::new(temp.path().join("account")).unwrap(),
        KeyFile::empty("account"),
        ReadOptions {
            allow_plaintext: true,
            stopped_or_consistent_snapshot: true,
            max_blob_bytes: 64 * 1024,
            ..Default::default()
        },
    )
    .unwrap();
    let mut scanner = reader
        .message_scanner(
            &MessageScanQuery {
                chat: Some("peer".into()),
                own_username: None,
                after: None,
                max_rows: 100,
                max_bytes: 64 * 1024,
            },
            |_| true,
        )
        .unwrap();
    let batch = scanner
        .next_batch(10, |row| {
            assert!(row.decode_content()?.is_none());
            Ok(false)
        })
        .unwrap();
    assert_eq!(batch.scanned_rows, 1);
    assert!(
        batch.scanned_bytes > 64 * 1024,
        "expected expanded bytes charged, got {}",
        batch.scanned_bytes
    );
    assert!(batch.budget_exhausted);
    assert!(batch.has_more);
}

#[test]
fn production_layout_uses_sort_seq_covering_index_without_temp_btree() {
    let db = Connection::open_in_memory().unwrap();
    let table = create_msg_table(&db, "prod_peer", true);
    let cols = "local_id,server_id,local_type,sort_seq,create_time,real_sender_id,\
                message_content,source,WCDB_CT_message_content,WCDB_CT_source";
    for i in 1..=200i64 {
        db.execute(
            &format!("INSERT INTO {table}({cols}) VALUES(?1,?1,1,?2,?3,1,'msg','',0,0)"),
            params![i, (1_700_000_000 + i) * 1000, 1_700_000_000 + i],
        )
        .unwrap();
    }
    let explain = |sql: &str| -> String {
        let mut stmt = db.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let bound = vec![1_700_000_100_000i64; stmt.parameter_count()];
        let rows: Vec<String> = stmt
            .query_map(rusqlite::params_from_iter(bound), |r| r.get::<_, String>(3))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        rows.join(" | ")
    };
    let expected_idx = format!("{table}_SORTSEQ");
    for (label, sql) in [
        ("head_no_after", sql::indexed_head_sql(&table, None)),
        (
            "head_less",
            sql::indexed_head_sql(&table, Some(std::cmp::Ordering::Less)),
        ),
        (
            "head_greater",
            sql::indexed_head_sql(&table, Some(std::cmp::Ordering::Greater)),
        ),
        (
            "head_equal",
            sql::indexed_head_sql(&table, Some(std::cmp::Ordering::Equal)),
        ),
        ("refill", sql::indexed_refill_sql(&table)),
    ] {
        let plan = explain(&sql);
        assert!(
            plan.contains("COVERING INDEX") && plan.contains(&expected_idx),
            "{label} plan must use covering index {expected_idx}, got: {plan}"
        );
        assert!(
            !plan.contains("TEMP B-TREE"),
            "{label} plan must not allocate a temp B-tree, got: {plan}"
        );
    }
}

#[test]
fn unindexed_and_null_sort_seq_tables_use_single_bounded_pass() {
    let temp = tempfile::tempdir().unwrap();
    let msg_dir = temp.path().join("account/db_storage/message");
    std::fs::create_dir_all(&msg_dir).unwrap();
    let db = Connection::open(msg_dir.join("message_0.db")).unwrap();
    db.execute_batch("CREATE TABLE Name2Id(user_name TEXT PRIMARY KEY, is_session INTEGER)")
        .unwrap();
    db.execute(
        "INSERT INTO Name2Id(user_name,is_session) VALUES('legacy', 1), ('mixed_null', 1)",
        [],
    )
    .unwrap();
    // Table 1: production schema but one row has NULL sort_seq -> falls back cleanly to single pass.
    let t_mixed = create_msg_table(&db, "mixed_null", true);
    let cols = "local_id,server_id,local_type,sort_seq,create_time,real_sender_id,\
                message_content,source,WCDB_CT_message_content,WCDB_CT_source";
    db.execute(
        &format!("INSERT INTO {t_mixed}({cols}) VALUES(1,1,1,NULL,200,1,'null-200','',0,0)"),
        [],
    )
    .unwrap();
    db.execute(
        &format!("INSERT INTO {t_mixed}({cols}) VALUES(2,2,1,300000,300,1,'int-300','',0,0)"),
        [],
    )
    .unwrap();
    // Table 2: unindexed table without sort_seq column -> single bounded pass on create_time * 1000.
    let t_legacy = create_msg_table(&db, "legacy", false);
    let legacy_cols = "local_id,server_id,local_type,create_time,real_sender_id,\
                       message_content,source,WCDB_CT_message_content,WCDB_CT_source";
    for (local, ts) in [(1i64, 150i64), (2, 250), (3, 350)] {
        db.execute(
            &format!("INSERT INTO {t_legacy}({legacy_cols}) VALUES(?1,?1,1,?2,1,?3,'',0,0)"),
            params![local, ts, format!("legacy-{ts}")],
        )
        .unwrap();
    }
    drop(db);

    let reader = open_reader(&temp.path().join("account"));
    let mut visited = Vec::new();
    let mut after = None;
    loop {
        let mut scanner = reader
            .message_scanner(
                &MessageScanQuery {
                    chat: None,
                    own_username: None,
                    after: after.clone(),
                    max_rows: 2,
                    max_bytes: 1024 * 1024,
                },
                |_| true,
            )
            .unwrap();
        // Both fallback cursors completed their single pass on open (`exhausted == true`).
        assert!(scanner
            .cursors
            .iter()
            .all(|c| !c.indexed_sort_seq && c.exhausted));
        let batch = scanner
            .next_batch(10, |row| {
                let _ = row.decode_content()?;
                Ok(true)
            })
            .unwrap();
        for (_, msg) in batch.candidates {
            visited.push(msg.content.text.unwrap());
        }
        if !batch.has_more {
            break;
        }
        after = batch.last_position;
    }
    assert_eq!(
        visited,
        vec![
            "legacy-350",
            "int-300",
            "legacy-250",
            "null-200",
            "legacy-150"
        ]
    );
}
