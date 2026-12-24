//! Call operation receipts, separate from canonical chat/call summary state.
use super::*;
use rusqlite::OptionalExtension;
use wechat_error::codes;
fn id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 200 && !value.chars().any(char::is_control)
}
/// Encrypted operational evidence only; reading it never permits submission.
pub struct CallActionRecord {
    pub action_id: String,
    pub route: u16,
    pub request_digest: String,
    pub outcome: String,
    pub encrypted_request: Option<Vec<u8>>,
    pub encrypted_reply: Option<Vec<u8>>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CallLocalEndReason {
    ControllerDisconnected,
    BackendStopped,
    ServerShutdown,
    NoRemoteMutation,
}
impl CallLocalEndReason {
    fn as_str(self) -> &'static str {
        match self {
            Self::ControllerDisconnected => "controller_disconnected",
            Self::BackendStopped => "backend_stopped",
            Self::ServerShutdown => "server_shutdown",
            Self::NoRemoteMutation => "not_submitted",
        }
    }
}
/// Operational session status, separate from retained wire action outcomes and
/// canonical chat history. Local closure does not assert remote success.
pub struct CallSessionStatus {
    pub local_closed: bool,
    pub local_end_reason: Option<String>,
    pub remote_terminal_confirmed: bool,
}
impl Store {
    /// Reserve a session once. An unfinished local session blocks reservation
    /// until cleanup or startup recovery closes it; requests are never retried.
    pub fn begin_call(
        &self,
        account: &str,
        call_id: &str,
        authority_generation: &str,
    ) -> Result<bool> {
        if !id(call_id) || !id(authority_generation) {
            bail!(codes::INVALID_CALL_INTENT);
        }
        self.control(account,|db|{
            let inserted=db.execute("INSERT INTO call_sessions(call_id,authority_generation,state,updated_at) SELECT ?1,?2,'active',?3 WHERE NOT EXISTS(SELECT 1 FROM call_sessions WHERE state!='ended') ON CONFLICT(call_id) DO NOTHING",params![call_id,authority_generation,unix_seconds()])?;
            Ok(inserted==1)
        })
    }
    /// Claim an immutable action before any socket submission. Reuse with a
    /// different request/route fails; matching reuse returns false, never resends.
    pub fn begin_call_action(
        &self,
        account: &str,
        call_id: &str,
        action_id: &str,
        route: u16,
        request_digest: &str,
        encrypted_request: &[u8],
    ) -> Result<bool> {
        if !id(call_id)
            || !id(action_id)
            || encrypted_request.len() < 29
            || encrypted_request.len() > 1024 * 1024 + 29
            || encrypted_request[0] != 1
            || request_digest.len() != 64
            || !request_digest.bytes().all(|b| b.is_ascii_hexdigit())
            || !matches!(
                route,
                172 | 173
                    | 174
                    | 178
                    | 305
                    | 7994
                    | 8069
                    | 11421
                    | 10342
                    | 9332
                    | 9262
                    | 14754
                    | 10857
            )
        {
            bail!(codes::INVALID_CALL_ACTION);
        }
        self.control(account,|db|{
            let tx=db.transaction()?;
            let active:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM call_sessions WHERE call_id=?1 AND state='active')",[call_id],|r|r.get(0))?;
            if !active{bail!(codes::CALL_NEEDS_REVIEW);}
            let prior:Option<(u16,String)>=tx.query_row("SELECT route,request_digest FROM call_actions WHERE call_id=?1 AND action_id=?2",params![call_id,action_id],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
            if let Some((old_route,old_digest))=prior{if old_route!=route||old_digest!=request_digest{bail!(codes::CALL_IDEMPOTENCY_CONFLICT);}return Ok(false);}
            tx.execute("INSERT INTO call_actions(call_id,action_id,route,request_digest,outcome,updated_at,encrypted_request)VALUES(?1,?2,?3,?4,'prepared',?5,?6)",params![call_id,action_id,route,request_digest,unix_seconds(),encrypted_request])?;
            tx.commit()?;Ok(true)
        })
    }
    /// Authenticated raw replies must be sealed by the Core vault before storage.
    /// An unacknowledged request remains needs_review even after local cleanup.
    pub fn finish_call_action(
        &self,
        account: &str,
        call_id: &str,
        action_id: &str,
        outcome: &str,
        encrypted_reply: Option<&[u8]>,
    ) -> Result<()> {
        if !id(call_id)
            || !id(action_id)
            || !matches!(outcome, "received" | "needs_review")
            || encrypted_reply.is_some_and(|v| v.is_empty() || v.len() > 1024 * 1024 + 4096)
            || (outcome == "received" && encrypted_reply.is_none())
        {
            bail!(codes::INVALID_CALL_RESULT);
        }
        self.control(account,|db|{
            let tx=db.transaction()?;
            let changed=tx.execute("UPDATE call_actions SET outcome=?3,encrypted_reply=?4,updated_at=?5 WHERE call_id=?1 AND action_id=?2 AND outcome='prepared'",params![call_id,action_id,outcome,encrypted_reply,unix_seconds()])?;
            if changed!=1{bail!(codes::CALL_ACTION_ALREADY_RECORDED);}
            if outcome=="needs_review"{tx.execute("UPDATE call_sessions SET state='needs_review',updated_at=?2 WHERE call_id=?1 AND state!='ended'",params![call_id,unix_seconds()])?;}
            tx.commit()?;Ok(())
        })
    }
    /// Record only a proven failure before the business request was handed off.
    /// This preserves the request and spent action ID; it grants no retry or new
    /// operation. An active session can still perform guarded cleanup, but an
    /// already uncertain or ended session is never reactivated here.
    pub fn finish_call_action_not_submitted(
        &self,
        account: &str,
        call_id: &str,
        action_id: &str,
    ) -> Result<()> {
        if !id(call_id) || !id(action_id) {
            bail!(codes::INVALID_CALL_RESULT);
        }
        self.control(account, |db| {
            let changed = db.execute(
                "UPDATE call_actions SET outcome='not_submitted',updated_at=?3 WHERE call_id=?1 AND action_id=?2 AND outcome='prepared'",
                params![call_id, action_id, unix_seconds()],
            )?;
            if changed != 1 {
                bail!(codes::CALL_ACTION_ALREADY_RECORDED);
            }
            Ok(())
        })
    }
    /// Report whether `call_id` currently has an active operational session.
    /// Used to fence read-only polls and keepalives without journaling rows.
    pub fn call_session_active(&self, account: &str, call_id: &str) -> Result<bool> {
        if !id(call_id) {
            bail!(codes::INVALID_CALL_INTENT);
        }
        self.control(account, |db| {
            Ok(db.query_row(
                "SELECT EXISTS(SELECT 1 FROM call_sessions WHERE call_id=?1 AND state='active')",
                [call_id],
                |r| r.get(0),
            )?)
        })
    }
    pub fn finish_call(
        &self,
        account: &str,
        call_id: &str,
        confirmed_terminal: bool,
    ) -> Result<()> {
        if !id(call_id) {
            bail!(codes::INVALID_CALL_INTENT);
        }
        self.control(account, |db| {
            let changed = db.execute(
                "UPDATE call_sessions SET state=CASE WHEN state='ended' THEN state ELSE ?2 END,updated_at=?3,remote_terminal_confirmed=MAX(remote_terminal_confirmed,?4) WHERE call_id=?1",
                params![
                    call_id,
                    if confirmed_terminal {
                        "ended"
                    } else {
                        "needs_review"
                    },
                    unix_seconds(),
                    confirmed_terminal
                ],
            )?;
            if changed != 1 {
                bail!(codes::CALL_NOT_FOUND);
            }
            Ok(())
        })
    }
    pub fn recover_call_sessions(&self, account: &str) -> Result<()> {
        self.control(account,|db|{let tx=db.transaction()?;
            // No owning socket or relay session survives this process restart.
            // Never infer a remote result or replay an old request here. With
            // nothing open, the transaction only reads (#988).
            let sql="SELECT EXISTS(SELECT 1 FROM call_sessions WHERE state!='ended'),
                EXISTS(SELECT 1 FROM call_actions WHERE outcome='prepared')";
            let (open,prepared):(bool,bool)=tx.query_row(sql,[],|r|Ok((r.get(0)?,r.get(1)?)))?;
            if open {tx.execute("UPDATE call_sessions SET state='ended',local_end_reason='server_restart',updated_at=?1 WHERE state!='ended'",[unix_seconds()])?;}
            if prepared {tx.execute("UPDATE call_actions SET outcome='needs_review',updated_at=?1 WHERE outcome='prepared'",[unix_seconds()])?;}
            tx.commit()?;Ok(())})
    }
    pub fn close_call_locally(
        &self,
        account: &str,
        call_id: &str,
        reason: CallLocalEndReason,
    ) -> Result<()> {
        if !id(call_id) {
            bail!(codes::INVALID_CALL_INTENT);
        }
        self.control(account, |db| {
            db.execute("UPDATE call_sessions SET state='ended',local_end_reason=COALESCE(local_end_reason,?2),updated_at=?3 WHERE call_id=?1 AND remote_terminal_confirmed=0",
                params![call_id,reason.as_str(),unix_seconds()])?;
            Ok(())
        })
    }
    pub fn call_session_status(
        &self,
        account: &str,
        call_id: &str,
    ) -> Result<Option<CallSessionStatus>> {
        self.control(account, |db| Ok(db.query_row(
            "SELECT state='ended',local_end_reason,remote_terminal_confirmed FROM call_sessions WHERE call_id=?1",[call_id],
            |row| Ok(CallSessionStatus { local_closed:row.get(0)?,local_end_reason:row.get(1)?,remote_terminal_confirmed:row.get(2)? })
        ).optional()?))
    }
    pub fn call_action_records(
        &self,
        account: &str,
        call_id: &str,
    ) -> Result<Vec<CallActionRecord>> {
        if !id(call_id) {
            bail!(codes::INVALID_CALL_INTENT);
        }
        self.control(account,|db|{
            let mut query=db.prepare("SELECT action_id,route,request_digest,outcome,encrypted_request,encrypted_reply FROM call_actions WHERE call_id=?1 ORDER BY rowid LIMIT 4097")?;
            let records=query.query_map([call_id],|r|Ok(CallActionRecord{action_id:r.get(0)?,route:r.get(1)?,request_digest:r.get(2)?,outcome:r.get(3)?,encrypted_request:r.get(4)?,encrypted_reply:r.get(5)?}))?.collect::<rusqlite::Result<Vec<_>>>()?;
            if records.len()>4096 {bail!(codes::CALL_ACTION_BUDGET_EXCEEDED);}Ok(records)
        })
    }
    pub fn unresolved_call(&self, account: &str) -> Result<Option<String>> {
        self.control(account, |db| Ok(db.query_row("SELECT call_id FROM call_sessions WHERE state!='ended' ORDER BY updated_at,call_id LIMIT 1", [], |r|r.get(0)).optional()?))
    }
    pub fn has_unresolved_call(&self, account: &str) -> Result<bool> {
        self.control(account, |db| {
            Ok(db.query_row(
                "SELECT EXISTS(SELECT 1 FROM call_sessions WHERE state!='ended')",
                [],
                |r| r.get(0),
            )?)
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn uncertain_additional_invitation_preserves_its_exact_intent_without_reclaiming() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(&tmp.path().join("data")).unwrap();
        store.create_account("a").unwrap();
        let vault = crate::vault::Vault::open(&tmp.path().join("secrets/key"), true).unwrap();
        let original = vault
            .seal("a", "call-request:c:add", b"synthetic addition")
            .unwrap();
        store.begin_call("a", "c", "generation").unwrap();
        assert!(store
            .begin_call_action("a", "c", "add", 10857, &"a".repeat(64), &original)
            .unwrap());
        store
            .finish_call_action("a", "c", "add", "needs_review", None)
            .unwrap();
        let replacement = vault
            .seal("a", "call-request:c:add", b"different addition")
            .unwrap();
        let blocked = store
            .begin_call_action("a", "c", "add", 10857, &"a".repeat(64), &replacement)
            .unwrap_err();
        assert_eq!(blocked.to_string(), "call_needs_review");
        assert!(!store.begin_call("a", "another", "generation").unwrap());
        let records = store.call_action_records("a", "c").unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].outcome, "needs_review");
        assert_eq!(records[0].encrypted_request, Some(original));
    }
    #[test]
    fn exact_request_is_sealed_before_claim_and_preserved_on_duplicate() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(&tmp.path().join("data")).unwrap();
        store.create_account("a").unwrap();
        let vault = crate::vault::Vault::open(&tmp.path().join("secrets/key"), true).unwrap();
        let request = b"synthetic exact common request with invite ID and task";
        let sealed = vault.seal("a", "call-request:c:1", request).unwrap();
        store.begin_call("a", "c", "generation").unwrap();
        assert!(store
            .begin_call_action("a", "c", "1", 10342, &"a".repeat(64), &sealed)
            .unwrap());
        let other = vault.seal("a", "call-request:c:1", b"replacement").unwrap();
        assert!(!store
            .begin_call_action("a", "c", "1", 10342, &"a".repeat(64), &other)
            .unwrap());
        let retained:Vec<u8>=store.control("a",|db|Ok(db.query_row("SELECT encrypted_request FROM call_actions WHERE call_id='c' AND action_id='1'",[],|r|r.get(0))?)).unwrap();
        assert_eq!(
            &*vault
                .open_record("a", "call-request:c:1", &retained)
                .unwrap(),
            request
        );
        assert!(!retained.windows(request.len()).any(|w| w == request));
        assert!(store
            .begin_call_action("a", "c", "1", 10342, &"b".repeat(64), &sealed)
            .is_err());
        let reply = vault
            .seal("a", "call-reply:c:1", b"synthetic receipt")
            .unwrap();
        store
            .finish_call_action("a", "c", "1", "received", Some(&reply))
            .unwrap();
        assert!(store
            .finish_call_action("a", "c", "1", "needs_review", None)
            .is_err());
        store.finish_call("a", "c", false).unwrap();
        drop(store);
        let store = Store::open_existing(&tmp.path().join("data")).unwrap();
        store.recover_call_sessions("a").unwrap();
        let record = store.call_action_records("a", "c").unwrap().remove(0);
        assert_eq!(record.outcome, "received");
        assert_eq!(record.encrypted_reply.as_deref(), Some(reply.as_slice()));
        assert!(!store.has_unresolved_call("a").unwrap());
        let status = store.call_session_status("a", "c").unwrap().unwrap();
        assert!(status.local_closed);
        assert_eq!(status.local_end_reason.as_deref(), Some("server_restart"));
        assert!(!status.remote_terminal_confirmed);
        assert!(store.begin_call("a", "next", "generation2").unwrap());
        store
            .begin_call_action("a", "next", "late", 11421, &"c".repeat(64), &sealed)
            .unwrap();
        store
            .close_call_locally("a", "next", CallLocalEndReason::ServerShutdown)
            .unwrap();
        store
            .finish_call_action("a", "next", "late", "needs_review", None)
            .unwrap();
        let closed = store.call_session_status("a", "next").unwrap().unwrap();
        assert!(closed.local_closed);
        assert_eq!(closed.local_end_reason.as_deref(), Some("server_shutdown"));
        assert!(!closed.remote_terminal_confirmed);
        assert!(!store.has_unresolved_call("a").unwrap());
        let late = store.call_action_records("a", "next").unwrap().remove(0);
        assert_eq!(late.outcome, "needs_review");
        assert_eq!(late.encrypted_request.as_deref(), Some(sealed.as_slice()));

        assert!(store
            .begin_call_action("a", "c", "1", 10342, &"a".repeat(64), &sealed)
            .is_err());
        store.finish_call("a", "c", false).unwrap();
        assert!(
            store
                .call_session_status("a", "c")
                .unwrap()
                .unwrap()
                .local_closed
        );
        store.finish_call("a", "c", true).unwrap();
        assert!(
            store
                .call_session_status("a", "c")
                .unwrap()
                .unwrap()
                .remote_terminal_confirmed
        );
    }
    #[test]
    fn proven_non_submission_preserves_intent_and_never_reuses_the_action() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("data");
        let store = Store::open(&root).unwrap();
        store.create_account("a").unwrap();
        store.begin_call("a", "call", "generation").unwrap();
        let request = [1; 30];
        store
            .begin_call_action("a", "call", "1", 9262, &"a".repeat(64), &request)
            .unwrap();
        store
            .finish_call_action_not_submitted("a", "call", "1")
            .unwrap();
        let record = store.call_action_records("a", "call").unwrap().remove(0);
        assert_eq!(record.outcome, "not_submitted");
        assert_eq!(
            record.encrypted_request.as_deref(),
            Some(request.as_slice())
        );
        assert!(record.encrypted_reply.is_none());
        assert!(store
            .finish_call_action_not_submitted("a", "call", "1")
            .is_err());
        assert!(!store
            .begin_call_action("a", "call", "1", 9262, &"a".repeat(64), &request)
            .unwrap());
        assert!(store
            .begin_call_action("a", "call", "2", 11421, &"b".repeat(64), &request)
            .unwrap());
        store
            .begin_call_action("a", "call", "received", 11421, &"d".repeat(64), &request)
            .unwrap();
        store
            .finish_call_action(
                "a",
                "call",
                "received",
                "received",
                Some(b"synthetic-sealed-reply"),
            )
            .unwrap();
        store
            .finish_call_action("a", "call", "2", "needs_review", None)
            .unwrap();
        for action in ["2", "received", "missing"] {
            assert!(store
                .finish_call_action_not_submitted("a", "call", action)
                .is_err());
        }
        assert!(store
            .begin_call_action("a", "call", "cleanup", 11421, &"e".repeat(64), &request)
            .is_err());
        assert!(!store.begin_call("a", "another", "generation").unwrap());
        drop(store);

        let store = Store::open_existing(&root).unwrap();
        store.recover_call_sessions("a").unwrap();
        let records = store.call_action_records("a", "call").unwrap();
        assert_eq!(records[0].outcome, "not_submitted");
        assert_eq!(records[1].outcome, "needs_review");
        assert!(store
            .begin_call_action("a", "call", "3", 11421, &"c".repeat(64), &request)
            .is_err());
    }
    #[test]
    fn legacy_migrations_preserve_evidence_and_never_fabricate_request_context() {
        for version in [9, 10] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().join("data");
            {
                let store = Store::open(&root).unwrap();
                store.create_account("a").unwrap();
                store.control("a", |db| {
                    db.execute_batch("ALTER TABLE media_assets DROP COLUMN payload_file;ALTER TABLE media_assets DROP COLUMN profile_key;ALTER TABLE media_sources DROP COLUMN payload_file;DROP TABLE call_actions; DROP TABLE call_sessions; DROP TABLE contact_mutations; DROP TABLE retired_keys; DROP TABLE message_forwards;DROP TABLE moment_comments;DROP TABLE moment_posts;")?;
                    db.execute_batch(include_str!("../migrations/account/V009__call_actions.sql"))?;
                    if version == 10 {
                        db.execute_batch(include_str!("../migrations/account/V010__call_request_context.sql"))?;
                    }
                    db.execute("INSERT INTO call_sessions(call_id,authority_generation,state,updated_at) VALUES('old','generation','active',1)", [])?;
                    db.execute("INSERT INTO call_actions(rowid,call_id,action_id,route,request_digest,outcome,encrypted_reply,updated_at) VALUES(4,'old','first',9262,?1,'prepared',NULL,1)", ["a".repeat(64)])?;
                    db.execute("INSERT INTO call_actions(rowid,call_id,action_id,route,request_digest,outcome,encrypted_reply,updated_at) VALUES(42,'old','last',11421,?1,'received',?2,2)", params!["b".repeat(64), &[2_u8; 30][..]])?;
                    if version == 10 {
                        db.execute("UPDATE call_actions SET encrypted_request=?1 WHERE action_id='last'", [&[1_u8; 30][..]])?;
                    }
                    db.pragma_update(None, "user_version", version)?;
                    Ok(())
                }).unwrap();
            }
            let store = Store::open_existing(&root).unwrap();
            let records = store.call_action_records("a", "old").unwrap();
            assert_eq!(records.len(), 2);
            assert_eq!(records[0].action_id, "first");
            assert!(records[0].encrypted_request.is_none());
            assert!(records[0].encrypted_reply.is_none());
            assert_eq!(records[1].action_id, "last");
            assert_eq!(
                records[1].encrypted_request.as_deref(),
                (version == 10).then_some([1; 30].as_slice())
            );
            assert_eq!(
                records[1].encrypted_reply.as_deref(),
                Some([2; 30].as_slice())
            );
            store
                .control("a", |db| {
                    assert_eq!(
                        db.pragma_query_value::<i64, _>(None, "user_version", |r| r.get(0))?,
                        ACCOUNT_SCHEMA_VERSION
                    );
                    let rows = db
                        .prepare("SELECT rowid FROM call_actions ORDER BY rowid")?
                        .query_map([], |r| r.get::<_, u64>(0))?
                        .collect::<rusqlite::Result<Vec<_>>>()?;
                    assert_eq!(rows, [4, 42]);
                    assert!(db
                        .prepare("PRAGMA foreign_key_check")?
                        .query([])?
                        .next()?
                        .is_none());
                    Ok(())
                })
                .unwrap();
            store.recover_call_sessions("a").unwrap();
            let records = store.call_action_records("a", "old").unwrap();
            assert_eq!(records[0].outcome, "needs_review");
            assert!(records[0].encrypted_request.is_none());
            assert_eq!(records[1].outcome, "received");
            assert!(store.begin_call("a", "new", "new-generation").unwrap());
            assert!(store
                .finish_call_action_not_submitted("a", "old", "first")
                .is_err());
        }
    }
    #[test]
    fn call_session_active_tracks_active_needs_review_and_ended_states() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(&tmp.path().join("data")).unwrap();
        store.create_account("a").unwrap();
        assert!(!store.call_session_active("a", "legacy-1").unwrap());
        assert!(store.begin_call("a", "legacy-1", "gen-1").unwrap());
        assert!(store.call_session_active("a", "legacy-1").unwrap());
        let mut request = vec![1u8; 32];
        request[0] = 1;
        for (idx, route) in [305u16, 172, 173].into_iter().enumerate() {
            let action = format!("act-{idx}");
            let digest = format!("{idx:064x}");
            assert!(store
                .begin_call_action("a", "legacy-1", &action, route, &digest, &request)
                .unwrap());
            store
                .finish_call_action("a", "legacy-1", &action, "received", Some(&[2u8; 30]))
                .unwrap();
        }
        assert!(store.call_session_active("a", "legacy-1").unwrap());
        // An unconfirmed mutating action moves the session to needs_review,
        // which must also fence subsequent read-only polls.
        assert!(store
            .begin_call_action("a", "legacy-1", "uncertain", 173, &"f".repeat(64), &request)
            .unwrap());
        store
            .finish_call_action("a", "legacy-1", "uncertain", "needs_review", None)
            .unwrap();
        assert!(!store.call_session_active("a", "legacy-1").unwrap());
        assert!(store.unresolved_call("a").unwrap().is_some());
        store.finish_call("a", "legacy-1", true).unwrap();
        assert!(!store.call_session_active("a", "legacy-1").unwrap());
        assert!(store.unresolved_call("a").unwrap().is_none());
    }
}
