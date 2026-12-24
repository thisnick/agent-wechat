//! Pure sans-I/O `BakChatMsgList` / `BakChatMsgItem` decoder without filesystem or SQLite I/O.

use super::wire_codec::aes_128_ecb_decrypt;
use super::{opt_bytes, opt_i64, opt_str, opt_u32, opt_u64};
use crate::protobuf as p;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// One referenced media asset attached to a migrated message.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BakMediaRef {
    /// Target conversation username.
    pub thread_id: String,
    /// String form of the message's `new_msg_id`.
    pub server_id: String,
    /// Message type (`3` image, `34` voice, etc.).
    pub msg_type: u32,
    /// Media slot type code from `BakChatMsgItem` field 12.
    pub media_type: u32,
    /// Referenced data ID from `BakChatMsgItem` field 11.
    pub media_id: String,
}

/// One decoded message record extracted from a `BakChatMsgList`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DecodedBakMessage {
    /// Resolved conversation username.
    pub thread_id: String,
    /// Local message ID from field 9.
    pub msg_id: u32,
    /// Server message ID from field 16, or deterministic fallback hash if absent.
    pub new_msg_id: u64,
    /// Sender username.
    pub from_user: String,
    /// Recipient username.
    pub to_user: String,
    /// WeChat message type.
    pub msg_type: u32,
    /// Message content text or XML.
    pub content: String,
    /// Status value (default `3`).
    pub msg_status: u32,
    /// Creation timestamp in Unix seconds.
    pub create_time: u32,
    /// Optional message source XML string.
    pub msg_source: String,
    /// Inline binary payload bytes from field 13, if present.
    pub inline_buf: Vec<u8>,
}

/// Structured result returned by [`decode_bak_chat_msg_list`].
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DecodedBakBatch {
    /// Decoded message records in wire order.
    pub messages: Vec<DecodedBakMessage>,
    /// Ordered media references linked to the decoded messages.
    pub media_refs: Vec<BakMediaRef>,
}

fn sk_str(fields: &[p::Field], number: u32) -> String {
    let Some(raw) = opt_bytes(fields, number) else {
        return String::new();
    };
    if let Ok(nested) = p::decode(raw) {
        if let Some(s) = opt_str(&nested, 1) {
            return s;
        }
    }
    String::from_utf8_lossy(raw).into_owned()
}

fn sk_buffer_bytes(fields: &[p::Field], number: u32, expected_len: usize) -> Vec<u8> {
    let Some(raw) = opt_bytes(fields, number) else {
        return Vec::new();
    };
    if let Ok(nested) = p::decode(raw) {
        if let Some(buf) = opt_bytes(&nested, 2) {
            return buf.to_vec();
        }
    }
    if expected_len > 0 && raw.len() == expected_len {
        return raw.to_vec();
    }
    Vec::new()
}

/// Derive a deterministic positive 63-bit message ID when `BakChatMsgItem.NewMsgId` is 0.
pub fn deterministic_new_msg_id(
    thread: &str,
    created_at: u32,
    msg_id: u32,
    client_msg_id: &str,
    index: usize,
) -> u64 {
    let mut hasher = Sha256::new();
    hasher.update(thread.as_bytes());
    hasher.update(b"|");
    hasher.update(created_at.to_le_bytes());
    hasher.update(msg_id.to_le_bytes());
    hasher.update(client_msg_id.as_bytes());
    hasher.update((index as u64).to_le_bytes());
    let digest = hasher.finalize();
    let raw = u64::from_le_bytes([
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7],
    ]);
    (raw & 0x7fff_ffff_ffff_ffff).max(1)
}

fn decode_bak_list_fields(raw: &[u8]) -> Option<Vec<Vec<u8>>> {
    let f = p::decode(raw).ok()?;
    let items: Vec<Vec<u8>> = f
        .iter()
        .filter(|field| field.number == 2)
        .filter_map(|field| match &field.value {
            p::Value::Bytes(b) => Some(b.clone()),
            _ => None,
        })
        .collect();
    if items.is_empty() && opt_u32(&f, 1).unwrap_or(0) > 0 {
        return None;
    }
    Some(items)
}

/// Decode a plaintext or AES-128-ECB-encrypted `BakChatMsgList` payload into messages and media refs.
pub fn decode_bak_chat_msg_list(
    raw_bytes: &[u8],
    key: &[u8],
    own_account: &str,
    fallback_thread: &str,
) -> DecodedBakBatch {
    let decoded = decode_bak_list_fields(raw_bytes).or_else(|| {
        aes_128_ecb_decrypt(raw_bytes, key, true).and_then(|plain| decode_bak_list_fields(&plain))
    });
    let Some(items) = decoded else {
        return DecodedBakBatch::default();
    };
    let mut batch = DecodedBakBatch::default();
    for (idx, item_bytes) in items.into_iter().enumerate() {
        let Ok(f) = p::decode(&item_bytes) else {
            continue;
        };
        let msg_type = opt_u32(&f, 1).unwrap_or(0);
        let client_msg_id = opt_str(&f, 2).unwrap_or_default();
        let mut from_user = sk_str(&f, 3);
        let mut to_user = sk_str(&f, 4);
        let mut content = sk_str(&f, 5);
        let msg_status = opt_u32(&f, 6).unwrap_or(3);
        let mill_time = opt_i64(&f, 18).unwrap_or(0);
        let mut create_time = opt_u32(&f, 7).unwrap_or(0);
        if create_time == 0 && mill_time > 0 {
            create_time = (mill_time / 1000) as u32;
        }
        let msg_source = opt_str(&f, 8).unwrap_or_default();
        let msg_id = opt_u32(&f, 9).unwrap_or(0);
        let mut new_msg_id = opt_u64(&f, 16).unwrap_or(0);
        let buf_len = opt_u32(&f, 14).unwrap_or(0) as usize;
        let inline_buf = sk_buffer_bytes(&f, 13, buf_len);

        if from_user.is_empty() && to_user.is_empty() {
            continue;
        }
        if from_user != own_account && to_user != own_account {
            if !fallback_thread.is_empty() {
                if from_user.ends_with("@chatroom") || from_user.ends_with("@im.chatroom") {
                    to_user = own_account.to_owned();
                } else {
                    if (fallback_thread.ends_with("@chatroom")
                        || fallback_thread.ends_with("@im.chatroom"))
                        && !from_user.is_empty()
                    {
                        let prefix = format!("{from_user}:\n");
                        if !content.starts_with(&prefix) {
                            content = format!("{prefix}{content}");
                        }
                    }
                    from_user = fallback_thread.to_owned();
                    to_user = own_account.to_owned();
                }
            } else {
                continue;
            }
        }
        let thread_id = if from_user == own_account {
            if !to_user.is_empty() && to_user != own_account {
                to_user.clone()
            } else if !fallback_thread.is_empty() {
                fallback_thread.to_owned()
            } else {
                to_user.clone()
            }
        } else if !from_user.is_empty() {
            from_user.clone()
        } else {
            fallback_thread.to_owned()
        };
        if new_msg_id == 0 {
            new_msg_id =
                deterministic_new_msg_id(&thread_id, create_time, msg_id, &client_msg_id, idx);
        }

        let media_ids: Vec<String> = f
            .iter()
            .filter(|field| field.number == 11)
            .filter_map(|field| match &field.value {
                p::Value::Bytes(b) => p::decode(b)
                    .ok()
                    .and_then(|nf| opt_str(&nf, 1))
                    .or_else(|| std::str::from_utf8(b).ok().map(str::to_owned)),
                _ => None,
            })
            .filter(|s| !s.is_empty())
            .collect();
        let media_types: Vec<u32> = f
            .iter()
            .filter(|field| field.number == 12)
            .filter_map(|field| match &field.value {
                p::Value::Bytes(b) => p::decode(b).ok().and_then(|nf| opt_u32(&nf, 1)),
                p::Value::Varint(v) => Some(*v as u32),
                _ => None,
            })
            .collect();
        let mut paired_media: Vec<(u32, String)> = media_ids
            .into_iter()
            .enumerate()
            .map(|(midx, mid)| (media_types.get(midx).copied().unwrap_or(0), mid))
            .collect();
        if msg_type == 3 && paired_media.len() > 1 {
            paired_media.sort_by_key(|(mtype, mid)| {
                if *mtype == 1 || mid.ends_with("_thumb") {
                    0u8
                } else if *mtype == 3 || mid.ends_with("_hd") {
                    2u8
                } else {
                    1u8
                }
            });
        }
        let server_id = new_msg_id.to_string();
        for (media_type, media_id) in paired_media {
            batch.media_refs.push(BakMediaRef {
                thread_id: thread_id.clone(),
                server_id: server_id.clone(),
                msg_type,
                media_type,
                media_id,
            });
        }
        batch.messages.push(DecodedBakMessage {
            thread_id,
            msg_id,
            new_msg_id,
            from_user,
            to_user,
            msg_type,
            content,
            msg_status,
            create_time,
            msg_source,
            inline_buf,
        });
    }
    batch
}
