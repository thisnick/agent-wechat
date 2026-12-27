//! Simulator handlers for raw authenticated RPC rules (`Control::RawRpcRule`, `Request::RawRpc`).

use crate::contract::{Control, RawRpcSimBehavior, RawRpcSimResponse, Session};
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use wechat_protocol::protobuf as p;
use wechat_protocol::wire::SyncCommand;

pub(super) fn create(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS raw_rpc_rules(\
           account TEXT NOT NULL,\
           cgi INTEGER NOT NULL,\
           path TEXT NOT NULL,\
           behavior TEXT NOT NULL,\
           PRIMARY KEY(account,cgi,path)\
         );",
    )?;
    Ok(())
}

/// Applies a raw control. The reply names the message it delivered, if any.
pub(super) fn handle_control(db: &mut Connection, control: Control) -> Result<Value> {
    let mut delivered = None;
    match control {
        Control::RawRpcRule {
            account,
            cgi,
            path,
            behavior,
        } => {
            super::seed(db, &account)?;
            set_rule(db, &account, cgi, &path, &behavior)?;
        }
        Control::RawSyncCommand {
            account,
            command_id,
            payload,
            notify,
        } => {
            super::seed(db, &account)?;
            let tx = db.transaction()?;
            super::append(
                &tx,
                &account,
                &SyncCommand {
                    id: command_id,
                    payload,
                },
            )?;
            if notify {
                super::notify(&tx, &account, 1)?;
            }
            tx.commit()?;
        }
        Control::RawInboundMessage {
            account,
            peer,
            message_type,
            content,
            source,
            notify,
        } => {
            super::seed(db, &account)?;
            let tx = db.transaction()?;
            let own_id = super::own(&account);
            let src = source.as_deref().unwrap_or("<msgsource/>");
            let (server_id, command) = super::store_message(
                &tx,
                &account,
                u32::try_from(message_type)?,
                &peer,
                &own_id,
                (&content, src),
                super::clock(&tx)?,
            )?;
            super::append(&tx, &account, &command)?;
            if notify {
                super::notify(&tx, &account, 1)?;
            }
            tx.commit()?;
            delivered = Some(server_id);
        }
        _ => unreachable!("raw_rpc::handle_control only handles raw control variants"),
    }
    Ok(json!({"ok":true,"clock":super::clock(db)?,"serverId":delivered}))
}

pub(super) fn set_rule(
    db: &Connection,
    account: &str,
    cgi: u16,
    path: &str,
    behavior: &RawRpcSimBehavior,
) -> Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO raw_rpc_rules(account,cgi,path,behavior) VALUES(?1,?2,?3,?4)",
        params![
            account,
            i64::from(cgi),
            path,
            serde_json::to_string(behavior)?
        ],
    )?;
    Ok(())
}

pub(super) fn handle(
    db: &Connection,
    session: &Session,
    cgi: u16,
    path: &str,
) -> Result<RawRpcSimResponse> {
    let scripted: Option<String> = db
        .query_row(
            "SELECT behavior FROM raw_rpc_rules WHERE account=?1 AND cgi=?2 AND path=?3",
            params![session.account, i64::from(cgi), path],
            |r| r.get(0),
        )
        .optional()?;
    let Some(raw) = scripted else {
        // Default synthetic BaseResponse{ret=0} so `wx-dev` works out of the box.
        let ok = p::message(&[p::bytes(1, &p::uint(1, 0))])?;
        return Ok(RawRpcSimResponse {
            body: ok,
            cookie_updated: false,
            envelope_error: None,
            drop_after_submit: false,
        });
    };
    let behavior: RawRpcSimBehavior = serde_json::from_str(&raw)?;
    match behavior {
        RawRpcSimBehavior::Reply {
            body,
            update_cookie,
        } => Ok(RawRpcSimResponse {
            body,
            cookie_updated: update_cookie,
            envelope_error: None,
            drop_after_submit: false,
        }),
        RawRpcSimBehavior::EnvelopeRejected { code } => Ok(RawRpcSimResponse {
            body: Vec::new(),
            cookie_updated: false,
            envelope_error: Some(code),
            drop_after_submit: false,
        }),
        RawRpcSimBehavior::DropAfterSubmit => Ok(RawRpcSimResponse {
            body: Vec::new(),
            cookie_updated: false,
            envelope_error: None,
            drop_after_submit: true,
        }),
        RawRpcSimBehavior::SignOutSession => {
            db.execute(
                "UPDATE accounts SET revoked=1 WHERE id=?1",
                params![session.account],
            )?;
            db.execute(
                "INSERT OR REPLACE INTO saved_login_faults(account,code) VALUES(?1,?2)",
                params![session.account, -13i64],
            )?;
            let ok = p::message(&[p::bytes(1, &p::uint(1, 0))])?;
            Ok(RawRpcSimResponse {
                body: ok,
                cookie_updated: false,
                envelope_error: None,
                drop_after_submit: false,
            })
        }
    }
}
