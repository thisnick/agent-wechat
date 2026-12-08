//! Staging for the two reliable-sync streams beside the message journal: the
//! contact drain (CGI 8674, `sync_11`) and WeCom contact sync (CGI 15031,
//! `sync_12`). Each keeps its received cursor next to its sealed pages; the
//! daemon publishes a cursor to the profile only once its pages are applied.
use super::*;
use crate::operations::SyncStage;

impl Store {
    pub fn stage_contact_sync(
        &self,
        account: &str,
        id: &str,
        payload: &[u8],
        received_cursor: &[u8],
    ) -> Result<()> {
        let staged = SyncStage {
            id,
            payload,
            received_cursor,
            stream: "contact",
            origin: None,
        };
        self.stage_sync_stream(account, staged).map(|_| ())
    }

    /// Pending pages of the contact drain and the WeCom reliable sync, as
    /// (stream, id, sealed payload), oldest first.
    pub fn pending_reliable_sync(&self, account: &str) -> Result<Vec<(String, String, Vec<u8>)>> {
        self.control(account, |db| {
            let mut q = db.prepare(concat!(
                "SELECT stream,id,payload FROM apply_intents WHERE stream IN ('contact','openim') ",
                "AND state='pending' ORDER BY created_at,id LIMIT 100",
            ))?;
            let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }
    /// Stage one WeCom reliable-sync reply (CGI 15031) with its received
    /// `sync_12` buffer, the same way [`Self::stage_contact_sync`] does.
    pub fn stage_openim_sync(
        &self,
        account: &str,
        id: &str,
        payload: &[u8],
        received_cursor: &[u8],
    ) -> Result<()> {
        let staged = SyncStage {
            id,
            payload,
            received_cursor,
            stream: "openim",
            origin: None,
        };
        self.stage_sync_stream(account, staged).map(|_| ())
    }
    pub fn pending_openim_sync_count(&self, account: &str) -> Result<usize> {
        self.control(account, |db| {
            Ok(db.query_row(
                "SELECT count(*) FROM apply_intents WHERE stream='openim' AND state!='projected'",
                [],
                |row| row.get::<_, i64>(0),
            )? as usize)
        })
    }
    pub fn pending_contact_sync_count(&self, account: &str) -> Result<usize> {
        self.control(account, |db| {
            Ok(db.query_row(
                "SELECT count(*) FROM apply_intents WHERE stream='contact' AND state!='projected'",
                [],
                |row| row.get::<_, i64>(0),
            )? as usize)
        })
    }
}
