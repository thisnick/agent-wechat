//! Starred favorites in the synthetic service. As WeChat does, the service
//! adds `<startype>` (1 with a star, 0 without) and `<starbizkey>` to its copy
//! of every item, and a change reaches the hub on the item sync stream.
use super::*;

pub(super) fn create(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS favorite_stars(
            account TEXT NOT NULL,
            item_id INTEGER NOT NULL,
            PRIMARY KEY(account, item_id)
        );",
    )?;
    Ok(())
}

pub(super) fn star_item(
    db: &mut Connection,
    account: &str,
    id: u32,
    starred: bool,
) -> Result<FavoriteChangeReply> {
    ensure_stream(db, account)?;
    let tx = db.transaction()?;
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM favorite_items WHERE account=?1 AND id=?2 AND flag=0)",
        params![account, i64::from(id)],
        |r| r.get(0),
    )?;
    ensure!(exists, "favorite_not_found");
    let statement = if starred {
        "INSERT OR IGNORE INTO favorite_stars(account, item_id) VALUES(?1, ?2)"
    } else {
        "DELETE FROM favorite_stars WHERE account=?1 AND item_id=?2"
    };
    tx.execute(statement, params![account, i64::from(id)])?;
    bump_item_for_sync(&tx, account, id)?;
    tx.commit()?;
    Ok(FavoriteChangeReply {
        results: vec![FavoriteChangeResult { id, ret: Some(0) }],
        tags: vec![],
        raw: vec![],
    })
}

/// `xml` with the item's star, in place of any the hub sent.
pub(super) fn with_star(db: &Connection, account: &str, id: u32, xml: &str) -> Result<String> {
    let starred: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM favorite_stars WHERE account=?1 AND item_id=?2)",
        params![account, i64::from(id)],
        |r| r.get(0),
    )?;
    let xml = strip_xml_element(&strip_xml_element(xml, "startype"), "starbizkey");
    let Some(close) = xml.rfind("</favitem>") else {
        return Ok(xml);
    };
    let star = u8::from(starred);
    Ok(format!(
        "{}<startype>{star}</startype><starbizkey></starbizkey>{}",
        &xml[..close],
        &xml[close..]
    ))
}
