//! A file announced by an upload notice first, as the official desktop client
//! sends it: `file_upload_notice` posts a 49/74 notice for the simulator's
//! file fixture, and `uploaded_file` then posts that file as a 49/6 naming the
//! chat's latest notice in `overwrite_newmsgid`, so the hub replaces it.
use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};

fn table(db: &Connection) -> Result<()> {
    db.execute_batch(concat!(
        "CREATE TABLE IF NOT EXISTS upload_notices(account TEXT NOT NULL,",
        "peer TEXT NOT NULL,server_id TEXT NOT NULL,PRIMARY KEY(account,peer))"
    ))?;
    Ok(())
}

/// The notice for a file of this name and size, shaped like the official
/// client's: indented, with a CDATA title, an upload token and no CDN fields.
pub(super) fn notice_xml(peer: &str, name: &str, bytes: usize) -> String {
    let extension = name.rsplit_once('.').map_or("", |(_, ext)| ext);
    format!(
        concat!(
            "<msg>\n\t<appmsg appid=\"\" sdkver=\"0\">\n",
            "\t\t<title><![CDATA[{name}]]></title>\n\t\t<type>74</type>\n",
            "\t\t<showtype>0</showtype>\n\t\t<appattach>\n",
            "\t\t\t<totallen>{bytes}</totallen>\n",
            "\t\t\t<fileext><![CDATA[{extension}]]></fileext>\n",
            "\t\t\t<fileuploadtoken>v1_simulator</fileuploadtoken>\n",
            "\t\t\t<status>0</status>\n\t\t</appattach>\n\t</appmsg>\n",
            "\t<fromusername>{peer}</fromusername>\n</msg>"
        ),
        name = name,
        bytes = bytes,
        extension = extension,
        peer = peer
    )
}

/// Remember the chat's latest notice, which the next `uploaded_file` names.
pub(super) fn remember_notice(
    db: &Connection,
    account: &str,
    peer: &str,
    server: &str,
) -> Result<()> {
    table(db)?;
    db.execute(
        concat!(
            "INSERT INTO upload_notices(account,peer,server_id) VALUES(?1,?2,?3) ",
            "ON CONFLICT(account,peer) DO UPDATE SET server_id=excluded.server_id"
        ),
        params![account, peer, server],
    )?;
    Ok(())
}

/// Add the chat's latest notice to a file's XML and forget the notice.
pub(super) fn name_notice(db: &Connection, account: &str, peer: &str, xml: &str) -> Result<String> {
    table(db)?;
    let server: String = db
        .query_row(
            "SELECT server_id FROM upload_notices WHERE account=?1 AND peer=?2",
            params![account, peer],
            |r| r.get(0),
        )
        .optional()?
        .context("simulator_upload_notice_missing")?;
    db.execute(
        "DELETE FROM upload_notices WHERE account=?1 AND peer=?2",
        params![account, peer],
    )?;
    let (head, tail) = xml
        .split_once("</appattach>")
        .context("simulator_file_attachment_missing")?;
    Ok(format!(
        "{head}<overwrite_newmsgid>{server}</overwrite_newmsgid></appattach>{tail}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_names_the_chats_latest_notice_once() {
        let db = Connection::open_in_memory().unwrap();
        let file = "<msg><appmsg><type>6</type><appattach><totallen>4</totallen></appattach></appmsg></msg>";
        assert!(name_notice(&db, "personal", "sim_mei", file).is_err());
        remember_notice(&db, "personal", "sim_mei", "100").unwrap();
        remember_notice(&db, "personal", "sim_mei", "101").unwrap();
        remember_notice(&db, "personal", "sim_daniel", "102").unwrap();
        let named = name_notice(&db, "personal", "sim_mei", file).unwrap();
        assert!(named.contains("<overwrite_newmsgid>101</overwrite_newmsgid></appattach>"));
        assert!(name_notice(&db, "personal", "sim_mei", file).is_err());
        let notice = notice_xml("sim_mei", "simulator-note.txt", 45);
        assert!(notice.contains("<type>74</type>") && notice.contains("<totallen>45</totallen>"));
        assert!(notice.contains("<fileext><![CDATA[txt]]></fileext>"));
    }
}
