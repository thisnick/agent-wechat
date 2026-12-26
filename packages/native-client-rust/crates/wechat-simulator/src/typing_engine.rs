//! Simulator handlers for typing ticket sync and typing indicators.

use super::check_session;
use crate::contract::Session;
use anyhow::{ensure, Result};
use rusqlite::{params, Connection};
use serde_json::{json, Value};

pub(super) fn sync_tickets(db: &Connection, session: &Session, synckey: u64) -> Result<Value> {
    check_session(db, session)?;
    let items = if synckey == 0 {
        ["sim_mei", "sim_daniel"]
            .into_iter()
            .map(|peer| {
                let mut ticket = vec![0x5a; 129];
                let name = peer.as_bytes();
                ticket[..name.len()].copy_from_slice(name);
                wechat_protocol::typing::TypingTicketItem {
                    username: peer.to_owned(),
                    ticket,
                    sub_type: 0,
                }
            })
            .collect()
    } else {
        Vec::new()
    };
    Ok(serde_json::to_value(
        wechat_protocol::typing::TypingTicketSyncReply {
            continue_flag: 0,
            synckey: synckey.max(1),
            reset: false,
            items,
        },
    )?)
}

pub(super) fn send(
    db: &Connection,
    session: &Session,
    receiver: &str,
    status: wechat_protocol::typing::TypingStatus,
) -> Result<Value> {
    check_session(db, session)?;
    ensure!(
        matches!(receiver, "sim_mei" | "sim_daniel"),
        "unknown_synthetic_peer"
    );
    let status_text = serde_json::to_value(status)?
        .as_str()
        .unwrap_or("typing")
        .to_owned();
    db.execute(
        "INSERT INTO typing_events(account, receiver, status) VALUES(?1, ?2, ?3)",
        params![session.account, receiver, status_text],
    )?;
    Ok(json!({ "accepted": true }))
}
