//! Wire codecs for WeChat's native typing and voice-recording indicators.
//!
//! WeChat carries 1:1 typing status on the persistent long link as a one-way
//! (`cmdId = 636`, `funcId = 100017`) AES-256-GCM envelope whose key is derived
//! from the account's UIN and 16-byte session key with HKDF-SHA256. Each
//! outbound update requires the peer's 129-byte per-contact ticket fetched via
//! CGI `17849` (`/cgi-bin/micromsg-bin/bypinfosynctypingcontactticket`).
use crate::{
    crypto,
    errors::{Service, ServiceRejected},
    protobuf as p, wire, AccountState,
};
use anyhow::{bail, ensure, Result};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

/// Persistent long-link command ID for one-way outbound typing frames.
pub const SEND_COMMAND: u32 = 636;
/// Persistent long-link command ID for inbound typing push frames.
pub const RECEIVE_COMMAND: u32 = 1_000_000_637;
/// Four-byte big-endian function identifier prefix on typing envelopes.
pub const FUNC_ID: u32 = 100_017;
/// Short-link CGI number for syncing per-contact typing tickets.
pub const TICKET_SYNC_CGI: u16 = 17_849;
/// Short-link CGI path for syncing per-contact typing tickets.
pub const TICKET_SYNC_PATH: &str = "/cgi-bin/micromsg-bin/bypinfosynctypingcontactticket";
/// Default scene used when initially syncing typing tickets.
pub const TICKET_SYNC_SCENE_DEFAULT: u32 = 1;
/// Scene used when refreshing typing tickets after a ReliableNotify hint.
pub const TICKET_SYNC_SCENE_NOTIFIED: u32 = 3;

const HKDF_INFO: &[u8] = b"TYPING_MSG";
const MAX_TICKET_BYTES: usize = 4096;
const MAX_RECEIVER_BYTES: usize = 256;

/// Wire status code carried inside a typing indicator protobuf payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TypingStatus {
    /// Text typing started or kept alive (`1`).
    Typing = 1,
    /// Text typing cleared (`2`).
    StopTyping = 2,
    /// Voice recording started or kept alive (`3`).
    Recording = 3,
    /// Voice recording cleared (`4`).
    StopRecording = 4,
}

impl TypingStatus {
    /// Wire integer value encoded in field 2 of the typing payload.
    pub const fn wire_code(self) -> u32 {
        self as u32
    }

    /// Decode a wire integer into a known [`TypingStatus`].
    pub const fn from_wire(code: u32) -> Option<Self> {
        match code {
            1 => Some(Self::Typing),
            2 => Some(Self::StopTyping),
            3 => Some(Self::Recording),
            4 => Some(Self::StopRecording),
            _ => None,
        }
    }
}

/// Decoded inbound typing status push (`cmdId = 1000000637`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypingStatusPush {
    /// Sender-chosen sequence timestamp in Unix seconds.
    pub seq: u32,
    /// Decoded typing or recording status.
    pub status: TypingStatus,
    /// Peer username (`wxid_...`) that emitted the status.
    pub sender: String,
}

/// One per-contact typing ticket entry returned by CGI `17849`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypingTicketItem {
    /// Peer username (`wxid_...`) this ticket authorizes.
    pub username: String,
    /// Raw opaque ticket bytes; empty when the server cleared a contact's ticket.
    pub ticket: Vec<u8>,
    /// Server-assigned ticket subtype.
    pub sub_type: u32,
}

/// Decoded response from CGI `17849` (`bypinfosynctypingcontactticket`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypingTicketSyncReply {
    /// Non-zero when another page of tickets is available.
    pub continue_flag: u32,
    /// Updated incremental sync key to send on the next ticket sync.
    pub synckey: u64,
    /// True when the server instructs the client to discard cached tickets before applying `items`.
    pub reset: bool,
    /// Per-contact ticket entries in this page.
    pub items: Vec<TypingTicketItem>,
}

/// Derive the 32-byte AES-256-GCM key used for typing indicator envelopes.
pub fn derive_typing_key(uin: u32, session_key: &[u8]) -> Result<Zeroizing<[u8; 32]>> {
    ensure!(session_key.len() == 16, "Expected 16-byte session key");
    let salt = uin.to_string();
    let derived = Zeroizing::new(crypto::hkdf_sha256(
        salt.as_bytes(),
        session_key,
        HKDF_INFO,
        32,
    )?);
    let mut key = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(&derived);
    Ok(key)
}

/// Encode an outbound typing frame payload for long-link command [`SEND_COMMAND`].
pub fn encode_typing_send(
    state: &AccountState,
    seq: u32,
    status: TypingStatus,
    receiver: &str,
    ticket: &[u8],
) -> Result<Vec<u8>> {
    let iv = crypto::random::<12>()?;
    encode_typing_send_with_iv(state, seq, status, receiver, ticket, &iv)
}

fn encode_typing_send_with_iv(
    state: &AccountState,
    seq: u32,
    status: TypingStatus,
    receiver: &str,
    ticket: &[u8],
    iv: &[u8; 12],
) -> Result<Vec<u8>> {
    ensure!(
        !receiver.is_empty() && receiver.len() <= MAX_RECEIVER_BYTES,
        "Invalid typing receiver"
    );
    ensure!(
        !ticket.is_empty() && ticket.len() <= MAX_TICKET_BYTES,
        "Invalid typing ticket"
    );
    let proto = p::message(&[
        p::uint(1, u64::from(seq)),
        p::uint(2, u64::from(status.wire_code())),
        p::bytes(3, receiver.as_bytes()),
        p::bytes(4, ticket),
    ])?;
    let key = derive_typing_key(state.uin, &state.session_key)?;
    let (ciphertext, tag) = crypto::gcm_seal(key.as_slice(), iv, b"", &proto)?;
    let blob_len = ciphertext.len() + iv.len() + tag.len();
    ensure!(blob_len <= usize::from(u16::MAX), "Typing blob too large");
    let mut out = Vec::with_capacity(6 + blob_len);
    out.extend_from_slice(&FUNC_ID.to_be_bytes());
    out.extend_from_slice(&(blob_len as u16).to_be_bytes());
    out.extend_from_slice(&ciphertext);
    out.extend_from_slice(iv);
    out.extend_from_slice(&tag);
    Ok(out)
}

/// Decode an inbound typing status push payload received on [`RECEIVE_COMMAND`].
pub fn decode_typing_push(state: &AccountState, payload: &[u8]) -> Result<TypingStatusPush> {
    ensure!(payload.len() >= 6, "Typing payload too short");
    let func_id = u32::from_be_bytes(payload[0..4].try_into()?);
    ensure!(func_id == FUNC_ID, "Unexpected typing funcId {func_id}");
    let blob_len = usize::from(u16::from_be_bytes(payload[4..6].try_into()?));
    ensure!(
        blob_len >= 28 && payload.len() == 6 + blob_len,
        "Invalid typing blob length {blob_len} (payload {})",
        payload.len()
    );
    let blob = &payload[6..6 + blob_len];
    let ciphertext = &blob[..blob_len - 28];
    let iv = &blob[blob_len - 28..blob_len - 16];
    let tag = &blob[blob_len - 16..];
    let key = derive_typing_key(state.uin, &state.session_key)?;
    let plain = crypto::gcm_open(key.as_slice(), iv, b"", ciphertext, tag)?;
    let fields = p::decode(&plain)?;
    let seq = u32::try_from(p::scalar(&fields, 1)?)?;
    let raw_status = u32::try_from(p::scalar(&fields, 2)?)?;
    let Some(status) = TypingStatus::from_wire(raw_status) else {
        bail!("Unknown typing status {raw_status}");
    };
    let sender = std::str::from_utf8(p::data(&fields, 3)?)?.to_owned();
    ensure!(!sender.is_empty(), "Empty typing sender");
    Ok(TypingStatusPush {
        seq,
        status,
        sender,
    })
}

/// Encode the protobuf request body for CGI `17849` (`bypinfosynctypingcontactticket`).
pub fn encode_ticket_sync_request(
    state: &AccountState,
    synckey: u64,
    scene: u32,
) -> Result<Vec<u8>> {
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, scene)?),
        p::uint(2, synckey),
        p::uint(3, u64::from(scene)),
    ])
}

/// Decode the protobuf response body from CGI `17849` (`bypinfosynctypingcontactticket`).
pub fn decode_ticket_sync_response(raw: &[u8]) -> Result<TypingTicketSyncReply> {
    let fields = p::decode(raw)?;
    let base = p::data(&fields, 1)?;
    let base_fields = p::decode(base)?;
    let ret = p::scalar(&base_fields, 1)? as i32;
    ServiceRejected::check(Service::TypingTicketSync, ret)?;
    let continue_flag = match p::optional(&fields, 2)? {
        Some(p::Value::Varint(value)) => u32::try_from(*value)?,
        _ => 0,
    };
    let synckey = match p::optional(&fields, 3)? {
        Some(p::Value::Varint(value)) => *value,
        _ => 0,
    };
    let reset = match p::optional(&fields, 5)? {
        Some(p::Value::Varint(value)) => *value != 0,
        _ => false,
    };
    let mut items = Vec::new();
    for field in &fields {
        if field.number == 4 {
            if let p::Value::Bytes(raw_item) = &field.value {
                let item_fields = p::decode(raw_item)?;
                let username = p::optional_data(&item_fields, 1)?
                    .map(|bytes| std::str::from_utf8(bytes).map(ToOwned::to_owned))
                    .transpose()?
                    .unwrap_or_default();
                let ticket = p::optional_data(&item_fields, 2)?.unwrap_or(&[]).to_vec();
                let sub_type = match p::optional(&item_fields, 3)? {
                    Some(p::Value::Varint(value)) => u32::try_from(*value)?,
                    _ => 0,
                };
                if !username.is_empty() {
                    items.push(TypingTicketItem {
                        username,
                        ticket,
                        sub_type,
                    });
                }
            }
        }
    }
    Ok(TypingTicketSyncReply {
        continue_flag,
        synckey,
        reset,
        items,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DeviceProfile;

    fn test_state() -> AccountState {
        AccountState {
            schema: 1,
            device: DeviceProfile::generate("UnifiedPCLinux x86_64".into()).unwrap(),
            uin: 1_234_567_890,
            own_username: "wxid_self_test".into(),
            session_key: vec![0x11; 16],
            request_key: vec![0x22; 24],
            response_key: vec![0x33; 24],
            auto_auth_key: vec![0x44; 16],
            key_info: Vec::new(),
            database_password: Vec::new(),
            auth_snapshot: Default::default(),
            cookie: Vec::new(),
            short_host: "szshort.weixin.qq.com".into(),
            long_host: "szlong.weixin.qq.com".into(),
        }
    }

    #[test]
    fn decodes_server_shaped_ticket_sync_response_fixture() {
        // Independently constructed from the verified CGI 17849 protobuf wire layout
        // (field 1 BaseResponse{ret=0, errMsg=""}, field 2 continueFlag=0, field 3 synckey=22,
        // field 4 item{key="wxid_peer_0001", buff=8-byte opaque ticket, subType=0}, field 5 reset=1).
        let wire_hex = concat!(
            "0a06080012020a00", // 1: BaseResponse { 1: 0, 2: "" }
            "1000",             // 2: continue_flag = 0
            "1816",             // 3: synckey = 22
            "221a0a0e777869645f706565725f3030303112080004f6f368050001", // 4: item { key, buff }
            "2801"              // 5: reset = true
        );
        let raw = hex::decode(wire_hex).unwrap();
        let reply = decode_ticket_sync_response(&raw).unwrap();
        assert_eq!(reply.continue_flag, 0);
        assert_eq!(reply.synckey, 22);
        assert!(reply.reset);
        assert_eq!(reply.items.len(), 1);
        assert_eq!(reply.items[0].username, "wxid_peer_0001");
        assert_eq!(
            reply.items[0].ticket,
            hex::decode("0004f6f368050001").unwrap()
        );
        assert_eq!(reply.items[0].sub_type, 0);
    }

    #[test]
    fn ticket_sync_rejects_nonzero_base_response_as_service_rejected() {
        // BaseResponse { ret = -13 (signed varint as u64) }
        let raw = p::message(&[p::bytes(
            1,
            &p::message(&[p::uint(1, (-13i32) as u64)]).unwrap(),
        )])
        .unwrap();
        let error = decode_ticket_sync_response(&raw).unwrap_err();
        let rejected = ServiceRejected::find(&error).expect("ServiceRejected");
        assert_eq!(rejected.service, Service::TypingTicketSync);
        assert_eq!(rejected.code, ServiceRejected::SESSION_REJECTED);
        assert!(rejected.is_session_rejected());
    }

    #[test]
    fn typing_envelope_round_trips_and_rejects_tampering() {
        let state = test_state();
        let iv = [
            0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c,
        ];
        let ticket = vec![0xaa; 129];
        let payload = encode_typing_send_with_iv(
            &state,
            1_797_281_435,
            TypingStatus::Typing,
            "wxid_peer_0001",
            &ticket,
            &iv,
        )
        .unwrap();
        assert_eq!(&payload[..4], &FUNC_ID.to_be_bytes());
        let blob_len = usize::from(u16::from_be_bytes([payload[4], payload[5]]));
        assert_eq!(payload.len(), 6 + blob_len);

        // Decrypt with the same key and confirm inner protobuf fields 1..=4.
        let decoded = decode_typing_push(&state, &payload).unwrap();
        assert_eq!(
            decoded,
            TypingStatusPush {
                seq: 1_797_281_435,
                status: TypingStatus::Typing,
                sender: "wxid_peer_0001".into(),
            }
        );

        // Tampering with ciphertext, IV or GCM tag must fail authentication.
        for offset in [6, payload.len() - 28, payload.len() - 1] {
            let mut bad = payload.clone();
            bad[offset] ^= 0x01;
            assert!(decode_typing_push(&state, &bad).is_err());
        }
    }

    #[test]
    fn decodes_independent_inbound_typing_push_fixture() {
        // Independently produced with RFC 5869 HKDF-SHA256 + NIST AES-256-GCM
        // (Python cryptography AESGCM) from the 3-field inbound push wire shape
        // (field 1 seq=1759997952 (0x68e77000), field 2 status=3 Recording,
        // field 3 sender="wxid_peer_0001"; no field 4 ticket), prefixed with
        // funcId=100017 (0x000186b1) and u16 blob length 0x0034.
        let state = test_state();
        let frame = hex::decode(concat!(
            "000186b10034",
            "0142a2f5437310bfead2ed89a0d952aa91e15cb82bd7c827",
            "a1a2a3a4a5a6a7a8a9aaabac",
            "cbcd9551a8ec6d1d2c00b718a2e2d8bb"
        ))
        .unwrap();
        let push = decode_typing_push(&state, &frame).unwrap();
        assert_eq!(push.seq, 1_759_997_952);
        assert_eq!(push.status, TypingStatus::Recording);
        assert_eq!(push.sender, "wxid_peer_0001");
    }

    #[test]
    fn rejects_empty_receiver_or_missing_ticket() {
        let state = test_state();
        assert!(encode_typing_send(&state, 1, TypingStatus::Typing, "", &[1u8; 8]).is_err());
        assert!(encode_typing_send(&state, 1, TypingStatus::Typing, "wxid_peer", &[]).is_err());
    }
}
