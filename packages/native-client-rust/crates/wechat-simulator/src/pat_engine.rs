//! Pats in the synthetic service. An incoming pat arrives as the type-10002
//! `<sysmsg type="pat">` the real service sends, with a group's `sender:\n`
//! prefix. A hub's pat is answered with the filled-in system message and, as
//! the real service does, is not echoed into the sender's sync stream.
use super::*;

/// The AddMsg type of the system control that carries a pat.
const PAT_CONTROL_TYPE: u32 = 10002;

/// The pat system message, laid out as the real service sends it.
fn sysmsg(from: &str, chat: &str, patted: &str, template: &str) -> String {
    format!(
        "<sysmsg type=\"pat\">\n<pat>\n  <fromusername>{from}</fromusername>\n  \
         <chatusername>{chat}</chatusername>\n  <pattedusername>{patted}</pattedusername>\n  \
         <patsuffix><![CDATA[]]></patsuffix>\n  <patsuffixversion>0</patsuffixversion>\n  \
         <template><![CDATA[{template}]]></template>\n</pat>\n</sysmsg>"
    )
}

/// Answer [`Request::SendPat`], honouring the account's send fault.
pub(super) fn send(
    db: &mut Connection,
    session: &Session,
    chat: &str,
    patted: &str,
    client_id: &str,
) -> Result<Value> {
    check_session(db, session)?;
    validate_destination(db, &session.account, chat)?;
    let own = own(&session.account);
    ensure!(
        (patted == own || validate_peer(patted).is_ok())
            && client_id.len() <= 1024
            && client_id.starts_with(&format!("{chat}_")),
        "invalid_pat"
    );
    let template = if patted == own {
        "I tickled myself".to_owned()
    } else {
        format!("I tickled ${{{patted}}}")
    };
    let xml = sysmsg(&own, chat, patted, &template);
    let tx = db.transaction()?;
    let fault: String = tx.query_row(
        "SELECT fault FROM accounts WHERE id=?1",
        [&session.account],
        |r| r.get(0),
    )?;
    tx.execute(
        "UPDATE accounts SET fault='none' WHERE id=?1",
        [&session.account],
    )?;
    let (accepted, service_code) = inbound::parse_send_fault(&fault);
    let server_id = if accepted {
        // Recorded for its server ID, but not added to the sync stream.
        let body = (xml.as_bytes(), "<msgsource/>");
        let time = clock(&tx)?;
        Some(
            store_message(
                &tx,
                &session.account,
                PAT_CONTROL_TYPE,
                &own,
                chat,
                body,
                time,
            )?
            .0,
        )
    } else {
        None
    };
    tx.commit()?;
    if fault == "lost_acknowledgment" {
        bail!("simulated_lost_acknowledgment");
    }
    Ok(serde_json::to_value(PatReply {
        accepted,
        server_id,
        sysmsg: if accepted { xml } else { String::new() },
        service_code,
    })?)
}

/// Deliver [`Control::Pat`]: `sender` pats `patted` (the account by default)
/// in `peer`, worded for the account as the real service words it.
pub(super) fn receive(
    db: &mut Connection,
    account: &str,
    peer: &str,
    sender: Option<&str>,
    patted: Option<&str>,
) -> Result<()> {
    let own = own(account);
    let group = peer.ends_with("@chatroom");
    let (envelope, from) = if group {
        let sender = sender.context("group_sender_required")?;
        (group_envelope(db, account, peer, Some(sender))?, sender)
    } else {
        validate_peer(peer)?;
        ensure!(sender.is_none_or(|s| s == peer), "sender_requires_group");
        (String::new(), peer)
    };
    let patted = patted.unwrap_or(&own);
    ensure!(
        patted == own || validate_peer(patted).is_ok(),
        "unknown_synthetic_peer"
    );
    let template = if patted == own {
        format!("\"${{{from}}}\" tickled me")
    } else {
        format!("\"${{{from}}}\" tickled \"${{{patted}}}\"")
    };
    let chat = if group { peer } else { &own };
    let body = format!("{envelope}{}", sysmsg(from, chat, patted, &template));
    seed(db, account)?;
    let tx = db.transaction()?;
    let time = clock(&tx)?;
    let source = "<msgsource><tmp_node/></msgsource>";
    let (_, command) = store_message(
        &tx,
        account,
        PAT_CONTROL_TYPE,
        peer,
        &own,
        (body.as_bytes(), source),
        time,
    )?;
    append(&tx, account, &command)?;
    notify(&tx, account, 1)?;
    tx.commit()?;
    Ok(())
}
