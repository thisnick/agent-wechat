//! Linux 4.1.13.26 contact stream (CGI8674). This stream has its own
//! `rs_config`/`sync_11` cursor; the message SyncKey is only request context.
use crate::errors::{Service, ServiceRejected};
use crate::openim::ContactSyncScene;
use crate::{protobuf as p, wire, AccountState, ContactRpc};
use anyhow::{bail, ensure, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// The field-3 value [`request`] always sends: the notify sequence of a live
/// phone mute toggle. Linux sends the notice's own sequence instead; see
/// [`sync_request`].
pub const CONTACT_SELECTOR: u64 = 0x20004;

#[derive(Clone, Serialize, Deserialize)]
pub struct ContactSyncBatch {
    pub cursor: Vec<u8>,
    pub continuation: Vec<u64>,
    pub commands: Vec<wire::SyncCommand>,
    pub raw: Vec<u8>,
}

/// SyncKeyBuffer: repeated field1 SyncKeyPair { key1:u32, value2:u64 }.
/// Keep the supplied encoding intact, including unknown fields, for publication.
pub fn validate_cursor(input: &[u8]) -> Result<()> {
    ensure!(input.len() <= 65536, "Contact cursor exceeds limit");
    let fields = p::decode(input)?;
    let mut keys = HashSet::new();
    for field in fields.iter().filter(|field| field.number == 1) {
        let p::Value::Bytes(raw) = &field.value else {
            bail!("Invalid contact cursor pair");
        };
        let pair = p::decode(raw)?;
        let key = u32::try_from(p::scalar(&pair, 1)?)?;
        p::scalar(&pair, 2)?;
        ensure!(
            keys.insert(key) && keys.len() <= 256,
            "Invalid contact cursor keys"
        );
    }
    Ok(())
}

/// The request body earlier builds sent for every page: scene 3, or 4 when
/// `continuation`, with field 3 = [`CONTACT_SELECTOR`]. Linux sends the
/// login scene and the notice's own sequence; see [`sync_request`].
pub fn request(
    state: &AccountState,
    cursor: &[u8],
    message_cursor: &[u8],
    continuation: bool,
) -> Result<Vec<u8>> {
    let scene = match continuation {
        true => ContactSyncScene::Continuation,
        false => ContactSyncScene::Notified,
    };
    body(state, scene, CONTACT_SELECTOR, cursor, message_cursor)
}

/// The CGI 8674 request as Linux 4.1.13.26 builds it (`ReliableSync::CoDoSync`):
/// `scene`'s number, field 3 = `[notify]`, the `sync_11` cursor and the
/// message SyncKey. `notify` is the push's notify sequence for
/// [`ContactSyncScene::Notified`], 0 at login, and the first page's value on
/// continuations. Send it with [`crate::NativeClient::contact_rpc_raw`] and
/// read the reply with [`decode`].
pub fn sync_request(
    state: &AccountState,
    scene: ContactSyncScene,
    notify: u64,
    cursor: &[u8],
    message_cursor: &[u8],
) -> Result<ContactRpc> {
    Ok(ContactRpc {
        cgi: 8674,
        path: "/cgi-bin/micromsg-bin/contactsync".into(),
        body: body(state, scene, notify, cursor, message_cursor)?,
    })
}

fn body(
    state: &AccountState,
    scene: ContactSyncScene,
    notify: u64,
    cursor: &[u8],
    message_cursor: &[u8],
) -> Result<Vec<u8>> {
    validate_cursor(cursor)?;
    ensure!(
        message_cursor.len() <= 65536,
        "Message cursor exceeds limit"
    );
    ensure!(
        !cursor.is_empty() || !message_cursor.is_empty(),
        "Contact sync has no cursor context"
    );
    // Field 3 is a repeated uint64, sent unpacked with one element.
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::uint(2, scene.wire()),
        p::uint(3, notify),
        p::bytes(4, cursor),
        p::bytes(5, message_cursor),
    ])
}

pub fn decode(input: &[u8]) -> Result<ContactSyncBatch> {
    ensure!(
        input.len() <= 16 * 1024 * 1024,
        "Contact response exceeds limit"
    );
    let fields = p::decode(input)?;
    let code = p::base_code(&fields)?;
    ServiceRejected::check(Service::ContactSync, code)?;
    let cursor = p::data(&fields, 3)?.to_vec();
    validate_cursor(&cursor)?;
    let mut continuation = Vec::new();
    let mut commands = Vec::new();
    for field in fields {
        match (field.number, field.value) {
            (2, p::Value::Varint(value)) => {
                continuation.push(value);
                ensure!(
                    continuation.len() <= 64,
                    "Contact continuation exceeds limit"
                );
            }
            (4, p::Value::Bytes(raw)) => {
                let item = p::decode(&raw)?;
                // This stream carries raw CmdItem payloads; NewSync uses SKBuffer.
                commands.push(wire::SyncCommand {
                    id: i32::try_from(p::scalar(&item, 1)?)?,
                    payload: p::data(&item, 2)?.to_vec(),
                });
                ensure!(commands.len() <= 10000, "Contact command limit");
            }
            (2 | 4, _) => bail!("Invalid contact response field type"),
            _ => {}
        }
    }
    Ok(ContactSyncBatch {
        cursor,
        continuation,
        commands,
        raw: input.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pair(key: u64, value: u64) -> Vec<u8> {
        p::bytes(
            1,
            &p::message(&[p::uint(1, key), p::uint(2, value)]).unwrap(),
        )
    }
    #[test]
    fn the_request_echoes_the_notify_sequence_in_linux_scenes() {
        let state = AccountState {
            schema: 1,
            device: crate::DeviceProfile {
                device_id: b"0123456789abcdef".to_vec(),
                device_type: "UnifiedPCLinux x86_64".into(),
                client_version: -227271398,
            },
            uin: 42,
            own_username: "synthetic_self".into(),
            cookie: vec![],
            session_key: vec![1; 16],
            request_key: vec![2; 24],
            response_key: vec![3; 24],
            auto_auth_key: vec![4; 16],
            key_info: vec![],
            database_password: vec![],
            auth_snapshot: crate::AuthSnapshot::default(),
            long_host: "long.weixin.qq.com".into(),
            short_host: "short.weixin.qq.com".into(),
        };
        let cursor = pair(11, 7);
        // After the base request: the scene, field 3, the `sync_11` cursor
        // and the SyncKey, written out by hand from the ReliableSyncRequest
        // layout in the Linux static report.
        for (scene, notify, tail) in [
            (
                ContactSyncScene::Notified,
                0x4000004,
                "1003188480802022060a04080b10072a016b",
            ),
            (ContactSyncScene::Login, 0, "1007180022060a04080b10072a016b"),
            (
                ContactSyncScene::Continuation,
                0x4000004,
                "1004188480802022060a04080b10072a016b",
            ),
        ] {
            let rpc = sync_request(&state, scene, notify, &cursor, b"k").unwrap();
            assert_eq!(
                (rpc.cgi, rpc.path.as_str()),
                (8674, "/cgi-bin/micromsg-bin/contactsync")
            );
            assert!(hex::encode(&rpc.body).ends_with(tail));
            crate::client::validate_contact_rpc(&rpc).unwrap();
        }
        assert!(sync_request(&state, ContactSyncScene::Login, 0, b"", b"").is_err());
    }
    #[test]
    fn cursor_values_keep_u64_and_reject_duplicate_or_malformed_keys() {
        validate_cursor(&pair(11, u64::MAX)).unwrap();
        assert!(validate_cursor(&[pair(11, 1), pair(11, 2)].concat()).is_err());
        assert!(validate_cursor(&p::uint(1, 11)).is_err());
        assert!(validate_cursor(&pair(u32::MAX as u64 + 1, 0)).is_err());
    }
    #[test]
    fn final_and_continuing_pages_retain_unknown_commands_and_raw_bytes() {
        for flags in [vec![0], vec![0, CONTACT_SELECTOR]] {
            let mut fields = vec![
                p::bytes(1, &p::message(&[p::int32(1, 0)]).unwrap()),
                p::bytes(3, &pair(11, 7)),
                p::bytes(
                    4,
                    &p::message(&[p::uint(1, 912), p::bytes(2, b"unknown")]).unwrap(),
                ),
            ];
            fields.extend(flags.iter().map(|value| p::uint(2, *value)));
            let raw = p::message(&fields).unwrap();
            let batch = decode(&raw).unwrap();
            assert_eq!(batch.continuation, flags);
            assert_eq!(batch.commands[0].id, 912);
            assert_eq!(batch.commands[0].payload, b"unknown");
            assert_eq!(batch.raw, raw);
        }
    }
}
