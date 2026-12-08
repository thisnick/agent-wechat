//! The two WeCom contact sync streams of Linux 4.1.13.26 and the commands both
//! deliver.
//!
//! - CGI 810 `openimsync` (Sync ID 2) sends selector [`OPENIM_SELECTOR`] and
//!   the shared message SyncKey. A non-empty returned key is merged into that
//!   same SyncKey by the unsigned maximum per key ID; the continue flag is
//!   ignored, so each trigger sends one request.
//! - CGI 15031 `openimcontactsync` (Sync ID 6) is a reliable-sync stream with
//!   its own `sync_12` buffer (kept in the profile's `config/rs_config`), plus
//!   the shared SyncKey as context. It continues with scene 4 while any
//!   returned continue flag is non-zero.
//!
//! Both deliver commands 400 (save a contact), 402 (delete a contact), 403
//! (save a WeCom group) and 404 (refresh one contact or group).
use super::{decode_contact_record, openim_username, OpenImContactRecord};
use crate::{protobuf as p, wire, AccountState, ContactRpc, Service, ServiceRejected};
use anyhow::{bail, ensure, Result};
use serde::{Deserialize, Serialize};

/// CGI and path of the selector-driven WeCom sync.
pub const SYNC_CGI: (u16, &str) = (810, "/cgi-bin/micromsg-bin/openimsync");
/// CGI and path of the reliable WeCom contact sync.
pub const CONTACT_SYNC_CGI: (u16, &str) = (15031, "/cgi-bin/micromsg-bin/openimcontactsync");
/// The selector CGI 810 always sends. The same bit in a push command 24
/// selector, a heartbeat selector or a NewSync continue flag asks for CGI 810.
pub const OPENIM_SELECTOR: u32 = 0x20_0000;
/// Command saving one WeCom contact (`micromsg.OpenIMContact`).
pub const MOD_CONTACT_COMMAND: i32 = 400;
/// Command deleting one WeCom contact; only field 1 (username) is read.
pub const DEL_CONTACT_COMMAND: i32 = 402;
/// Command saving one WeCom group (`micromsg.OpenIMChatRoomContact`).
pub const MOD_CHATROOM_COMMAND: i32 = 403;
/// Command asking to refresh one WeCom contact (CGI 881) or group (CGI 407).
pub const REFRESH_COMMAND: i32 = 404;
/// Code a reliable-sync reply returns when the server resets the buffer.
pub const RESET_CODE: i32 = -2006;

const MAX_KEY_BYTES: usize = 65_536;
const MAX_COMMANDS: usize = 10_000;
const MAX_CONTINUATION: usize = 64;

/// The CGI 810 request: selector [`OPENIM_SELECTOR`] and the shared SyncKey,
/// or a single zero byte when the account has none yet.
pub fn sync_request(state: &AccountState, sync_key: &[u8]) -> Result<ContactRpc> {
    ensure!(
        sync_key.len() <= MAX_KEY_BYTES,
        "OpenIM sync key exceeds limit"
    );
    let key: &[u8] = if sync_key.is_empty() { &[0] } else { sync_key };
    Ok(ContactRpc {
        cgi: SYNC_CGI.0,
        path: SYNC_CGI.1.into(),
        body: p::message(&[
            p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
            p::uint(2, u64::from(OPENIM_SELECTOR)),
            p::bytes(3, &p::buffer(key)),
        ])?,
    })
}

/// An accepted CGI 810 reply.
#[derive(Clone, Serialize, Deserialize)]
pub struct OpenImSyncReply {
    /// Commands in reply order, payloads unwrapped from their buffer.
    pub commands: Vec<wire::SyncCommand>,
    /// Field 3, kept for the record; Linux does not act on it.
    pub continue_flag: u32,
    /// Field 4, the key to merge into the shared SyncKey; empty when the reply
    /// carries none, and then the SyncKey stays as it was.
    pub sync_key: Vec<u8>,
}

/// Decode a CGI 810 reply. A non-zero code is a [`ServiceRejected`] and Linux
/// processes nothing from such a reply.
pub fn decode_sync(raw: &[u8]) -> Result<OpenImSyncReply> {
    let fields = p::decode(raw)?;
    ServiceRejected::check(Service::ContactSync, p::base_code(&fields)?)?;
    let mut commands = Vec::new();
    if let Some(list) = p::optional_data(&fields, 2)? {
        let list = p::decode(list)?;
        for field in list.iter().filter(|field| field.number == 2) {
            let p::Value::Bytes(raw) = &field.value else {
                bail!("Invalid OpenIM sync command");
            };
            let item = p::decode(raw)?;
            commands.push(wire::SyncCommand {
                id: p::scalar(&item, 1)? as u32 as i32,
                payload: p::unbuffer(p::data(&item, 2)?)?,
            });
            ensure!(commands.len() <= MAX_COMMANDS, "OpenIM sync command limit");
        }
        let count = match p::optional(&list, 1)? {
            None => 0,
            Some(p::Value::Varint(count)) => *count,
            Some(_) => bail!("Invalid OpenIM sync command count"),
        };
        ensure!(
            count == commands.len() as u64,
            "OpenIM sync command count mismatch"
        );
    }
    let continue_flag = match p::optional(&fields, 3)? {
        None => 0,
        Some(p::Value::Varint(flag)) => u32::try_from(*flag)?,
        Some(_) => bail!("Invalid OpenIM sync continue flag"),
    };
    let sync_key = match p::optional_data(&fields, 4)? {
        Some(buffer) => p::unbuffer(buffer)?,
        None => Vec::new(),
    };
    if !sync_key.is_empty() {
        wire::decode_cursor(&sync_key)?;
    }
    Ok(OpenImSyncReply {
        commands,
        continue_flag,
        sync_key,
    })
}

/// Why a CGI 15031 request is sent; each maps to the scene Linux sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContactSyncScene {
    /// The sync after login (scene 7).
    Login,
    /// A ReliableNotify push for this stream (scene 3).
    Notified,
    /// The sync after automatic authentication (scene 1).
    AutoAuth,
    /// The next page while a continue flag is set (scene 4).
    Continuation,
}

impl ContactSyncScene {
    /// The request's scene number.
    pub fn wire(self) -> u64 {
        match self {
            Self::Login => 7,
            Self::Notified => 3,
            Self::AutoAuth => 1,
            Self::Continuation => 4,
        }
    }
}

/// The CGI 15031 request, or `None` when Linux would skip it because both the
/// stream buffer and the shared SyncKey are empty. `notify` is the push's
/// notify sequence for [`ContactSyncScene::Notified`], 0 for login and
/// automatic authentication, and the first page's value on continuations.
pub fn contact_sync_request(
    state: &AccountState,
    scene: ContactSyncScene,
    notify: u64,
    buffer: &[u8],
    sync_key: &[u8],
) -> Result<Option<ContactRpc>> {
    ensure!(
        buffer.len() <= MAX_KEY_BYTES && sync_key.len() <= MAX_KEY_BYTES,
        "OpenIM contact sync buffer exceeds limit"
    );
    if buffer.is_empty() && sync_key.is_empty() {
        return Ok(None);
    }
    Ok(Some(ContactRpc {
        cgi: CONTACT_SYNC_CGI.0,
        path: CONTACT_SYNC_CGI.1.into(),
        body: p::message(&[
            p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
            p::uint(2, scene.wire()),
            p::uint(3, notify),
            p::bytes(4, buffer),
            p::bytes(5, sync_key),
        ])?,
    }))
}

/// An accepted CGI 15031 reply, or the server's buffer reset.
#[derive(Clone, Serialize, Deserialize)]
pub struct OpenImContactSyncReply {
    /// True for code [`RESET_CODE`]: Linux saves `buffer` (when non-empty) and
    /// stops without processing commands.
    pub reset: bool,
    /// Field 2 continue flags.
    pub continuation: Vec<u64>,
    /// Field 3, the new `sync_12` buffer; empty when the reply carries none.
    pub buffer: Vec<u8>,
    /// Field 4 items; their payloads are raw protobuf, not wrapped in a buffer.
    pub commands: Vec<wire::SyncCommand>,
}

impl OpenImContactSyncReply {
    /// Whether Linux asks for the next page (scene 4).
    pub fn has_more(&self) -> bool {
        !self.reset && self.continuation.iter().any(|flag| *flag != 0)
    }
}

/// Decode a CGI 15031 reply. Codes other than 0 and [`RESET_CODE`] are a
/// [`ServiceRejected`]; Linux then keeps its buffer and waits for a trigger.
pub fn decode_contact_sync(raw: &[u8]) -> Result<OpenImContactSyncReply> {
    let fields = p::decode(raw)?;
    let code = p::base_code(&fields)?;
    if code != RESET_CODE {
        ServiceRejected::check(Service::ContactSync, code)?;
    }
    let buffer = p::optional_data(&fields, 3)?.unwrap_or_default().to_vec();
    ensure!(
        buffer.len() <= MAX_KEY_BYTES,
        "OpenIM contact sync buffer exceeds limit"
    );
    let mut reply = OpenImContactSyncReply {
        reset: code == RESET_CODE,
        continuation: Vec::new(),
        buffer,
        commands: Vec::new(),
    };
    if reply.reset {
        return Ok(reply);
    }
    for field in fields {
        match (field.number, field.value) {
            (2, p::Value::Varint(flag)) => {
                reply.continuation.push(flag);
                ensure!(
                    reply.continuation.len() <= MAX_CONTINUATION,
                    "OpenIM contact sync continuation exceeds limit"
                );
            }
            (4, p::Value::Bytes(raw)) => {
                let item = p::decode(&raw)?;
                reply.commands.push(wire::SyncCommand {
                    id: i32::try_from(p::scalar(&item, 1)?)?,
                    payload: p::optional_data(&item, 2)?.unwrap_or_default().to_vec(),
                });
                ensure!(
                    reply.commands.len() <= MAX_COMMANDS,
                    "OpenIM contact sync command limit"
                );
            }
            (2 | 4, _) => bail!("Invalid OpenIM contact sync field type"),
            _ => {}
        }
    }
    Ok(reply)
}

/// One decoded WeCom sync command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenImCommand {
    /// Command 400: replace the contact row with this record.
    ModContact(OpenImContactRecord),
    /// Command 402: delete this contact.
    DelContact(String),
    /// Command 403: save this WeCom group.
    ModChatroom(OpenImChatroomRecord),
    /// Command 404: refresh this contact (`@openim`) or group (`@im.chatroom`).
    Refresh(String),
}

/// The fields of command 403 (`micromsg.OpenIMChatRoomContact`) that Linux
/// writes to the group's `contact` row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenImChatroomRecord {
    /// Field 1: the `@im.chatroom` username.
    pub username: String,
    /// Field 3 (`OpenIMChatRoomData`), kept as received.
    pub data: Vec<u8>,
    /// Field 8: flags; bit 0 marks a group saved to contacts.
    pub flag: u32,
    /// Field 9: the bitmask Linux copies to `ContactExtData` field 10.
    pub ext_flag: u32,
    /// Field 10: WeCom application ID.
    pub app_id: String,
}

impl OpenImChatroomRecord {
    /// The `contact.local_type` Linux stores: 1 for a group saved to
    /// contacts, 2 otherwise.
    pub fn local_type(&self) -> u32 {
        2 - (self.flag & 1)
    }
}

fn username_only(payload: &[u8]) -> Result<String> {
    let fields = p::decode(payload)?;
    let username = std::str::from_utf8(p::data(&fields, 1)?)?.to_owned();
    ensure!(
        !username.is_empty() && username.len() <= 256,
        "Invalid OpenIM command identity"
    );
    Ok(username)
}

fn chatroom(payload: &[u8]) -> Result<OpenImChatroomRecord> {
    let fields = p::decode(payload)?;
    let username = username_only(payload)?;
    ensure!(
        username.ends_with("@im.chatroom"),
        "Invalid OpenIM group identity"
    );
    let small = |number| -> Result<u32> {
        match p::optional(&fields, number)? {
            None => Ok(0),
            Some(p::Value::Varint(value)) => Ok(u32::try_from(*value)?),
            Some(_) => bail!("Invalid OpenIM group field {number}"),
        }
    };
    Ok(OpenImChatroomRecord {
        username,
        data: p::optional_data(&fields, 3)?.unwrap_or_default().to_vec(),
        flag: small(8)?,
        ext_flag: small(9)?,
        app_id: std::str::from_utf8(p::optional_data(&fields, 10)?.unwrap_or_default())?.to_owned(),
    })
}

/// Decode one command from either stream. Unknown command IDs (Linux skips
/// them, 401 included) return `None`; a malformed payload is an error.
pub fn decode_command(command: &wire::SyncCommand) -> Result<Option<OpenImCommand>> {
    Ok(Some(match command.id {
        MOD_CONTACT_COMMAND => OpenImCommand::ModContact(decode_contact_record(&command.payload)?),
        DEL_CONTACT_COMMAND => {
            let username = username_only(&command.payload)?;
            ensure!(openim_username(&username), "Invalid OpenIM identity");
            OpenImCommand::DelContact(username)
        }
        MOD_CHATROOM_COMMAND => OpenImCommand::ModChatroom(chatroom(&command.payload)?),
        REFRESH_COMMAND => {
            let username = username_only(&command.payload)?;
            ensure!(
                openim_username(&username) || username.ends_with("@im.chatroom"),
                "Invalid OpenIM refresh identity"
            );
            OpenImCommand::Refresh(username)
        }
        _ => return Ok(None),
    }))
}

#[cfg(test)]
#[path = "openim_sync_tests.rs"]
mod tests;
