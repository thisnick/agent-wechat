//! A contact's private description (operation-log command 54) and remark image
//! (CGI 575 in pieces, CGI 576 to remove). Both are served in the contact's
//! record, fields 59 and 60.
use super::*;
use crate::contract::REMARK_IMAGE_ADDRESS;

fn row(db: &Connection, account: &str, username: &str) -> Result<()> {
    db.execute(
        "INSERT OR IGNORE INTO contact_notes(account,username) VALUES(?1,?2)",
        params![account, username],
    )?;
    Ok(())
}

pub(super) fn set_description(db: &Connection, account: &str, payload: &[u8]) -> Result<()> {
    let fields = p::decode(payload)?;
    let username = text(&fields, 1)?;
    friend(&username)?;
    row(db, account, &username)?;
    db.execute(
        "UPDATE contact_notes SET description=?3 WHERE account=?1 AND username=?2",
        params![account, username, text(&fields, 2)?],
    )?;
    Ok(())
}

/// Fields 59 and 60 of a contact's record. The address changes with the image.
pub(in crate::engine) fn fields(
    db: &Connection,
    account: &str,
    username: &str,
) -> Result<Vec<Vec<u8>>> {
    let (description, image): (String, Option<Vec<u8>>) = db
        .query_row(
            "SELECT description,image FROM contact_notes WHERE account=?1 AND username=?2",
            params![account, username],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .unwrap_or_default();
    let address = image.map_or(String::new(), |image| address(username, &image));
    Ok(vec![
        p::bytes(59, description.as_bytes()),
        p::bytes(60, address.as_bytes()),
    ])
}

fn address(username: &str, image: &[u8]) -> String {
    format!(
        "{REMARK_IMAGE_ADDRESS}{username}?v={:x}",
        Sha256::digest(image)
    )
}

pub(in crate::engine) fn image(
    db: &Connection,
    session: &Session,
    username: &str,
) -> Result<Vec<u8>> {
    check_session(db, session)?;
    db.query_row(
        "SELECT image FROM contact_notes WHERE account=?1 AND username=?2",
        params![session.account, username],
        |row| row.get::<_, Option<Vec<u8>>>(0),
    )
    .optional()?
    .flatten()
    .context("contact_remark_image_unavailable")
}

/// One piece of an upload. Pieces must follow each other; the last one saves
/// the image and gets its address.
pub(super) fn upload(db: &Connection, account: &str, request: &[p::Field]) -> Result<Vec<u8>> {
    let (upload_id, username) = (text(request, 2)?, text(request, 7)?);
    friend(&username)?;
    row(db, account, &username)?;
    let (total, offset) = (p::scalar(request, 3)?, p::scalar(request, 4)?);
    let piece = p::unbuffer(p::data(request, 6)?)?;
    let (saved_id, saved): (Option<String>, Option<Vec<u8>>) = db.query_row(
        "SELECT upload_id,upload FROM contact_notes WHERE account=?1 AND username=?2",
        params![account, username],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let mut received = saved
        .filter(|_| offset > 0 && saved_id.as_ref() == Some(&upload_id))
        .unwrap_or_default();
    ensure!(
        received.len() as u64 == offset && piece.len() as u64 == p::scalar(request, 5)?,
        "invalid_simulator_contact_request"
    );
    received.extend_from_slice(&piece);
    let mut reply = vec![
        p::bytes(1, &p::int32(1, 0)),
        p::uint(2, received.len() as u64),
    ];
    if received.len() as u64 == total {
        db.execute(
            "UPDATE contact_notes SET image=?3,upload_id=NULL,upload=NULL
            WHERE account=?1 AND username=?2",
            params![account, username, received],
        )?;
        reply.push(p::bytes(5, address(&username, &received).as_bytes()));
    } else {
        db.execute(
            "UPDATE contact_notes SET upload_id=?3,upload=?4 WHERE account=?1 AND username=?2",
            params![account, username, upload_id, received],
        )?;
    }
    p::message(&reply)
}

pub(super) fn remove_image(
    db: &Connection,
    account: &str,
    request: &[p::Field],
) -> Result<Vec<u8>> {
    let username = text(request, 2)?;
    friend(&username)?;
    db.execute(
        "UPDATE contact_notes SET image=NULL WHERE account=?1 AND username=?2",
        params![account, username],
    )?;
    p::message(&[p::bytes(1, &p::int32(1, 0))])
}
