//! Favorites tag mutations in the synthetic simulator service: binding,
//! unbinding, creation on bind, orphan cleanup, renaming and deletion.
use super::*;
use std::collections::BTreeSet;
use wechat_protocol::favorites::{
    FavoriteChangeReply, FavoriteChangeResult, FavoriteTagBinding, FavoriteTagChange,
    FavoriteTagOperation, FavoriteTagRename,
};

pub(super) fn bind_tags(
    db: &mut Connection,
    account: &str,
    bindings: &[FavoriteTagBinding],
) -> Result<FavoriteChangeReply> {
    ensure_stream(db, account)?;
    let tx = db.transaction()?;
    let mut created_tags = Vec::new();
    let mut touched_items = BTreeSet::new();
    for binding in bindings {
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM favorite_items WHERE account=?1 AND id=?2 AND flag=0)",
            params![account, i64::from(binding.item)],
            |r| r.get(0),
        )?;
        if !exists {
            continue;
        }
        match binding.operation {
            FavoriteTagOperation::Bind => {
                let tag_id = if binding.tag != 0 {
                    let tag_exists: bool = tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM favorite_tags \
                         WHERE account=?1 AND id=?2 AND deleted=0)",
                        params![account, i64::from(binding.tag)],
                        |r| r.get(0),
                    )?;
                    if !tag_exists {
                        continue;
                    }
                    binding.tag
                } else {
                    find_or_create_tag(&tx, account, &binding.name, &mut created_tags)?
                };
                tx.execute(
                    "INSERT OR IGNORE INTO favorite_item_tags(account, item_id, tag_id) \
                     VALUES(?1, ?2, ?3)",
                    params![account, i64::from(binding.item), i64::from(tag_id)],
                )?;
                touched_items.insert(binding.item);
            }
            FavoriteTagOperation::Unbind => {
                let tag_id = if binding.tag != 0 {
                    Some(binding.tag)
                } else {
                    tx.query_row(
                        "SELECT id FROM favorite_tags WHERE account=?1 AND name=?2 AND deleted=0",
                        params![account, binding.name],
                        |r| r.get::<_, u32>(0),
                    )
                    .optional()?
                };
                if let Some(tag_id) = tag_id {
                    tx.execute(
                        "DELETE FROM favorite_item_tags \
                         WHERE account=?1 AND item_id=?2 AND tag_id=?3",
                        params![account, i64::from(binding.item), i64::from(tag_id)],
                    )?;
                    touched_items.insert(binding.item);
                    delete_tag_if_unused(&tx, account, tag_id)?;
                }
            }
            _ => bail!("unsupported_favorite_tag_operation"),
        }
    }
    for item_id in touched_items {
        bump_item_for_sync(&tx, account, item_id)?;
    }
    tx.commit()?;
    Ok(FavoriteChangeReply {
        results: vec![],
        tags: created_tags,
        raw: vec![],
    })
}

pub(super) fn find_or_create_tag(
    tx: &Connection,
    account: &str,
    name: &str,
    created: &mut Vec<FavoriteTagChange>,
) -> Result<u32> {
    if let Some((id, seq)) = tx
        .query_row(
            "SELECT id, seq FROM favorite_tags WHERE account=?1 AND name=?2 AND deleted=0",
            params![account, name],
            |r| Ok((r.get::<_, u32>(0)?, r.get::<_, u32>(1)?)),
        )
        .optional()?
    {
        if !created.iter().any(|tag| tag.id == id) {
            created.push(FavoriteTagChange {
                id,
                name: name.to_owned(),
                deleted: false,
                seq,
            });
        }
        return Ok(id);
    }
    let id: u32 = tx
        .query_row(
            "SELECT MAX(id) FROM favorite_tags WHERE account=?1",
            [account],
            |r| r.get::<_, Option<u32>>(0),
        )?
        .map_or(1, |last| last.saturating_add(1));
    let seq = next_tag_seq(tx, account)? as u32;
    tx.execute(
        "INSERT INTO favorite_tags(account, id, name, seq, deleted) VALUES(?1, ?2, ?3, ?4, 0)",
        params![account, i64::from(id), name, i64::from(seq)],
    )?;
    append_tag_change(tx, account, id, name, false, seq)?;
    created.push(FavoriteTagChange {
        id,
        name: name.to_owned(),
        deleted: false,
        seq,
    });
    Ok(id)
}

fn delete_tag_if_unused(tx: &Connection, account: &str, tag_id: u32) -> Result<()> {
    let remaining: i64 = tx.query_row(
        "SELECT COUNT(*) FROM favorite_item_tags WHERE account=?1 AND tag_id=?2",
        params![account, i64::from(tag_id)],
        |r| r.get(0),
    )?;
    if remaining > 0 {
        return Ok(());
    }
    let next_seq = next_tag_seq(tx, account)? as u32;
    let changed = tx.execute(
        "UPDATE favorite_tags SET deleted=1, seq=?3 WHERE account=?1 AND id=?2 AND deleted=0",
        params![account, i64::from(tag_id), i64::from(next_seq)],
    )?;
    if changed == 1 {
        append_tag_change(tx, account, tag_id, "", true, next_seq)?;
    }
    Ok(())
}

pub(super) fn rename_tags(
    db: &mut Connection,
    account: &str,
    renames: &[FavoriteTagRename],
) -> Result<FavoriteChangeReply> {
    ensure_stream(db, account)?;
    let tx = db.transaction()?;
    let mut results = Vec::with_capacity(renames.len());
    let mut tags = Vec::new();
    for rename in renames {
        let existing: Option<(String, u32)> = tx
            .query_row(
                "SELECT name, seq FROM favorite_tags WHERE account=?1 AND id=?2 AND deleted=0",
                params![account, i64::from(rename.id)],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((_, _)) = existing else {
            results.push(FavoriteChangeResult {
                id: rename.id,
                ret: Some(-1),
            });
            continue;
        };
        let next_seq = next_tag_seq(&tx, account)? as u32;
        tx.execute(
            "UPDATE favorite_tags SET name=?3, seq=?4 WHERE account=?1 AND id=?2",
            params![
                account,
                i64::from(rename.id),
                rename.name,
                i64::from(next_seq)
            ],
        )?;
        append_tag_change(&tx, account, rename.id, &rename.name, false, next_seq)?;
        tags.push(FavoriteTagChange {
            id: rename.id,
            name: rename.name.clone(),
            deleted: false,
            seq: next_seq,
        });
        results.push(FavoriteChangeResult {
            id: rename.id,
            ret: Some(0),
        });
    }
    tx.commit()?;
    Ok(FavoriteChangeReply {
        results,
        tags,
        raw: vec![],
    })
}

pub(super) fn delete_tags(
    db: &mut Connection,
    account: &str,
    ids: &[u32],
) -> Result<FavoriteChangeReply> {
    ensure_stream(db, account)?;
    let tx = db.transaction()?;
    let mut results = Vec::with_capacity(ids.len());
    let mut touched_items = BTreeSet::new();
    for &tag_id in ids {
        let items = {
            let mut query = tx
                .prepare("SELECT item_id FROM favorite_item_tags WHERE account=?1 AND tag_id=?2")?;
            let rows = query
                .query_map(params![account, i64::from(tag_id)], |r| r.get::<_, u32>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        };
        touched_items.extend(items);
        tx.execute(
            "DELETE FROM favorite_item_tags WHERE account=?1 AND tag_id=?2",
            params![account, i64::from(tag_id)],
        )?;
        let next_seq = next_tag_seq(&tx, account)? as u32;
        let changed = tx.execute(
            "UPDATE favorite_tags SET deleted=1, seq=?3 WHERE account=?1 AND id=?2 AND deleted=0",
            params![account, i64::from(tag_id), i64::from(next_seq)],
        )?;
        if changed == 1 {
            append_tag_change(&tx, account, tag_id, "", true, next_seq)?;
        }
        results.push(FavoriteChangeResult {
            id: tag_id,
            ret: Some(0),
        });
    }
    for item_id in touched_items {
        bump_item_for_sync(&tx, account, item_id)?;
    }
    tx.commit()?;
    Ok(FavoriteChangeReply {
        results,
        tags: vec![],
        raw: vec![],
    })
}
