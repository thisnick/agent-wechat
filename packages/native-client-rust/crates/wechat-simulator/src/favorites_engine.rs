//! Favorites in the synthetic service: items, tags, storage usage, sync
//! streams, batch detail reads, adds, deletes, tag edits and CDN upload stubs.
//! All data is synthetic and runs through the real hub profile and sync path.
use super::*;
use wechat_protocol::favorites::{
    parse_favorite_note, FavoriteAddReply, FavoriteAddRequest, FavoriteBatch, FavoriteCdnFile,
    FavoriteChangeReply, FavoriteChangeResult, FavoriteEditReply, FavoriteFastUploadCheck,
    FavoriteFastUploadResult, FavoriteFileDigest, FavoriteFileType, FavoriteItemChange,
    FavoriteObject, FavoriteSyncPage, FavoriteSyncScene, FavoriteSyncSelector, FavoriteTagChange,
    FavoriteTouchReply, FavoritesInfo, EDIT_VERSION_CONFLICT,
};

#[path = "favorites_seed.rs"]
mod seed;
#[path = "favorites_tags.rs"]
mod tags;

pub(super) use seed::seed_favorites;

/// Default synthetic quota: 2 GiB total.
const DEFAULT_TOTAL_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// Seeded synthetic usage: 128 MiB used.
const SEEDED_USED_BYTES: u64 = 128 * 1024 * 1024;
/// Maximum changes returned in one sync page.
const PAGE: u32 = 32;
/// First server item ID allocated by the simulator.
const FIRST_ITEM_ID: u32 = 1001;
/// Flag bit marking a deleted favorite item.
const FLAG_DELETED: u32 = 1;

pub(super) fn create(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS favorite_tags(
            account TEXT NOT NULL,
            id INTEGER NOT NULL,
            name TEXT NOT NULL,
            seq INTEGER NOT NULL,
            deleted INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY(account, id)
        );
        CREATE TABLE IF NOT EXISTS favorite_items(
            account TEXT NOT NULL,
            id INTEGER NOT NULL,
            item_type INTEGER NOT NULL,
            flag INTEGER NOT NULL DEFAULT 0,
            update_time INTEGER NOT NULL,
            update_seq INTEGER NOT NULL,
            edit_count INTEGER NOT NULL DEFAULT 1,
            source_id TEXT NOT NULL DEFAULT '',
            client_id TEXT NOT NULL DEFAULT '',
            xml TEXT NOT NULL,
            PRIMARY KEY(account, id)
        );
        CREATE TABLE IF NOT EXISTS favorite_item_tags(
            account TEXT NOT NULL,
            item_id INTEGER NOT NULL,
            tag_id INTEGER NOT NULL,
            PRIMARY KEY(account, item_id, tag_id)
        );
        CREATE TABLE IF NOT EXISTS favorite_tag_changes(
            account TEXT NOT NULL,
            sequence INTEGER NOT NULL,
            tag_id INTEGER NOT NULL,
            name TEXT NOT NULL,
            deleted INTEGER NOT NULL,
            tag_seq INTEGER NOT NULL,
            PRIMARY KEY(account, sequence)
        );
        CREATE TABLE IF NOT EXISTS favorite_item_changes(
            account TEXT NOT NULL,
            sequence INTEGER NOT NULL,
            item_id INTEGER NOT NULL,
            item_type INTEGER NOT NULL,
            flag INTEGER NOT NULL,
            update_time INTEGER NOT NULL,
            update_seq INTEGER NOT NULL,
            PRIMARY KEY(account, sequence)
        );
        CREATE TABLE IF NOT EXISTS favorite_uploads(
            account TEXT NOT NULL,
            file_key TEXT NOT NULL,
            file_id TEXT NOT NULL,
            aes_key TEXT NOT NULL,
            full_md5 TEXT NOT NULL,
            size INTEGER NOT NULL,
            PRIMARY KEY(account, file_key)
        );
        CREATE TABLE IF NOT EXISTS favorite_streams(
            account TEXT PRIMARY KEY,
            waiting INTEGER NOT NULL DEFAULT 0,
            used_bytes INTEGER NOT NULL DEFAULT 0,
            total_bytes INTEGER NOT NULL DEFAULT 2147483648
        );",
    )?;
    Ok(())
}

/// Answer [`Request::Favorites`].
pub(super) fn request(db: &mut Connection, session: &Session, rpc: FavoritesRpc) -> Result<Value> {
    check_session(db, session)?;
    let account = &session.account;
    match rpc {
        FavoritesRpc::Info => Ok(serde_json::to_value(info(db, account)?)?),
        FavoritesRpc::SyncPage {
            selector,
            key,
            scene,
        } => Ok(serde_json::to_value(sync_page(
            db, account, selector, &key, scene,
        )?)?),
        FavoritesRpc::BatchGet { ids } => Ok(serde_json::to_value(batch_get(db, account, &ids)?)?),
        FavoritesRpc::Delete { ids } => Ok(serde_json::to_value(delete_items(db, account, &ids)?)?),
        FavoritesRpc::BindTags { bindings } => Ok(serde_json::to_value(tags::bind_tags(
            db, account, &bindings,
        )?)?),
        FavoritesRpc::RenameTags { renames } => Ok(serde_json::to_value(tags::rename_tags(
            db, account, &renames,
        )?)?),
        FavoritesRpc::DeleteTags { ids } => {
            Ok(serde_json::to_value(tags::delete_tags(db, account, &ids)?)?)
        }
        FavoritesRpc::Add { request } => {
            Ok(serde_json::to_value(add_item(db, account, &request)?)?)
        }
        FavoritesRpc::CheckFastUpload { checks } => Ok(serde_json::to_value(check_fast_upload(
            db, account, &checks,
        )?)?),
        FavoritesRpc::Upload {
            file_type,
            file_key,
            aes_key_hex,
            digest,
        } => Ok(serde_json::to_value(upload_file(
            db,
            account,
            file_type,
            &file_key,
            &aes_key_hex,
            digest,
        )?)?),
        FavoritesRpc::Touch { id, update_time } => Ok(serde_json::to_value(touch_item(
            db,
            account,
            id,
            update_time,
        )?)?),
        FavoritesRpc::Edit { id, xml } => {
            Ok(serde_json::to_value(edit_item(db, account, id, &xml)?)?)
        }
    }
}

/// Take the account's waiting Favorites push notice, if any.
pub(super) fn take_notice(db: &Connection, account: &str) -> Result<bool> {
    Ok(db.execute(
        "UPDATE favorite_streams SET waiting=0 WHERE account=?1 AND waiting=1",
        [account],
    )? == 1)
}

fn ensure_stream(db: &Connection, account: &str) -> Result<()> {
    db.execute(
        "INSERT OR IGNORE INTO favorite_streams(account, waiting, used_bytes, total_bytes) \
         VALUES(?1, 0, 0, ?2)",
        params![account, DEFAULT_TOTAL_BYTES as i64],
    )?;
    Ok(())
}

fn decode_cursor(key: &[u8]) -> Result<u64> {
    if key.is_empty() {
        return Ok(0);
    }
    let bytes: [u8; 8] = key
        .try_into()
        .ok()
        .context("invalid_favorites_sync_cursor")?;
    Ok(u64::from_le_bytes(bytes))
}

fn encode_cursor(seq: u64) -> Vec<u8> {
    seq.to_le_bytes().to_vec()
}

fn info(db: &Connection, account: &str) -> Result<FavoritesInfo> {
    ensure_stream(db, account)?;
    let (used, total): (i64, i64) = db.query_row(
        "SELECT used_bytes, total_bytes FROM favorite_streams WHERE account=?1",
        [account],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(FavoritesInfo {
        used_bytes: used.max(0) as u64,
        total_bytes: total.max(0) as u64,
        new_note_upload: true,
        raw: vec![],
    })
}

fn sync_page(
    db: &Connection,
    account: &str,
    selector: FavoriteSyncSelector,
    key: &[u8],
    _scene: FavoriteSyncScene,
) -> Result<FavoriteSyncPage> {
    ensure_stream(db, account)?;
    let after = decode_cursor(key)?;
    match selector {
        FavoriteSyncSelector::Tags => sync_tags_page(db, account, after),
        FavoriteSyncSelector::Items => sync_items_page(db, account, after),
        _ => bail!("unsupported_favorites_selector"),
    }
}

fn sync_tags_page(db: &Connection, account: &str, after: u64) -> Result<FavoriteSyncPage> {
    let mut query = db.prepare(
        "SELECT sequence, tag_id, name, deleted, tag_seq \
         FROM favorite_tag_changes WHERE account=?1 AND sequence>?2 \
         ORDER BY sequence LIMIT ?3",
    )?;
    let rows = query
        .query_map(params![account, after as i64, PAGE + 1], |r| {
            Ok((
                r.get::<_, i64>(0)? as u64,
                FavoriteTagChange {
                    id: r.get::<_, u32>(1)?,
                    name: r.get(2)?,
                    deleted: r.get::<_, i64>(3)? != 0,
                    seq: r.get::<_, u32>(4)?,
                },
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let more = rows.len() > PAGE as usize;
    let slice: Vec<_> = rows.into_iter().take(PAGE as usize).collect();
    let next = slice.last().map_or(after, |(seq, _)| *seq);
    Ok(FavoriteSyncPage {
        items: vec![],
        tags: slice.into_iter().map(|(_, tag)| tag).collect(),
        skipped: vec![],
        next_key: encode_cursor(next),
        more,
        raw: vec![],
    })
}

fn sync_items_page(db: &Connection, account: &str, after: u64) -> Result<FavoriteSyncPage> {
    let mut query = db.prepare(
        "SELECT sequence, item_id, item_type, flag, update_time, update_seq \
         FROM favorite_item_changes WHERE account=?1 AND sequence>?2 \
         ORDER BY sequence LIMIT ?3",
    )?;
    let rows = query
        .query_map(params![account, after as i64, PAGE + 1], |r| {
            Ok((
                r.get::<_, i64>(0)? as u64,
                FavoriteItemChange {
                    id: r.get::<_, u32>(1)?,
                    kind: r.get(2)?,
                    flag: r.get::<_, u32>(3)?,
                    update_time: r.get::<_, u32>(4)?,
                    update_seq: r.get::<_, u32>(5)?,
                },
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let more = rows.len() > PAGE as usize;
    let slice: Vec<_> = rows.into_iter().take(PAGE as usize).collect();
    let next = slice.last().map_or(after, |(seq, _)| *seq);
    Ok(FavoriteSyncPage {
        items: slice.into_iter().map(|(_, item)| item).collect(),
        tags: vec![],
        skipped: vec![],
        next_key: encode_cursor(next),
        more,
        raw: vec![],
    })
}

fn strip_xml_element(xml: &str, tag: &str) -> String {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let empty = format!("<{tag}/>");
    if let Some(start) = xml.find(&open) {
        if let Some(rel_end) = xml[start..].find(&close) {
            return format!("{}{}", &xml[..start], &xml[start + rel_end + close.len()..]);
        }
    }
    if let Some(start) = xml.find(&empty) {
        return format!("{}{}", &xml[..start], &xml[start + empty.len()..]);
    }
    xml.to_owned()
}

fn escape_xml(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

/// Replace or insert `<taglist>` and `<tagidlist>` inside `<favitem>...</favitem>`
/// so detail and edit replies always reflect the current server-side tag bindings.
fn with_tag_list(xml: &str, tags: &[(u32, String)]) -> String {
    let stripped = strip_xml_element(&strip_xml_element(xml, "taglist"), "tagidlist");
    if tags.is_empty() {
        return stripped;
    }
    let names: String = tags
        .iter()
        .map(|(_, name)| format!("<tag>{}</tag>", escape_xml(name)))
        .collect();
    let ids: String = tags
        .iter()
        .map(|(id, _)| format!("<tagid>{id}</tagid>"))
        .collect();
    let block = format!("<taglist>{names}</taglist><tagidlist>{ids}</tagidlist>");
    if let Some(close) = stripped.rfind("</favitem>") {
        format!("{}{block}{}", &stripped[..close], &stripped[close..])
    } else {
        stripped
    }
}

fn item_tags(db: &Connection, account: &str, item_id: u32) -> Result<Vec<(u32, String)>> {
    let mut query = db.prepare(
        "SELECT b.tag_id, t.name FROM favorite_item_tags b \
         JOIN favorite_tags t ON t.account=b.account AND t.id=b.tag_id AND t.deleted=0 \
         WHERE b.account=?1 AND b.item_id=?2 ORDER BY b.tag_id",
    )?;
    let rows = query
        .query_map(params![account, i64::from(item_id)], |r| {
            Ok((r.get::<_, u32>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

fn batch_get(db: &Connection, account: &str, ids: &[u32]) -> Result<FavoriteBatch> {
    let mut objects = Vec::new();
    let mut missing = Vec::new();
    for &id in ids {
        let row: Option<(u32, u32, u32, u32, String)> = db
            .query_row(
                "SELECT flag, update_time, update_seq, edit_count, xml \
                 FROM favorite_items WHERE account=?1 AND id=?2",
                params![account, i64::from(id)],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        let Some((flag, update_time, update_seq, edit_count, xml)) = row else {
            missing.push(id);
            continue;
        };
        let tags = item_tags(db, account, id)?;
        objects.push(FavoriteObject {
            id,
            status: 0,
            xml: with_tag_list(&xml, &tags),
            flag,
            update_time,
            update_seq,
            edit_count,
        });
    }
    Ok(FavoriteBatch {
        objects,
        skipped: vec![],
        missing,
        raw: vec![],
    })
}

fn next_item_seq(db: &Connection, account: &str) -> Result<u64> {
    Ok(db.query_row(
        "SELECT COALESCE(MAX(sequence), 0) + 1 FROM favorite_item_changes WHERE account=?1",
        [account],
        |r| r.get::<_, i64>(0),
    )? as u64)
}

fn next_tag_seq(db: &Connection, account: &str) -> Result<u64> {
    Ok(db.query_row(
        "SELECT COALESCE(MAX(sequence), 0) + 1 FROM favorite_tag_changes WHERE account=?1",
        [account],
        |r| r.get::<_, i64>(0),
    )? as u64)
}

fn append_item_change(
    db: &Connection,
    account: &str,
    item_id: u32,
    item_type: i32,
    flag: u32,
    update_time: u32,
    update_seq: u32,
) -> Result<()> {
    let seq = next_item_seq(db, account)?;
    db.execute(
        "INSERT INTO favorite_item_changes(\
             account, sequence, item_id, item_type, flag, update_time, update_seq\
         ) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            account,
            seq as i64,
            i64::from(item_id),
            item_type,
            i64::from(flag),
            i64::from(update_time),
            i64::from(update_seq),
        ],
    )?;
    Ok(())
}

fn append_tag_change(
    db: &Connection,
    account: &str,
    tag_id: u32,
    name: &str,
    deleted: bool,
    tag_seq: u32,
) -> Result<()> {
    let seq = next_tag_seq(db, account)?;
    db.execute(
        "INSERT INTO favorite_tag_changes(\
             account, sequence, tag_id, name, deleted, tag_seq\
         ) VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            account,
            seq as i64,
            i64::from(tag_id),
            name,
            i64::from(deleted),
            i64::from(tag_seq),
        ],
    )?;
    Ok(())
}

fn bump_item_for_sync(db: &Connection, account: &str, item_id: u32) -> Result<()> {
    let row: Option<(i32, u32, u32, u32)> = db
        .query_row(
            "SELECT item_type, flag, update_time, update_seq \
             FROM favorite_items WHERE account=?1 AND id=?2 AND flag=0",
            params![account, i64::from(item_id)],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((item_type, flag, update_time, update_seq)) = row else {
        return Ok(());
    };
    let next_seq = update_seq.saturating_add(1);
    db.execute(
        "UPDATE favorite_items SET update_seq=?3, edit_count=edit_count+1 \
         WHERE account=?1 AND id=?2",
        params![account, i64::from(item_id), i64::from(next_seq)],
    )?;
    append_item_change(db, account, item_id, item_type, flag, update_time, next_seq)
}

fn add_item(
    db: &mut Connection,
    account: &str,
    request: &FavoriteAddRequest,
) -> Result<FavoriteAddReply> {
    ensure_stream(db, account)?;
    let tx = db.transaction()?;
    if let Some((id, update_seq, version)) = tx
        .query_row(
            "SELECT id, update_seq, edit_count FROM favorite_items \
             WHERE account=?1 AND client_id=?2 AND client_id!=''",
            params![account, request.client_id],
            |r| {
                Ok((
                    r.get::<_, u32>(0)?,
                    r.get::<_, u32>(1)?,
                    r.get::<_, u32>(2)?,
                ))
            },
        )
        .optional()?
    {
        let used_bytes: i64 = tx.query_row(
            "SELECT used_bytes FROM favorite_streams WHERE account=?1",
            [account],
            |r| r.get(0),
        )?;
        tx.commit()?;
        return Ok(FavoriteAddReply {
            ret: 0,
            id,
            update_seq,
            used_bytes: used_bytes.max(0) as u64,
            version,
            failed_file_ids: vec![],
            raw: vec![],
        });
    }
    let next_id: u32 = tx
        .query_row(
            "SELECT MAX(id) FROM favorite_items WHERE account=?1",
            [account],
            |r| r.get::<_, Option<u32>>(0),
        )?
        .map_or(FIRST_ITEM_ID, |id| id.saturating_add(1));
    let update_time = clock(&tx)?;
    let update_seq = next_item_seq(&tx, account)? as u32;
    tx.execute(
        "INSERT INTO favorite_items(\
             account, id, item_type, flag, update_time, update_seq, edit_count, \
             source_id, client_id, xml\
         ) VALUES(?1, ?2, ?3, 0, ?4, ?5, 1, ?6, ?7, ?8)",
        params![
            account,
            i64::from(next_id),
            request.item_type as i32,
            i64::from(update_time),
            i64::from(update_seq),
            request.source_id,
            request.client_id,
            request.xml,
        ],
    )?;
    if request.item_type == 18 {
        if let Ok(note) = parse_favorite_note(&request.xml) {
            for tag_id in note.tag_ids {
                tx.execute(
                    "INSERT OR IGNORE INTO favorite_item_tags(account, item_id, tag_id) \
                     SELECT ?1, ?2, id FROM favorite_tags WHERE account=?1 AND id=?3 AND deleted=0",
                    params![account, i64::from(next_id), i64::from(tag_id)],
                )?;
            }
        }
    }
    let added_bytes = (request.xml.len() as i64).max(1024);
    tx.execute(
        "UPDATE favorite_streams SET used_bytes=used_bytes+?2 WHERE account=?1",
        params![account, added_bytes],
    )?;
    let used_bytes: i64 = tx.query_row(
        "SELECT used_bytes FROM favorite_streams WHERE account=?1",
        [account],
        |r| r.get(0),
    )?;
    append_item_change(
        &tx,
        account,
        next_id,
        request.item_type as i32,
        0,
        update_time,
        update_seq,
    )?;
    tx.commit()?;
    Ok(FavoriteAddReply {
        ret: 0,
        id: next_id,
        update_seq,
        used_bytes: used_bytes.max(0) as u64,
        version: 1,
        failed_file_ids: vec![],
        raw: vec![],
    })
}

fn touch_item(
    db: &mut Connection,
    account: &str,
    id: u32,
    update_time: u32,
) -> Result<FavoriteTouchReply> {
    ensure_stream(db, account)?;
    let tx = db.transaction()?;
    let row: Option<i32> = tx
        .query_row(
            "SELECT item_type FROM favorite_items \
             WHERE account=?1 AND id=?2 AND flag=0",
            params![account, i64::from(id)],
            |r| r.get(0),
        )
        .optional()?;
    let Some(item_type) = row else {
        tx.commit()?;
        return Ok(FavoriteTouchReply {
            ret: -430,
            update_seq: 0,
            update_time: 0,
            raw: vec![],
        });
    };
    let next_seq = next_item_seq(&tx, account)? as u32;
    tx.execute(
        "UPDATE favorite_items SET update_time=?3, update_seq=?4, edit_count=edit_count+1 \
         WHERE account=?1 AND id=?2",
        params![
            account,
            i64::from(id),
            i64::from(update_time),
            i64::from(next_seq),
        ],
    )?;
    append_item_change(&tx, account, id, item_type, 0, update_time, next_seq)?;
    tx.commit()?;
    Ok(FavoriteTouchReply {
        ret: 0,
        update_seq: next_seq,
        update_time,
        raw: vec![],
    })
}

fn edit_item(db: &mut Connection, account: &str, id: u32, xml: &str) -> Result<FavoriteEditReply> {
    ensure_stream(db, account)?;
    let tx = db.transaction()?;
    let row: Option<(i32, u32, u32, String)> = tx
        .query_row(
            "SELECT item_type, update_time, update_seq, xml FROM favorite_items \
             WHERE account=?1 AND id=?2 AND flag=0",
            params![account, i64::from(id)],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((item_type, stored_time, stored_seq, stored_xml)) = row else {
        tx.commit()?;
        return Ok(FavoriteEditReply {
            ret: -430,
            xml: String::new(),
            update_seq: 0,
            update_time: 0,
            device_id: String::new(),
            failed_file_ids: vec![],
            raw: vec![],
        });
    };
    let tags = item_tags(&tx, account, id)?;
    let incoming_note = parse_favorite_note(xml).ok();
    if let (Ok(stored_note), Some(incoming)) = (parse_favorite_note(&stored_xml), &incoming_note) {
        if incoming.version != stored_note.version.saturating_add(1) {
            let reply_xml = with_tag_list(&stored_xml, &tags);
            tx.commit()?;
            return Ok(FavoriteEditReply {
                ret: EDIT_VERSION_CONFLICT,
                xml: reply_xml,
                update_seq: stored_seq,
                update_time: stored_time,
                device_id: stored_note.device_id,
                failed_file_ids: vec![],
                raw: vec![],
            });
        }
    }
    let update_time = clock(&tx)?.max(stored_time);
    let next_seq = (next_item_seq(&tx, account)? as u32).max(stored_seq.saturating_add(1));
    tx.execute(
        "UPDATE favorite_items SET xml=?3, update_time=?4, update_seq=?5, edit_count=edit_count+1 \
         WHERE account=?1 AND id=?2",
        params![
            account,
            i64::from(id),
            xml,
            i64::from(update_time),
            i64::from(next_seq),
        ],
    )?;
    append_item_change(&tx, account, id, item_type, 0, update_time, next_seq)?;
    let server_xml = with_tag_list(xml, &tags);
    let device_id = incoming_note.map_or_else(String::new, |note| note.device_id);
    tx.commit()?;
    Ok(FavoriteEditReply {
        ret: 0,
        xml: server_xml,
        update_seq: next_seq,
        update_time,
        device_id,
        failed_file_ids: vec![],
        raw: vec![],
    })
}

fn delete_items(db: &mut Connection, account: &str, ids: &[u32]) -> Result<FavoriteChangeReply> {
    ensure_stream(db, account)?;
    let tx = db.transaction()?;
    let mut results = Vec::with_capacity(ids.len());
    for &id in ids {
        let row: Option<(i32, u32, u32, u32)> = tx
            .query_row(
                "SELECT item_type, flag, update_time, update_seq \
                 FROM favorite_items WHERE account=?1 AND id=?2",
                params![account, i64::from(id)],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        if let Some((item_type, flag, update_time, seq)) = row {
            if flag & FLAG_DELETED == 0 {
                let next_seq = seq.saturating_add(1);
                tx.execute(
                    "UPDATE favorite_items SET flag=?3, update_seq=?4 WHERE account=?1 AND id=?2",
                    params![
                        account,
                        i64::from(id),
                        i64::from(FLAG_DELETED),
                        i64::from(next_seq)
                    ],
                )?;
                tx.execute(
                    "DELETE FROM favorite_item_tags WHERE account=?1 AND item_id=?2",
                    params![account, i64::from(id)],
                )?;
                append_item_change(
                    &tx,
                    account,
                    id,
                    item_type,
                    FLAG_DELETED,
                    update_time,
                    next_seq,
                )?;
            }
        }
        results.push(FavoriteChangeResult { id, ret: Some(0) });
    }
    tx.commit()?;
    Ok(FavoriteChangeReply {
        results,
        tags: vec![],
        raw: vec![],
    })
}

fn check_fast_upload(
    db: &Connection,
    account: &str,
    checks: &[FavoriteFastUploadCheck],
) -> Result<Vec<FavoriteFastUploadResult>> {
    let mut results = Vec::with_capacity(checks.len());
    for check in checks {
        let found: Option<(String, String)> = db
            .query_row(
                "SELECT file_id, aes_key FROM favorite_uploads \
                 WHERE account=?1 AND full_md5=?2 AND size=?3 LIMIT 1",
                params![account, check.digest.full_md5, i64::from(check.digest.size)],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (file_id, aes_key) = found.unwrap_or_default();
        results.push(FavoriteFastUploadResult {
            data_id: check.data_id.clone(),
            file_id,
            aes_key,
            status: 0,
        });
    }
    Ok(results)
}

fn upload_file(
    db: &Connection,
    account: &str,
    file_type: FavoriteFileType,
    file_key: &str,
    aes_key_hex: &str,
    digest: FavoriteFileDigest,
) -> Result<FavoriteCdnFile> {
    let file_id = format!("simfav_{}_{file_key}", file_type.code());
    db.execute(
        "INSERT OR REPLACE INTO favorite_uploads(\
             account, file_key, file_id, aes_key, full_md5, size\
         ) VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            account,
            file_key,
            file_id,
            aes_key_hex,
            digest.full_md5,
            i64::from(digest.size),
        ],
    )?;
    Ok(FavoriteCdnFile {
        url: file_id,
        key: aes_key_hex.to_owned(),
        digest,
    })
}

#[cfg(test)]
#[path = "favorites_engine_tests.rs"]
mod tests;
