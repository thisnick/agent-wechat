//! The contact records of WeChat ClawBot (`@weclaw`) chats, `bypgetcontact`
//! (CGI 15915), and the settings kept in them, `bypoplog` (CGI 12607). A
//! record is an ordinary contact record: the chat's name, and its pin and mute
//! as bits of the contact flag.
use crate::byp_sync::{is_clawbot_chat, CLAWBOT_SELECTOR};
use crate::{protobuf as p, wire, AccountState, ContactRpc};
use anyhow::{bail, ensure, Result};

/// The command number of `bypgetcontact`.
pub const CONTACT_CGI: u16 = 15915;
/// The command number of `bypoplog`.
pub const OPLOG_CGI: u16 = 12607;
/// Most chats one `bypgetcontact` asks for.
pub const CONTACT_LIMIT: usize = 20;
/// The kind of a reply entry that holds a contact record.
const CONTACT_ENTRY: u64 = 1;

/// A ClawBot chat's setting that `bypoplog` changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatSetting {
    /// Pin the chat.
    Pin,
    /// Mute the chat's notifications.
    Mute,
}

fn rpc(cgi: u16, name: &str, fields: &[Vec<u8>]) -> Result<ContactRpc> {
    Ok(ContactRpc {
        cgi,
        path: format!("/cgi-bin/micromsg-bin/{name}"),
        body: p::message(fields)?,
    })
}

/// The request for the records of up to [`CONTACT_LIMIT`] ClawBot chats.
pub fn contacts_request(state: &AccountState, chats: &[String]) -> Result<ContactRpc> {
    ensure!(
        (1..=CONTACT_LIMIT).contains(&chats.len()) && chats.iter().all(|id| is_clawbot_chat(id)),
        "Invalid ClawBot contact request"
    );
    let mut fields = vec![
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::uint(2, u64::from(CLAWBOT_SELECTOR)),
    ];
    fields.extend(
        chats
            .iter()
            .map(|chat| p::bytes(3, &p::bytes(1, chat.as_bytes()))),
    );
    rpc(CONTACT_CGI, "bypgetcontact", &fields)
}

/// The records in a reply. A refusal is an error.
pub fn contacts_response(raw: &[u8]) -> Result<Vec<wire::ContactRecord>> {
    let fields = p::decode(raw)?;
    let code = p::base_code(&fields)?;
    if code != 0 {
        bail!("ClawBot contacts refused with code {code}");
    }
    let mut records = Vec::new();
    for field in &fields {
        let (p::Value::Bytes(entry), 2) = (&field.value, field.number) else {
            continue;
        };
        let entry = p::decode(entry)?;
        if p::scalar(&entry, 1)? == CONTACT_ENTRY {
            records.push(wire::decode_contact_record(p::data(&entry, 2)?)?);
        }
    }
    Ok(records)
}

/// The request that turns a ClawBot chat's setting on or off.
pub fn setting_request(
    state: &AccountState,
    chat: &str,
    setting: ChatSetting,
    on: bool,
) -> Result<ContactRpc> {
    ensure!(is_clawbot_chat(chat), "Invalid ClawBot setting");
    let command = match setting {
        ChatSetting::Pin => 4,
        ChatSetting::Mute => 5,
    };
    let change = p::message(&[p::bytes(1, chat.as_bytes()), p::uint(2, on.into())])?;
    let fields = [
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::uint(2, u64::from(CLAWBOT_SELECTOR)),
        p::uint(3, command),
        p::bytes(4, &change),
    ];
    rpc(OPLOG_CGI, "bypoplog", &fields)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOT: &str = "bot@weclaw";

    #[test]
    fn a_contact_request_names_each_chat_once() {
        let state = crate::byp_send::tests::state();
        let request = contacts_request(&state, &[BOT.into(), "b@weclaw".into()]).unwrap();
        assert_eq!(
            (request.cgi, request.path.as_str()),
            (15915, "/cgi-bin/micromsg-bin/bypgetcontact")
        );
        let fields = p::decode(&request.body).unwrap();
        assert_eq!(p::scalar(&fields, 2).unwrap(), 24);
        assert_eq!(fields.iter().filter(|field| field.number == 3).count(), 2);
        assert!(contacts_request(&state, &["friend".into()]).is_err());
        assert!(contacts_request(&state, &[]).is_err());
    }

    /// Hand-written wire bytes, not produced by this crate's encoder: base
    /// response 0, an entry of kind 2 and one of kind 1 with the contact
    /// `b@weclaw` named `B`.
    #[test]
    fn only_contact_entries_are_read() {
        let reply = hex::decode(
            "0a020800\
             120408021200\
             121508011211\
             0a0a0a0862407765636c6177\
             12030a0142",
        )
        .unwrap();
        let records = contacts_response(&reply).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].username, "b@weclaw");
        assert_eq!(records[0].nickname.as_deref(), Some("B"));
        let refused = p::bytes(1, &p::int32(1, -13));
        let error = contacts_response(&refused).err().unwrap().to_string();
        assert!(error.contains("-13"));
    }

    #[test]
    fn a_setting_names_its_command_the_chat_and_its_state() {
        let state = crate::byp_send::tests::state();
        for (setting, on, command) in [(ChatSetting::Pin, true, 4), (ChatSetting::Mute, false, 5)] {
            let request = setting_request(&state, BOT, setting, on).unwrap();
            assert_eq!(
                (request.cgi, request.path.as_str()),
                (12607, "/cgi-bin/micromsg-bin/bypoplog")
            );
            let fields = p::decode(&request.body).unwrap();
            assert_eq!(p::scalar(&fields, 2).unwrap(), 24);
            assert_eq!(p::scalar(&fields, 3).unwrap(), command);
            let change = p::decode(p::data(&fields, 4).unwrap()).unwrap();
            assert_eq!(p::data(&change, 1).unwrap(), BOT.as_bytes());
            assert_eq!(p::scalar(&change, 2).unwrap(), u64::from(on));
        }
        assert!(setting_request(&state, "friend", ChatSetting::Pin, true).is_err());
    }
}
