//! WeCom groups (`@im.chatroom`): command 403 and the CGI 407
//! `getopenimchatroomcontact` reply carry one `micromsg.OpenIMChatRoomContact`,
//! which Linux 4.1.13.26 converts (`ConvertOpenIMChatRoomContactToContact`)
//! into the group's `contact` row only; `chat_room` and `chatroom_member` are
//! never written from it.
use super::{username_only, MAX_LABEL_BYTES, MAX_URL_BYTES};
use crate::{protobuf as p, ContactRpc, Service, ServiceRejected};
use anyhow::{bail, ensure, Result};
use serde::{Deserialize, Serialize};

/// CGI and path of the WeCom group lookup that command 404 asks for.
pub const CHATROOM_CONTACT_CGI: (u16, &str) =
    (407, "/cgi-bin/micromsg-bin/getopenimchatroomcontact");

/// The fields of one `OpenIMChatRoomContact` that Linux writes to the group's
/// `contact` row. The other fields (2, 4, 5, 7, 11, and data fields 1, 4 and
/// 8 to 11) are not used.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenImChatroomRecord {
    /// Field 1: the `@im.chatroom` username.
    pub username: String,
    /// Field 3.5 (`OpenIMChatRoomData`): the group name.
    pub nickname: String,
    /// Field 3.2: large avatar URL.
    pub large_avatar_url: String,
    /// Field 3.3: small avatar URL.
    pub small_avatar_url: String,
    /// Field 3.6: name pinyin initials.
    pub nickname_initials: String,
    /// Field 3.7: name full pinyin.
    pub nickname_pinyin: String,
    /// Field 8: flags; bit 0 marks a group saved to contacts.
    pub flag: u32,
    /// Field 9: copied to `ContactExtData` field 10.
    pub ext_flag: u32,
    /// Field 10: WeCom application ID. Linux drops it when saving a group row.
    pub app_id: String,
}

impl OpenImChatroomRecord {
    /// The `contact.local_type` Linux stores: 1 for a group saved to
    /// contacts, 2 otherwise.
    pub fn local_type(&self) -> u32 {
        2 - (self.flag & 1)
    }
}

fn text(fields: &[p::Field], number: u32, max: usize) -> Result<String> {
    let raw = p::optional_data(fields, number)?.unwrap_or_default();
    ensure!(raw.len() <= max, "OpenIM group field exceeds limit");
    Ok(std::str::from_utf8(raw)?.to_owned())
}

fn small(fields: &[p::Field], number: u32) -> Result<u32> {
    match p::optional(fields, number)? {
        None => Ok(0),
        Some(p::Value::Varint(value)) => Ok(u32::try_from(*value)?),
        Some(_) => bail!("Invalid OpenIM group field {number}"),
    }
}

/// Decode one `OpenIMChatRoomContact` (a command 403 payload).
pub fn decode_chatroom_record(raw: &[u8]) -> Result<OpenImChatroomRecord> {
    let fields = p::decode(raw)?;
    let username = username_only(raw)?;
    ensure!(
        username.ends_with("@im.chatroom"),
        "Invalid OpenIM group identity"
    );
    let data = p::decode(p::optional_data(&fields, 3)?.unwrap_or_default())?;
    Ok(OpenImChatroomRecord {
        username,
        nickname: text(&data, 5, MAX_LABEL_BYTES)?,
        large_avatar_url: text(&data, 2, MAX_URL_BYTES)?,
        small_avatar_url: text(&data, 3, MAX_URL_BYTES)?,
        nickname_initials: text(&data, 6, MAX_LABEL_BYTES)?,
        nickname_pinyin: text(&data, 7, MAX_LABEL_BYTES)?,
        flag: small(&fields, 8)?,
        ext_flag: small(&fields, 9)?,
        app_id: text(&fields, 10, MAX_LABEL_BYTES)?,
    })
}

/// The CGI 407 request: the `@im.chatroom` username only, no BaseRequest.
pub fn chatroom_contact_request(room: &str) -> Result<ContactRpc> {
    ensure!(
        room.len() <= 256
            && room
                .strip_suffix("@im.chatroom")
                .is_some_and(|rest| !rest.is_empty())
            && !room.chars().any(|c| c.is_control() || c.is_whitespace()),
        "Invalid OpenIM group identity"
    );
    Ok(ContactRpc {
        cgi: CHATROOM_CONTACT_CGI.0,
        path: CHATROOM_CONTACT_CGI.1.into(),
        body: p::message(&[p::bytes(1, room.as_bytes())])?,
    })
}

/// Decode a CGI 407 reply (a standard BaseResponse, unlike CGI 881) and
/// require the requested group. A non-zero code is a [`ServiceRejected`].
pub fn decode_chatroom_contact(raw: &[u8], room: &str) -> Result<OpenImChatroomRecord> {
    let fields = p::decode(raw)?;
    ServiceRejected::check(Service::Contact, p::base_code(&fields)?)?;
    let record = decode_chatroom_record(p::data(&fields, 2)?)?;
    ensure!(record.username == room, "OpenIM group identity mismatch");
    Ok(record)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Hand-written from the Linux 4.1.13.26 `OpenIMChatRoomContact` /
    // `OpenIMChatRoomData` and `GetOpenIMChatRoomContactReq/Resp` schemas in
    // the follow-up static report; values are made up.
    #[test]
    fn the_group_record_takes_name_avatars_and_pinyin_from_field_3() {
        let raw = hex::decode(concat!(
            "0a0d6740696d2e63686174726f6f6d", // 1: "g@im.chatroom"
            "1a12",                           // 3: OpenIMChatRoomData (18 bytes)
            "0a0178",                         //   1: "x" (unused)
            "12014c",                         //   2: "L"
            "1a0153",                         //   3: "S"
            "2a0154",                         //   5: "T"
            "320174",                         //   6: "t"
            "3a0174",                         //   7: "t"
            "4001",                           // 8: 1
            "4804",                           // 9: 4
            "520477783031",                   // 10: "wx01"
        ))
        .unwrap();
        let group = decode_chatroom_record(&raw).unwrap();
        assert_eq!(group.username, "g@im.chatroom");
        assert_eq!(
            (
                group.nickname.as_str(),
                group.large_avatar_url.as_str(),
                group.small_avatar_url.as_str()
            ),
            ("T", "L", "S")
        );
        assert_eq!(
            (
                group.nickname_initials.as_str(),
                group.nickname_pinyin.as_str()
            ),
            ("t", "t")
        );
        assert_eq!((group.flag, group.ext_flag, group.local_type()), (1, 4, 1));
        assert_eq!(group.app_id, "wx01");
        // Field 3 holding field 2 twice is ambiguous and refused.
        let twice = concat!("0a0d6740696d2e63686174726f6f6d", "1a0612014c120153");
        assert!(decode_chatroom_record(&hex::decode(twice).unwrap()).is_err());
    }

    #[test]
    fn the_407_request_and_reply() {
        let rpc = chatroom_contact_request("g@im.chatroom").unwrap();
        assert_eq!(
            (rpc.cgi, rpc.path.as_str()),
            (407, "/cgi-bin/micromsg-bin/getopenimchatroomcontact")
        );
        assert_eq!(
            rpc.body,
            hex::decode("0a0d6740696d2e63686174726f6f6d").unwrap()
        );
        assert!(chatroom_contact_request("1@chatroom").is_err());
        let reply = hex::decode(concat!(
            "0a020800",                           // 1: BaseResponse {1: 0}
            "1211",                               // 2: OpenIMChatRoomContact
            "0a0d6740696d2e63686174726f6f6d4802", //   {1: "g@im.chatroom", 9: 2}
        ))
        .unwrap();
        let group = decode_chatroom_contact(&reply, "g@im.chatroom").unwrap();
        assert_eq!((group.ext_flag, group.local_type()), (2, 2));
        assert!(decode_chatroom_contact(&reply, "h@im.chatroom").is_err());
        let rejected = decode_chatroom_contact(
            &hex::decode("0a0b08ffffffffffffffffff01").unwrap(),
            "g@im.chatroom",
        )
        .unwrap_err();
        assert_eq!(ServiceRejected::find(&rejected).unwrap().code, -1);
    }
}
