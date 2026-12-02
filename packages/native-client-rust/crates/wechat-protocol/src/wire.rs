//! Typed numbered business messages for the supported native profile.
use crate::errors::{Service, ServiceRejected};
use crate::{crypto::random, protobuf as p, AccountState, DeviceProfile};
use anyhow::{bail, ensure, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
#[cfg(not(target_arch = "wasm32"))]
use std::time::{SystemTime, UNIX_EPOCH};

/// Current Unix timestamp in seconds from `SystemTime::now()`.
///
/// On `wasm32-unknown-unknown`, `SystemTime::now()` panics; use a [`crate::transport::Clock`] instead.
#[cfg(not(target_arch = "wasm32"))]
pub fn unix_time() -> Result<u32> {
    Ok(u32::try_from(
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
    )?)
}

#[cfg(target_arch = "wasm32")]
pub fn unix_time() -> Result<u32> {
    bail!("SystemTime::now() is unavailable on wasm32; supply a Clock via ProtocolTransport")
}
fn text(value: &str, max: usize, empty: bool) -> Result<&[u8]> {
    ensure!(
        (empty || !value.is_empty()) && !value.contains('\0') && value.len() <= max,
        "Invalid text input"
    );
    Ok(value.as_bytes())
}
pub fn base_request(profile: &DeviceProfile, uin: u32, task: u32) -> Result<Vec<u8>> {
    profile.validate()?;
    p::message(&[
        p::bytes(1, &[0]),
        p::uint(2, uin as u64),
        p::bytes(3, &profile.device_id),
        p::int32(4, profile.client_version),
        p::bytes(5, text(&profile.device_type, 1024, false)?),
        p::uint(6, task as u64),
    ])
}
pub fn qr_request(profile: &DeviceProfile, computer_name: &str) -> Result<Vec<u8>> {
    p::message(&[
        p::bytes(1, &base_request(profile, 0, 0)?),
        p::bytes(2, &p::buffer(&random::<16>()?)),
        p::uint(3, 0),
        p::bytes(4, text(computer_name, 255, false)?),
    ])
}
pub fn poll_request(profile: &DeviceProfile, identifier: &[u8]) -> Result<Vec<u8>> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let ms = u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())
            .map_err(|_| anyhow::anyhow!("Clock timestamp overflow"))?;
        poll_request_at(profile, identifier, ms)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (profile, identifier);
        bail!("SystemTime::now() is unavailable on wasm32; use poll_request_at with a Clock")
    }
}

/// Build a QR/saved-device poll request using a caller-supplied Unix timestamp
/// in milliseconds (usable on `wasm32-unknown-unknown` with a [`crate::transport::Clock`]).
pub fn poll_request_at(
    profile: &DeviceProfile,
    identifier: &[u8],
    unix_time_ms: u64,
) -> Result<Vec<u8>> {
    ensure!(
        !identifier.is_empty() && identifier.len() <= 4096,
        "Invalid login identifier"
    );
    let timestamp = (u128::from(unix_time_ms) & 0xffffffff) as u64 / 1000;
    p::message(&[
        p::bytes(1, &base_request(profile, 0, 0)?),
        p::bytes(2, &p::buffer(&random::<16>()?)),
        p::bytes(3, identifier),
        p::uint(4, timestamp),
        p::uint(5, 0),
    ])
}
pub struct QrResponse {
    pub image: Vec<u8>,
    pub identifier: Vec<u8>,
    pub notify_key: Vec<u8>,
    pub width: u32,
    pub height: u32,
}
pub fn decode_qr(input: &[u8]) -> Result<QrResponse> {
    let f = p::decode(input)?;
    let code = p::base_code(&f)?;
    ServiceRejected::check(Service::QrLogin, code)?;
    let image = p::unbuffer(p::data(&f, 2)?)?;
    let identifier = p::data(&f, 3)?.to_vec();
    p::scalar(&f, 4)?;
    let notify_key = p::unbuffer(p::data(&f, 5)?)?;
    ensure!(
        !identifier.is_empty()
            && identifier.len() <= 4096
            && !notify_key.is_empty()
            && notify_key.len() <= 1024,
        "Invalid QR state"
    );
    ensure!(
        image.len() >= 33 && image[..8] == *b"\x89PNG\r\n\x1a\n" && image[12..16] == *b"IHDR",
        "Invalid QR image"
    );
    let width = u32::from_be_bytes(image[16..20].try_into()?);
    let height = u32::from_be_bytes(image[20..24].try_into()?);
    ensure!(
        (21..=4096).contains(&width) && (21..=4096).contains(&height),
        "QR image dimensions invalid"
    );
    Ok(QrResponse {
        image,
        identifier,
        notify_key,
        width,
        height,
    })
}
pub struct PollResponse {
    pub status: Option<u32>,
    pub credential3: Option<Vec<u8>>,
    pub credential4: Option<Vec<u8>>,
    pub lan_challenge: bool,
}
pub fn decode_poll(input: &[u8], notify_key: &[u8]) -> Result<PollResponse> {
    let f = p::decode(input)?;
    let code = p::base_code(&f)?;
    ServiceRejected::check(Service::LoginPoll, code)?;
    let Some(pkg) = p::optional_data(&f, 3)? else {
        return Ok(PollResponse {
            status: None,
            credential3: None,
            credential4: None,
            lan_challenge: false,
        });
    };
    let pkg = p::decode(pkg)?;
    let ciphertext = p::unbuffer(p::data(&pkg, 1)?)?;
    p::scalar(&pkg, 2)?;
    let plain = crate::crypto::cbc_decrypt(&ciphertext, notify_key)?;
    let notify = p::decode(&plain)?;
    // LoginQRCodeNotifyData.f17 is an SKBuffer containing
    // LoginQRCodeNonStoreExtNotifyData; its f1 is the risk state.
    let lan_challenge = match p::optional_data(&notify, 17)? {
        Some(buffer) => {
            ensure!(buffer.len() <= 4096, "Login risk extension too large");
            let extension = p::unbuffer(buffer)?;
            let extension = p::decode(&extension)?;
            match p::optional(&extension, 1)? {
                Some(p::Value::Varint(state)) => *state == 11,
                None => false,
                _ => bail!("Invalid login risk state"),
            }
        }
        None => false,
    };
    let status = u32::try_from(p::scalar(&notify, 2)?)?;
    let credential3 = p::optional_data(&notify, 3)?.map(Vec::from);
    let credential4 = p::optional_data(&notify, 4)?.map(Vec::from);
    if status == 2 && !lan_challenge {
        ensure!(
            credential3
                .as_ref()
                .is_some_and(|b| !b.is_empty() && b.len() <= 65536)
                && credential4
                    .as_ref()
                    .is_some_and(|b| !b.is_empty() && b.len() <= 65536),
            "Approved login lacks credentials"
        );
    }
    Ok(PollResponse {
        status: Some(status),
        credential3,
        credential4,
        lan_challenge,
    })
}
pub fn manual_auth(
    profile: &DeviceProfile,
    computer_name: &str,
    c3: &[u8],
    c4: &[u8],
    point: &[u8],
    key_info: &[u8],
) -> Result<Vec<u8>> {
    ensure!(
        !c3.is_empty()
            && !c4.is_empty()
            && c3.len() <= 65536
            && c4.len() <= 65536
            && point.len() == 57
            && point[0] == 4
            && key_info.len() <= 1024 * 1024,
        "Invalid manual auth inputs"
    );
    let rsa = p::message(&[
        p::bytes(1, &p::buffer(&random::<16>()?)),
        p::bytes(
            2,
            &p::message(&[p::int32(1, 713), p::bytes(2, &p::buffer(point))])?,
        ),
        p::bytes(3, c3),
        p::bytes(4, c4),
        p::bytes(5, &[]),
    ])?;
    let wt = p::message(&[p::bytes(1, &[]), p::bytes(4, &p::buffer(&[0]))])?;
    let mut base = vec![p::bytes(2, &wt)];
    if !key_info.is_empty() {
        base.push(p::bytes(5, &p::buffer(key_info)));
    }
    let aes = p::message(&[
        p::bytes(1, &base_request(profile, 0, 1)?),
        p::bytes(2, &p::message(&base)?),
        p::uint(5, 0),
        p::bytes(8, text(computer_name, 255, false)?),
        p::bytes(9, profile.device_type.as_bytes()),
        p::bytes(11, &[]),
        p::int32(13, 1000),
        p::bytes(19, b"0"),
        p::uint(22, 2),
    ])?;
    p::message(&[p::bytes(1, &rsa), p::bytes(2, &aes)])
}
pub fn auto_auth(state: &AccountState, point: &[u8], computer_name: &str) -> Result<Vec<u8>> {
    state.validate()?;
    ensure!(point.len() == 57 && point[0] == 4, "Invalid P224 point");
    let token = p::decode(&state.auto_auth_key)?;
    let part1 = p::unbuffer(p::data(&token, 1)?)?;
    let part2 = p::unbuffer(p::data(&token, 2)?)?;
    ensure!(
        part1.len() == 32 && !part2.is_empty(),
        "Unsupported saved auto-auth token"
    );
    let wt = p::message(&[p::bytes(4, &p::buffer(&[0]))])?;
    let mut base_auth = vec![p::bytes(2, &wt)];
    if !state.key_info.is_empty() {
        base_auth.push(p::bytes(5, &p::buffer(&state.key_info)));
    }
    let aes = p::message(&[
        p::bytes(1, &base_request(&state.device, state.uin, 12)?),
        p::bytes(2, &p::message(&base_auth)?),
        p::bytes(3, &p::buffer(&state.auto_auth_key)),
        p::uint(6, 0),
        p::bytes(9, text(computer_name, 255, true)?),
        p::bytes(10, state.device.device_type.as_bytes()),
        p::bytes(11, b"en"),
        p::bytes(12, &[]),
        p::bytes(19, state.device.device_type.as_bytes()),
    ])?;
    let rsa = p::message(&[
        p::bytes(2, &p::buffer(&part1)),
        p::bytes(
            3,
            &p::message(&[p::int32(1, 713), p::bytes(2, &p::buffer(point))])?,
        ),
    ])?;
    p::message(&[p::bytes(1, &rsa), p::bytes(2, &aes)])
}
pub fn push_login(
    profile: &DeviceProfile,
    username: &str,
    token: &[u8],
    public_key: &[u8],
) -> Result<Vec<u8>> {
    ensure!(
        !token.is_empty() && token.len() <= 1024 * 1024,
        "Missing saved token"
    );
    p::message(&[
        p::bytes(1, &base_request(profile, 0, 0)?),
        p::bytes(2, text(username, 128, false)?),
        p::bytes(4, &random::<32>()?),
        p::bytes(5, &p::buffer(&random::<16>()?)),
        p::uint(6, 3),
        p::bytes(8, &p::buffer(token)),
        p::bytes(10, &p::buffer(public_key)),
        p::uint(12, 1),
        p::bytes(13, b"en"),
        p::uint(14, 0),
        p::uint(15, 0),
    ])
}
pub fn decode_push(input: &[u8]) -> Result<(Vec<u8>, Vec<u8>)> {
    let f = p::decode(input)?;
    let code = p::base_code(&f)?;
    ServiceRejected::check(Service::SavedDeviceLogin, code)?;
    let id = p::data(&f, 2)?.to_vec();
    let key = p::unbuffer(p::data(&f, 3)?)?;
    ensure!(
        id.len() == 20 && key.len() == 16,
        "Unsupported saved-device login state"
    );
    Ok((id, key))
}

#[derive(Clone, Serialize, Deserialize)]
pub struct SyncCommand {
    pub id: i32,
    pub payload: Vec<u8>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct SyncBatch {
    pub code: i32,
    pub flags: u32,
    pub cursor: Vec<u8>,
    pub commands: Vec<SyncCommand>,
    pub continuation: bool,
}
pub fn sync_request(cursor: &[u8], device_type: &str, scene: u32) -> Result<Vec<u8>> {
    ensure!(
        !cursor.is_empty() && cursor.len() <= 65536,
        "Invalid sync cursor"
    );
    p::message(&[
        p::bytes(1, &p::uint(1, 0)),
        p::uint(2, 7),
        p::bytes(3, &p::buffer(cursor)),
        p::uint(4, scene as u64),
        p::bytes(5, text(device_type, 1024, false)?),
        p::uint(9, 0),
    ])
}
pub fn decode_sync(input: &[u8], prior: &[u8]) -> Result<SyncBatch> {
    let f = p::decode(input)?;
    let code = p::scalar(&f, 1)? as u32 as i32;
    if code != -2006 {
        ServiceRejected::check(Service::Sync, code)?;
    }
    let list = p::decode(p::data(&f, 2)?)?;
    let flags = u32::try_from(p::scalar(&f, 3)?)?;
    let incoming = p::unbuffer(p::data(&f, 4)?)?;
    if !incoming.is_empty() {
        decode_cursor(&incoming)?;
    }
    let mut commands = vec![];
    for field in list.iter().filter(|f| f.number == 2) {
        let p::Value::Bytes(v) = &field.value else {
            bail!("Invalid sync command");
        };
        let item = p::decode(v)?;
        commands.push(SyncCommand {
            id: p::scalar(&item, 1)? as u32 as i32,
            payload: p::unbuffer(p::data(&item, 2)?)?,
        });
    }
    ensure!(
        p::scalar(&list, 1)? == commands.len() as u64,
        "Sync command count mismatch"
    );
    let cursor = apply_cursor(prior, &incoming, code)?;
    let sent = if prior.is_empty() { &[0][..] } else { prior };
    let continuation = flags & 7 != 0 && incoming != sent;
    Ok(SyncBatch {
        code,
        flags,
        cursor,
        commands,
        continuation,
    })
}
#[derive(Clone, Serialize, Deserialize)]
pub struct AddMessage {
    pub from: String,
    pub to: String,
    pub peer: String,
    pub sender_id: Option<String>,
    pub outgoing: bool,
    pub server_message_id: Option<String>,
    pub numbered1: i32,
    pub message_type: i32,
    pub content: Vec<u8>,
    pub content_text: Option<String>,
    pub numbered6: u32,
    pub numbered7: u32,
    pub inline_data: Vec<u8>,
    pub created_at: u32,
    pub msgsource: Option<Vec<u8>>,
    pub opaque11: Option<Vec<u8>>,
    pub numbered13: Option<u32>,
    /// Present field 13 correlated to official server_seq on the supported
    /// profile (319 exact joined records). Missing remains unsupported for
    /// official-store projection, never a fabricated sequence zero.
    pub server_sequence: Option<u32>,
    pub raw: Vec<u8>,
}
fn is_group_chat_id(value: &str) -> bool {
    value.ends_with("@chatroom") || value.ends_with("@im.chatroom")
}

/// Decode AddMsg command 5. Fields 6/7 remain numbered. Present field 13 has a
/// bounded official server_seq correlation; this does not enable every message
/// class for official writes. A room's actual sender requires separate, validated
/// group-envelope/member resolution and is deliberately unresolved here.
pub fn decode_add_message(input: &[u8], own_username: &str) -> Result<AddMessage> {
    let f = p::decode(input)?;
    let sk = |n| -> Result<Vec<u8>> {
        let nested = p::decode(p::data(&f, n)?)?;
        Ok(p::optional_data(&nested, 1)?.unwrap_or_default().to_vec())
    };
    let from = String::from_utf8(sk(2)?)?;
    let to = String::from_utf8(sk(3)?)?;
    ensure!(
        !from.is_empty()
            && !to.is_empty()
            && from.len() <= 512
            && to.len() <= 512
            && !own_username.is_empty(),
        "Invalid message identities"
    );
    let message_type = p::scalar(&f, 4)? as u32 as i32;
    let peer = if message_type == 10000 {
        from.clone()
    } else if from == own_username {
        to.clone()
    } else {
        from.clone()
    };
    ensure!(
        from == own_username || to == own_username || is_group_chat_id(&peer),
        "Message does not match account"
    );
    let content = sk(5)?;
    let content_text = String::from_utf8(content.clone()).ok();
    let server_message_id = match p::optional(&f, 12)? {
        Some(p::Value::Varint(v)) => {
            if *v == 0 {
                None
            } else {
                Some(v.to_string())
            }
        }
        None => None,
        _ => bail!("Invalid message server ID"),
    };
    let numbered13 = match p::optional(&f, 13)? {
        Some(p::Value::Varint(v)) => Some(u32::try_from(*v)?),
        None => None,
        _ => bail!("Invalid numbered field13"),
    };
    Ok(AddMessage {
        sender_id: (!is_group_chat_id(&from)).then(|| from.clone()),
        outgoing: from == own_username,
        from,
        to,
        peer,
        server_message_id,
        numbered1: p::scalar(&f, 1)? as u32 as i32,
        message_type,
        content,
        content_text,
        numbered6: u32::try_from(p::scalar(&f, 6)?)?,
        numbered7: u32::try_from(p::scalar(&f, 7)?)?,
        inline_data: p::unbuffer(p::data(&f, 8)?)?,
        created_at: u32::try_from(p::scalar(&f, 9)?)?,
        msgsource: p::optional_data(&f, 10)?.map(Vec::from),
        opaque11: p::optional_data(&f, 11)?.map(Vec::from),
        numbered13,
        server_sequence: numbered13,
        raw: input.to_vec(),
    })
}
pub fn decode_cursor(input: &[u8]) -> Result<Vec<(u32, u32)>> {
    let f = p::decode(input)?;
    u32::try_from(p::scalar(&f, 1)?)?;
    let mut out = vec![];
    for item in f.iter().filter(|f| f.number == 2) {
        let p::Value::Bytes(v) = &item.value else {
            bail!("Invalid cursor entry");
        };
        let nested = p::decode(v)?;
        out.push((
            u32::try_from(p::scalar(&nested, 1)?)?,
            u32::try_from(p::scalar(&nested, 2)?)?,
        ));
    }
    Ok(out)
}
pub fn apply_cursor(prior: &[u8], incoming: &[u8], code: i32) -> Result<Vec<u8>> {
    if code == -2006 {
        return Ok(incoming.to_vec());
    }
    ensure!(code == 0, "Unsupported sync status");
    if incoming.is_empty() {
        return Ok(prior.to_vec());
    }
    if prior.is_empty() {
        return Ok(incoming.to_vec());
    }
    let mut merged = BTreeMap::new();
    for (k, v) in decode_cursor(prior)? {
        merged.entry(k).or_insert(v);
    }
    for (k, v) in decode_cursor(incoming)? {
        let value = merged.entry(k).or_insert(0);
        *value = (*value).max(v);
    }
    let mut out = vec![p::uint(1, merged.len() as u64)];
    for (k, v) in merged {
        out.push(p::bytes(
            2,
            &p::message(&[p::uint(1, k as u64), p::uint(2, v as u64)])?,
        ));
    }
    p::message(&out)
}
#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Heartbeat {
    pub next_interval: u32,
    pub selector: u32,
}
pub fn heartbeat_request(state: &AccountState, cursor: &[u8]) -> Result<Vec<u8>> {
    heartbeat_request_at(state, cursor, unix_time()?)
}

/// Build an authenticated heartbeat request using a caller-supplied Unix
/// timestamp in seconds (usable on `wasm32-unknown-unknown` with a [`crate::transport::Clock`]).
pub fn heartbeat_request_at(
    state: &AccountState,
    cursor: &[u8],
    unix_time_secs: u32,
) -> Result<Vec<u8>> {
    p::message(&[
        p::bytes(1, &base_request(&state.device, state.uin, 0)?),
        p::uint(2, unix_time_secs as u64),
        p::bytes(3, &p::buffer(cursor)),
    ])
}
pub fn decode_heartbeat(input: &[u8]) -> Result<Heartbeat> {
    let f = p::decode(input)?;
    let code = p::base_code(&f)?;
    ServiceRejected::check(Service::Heartbeat, code)?;
    Ok(Heartbeat {
        next_interval: u32::try_from(p::scalar(&f, 2)?)?,
        selector: u32::try_from(p::scalar(&f, 3)?)?,
    })
}

pub fn text_send_request(
    destination: &str,
    content: &str,
    created_at: u32,
    client_id: u32,
) -> Result<Vec<u8>> {
    text_send_request_with_source(destination, content, created_at, client_id, None)
}

/// Encode a CGI `522` (`newsendmsg`) request for a text message with optional `MsgSource`.
pub fn text_send_request_with_source(
    destination: &str,
    content: &str,
    created_at: u32,
    client_id: u32,
    source: Option<&str>,
) -> Result<Vec<u8>> {
    typed_send_request_with_source(destination, content, 1, created_at, client_id, source)
}

/// Encode a CGI `522` (`newsendmsg`) request for a contact-card message (`Type` 42, 66, or 67).
pub fn contact_card_send_request(
    destination: &str,
    content: &str,
    msg_type: u32,
    created_at: u32,
    client_id: u32,
) -> Result<Vec<u8>> {
    ensure!(
        matches!(msg_type, 42 | 66 | 67),
        "Unsupported contact card message type"
    );
    ensure!(
        !content.trim().is_empty(),
        "Contact card content must not be empty"
    );
    typed_send_request_with_source(destination, content, msg_type, created_at, client_id, None)
}

/// Encode a CGI `522` (`newsendmsg`) request with an explicit WeChat message type.
pub fn typed_send_request_with_source(
    destination: &str,
    content: &str,
    msg_type: u32,
    created_at: u32,
    client_id: u32,
    source: Option<&str>,
) -> Result<Vec<u8>> {
    ensure!(
        created_at > 0 && client_id > 0,
        "Invalid send timestamp/client ID"
    );
    let mut fields = vec![
        p::bytes(1, &p::bytes(1, text(destination, 256, false)?)),
        p::bytes(2, text(content, 64 * 1024, false)?),
        p::uint(3, msg_type as u64),
        p::uint(4, created_at as u64),
        p::uint(5, client_id as u64),
    ];
    if let Some(source) = source.filter(|value| !value.is_empty()) {
        fields.push(p::bytes(6, text(source, 256 * 1024, false)?));
    }
    let item = p::message(&fields)?;
    p::message(&[p::uint(1, 1), p::bytes(2, &item)])
}
/// Native SuperFastHash of the persisted task client-ID string. Tail bytes have
/// signed int8 semantics in the supported AMD64 profile. This is not a hash of
/// message content and is not a server idempotency guarantee.
pub fn client_message_id(data: &[u8]) -> u32 {
    if data.is_empty() || data.len() > i32::MAX as usize {
        return 0;
    }
    let word = |i| u16::from_le_bytes([data[i], data[i + 1]]) as u32;
    let signed = |i| data[i] as i8 as i32 as u32;
    let mut h = data.len() as u32;
    let mut p = 0;
    for _ in 0..data.len() / 4 {
        h = h.wrapping_add(word(p));
        let tmp = (word(p + 2) << 11) ^ h;
        h = (h << 16) ^ tmp;
        p += 4;
        h = h.wrapping_add(h >> 11);
    }
    match data.len() & 3 {
        3 => {
            h = h.wrapping_add(word(p));
            h = (h << 16) ^ h ^ (signed(p + 2) << 18);
            h = h.wrapping_add(h >> 11);
        }
        2 => {
            h = h.wrapping_add(word(p));
            h ^= h << 11;
            h = h.wrapping_add(h >> 17);
        }
        1 => {
            h = h.wrapping_add(signed(p));
            h ^= h << 10;
            h = h.wrapping_add(h >> 1);
        }
        _ => {}
    }
    h ^= h << 3;
    h = h.wrapping_add(h >> 5);
    h ^= h << 4;
    h = h.wrapping_add(h >> 17);
    h ^= h << 25;
    h.wrapping_add(h >> 6)
}
#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct TextSendResult {
    pub accepted: bool,
    pub outer_code: i32,
    pub item_code: Option<i32>,
    pub server_message_id: Option<String>,
    pub returned_destination_matches: bool,
    pub returned_client_id_matches: bool,
}
pub fn decode_text_send(input: &[u8], destination: &str, client_id: u32) -> Result<TextSendResult> {
    let f = p::decode(input)?;
    let code = p::base_code(&f)?;
    let declared = p::scalar(&f, 2)?;
    if code != 0 {
        return Ok(TextSendResult {
            accepted: false,
            outer_code: code,
            item_code: None,
            server_message_id: None,
            returned_destination_matches: false,
            returned_client_id_matches: false,
        });
    }
    let list: Vec<_> = f.iter().filter(|f| f.number == 3).collect();
    ensure!(
        declared == 1 && list.len() == 1,
        "Send response cardinality differs"
    );
    let p::Value::Bytes(raw) = &list[0].value else {
        bail!("Invalid send response");
    };
    let item = p::decode(raw)?;
    let item_code = p::scalar(&item, 1)? as u32 as i32;
    let returned = p::decode(p::data(&item, 2)?)?;
    let dest = p::data(&returned, 1)?;
    for n in 3..=7 {
        u32::try_from(p::scalar(&item, n)?)?;
    }
    let id = if item_code == 0 {
        let id = p::scalar(&item, 8)?;
        ensure!(id != 0, "Accepted send has no server ID");
        Some(id.to_string())
    } else {
        None
    };
    Ok(TextSendResult {
        accepted: item_code == 0,
        outer_code: code,
        item_code: Some(item_code),
        server_message_id: id,
        returned_destination_matches: dest == destination.as_bytes(),
        returned_client_id_matches: p::scalar(&item, 4)? == client_id as u64,
    })
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ContactRecord {
    pub username: String,
    pub nickname: Option<String>,
    pub remark: Option<String>,
    pub alias: Option<String>,
    pub large_avatar_url: Option<String>,
    pub small_avatar_url: Option<String>,
    pub raw: Vec<u8>,
}
pub fn contact_request(state: &AccountState, usernames: &[String]) -> Result<Vec<u8>> {
    ensure!(
        !usernames.is_empty() && usernames.len() <= 2,
        "Supported contact batch is 1 or 2 identities"
    );
    let mut seen = HashSet::new();
    let mut fields = vec![
        p::bytes(1, &base_request(&state.device, state.uin, 0)?),
        p::uint(2, usernames.len() as u64),
    ];
    for user in usernames {
        ensure!(seen.insert(user), "Duplicate requested contact");
        fields.push(p::bytes(3, &p::bytes(1, text(user, 256, false)?)));
    }
    fields.extend([p::uint(4, 0), p::uint(6, 0)]);
    p::message(&fields)
}
fn raw_text(bytes: &[u8]) -> Result<String> {
    Ok(std::str::from_utf8(bytes)?.to_string())
}
fn skstring(f: &[p::Field], n: u32) -> Result<Option<String>> {
    let Some(v) = p::optional_data(f, n)? else {
        return Ok(None);
    };
    let nested = p::decode(v)?;
    Ok(Some(raw_text(
        p::optional_data(&nested, 1)?.unwrap_or_default(),
    )?))
}
pub fn decode_contact_record(raw: &[u8]) -> Result<ContactRecord> {
    let f = p::decode(raw)?;
    let username = skstring(&f, 1)?.ok_or_else(|| anyhow::anyhow!("Contact has no identity"))?;
    ensure!(!username.is_empty(), "Empty contact identity");
    let direct =
        |n| -> Result<Option<String>> { p::optional_data(&f, n)?.map(raw_text).transpose() };
    Ok(ContactRecord {
        username,
        nickname: skstring(&f, 2)?,
        remark: skstring(&f, 10)?,
        alias: direct(30)?,
        large_avatar_url: direct(39)?,
        small_avatar_url: direct(40)?,
        raw: raw.to_vec(),
    })
}
#[derive(Clone, Serialize, Deserialize)]
pub struct ContactLookup {
    pub contacts: Vec<ContactRecord>,
    pub results: Vec<i32>,
}
fn contact_result_code(value: u64) -> Result<i32> {
    let signed = value as u32 as i32;
    ensure!(
        value <= u32::MAX as u64 || (signed < 0 && value == signed as i64 as u64),
        "Invalid per-contact int32 result"
    );
    Ok(signed)
}
pub fn decode_contacts(input: &[u8], requested: &[String]) -> Result<ContactLookup> {
    ensure!(
        input.len() <= crate::MAX_MESSAGE_BYTES,
        "Contact response exceeds bound"
    );
    let f = p::decode(input)?;
    let code = p::base_code(&f)?;
    ServiceRejected::check(Service::Contact, code)?;
    let mut slots = vec![];
    let mut results = vec![];
    for field in &f {
        match (field.number, &field.value) {
            (3, p::Value::Bytes(raw)) => slots.push(raw.as_slice()),
            (4, p::Value::Varint(n)) => results.push(contact_result_code(*n)?),
            (4, p::Value::Bytes(raw)) => {
                let mut offset = 0;
                while offset < raw.len() {
                    results.push(contact_result_code(p::read_varint(raw, &mut offset)?)?);
                }
            }
            (3 | 4, _) => bail!("Invalid contact response field"),
            _ => {}
        }
    }
    // The declared count includes default ModContact placeholders for rejected
    // slots. Count the wire slots before interpreting their contact identities.
    ensure!(
        p::scalar(&f, 2)? == slots.len() as u64 && slots.len() <= requested.len(),
        "Contact count mismatch"
    );
    ensure!(
        results.is_empty() || results.len() == requested.len(),
        "Contact result count mismatch"
    );
    let aligned = slots.len() == requested.len() && results.len() == requested.len();
    let mut contacts = vec![];
    let mut seen = HashSet::new();
    let mut omitted_unavailable = false;
    for (index, raw) in slots.iter().enumerate() {
        let fields = p::decode(raw)?;
        let identity = p::optional_data(&fields, 1)?;
        // Observed service code1 accompanies an explicitly present, empty
        // SKString slot. It rejects this lookup; it does not prove deletion or
        // permanent unavailability. Other empty/missing/unknown cases fail.
        if identity == Some(&[][..]) && aligned && results[index] == 1 {
            omitted_unavailable = true;
            continue;
        }
        let record = decode_contact_record(raw)?;
        ensure!(
            requested.contains(&record.username) && seen.insert(record.username.clone()),
            "Unrequested or duplicate contact"
        );
        contacts.push((index, record));
    }
    if omitted_unavailable {
        ensure!(
            contacts
                .iter()
                .all(|(index, record)| requested.get(*index) == Some(&record.username)),
            "Unavailable contact slot alignment mismatch"
        );
    }
    Ok(ContactLookup {
        contacts: contacts.into_iter().map(|(_, record)| record).collect(),
        results,
    })
}

#[derive(Clone, Serialize, Deserialize)]
pub struct RoomMember {
    pub username: String,
    pub nickname: Option<String>,
    pub room_display_name: Option<String>,
    pub raw: Vec<u8>,
    #[serde(default)]
    pub flags: u32,
    #[serde(default)]
    pub opaque: Option<Vec<u8>>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct RoomRoster {
    pub room_id: String,
    pub version: u32,
    pub members: Vec<RoomMember>,
    #[serde(default)]
    pub full_member_ids: Option<Vec<String>>,
    #[serde(default)]
    pub owner: Option<String>,
    /// None preserves the cached list; Some replaces it, including an empty list.
    #[serde(default)]
    pub administrator_ids: Option<Vec<String>>,
}
pub fn room_request(state: &AccountState, room_id: &str, version: u32) -> Result<Vec<u8>> {
    ensure!(room_id.ends_with("@chatroom"), "Invalid room identity");
    p::message(&[
        p::bytes(1, &base_request(&state.device, state.uin, 0)?),
        p::bytes(2, text(room_id, 256, false)?),
        p::uint(3, version as u64),
    ])
}
pub fn decode_room(input: &[u8], room_id: &str) -> Result<RoomRoster> {
    let f = p::decode(input)?;
    let code = p::base_code(&f)?;
    ServiceRejected::check(Service::Room, code)?;
    if let Some(echo) = p::optional_data(&f, 2)? {
        ensure!(echo == room_id.as_bytes(), "Foreign room reply");
    }
    let version = u32::try_from(p::scalar(&f, 3)?)?;
    let member_data = p::decode(p::data(&f, 4)?)?;
    let mut members = vec![];
    let mut seen = HashSet::new();
    for field in member_data.iter().filter(|f| f.number == 2) {
        let p::Value::Bytes(raw) = &field.value else {
            bail!("Invalid member field");
        };
        let m = p::decode(raw)?;
        let username = raw_text(p::data(&m, 1)?)?;
        ensure!(
            !username.is_empty() && seen.insert(username.clone()),
            "Invalid member identity"
        );
        members.push(RoomMember {
            username,
            nickname: p::optional_data(&m, 2)?.map(raw_text).transpose()?,
            room_display_name: p::optional_data(&m, 3)?.map(raw_text).transpose()?,
            raw: raw.clone(),
            flags: u32::try_from(p::scalar(&m, 6)?)?,
            opaque: p::optional_data(&m, 7)?.map(Vec::from),
        });
    }
    match p::optional(&member_data, 1)? {
        Some(p::Value::Varint(n)) => ensure!(*n == members.len() as u64, "Member count mismatch"),
        None => {}
        _ => bail!("Invalid member count"),
    }
    let mut full_ids = vec![];
    let mut full_seen = HashSet::new();
    for field in f.iter().filter(|v| v.number == 7) {
        let p::Value::Bytes(raw) = &field.value else {
            bail!("Invalid full member identity");
        };
        let name = raw_text(p::data(&p::decode(raw)?, 1)?)?;
        ensure!(
            !name.is_empty()
                && name.len() <= 256
                && !name.chars().any(|c| c.is_control() || c.is_whitespace())
                && full_seen.insert(name.clone())
                && full_ids.len() < 10000,
            "Invalid full member identity"
        );
        full_ids.push(name);
    }
    let full_member_ids = match p::optional(&f, 6)? {
        Some(p::Value::Varint(n)) => {
            ensure!(
                u32::try_from(*n)? as usize == full_ids.len(),
                "Full member count mismatch"
            );
            Some(full_ids)
        }
        None if full_ids.is_empty() => None,
        _ => bail!("Invalid full member count"),
    };
    let administrator_control = match p::optional(&f, 8)? {
        None => 0,
        Some(p::Value::Varint(value)) => u32::try_from(*value)?,
        _ => bail!("Invalid administrator control"),
    };
    let mut administrator_ids = vec![];
    let mut administrator_seen = HashSet::new();
    for (index, field) in f.iter().filter(|v| v.number == 9).enumerate() {
        ensure!(index < 10000, "Excessive administrator identities");
        let p::Value::Bytes(raw) = &field.value else {
            bail!("Invalid administrator identity");
        };
        let nested = p::decode(raw)?;
        let name = raw_text(p::optional_data(&nested, 1)?.unwrap_or_default())?;
        // Empty SKString entries are sentinels, not administrator identities.
        if name.is_empty() {
            continue;
        }
        ensure!(
            name.len() <= 256
                && !name.chars().any(|c| c.is_control() || c.is_whitespace())
                && administrator_seen.insert(name.clone()),
            "Invalid administrator identity"
        );
        administrator_ids.push(name);
    }
    // The supported native consumer uses field 8 as a nonzero replacement
    // control, not as a count of the field 9 SKString entries.
    let administrator_ids = (administrator_control != 0).then_some(administrator_ids);
    let owner = p::optional_data(&f, 5)?
        .map(raw_text)
        .transpose()?
        .filter(|s| !s.is_empty());
    Ok(RoomRoster {
        room_id: room_id.to_string(),
        version,
        members,
        full_member_ids,
        owner,
        administrator_ids,
    })
}

#[derive(Clone, Serialize, Deserialize)]
pub struct InitContactPage {
    pub contact_sequence: u32,
    pub room_sequence: u32,
    pub more: bool,
    pub usernames: Vec<String>,
}
pub fn init_contacts_request(
    username: &str,
    contact_sequence: u32,
    room_sequence: u32,
) -> Result<Vec<u8>> {
    p::message(&[
        p::bytes(1, text(username, 256, false)?),
        p::uint(2, contact_sequence as u64),
        p::uint(3, room_sequence as u64),
    ])
}
pub fn decode_init_contacts(input: &[u8]) -> Result<InitContactPage> {
    let f = p::decode(input)?;
    let code = p::base_code(&f)?;
    ServiceRejected::check(Service::ContactBootstrap, code)?;
    let optional_scalar = |n| -> Result<u32> {
        match p::optional(&f, n)? {
            Some(p::Value::Varint(v)) => Ok(u32::try_from(*v)?),
            None => Ok(0),
            _ => bail!("Invalid contact cursor field"),
        }
    };
    let mut seen = HashSet::new();
    let mut usernames = vec![];
    for field in f.iter().filter(|f| f.number == 5) {
        let p::Value::Bytes(raw) = &field.value else {
            bail!("Invalid contact identifier");
        };
        let user = raw_text(raw)?;
        ensure!(
            !user.is_empty()
                && user.len() <= 512
                && !user.chars().any(|c| c.is_control() || c.is_whitespace())
                && seen.insert(user.clone())
                && usernames.len() < 10000,
            "Invalid contact bootstrap identity"
        );
        usernames.push(user);
    }
    Ok(InitContactPage {
        contact_sequence: optional_scalar(2)?,
        room_sequence: optional_scalar(3)?,
        more: optional_scalar(4)? != 0,
        usernames,
    })
}
#[derive(Clone, Serialize, Deserialize)]
pub struct AvatarBytes {
    pub username: String,
    pub bytes: Vec<u8>,
}
pub fn avatar_request(state: &AccountState, usernames: &[String]) -> Result<Vec<u8>> {
    ensure!(
        !usernames.is_empty() && usernames.len() <= 2,
        "Supported avatar batch is 1 or 2 identities"
    );
    let mut parts = vec![
        p::bytes(1, &base_request(&state.device, state.uin, 0)?),
        p::uint(2, usernames.len() as u64),
    ];
    let mut seen = HashSet::new();
    for user in usernames {
        ensure!(seen.insert(user), "Duplicate avatar identity");
        parts.push(p::bytes(3, &p::bytes(1, text(user, 256, false)?)));
    }
    p::message(&parts)
}
/// Returns exact bounded bytes. The service must fully decode the image before
/// treating this response as a displayable avatar or storing an image mime type.
pub fn decode_avatars(input: &[u8], requested: &[String]) -> Result<Vec<AvatarBytes>> {
    let f = p::decode(input)?;
    let code = p::base_code(&f)?;
    ServiceRejected::check(Service::Avatar, code)?;
    let mut out = vec![];
    let mut seen = HashSet::new();
    for field in f.iter().filter(|f| f.number == 3) {
        let p::Value::Bytes(raw) = &field.value else {
            bail!("Invalid avatar item");
        };
        let pair = p::decode(raw)?;
        let username =
            skstring(&pair, 2)?.ok_or_else(|| anyhow::anyhow!("Missing avatar identity"))?;
        ensure!(
            requested.contains(&username) && seen.insert(username.clone()),
            "Foreign or duplicate avatar"
        );
        let bytes = p::unbuffer(p::data(&pair, 1)?)?;
        ensure!(
            !bytes.is_empty() && bytes.len() <= 2 * 1024 * 1024,
            "Avatar bytes outside limit"
        );
        out.push(AvatarBytes { username, bytes });
    }
    ensure!(
        p::scalar(&f, 2)? == out.len() as u64 && out.len() <= requested.len(),
        "Avatar count mismatch"
    );
    Ok(out)
}
#[derive(Clone, Serialize, Deserialize)]
pub struct VoiceChunk {
    pub offset: u32,
    pub next_offset: u32,
    pub total_length: u32,
    pub complete: bool,
    pub bytes: Vec<u8>,
    pub echoed_server_id: Option<String>,
    pub offset_matches: bool,
}
fn voice_range(total: u32, offset: u32) -> Result<u32> {
    ensure!(
        total > 0 && total <= crate::MAX_MESSAGE_BYTES as u32 && offset < total,
        "Invalid voice range"
    );
    Ok((total - offset).min(32768))
}
pub fn voice_request(
    state: &AccountState,
    server_id: u64,
    total: u32,
    offset: u32,
) -> Result<Vec<u8>> {
    ensure!(server_id != 0, "Missing voice server ID");
    let length = voice_range(total, offset)?;
    p::message(&[
        p::uint(1, 0),
        p::uint(2, offset as u64),
        p::uint(3, length as u64),
        p::bytes(5, &base_request(&state.device, state.uin, 0)?),
        p::uint(6, server_id),
    ])
}
pub fn decode_voice(input: &[u8], server_id: u64, total: u32, offset: u32) -> Result<VoiceChunk> {
    let _requested = voice_range(total, offset)?;
    let f = p::decode(input)?;
    let base = p::decode(p::data(&f, 9)?)?;
    let code = p::scalar(&base, 1)? as u32 as i32;
    ServiceRejected::check(Service::Voice, code)?;
    if matches!(p::optional(&f, 10)?, Some(p::Value::Varint(1))) {
        bail!("voice_cancelled");
    }
    // Official clients read the payload bytes directly without requiring
    // `SKBuiltinBuffer_t.iLen` to match `Buffer.len()`, and tolerate length
    // drift or empty trailing chunks when the server transcodes audio.
    let bytes = match p::optional_data(&f, 7)? {
        Some(buf) => {
            let inner = p::decode(buf)?;
            p::optional_data(&inner, 2)?.unwrap_or_default().to_vec()
        }
        None => Vec::new(),
    };
    ensure!(
        bytes.len() <= crate::MAX_MESSAGE_BYTES,
        "Voice response length invalid"
    );
    let echoed = match p::optional(&f, 11)? {
        Some(p::Value::Varint(id)) if *id != 0 => Some(*id),
        Some(p::Value::Varint(0)) | None => None,
        _ => bail!("Invalid voice server ID echo"),
    };
    ensure!(
        echoed.is_none_or(|id| id == server_id),
        "Foreign voice server ID"
    );
    let chunk_len =
        u32::try_from(bytes.len()).map_err(|_| anyhow::anyhow!("Voice chunk overflow"))?;
    let next_offset = offset
        .checked_add(chunk_len)
        .filter(|&n| n <= crate::MAX_MESSAGE_BYTES as u32)
        .ok_or_else(|| anyhow::anyhow!("Voice chunk overflow"))?;
    let offset_matches = match p::optional(&f, 2)? {
        Some(p::Value::Varint(v)) => *v == u64::from(offset),
        None => true,
        _ => false,
    };
    Ok(VoiceChunk {
        offset,
        next_offset,
        total_length: total.max(next_offset),
        complete: !bytes.is_empty() && next_offset >= total,
        bytes,
        echoed_server_id: echoed.map(|v| v.to_string()),
        offset_matches,
    })
}

const MAX_APP_ATTACH_BYTES: usize = 1024 * 1024;

/// Parameters for one `/cgi-bin/micromsg-bin/downloadappattach` chunk request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppAttachRequest {
    /// Application ID from `<appmsg appid="...">`, empty when absent.
    pub app_id: String,
    /// SDK version from `<appmsg sdkver="...">`, `0` when absent.
    pub sdk_version: u32,
    /// Media/attachment ID from `<appattach><attachid>`, empty for stubs without `<appattach>`.
    pub media_id: String,
    /// Conversation peer (`talker`), including `...@chatroom` for group messages.
    pub username: String,
    /// Advertised or previously reported total byte length (`0` on the first request when omitted).
    pub total_length: u32,
    /// Byte offset to fetch next, starting at `0`.
    pub start_pos: u32,
    /// Application message subtype (`40` for oversized-XML stubs).
    pub app_type: u32,
    /// Server message ID (`NewMsgId`).
    pub server_message_id: u64,
}

/// One verified chunk returned by `/cgi-bin/micromsg-bin/downloadappattach`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppAttachChunk {
    /// Requested byte offset for this chunk.
    pub start_pos: u32,
    /// Byte offset for the following chunk request (`start_pos + bytes.len()`).
    pub next_pos: u32,
    /// Authoritative total byte length reported by the server.
    pub total_length: u32,
    /// Whether `next_pos == total_length`.
    pub complete: bool,
    /// Raw downloaded payload bytes for this chunk.
    pub bytes: Vec<u8>,
}

/// Encode a `DownloadAppAttachRequest` protobuf for CGI `221`.
pub fn app_attach_request(state: &AccountState, request: &AppAttachRequest) -> Result<Vec<u8>> {
    ensure!(
        request.server_message_id != 0,
        "Missing app attachment server ID"
    );
    ensure!(
        !request.username.is_empty()
            && request.username.len() <= 512
            && !request.username.contains('\0'),
        "Invalid app attachment peer"
    );
    ensure!(
        request.app_id.len() <= 512
            && !request.app_id.contains('\0')
            && request.media_id.len() <= 2048
            && !request.media_id.contains('\0'),
        "Invalid app attachment metadata"
    );
    ensure!(
        (request.total_length as usize) <= MAX_APP_ATTACH_BYTES
            && (request.total_length == 0 || request.start_pos < request.total_length),
        "Invalid app attachment range"
    );
    ensure!(
        request.total_length != 0 || request.start_pos == 0,
        "Invalid app attachment start position"
    );
    p::message(&[
        p::bytes(1, &base_request(&state.device, state.uin, 0)?),
        p::bytes(2, request.app_id.as_bytes()),
        p::uint(3, request.sdk_version as u64),
        p::bytes(4, request.media_id.as_bytes()),
        p::bytes(5, request.username.as_bytes()),
        p::uint(6, request.total_length as u64),
        p::uint(7, request.start_pos as u64),
        p::uint(8, 0),
        p::uint(11, request.app_type as u64),
        p::uint(13, request.server_message_id),
    ])
}

/// Decode and validate a `DownloadAppAttachResponse` protobuf from CGI `221`.
pub fn decode_app_attach(input: &[u8], request: &AppAttachRequest) -> Result<AppAttachChunk> {
    let f = p::decode(input)?;
    let code = p::base_code(&f)?;
    ServiceRejected::check(Service::AppAttachment, code)?;
    let total_length = u32::try_from(p::scalar(&f, 5)?)?;
    ensure!(
        total_length > 0 && (total_length as usize) <= MAX_APP_ATTACH_BYTES,
        "App attachment total length invalid ({total_length})"
    );
    if request.start_pos > 0 && request.total_length > 0 {
        ensure!(
            total_length == request.total_length,
            "App attachment total length changed ({total_length} != {})",
            request.total_length
        );
    }
    match p::optional(&f, 6)? {
        Some(p::Value::Varint(start)) => {
            let echoed_start = u32::try_from(*start)?;
            ensure!(
                echoed_start == request.start_pos,
                "App attachment start position mismatch ({echoed_start} != {})",
                request.start_pos
            );
        }
        Some(_) => bail!("Invalid app attachment start position"),
        None => {}
    }
    let bytes = p::unbuffer(p::data(&f, 8)?)?;
    ensure!(
        !bytes.is_empty() && bytes.len() <= MAX_APP_ATTACH_BYTES,
        "App attachment chunk length invalid ({})",
        bytes.len()
    );
    match p::optional(&f, 7)? {
        Some(p::Value::Varint(data_len)) => {
            ensure!(
                *data_len == bytes.len() as u64,
                "App attachment data length mismatch ({data_len} != {})",
                bytes.len()
            );
        }
        Some(_) => bail!("Invalid app attachment data length"),
        None => {}
    }
    let chunk_len = u32::try_from(bytes.len())?;
    let next_pos = request
        .start_pos
        .checked_add(chunk_len)
        .ok_or_else(|| anyhow::anyhow!("App attachment offset overflow"))?;
    ensure!(next_pos <= total_length, "App attachment chunk overflow");
    Ok(AppAttachChunk {
        start_pos: request.start_pos,
        next_pos,
        total_length,
        complete: next_pos == total_length,
        bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn room_delta_count_is_independent_of_complete_identity_list() {
        let member = p::message(&[
            p::bytes(1, b"changed"),
            p::uint(6, 0x2000),
            p::bytes(7, b"opaque"),
        ])
        .unwrap();
        let roster = |nested: Vec<u8>, extra: Vec<Vec<u8>>| {
            let mut fields = vec![
                p::bytes(1, &p::uint(1, 0)),
                p::uint(3, 7),
                p::bytes(4, &nested),
            ];
            fields.extend(extra);
            p::message(&fields).unwrap()
        };
        let nested = p::message(&[p::uint(1, 1), p::bytes(2, &member)]).unwrap();
        let full = vec![
            p::uint(6, 2),
            p::bytes(7, &p::bytes(1, b"changed")),
            p::bytes(7, &p::bytes(1, b"unchanged")),
        ];
        let decoded = decode_room(&roster(nested.clone(), full.clone()), "room@chatroom").unwrap();
        assert_eq!(decoded.members.len(), 1);
        assert_eq!(decoded.members[0].flags, 0x2000);
        assert_eq!(
            decoded.members[0].opaque.as_deref(),
            Some(b"opaque".as_slice())
        );
        assert_eq!(decoded.full_member_ids.unwrap(), ["changed", "unchanged"]);
        assert!(decode_room(
            &roster(nested.clone(), vec![p::uint(6, 2)]),
            "room@chatroom"
        )
        .is_err());
        assert!(decode_room(&roster(p::bytes(1, b"wrong type"), vec![]), "room@chatroom").is_err());
        assert!(decode_room(
            &roster(p::bytes(2, &p::bytes(1, b"missing-flags")), vec![]),
            "room@chatroom"
        )
        .is_err());
        let mut administrator_clear = full;
        administrator_clear.push(p::uint(8, 1));
        assert_eq!(
            decode_room(
                &roster(nested.clone(), administrator_clear),
                "room@chatroom"
            )
            .unwrap()
            .administrator_ids,
            Some(vec![])
        );
        assert!(decode_room(&roster(nested, vec![]), "room@chatroom")
            .unwrap()
            .full_member_ids
            .is_none());
    }

    fn room_administrator_fixture(extra: &[u8]) -> Vec<u8> {
        // CGI551 response: BaseResponse{ret=0}, version=7,
        // ChatRoomMemberData{member_count=0}. These tags are independent of
        // the codec under test and retain an empty changed-member list.
        let mut raw = vec![0x0a, 0x02, 0x08, 0x00, 0x18, 0x07, 0x22, 0x02, 0x08, 0x00];
        raw.extend_from_slice(extra);
        raw
    }

    #[test]
    fn room_administrator_control_replaces_list_without_count_semantics() {
        // Field 8=42; repeated field 9 SKString values: alice, empty, bob.
        // The native consumer filters empty strings and replaces the list
        // whenever field 8 is nonzero, without comparing it to a count.
        let raw = room_administrator_fixture(&[
            0x40, 0x2a, 0x4a, 0x07, 0x0a, 0x05, b'a', b'l', b'i', b'c', b'e', 0x4a, 0x00, 0x4a,
            0x05, 0x0a, 0x03, b'b', b'o', b'b',
        ]);
        let roster = decode_room(&raw, "room@chatroom").unwrap();
        assert_eq!(roster.administrator_ids.unwrap(), ["alice", "bob"]);
        assert!(roster.members.is_empty());
        assert!(roster.full_member_ids.is_none());
    }

    #[test]
    fn room_administrator_absent_or_zero_control_preserves_list() {
        for extra in [
            vec![],
            vec![0x40, 0x00],
            vec![0x4a, 0x07, 0x0a, 0x05, b'a', b'l', b'i', b'c', b'e'],
            vec![
                0x40, 0x00, 0x4a, 0x07, 0x0a, 0x05, b'a', b'l', b'i', b'c', b'e',
            ],
        ] {
            assert!(
                decode_room(&room_administrator_fixture(&extra), "room@chatroom")
                    .unwrap()
                    .administrator_ids
                    .is_none()
            );
        }
        // Persisted metadata receipts from before this field was understood
        // preserve the cached administrator list when deserialized.
        let old: RoomRoster = serde_json::from_value(serde_json::json!({
            "room_id":"room@chatroom", "version":7, "members":[]
        }))
        .unwrap();
        assert!(old.administrator_ids.is_none());
    }

    #[test]
    fn room_administrator_control_clears_absent_and_empty_entries() {
        for extra in [
            vec![0x40, 0x01],
            vec![0x40, 0x01, 0x4a, 0x00],
            vec![0x40, 0x01, 0x4a, 0x02, 0x0a, 0x00],
        ] {
            assert_eq!(
                decode_room(&room_administrator_fixture(&extra), "room@chatroom")
                    .unwrap()
                    .administrator_ids,
                Some(vec![])
            );
        }
    }

    #[test]
    fn room_administrator_fields_reject_malformed_and_unbounded_values() {
        let string = |value: &[u8]| p::bytes(9, &p::bytes(1, value));
        let repeated = string(b"alice");
        for extra in [
            p::bytes(8, &[]),
            p::uint(8, u64::from(u32::MAX) + 1),
            [p::uint(8, 1), p::uint(8, 1)].concat(),
            p::uint(9, 1),
            p::bytes(9, &[0x0a, 0x01]),
            p::bytes(9, &p::uint(1, 1)),
            p::bytes(9, &[p::bytes(1, b"a"), p::bytes(1, b"b")].concat()),
            string(&[0xff]),
            string(b"alice bob"),
            string(b"alice\n"),
            string(&[b'a'; 257]),
            [repeated.clone(), repeated].concat(),
            p::bytes(9, &[]).repeat(10001),
        ] {
            assert!(decode_room(&room_administrator_fixture(&extra), "room@chatroom").is_err());
        }
    }
    fn cursor(k: u64, v: u64) -> Vec<u8> {
        p::message(&[
            p::uint(1, 1),
            p::bytes(2, &p::message(&[p::uint(1, k), p::uint(2, v)]).unwrap()),
        ])
        .unwrap()
    }
    #[test]
    fn explicit_code1_contact_slot_does_not_hide_successful_neighbor() {
        let requested = vec!["unavailable".into(), "available".into()];
        let empty = p::bytes(1, &[]);
        let available = p::bytes(1, &p::bytes(1, b"available"));
        for codes in [
            p::bytes(4, &[1, 0]),
            p::message(&[p::uint(4, 1), p::uint(4, 0)]).unwrap(),
        ] {
            let raw = p::message(&[
                p::bytes(1, &p::uint(1, 0)),
                p::uint(2, 2),
                p::bytes(3, &empty),
                p::bytes(3, &available),
                codes,
            ])
            .unwrap();
            let result = decode_contacts(&raw, &requested).unwrap();
            assert_eq!(result.results, vec![1, 0]);
            assert_eq!(result.contacts.len(), 1);
            assert_eq!(result.contacts[0].username, "available");
            assert!(decode_contact_record(&empty).is_err());
        }
    }
    #[test]
    fn contact_result_overflow_cannot_alias_success_or_unavailable() {
        let requested = vec!["unavailable".into(), "available".into()];
        let empty = p::bytes(1, &[]);
        let available = p::bytes(1, &p::bytes(1, b"available"));
        for overflow in [1u64 << 32, (1u64 << 32) + 1, (1u64 << 32) + u32::MAX as u64] {
            let packed = p::uint(1, overflow)[1..].to_vec();
            for codes in [
                p::message(&[p::uint(4, overflow), p::uint(4, 0)]).unwrap(),
                p::bytes(4, &[packed.as_slice(), &[0]].concat()),
            ] {
                let raw = p::message(&[
                    p::bytes(1, &p::uint(1, 0)),
                    p::uint(2, 2),
                    p::bytes(3, &empty),
                    p::bytes(3, &available),
                    codes,
                ])
                .unwrap();
                assert!(decode_contacts(&raw, &requested).is_err());
            }
        }
        assert_eq!(contact_result_code(0).unwrap(), 0);
        assert_eq!(contact_result_code(1).unwrap(), 1);
        assert_eq!(contact_result_code(u32::MAX as u64).unwrap(), -1);
        assert_eq!(contact_result_code(u64::MAX).unwrap(), -1);
        assert_eq!(
            contact_result_code(i32::MIN as i64 as u64).unwrap(),
            i32::MIN
        );
    }
    #[test]
    fn unexplained_empty_contact_slots_and_unproved_alignment_remain_errors() {
        let ids = vec!["unavailable".into(), "available".into()];
        let empty = p::bytes(1, &[]);
        let available = p::bytes(1, &p::bytes(1, b"available"));
        for codes in [vec![], p::bytes(4, &[0, 0]), p::bytes(4, &[2, 0])] {
            let raw = p::message(&[
                p::bytes(1, &p::uint(1, 0)),
                p::uint(2, 2),
                p::bytes(3, &empty),
                p::bytes(3, &available),
                codes,
            ])
            .unwrap();
            assert!(decode_contacts(&raw, &ids).is_err());
        }
        let partial = p::message(&[
            p::bytes(1, &p::uint(1, 0)),
            p::uint(2, 1),
            p::bytes(3, &empty),
            p::bytes(4, &[1, 0]),
        ])
        .unwrap();
        assert!(decode_contacts(&partial, &ids).is_err());
        let wrong = p::message(&[
            p::bytes(1, &p::uint(1, 0)),
            p::uint(2, 2),
            p::bytes(3, &empty),
            p::bytes(3, &p::bytes(1, &p::bytes(1, b"unavailable"))),
            p::bytes(4, &[1, 0]),
        ])
        .unwrap();
        assert!(decode_contacts(&wrong, &ids).is_err());
        let absent = p::message(&[
            p::bytes(1, &p::uint(1, 0)),
            p::uint(2, 2),
            p::bytes(3, &[]),
            p::bytes(3, &available),
            p::bytes(4, &[1, 0]),
        ])
        .unwrap();
        assert!(decode_contacts(&absent, &ids).is_err());
    }
    #[test]
    fn cursor_merge_and_reset() {
        assert_eq!(
            decode_cursor(&apply_cursor(&cursor(1, 9), &cursor(1, 2), 0).unwrap()).unwrap(),
            vec![(1, 9)]
        );
        assert_eq!(
            apply_cursor(&cursor(1, 9), &cursor(1, 2), -2006).unwrap(),
            cursor(1, 2)
        );
        assert!(apply_cursor(&[], &[], 3).is_err());
    }
    #[test]
    fn send_u64_ids_lossless() {
        let item = p::message(&[
            p::uint(1, 0),
            p::bytes(2, &p::bytes(1, b"filehelper")),
            p::uint(3, 0),
            p::uint(4, 99),
            p::uint(5, 0),
            p::uint(6, 0),
            p::uint(7, 0),
            p::uint(8, u64::MAX),
        ])
        .unwrap();
        let response = p::message(&[
            p::bytes(1, &p::uint(1, 0)),
            p::uint(2, 1),
            p::bytes(3, &item),
        ])
        .unwrap();
        assert_eq!(
            decode_text_send(&response, "filehelper", 99)
                .unwrap()
                .server_message_id,
            Some(u64::MAX.to_string())
        );
    }
    #[test]
    fn foreign_room_rejected() {
        let response = p::message(&[
            p::bytes(1, &p::uint(1, 0)),
            p::bytes(2, b"foreign@chatroom"),
            p::uint(3, 0),
            p::bytes(4, &p::uint(1, 0)),
        ])
        .unwrap();
        assert!(decode_room(&response, "known@chatroom").is_err());
    }
    #[test]
    fn native_client_id_vectors_include_signed_tail_bytes() {
        for (data, expected) in [
            (b"".to_vec(), 0),
            (b"a".to_vec(), 291415938),
            (b"abc".to_vec(), 3535673738),
            (b"native_test_0123456789".to_vec(), 483784200),
            (vec![255], 0),
            (vec![1, 2, 255], 2571803832),
            ((0..=255).collect(), 3840866583),
        ] {
            assert_eq!(client_message_id(&data), expected);
        }
    }
    #[test]
    fn text_source_is_optional_length_delimited_item_field_six() {
        let request = text_send_request_with_source("r", "x", 1, 2, Some("<msgsource/>")).unwrap();
        // One outer item; its nested destination is field 1, scalars 3/4/5
        // remain varints, and the source uses tag 0x32 (field 6, wire 2).
        assert_eq!(
            hex::encode(request),
            "0801121c0a030a0172120178180120012802320c3c6d7367736f757263652f3e"
        );
        let plain = text_send_request("r", "x", 1, 2).unwrap();
        assert_eq!(
            plain,
            text_send_request_with_source("r", "x", 1, 2, None).unwrap()
        );
        assert_eq!(
            plain,
            text_send_request_with_source("r", "x", 1, 2, Some("")).unwrap()
        );
        assert!(
            text_send_request_with_source("r", "x", 1, 2, Some(&"x".repeat(256 * 1024 + 1)))
                .is_err()
        );
    }
    #[test]
    fn addmsg_preserves_numbered_fields_and_opaque_source() {
        let payload = p::message(&[
            p::uint(1, 7),
            p::bytes(2, &p::bytes(1, b"room@chatroom")),
            p::bytes(3, &p::bytes(1, b"synthetic-self")),
            p::uint(4, 1),
            p::bytes(5, &p::bytes(1, b"synthetic content")),
            p::uint(6, 123),
            p::uint(7, 456),
            p::bytes(8, &p::buffer(&[])),
            p::uint(9, 999),
            p::bytes(10, b"<msgsource/>"),
            p::bytes(11, &[255, 0]),
            p::uint(12, u64::MAX),
            p::uint(13, 789),
        ])
        .unwrap();
        let decoded = decode_add_message(&payload, "synthetic-self").unwrap();
        assert_eq!(decoded.peer, "room@chatroom");
        assert!(decoded.sender_id.is_none());
        assert_eq!(decoded.server_message_id, Some(u64::MAX.to_string()));
        assert_eq!(decoded.numbered13, Some(789));
        assert_eq!(decoded.opaque11, Some(vec![255, 0]));
        assert_eq!(decoded.raw, payload);
    }

    #[test]
    fn app_attach_request_and_response_validate_fields_and_chunks() {
        let state = AccountState {
            schema: 1,
            device: crate::DeviceProfile::generate("linux".into()).unwrap(),
            uin: 42,
            own_username: "wxid_self".into(),
            cookie: vec![],
            session_key: vec![2; 16],
            request_key: vec![],
            response_key: vec![],
            auto_auth_key: vec![],
            key_info: vec![],
            database_password: vec![],
            auth_snapshot: Default::default(),
            long_host: "long.example".into(),
            short_host: "short.example".into(),
        };
        let req = AppAttachRequest {
            app_id: String::new(),
            sdk_version: 0,
            media_id: String::new(),
            username: "room@chatroom".into(),
            total_length: 0,
            start_pos: 0,
            app_type: 40,
            server_message_id: 9_007_199_254_740_993,
        };
        let encoded = app_attach_request(&state, &req).unwrap();
        let fields = p::decode(&encoded).unwrap();
        assert_eq!(p::data(&fields, 2).unwrap(), b"");
        assert_eq!(p::scalar(&fields, 3).unwrap(), 0);
        assert_eq!(p::data(&fields, 4).unwrap(), b"");
        assert_eq!(p::data(&fields, 5).unwrap(), b"room@chatroom");
        assert_eq!(p::scalar(&fields, 6).unwrap(), 0);
        assert_eq!(p::scalar(&fields, 7).unwrap(), 0);
        assert_eq!(p::scalar(&fields, 8).unwrap(), 0);
        assert_eq!(p::scalar(&fields, 11).unwrap(), 40);
        assert_eq!(p::scalar(&fields, 13).unwrap(), 9_007_199_254_740_993);

        let chunk1_reply = p::message(&[
            p::bytes(1, &p::int32(1, 0)),
            p::uint(5, 10),
            p::uint(6, 0),
            p::uint(7, 4),
            p::bytes(8, &p::buffer(b"<app")),
        ])
        .unwrap();
        let chunk1 = decode_app_attach(&chunk1_reply, &req).unwrap();
        assert_eq!(chunk1.start_pos, 0);
        assert_eq!(chunk1.next_pos, 4);
        assert_eq!(chunk1.total_length, 10);
        assert!(!chunk1.complete);
        assert_eq!(chunk1.bytes, b"<app");

        let req2 = AppAttachRequest {
            total_length: chunk1.total_length,
            start_pos: chunk1.next_pos,
            ..req.clone()
        };
        let chunk2_reply = p::message(&[
            p::bytes(1, &p::int32(1, 0)),
            p::uint(5, 10),
            p::uint(6, 4),
            p::uint(7, 6),
            p::bytes(8, &p::buffer(b"msg/>!")),
        ])
        .unwrap();
        let chunk2 = decode_app_attach(&chunk2_reply, &req2).unwrap();
        assert!(chunk2.complete);
        assert_eq!(chunk2.next_pos, 10);

        // Changed total length on continuation must be rejected.
        let bad_total = p::message(&[
            p::bytes(1, &p::int32(1, 0)),
            p::uint(5, 12),
            p::uint(6, 4),
            p::uint(7, 6),
            p::bytes(8, &p::buffer(b"msg/>!")),
        ])
        .unwrap();
        assert!(decode_app_attach(&bad_total, &req2).is_err());

        // Empty chunk or non-zero BaseResponse must be rejected.
        let empty_chunk = p::message(&[
            p::bytes(1, &p::int32(1, 0)),
            p::uint(5, 10),
            p::uint(6, 0),
            p::uint(7, 0),
            p::bytes(8, &p::buffer(b"")),
        ])
        .unwrap();
        assert!(decode_app_attach(&empty_chunk, &req).is_err());

        let rejected = p::message(&[p::bytes(1, &p::int32(1, -1))]).unwrap();
        let err = decode_app_attach(&rejected, &req).unwrap_err();
        assert_eq!(
            ServiceRejected::find(&err),
            Some(&ServiceRejected::new(Service::AppAttachment, -1))
        );

        // NUL bytes in metadata fields must be rejected.
        for bad in [
            AppAttachRequest {
                username: "bad\0peer".into(),
                ..req.clone()
            },
            AppAttachRequest {
                app_id: "wx\0id".into(),
                ..req.clone()
            },
            AppAttachRequest {
                media_id: "m\0id".into(),
                ..req.clone()
            },
        ] {
            assert!(app_attach_request(&state, &bad).is_err());
        }

        // Chunk 0 accepts the server's authoritative TotalLen even if stub advertised another value.
        let advertised_req = AppAttachRequest {
            total_length: 99,
            start_pos: 0,
            ..req.clone()
        };
        let chunk0_authoritative = decode_app_attach(&chunk1_reply, &advertised_req).unwrap();
        assert_eq!(chunk0_authoritative.total_length, 10);

        // Non-varint wire types for optional fields 6 and 7 must be rejected.
        let bad_start_wire = p::message(&[
            p::bytes(1, &p::int32(1, 0)),
            p::uint(5, 10),
            p::bytes(6, b"bad"),
            p::uint(7, 4),
            p::bytes(8, &p::buffer(b"<app")),
        ])
        .unwrap();
        assert!(decode_app_attach(&bad_start_wire, &req).is_err());
        let bad_len_wire = p::message(&[
            p::bytes(1, &p::int32(1, 0)),
            p::uint(5, 10),
            p::uint(6, 0),
            p::bytes(7, b"bad"),
            p::bytes(8, &p::buffer(b"<app")),
        ])
        .unwrap();
        assert!(decode_app_attach(&bad_len_wire, &req).is_err());
    }

    #[test]
    fn decode_voice_matches_official_tolerance_and_rejects_foreign_or_cancelled() {
        let ok_base = p::bytes(9, &p::int32(1, 0));

        // Offset mismatch, iLen mismatch, and transcoded overflow all succeed.
        let mismatched_buf = p::message(&[p::uint(1, 99), p::bytes(2, b"1234567890ab")]).unwrap();
        let reply = p::message(&[
            ok_base.clone(),
            p::uint(2, 0),
            p::uint(3, 12),
            p::bytes(7, &mismatched_buf),
            p::uint(11, 0),
        ])
        .unwrap();
        let chunk = decode_voice(&reply, 777, 10, 4).unwrap();
        assert_eq!(chunk.bytes, b"1234567890ab");
        assert!(!chunk.offset_matches);
        assert_eq!(chunk.next_offset, 16);
        assert_eq!(chunk.total_length, 16);
        assert!(chunk.complete);
        assert!(chunk.echoed_server_id.is_none());

        // Empty trailing chunk returns an empty VoiceChunk (not an error) so the caller can complete.
        let empty_reply = p::message(&[
            ok_base.clone(),
            p::uint(2, 10),
            p::uint(3, 0),
            p::bytes(7, &p::buffer(&[])),
            p::uint(11, 777),
        ])
        .unwrap();
        let empty = decode_voice(&empty_reply, 777, 20, 10).unwrap();
        assert!(empty.bytes.is_empty());
        assert!(!empty.complete);
        assert!(empty.offset_matches);
        assert_eq!(empty.echoed_server_id.as_deref(), Some("777"));

        // CancelFlag = 1 maps cleanly to voice_cancelled (terminal, non-retryable).
        let cancelled = p::message(&[ok_base.clone(), p::uint(10, 1)]).unwrap();
        assert_eq!(
            decode_voice(&cancelled, 777, 20, 0)
                .err()
                .unwrap()
                .to_string(),
            "voice_cancelled"
        );

        // Non-zero foreign NewMsgId is still refused.
        let foreign =
            p::message(&[ok_base, p::bytes(7, &p::buffer(b"abc")), p::uint(11, 888)]).unwrap();
        assert!(decode_voice(&foreign, 777, 20, 0).is_err());

        // Non-zero BaseResponse still reports ServiceRejected(Service::Voice).
        let rejected = p::message(&[p::bytes(9, &p::int32(1, -13))]).unwrap();
        let err = decode_voice(&rejected, 777, 20, 0).err().unwrap();
        assert_eq!(
            ServiceRejected::find(&err),
            Some(&ServiceRejected::new(Service::Voice, -13))
        );
    }

    #[test]
    fn contact_card_send_request_encodes_expected_cgi522_wire_shape_and_bounds() {
        // Independent CGI 522 (NewSendMsgRequest -> MicroMsgRequestNew) protobuf layout:
        //   NewSendMsgRequest { 1: Count (uint32), 2: List (MicroMsgRequestNew) }
        //   MicroMsgRequestNew {
        //     1: ToUserName (SKBuiltinString_t { 1: String }),
        //     2: Content (string),
        //     3: Type (uint32),
        //     4: CreateTime (uint32),
        //     5: ClientMsgId (uint32),
        //     6: MsgSource (optional string)
        //   }
        let xml =
            "<msg username=\"wxid_alice\" nickname=\"Alice\" antispamticket=\"\" scene=\"17\" />";
        for msg_type in [42u32, 66, 67] {
            let encoded =
                contact_card_send_request("wxid_bob", xml, msg_type, 1_700_000_000, 4242).unwrap();
            let outer = p::decode(&encoded).unwrap();
            assert_eq!(p::scalar(&outer, 1).unwrap(), 1);
            let item = p::decode(p::data(&outer, 2).unwrap()).unwrap();
            let to_user = p::decode(p::data(&item, 1).unwrap()).unwrap();
            assert_eq!(p::data(&to_user, 1).unwrap(), b"wxid_bob");
            assert_eq!(p::data(&item, 2).unwrap(), xml.as_bytes());
            assert_eq!(p::scalar(&item, 3).unwrap(), u64::from(msg_type));
            assert_eq!(p::scalar(&item, 4).unwrap(), 1_700_000_000);
            assert_eq!(p::scalar(&item, 5).unwrap(), 4242);
            assert!(
                p::optional(&item, 6).unwrap().is_none(),
                "MsgSource field 6 must be omitted when source is None"
            );
        }

        // typed_send_request_with_source includes field 6 only when non-empty.
        let with_source = typed_send_request_with_source(
            "room@chatroom",
            xml,
            42,
            1_700_000_001,
            4243,
            Some("<msgsource/>"),
        )
        .unwrap();
        let outer = p::decode(&with_source).unwrap();
        let item = p::decode(p::data(&outer, 2).unwrap()).unwrap();
        assert_eq!(p::scalar(&item, 3).unwrap(), 42);
        assert_eq!(p::data(&item, 6).unwrap(), b"<msgsource/>");

        // Enforce 64 KiB Content limit, type allowlist, and non-empty/non-zero guards.
        let max_content = "x".repeat(64 * 1024);
        assert!(contact_card_send_request("wxid_bob", &max_content, 42, 1, 1).is_ok());
        let oversized = "x".repeat(64 * 1024 + 1);
        assert!(contact_card_send_request("wxid_bob", &oversized, 42, 1, 1).is_err());
        assert!(contact_card_send_request("wxid_bob", "   ", 42, 1, 1).is_err());
        assert!(contact_card_send_request("wxid_bob", xml, 1, 1, 1).is_err());
        assert!(contact_card_send_request("wxid_bob", xml, 43, 1, 1).is_err());
        assert!(contact_card_send_request("wxid_bob", xml, 42, 0, 1).is_err());
        assert!(contact_card_send_request("wxid_bob", xml, 42, 1, 0).is_err());
        assert!(contact_card_send_request("wxid_bob", "<msg\0/>", 42, 1, 1).is_err());
    }
}
