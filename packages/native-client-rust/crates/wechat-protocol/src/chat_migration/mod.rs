//! Sans-I/O WeChat LAN chat migration protocol codecs: CGI 595 (`getconnectinfo`),
//! CGI 704 (`bakchatcreateqrcode`), QR inspection, `GSMW` framing with CRC32/RC4/AES-128-ECB,
//! and `BakChatMsgList` message-batch decoding.

use crate::errors::{Service, ServiceRejected};
use crate::protobuf as p;

mod msg_list;
mod wire_codec;

#[cfg(test)]
mod tests;

pub use msg_list::{
    decode_bak_chat_msg_list, deterministic_new_msg_id, BakMediaRef, DecodedBakBatch,
    DecodedBakMessage,
};
pub use wire_codec::{
    aes_128_ecb_decrypt, crc32_ieee, decode_bak_chat_create_qrcode_response,
    decode_get_connect_info_response, decode_gsmw_frame, decrypt_data_push_chunk,
    encode_bak_chat_create_qrcode_request, encode_get_connect_info_request, encode_gsmw_frame,
    inspect_migration_qr, rc4_crypt, ConnectInfoEndpoint, CreateMigrationQrRequest,
    CreatedMigrationServerTicket, GsmwFrame, MigrationQrSummary, ResolvedConnectInfo,
    BAK_CHAT_CREATE_QRCODE_CGI, BAK_CHAT_CREATE_QRCODE_PATH, GET_CONNECT_INFO_CGI,
    GET_CONNECT_INFO_PATH, GSMW_HEADER_LEN, GSMW_MAGIC, MAX_FRAME_BYTES, PKT_AUTH_REQ,
    PKT_AUTH_RESP, PKT_CANCEL_REQ, PKT_COMMAND_REQ, PKT_COMMAND_RESP, PKT_DATA_PUSH, PKT_DATA_RESP,
    PKT_DATA_TAG, PKT_DATA_TAG_RESP, PKT_FILTER_REQ, PKT_FILTER_RESP, PKT_FINISH_REQ,
    PKT_HEARTBEAT_REQ, PKT_HEARTBEAT_RESP, PKT_REQUEST_SESSION, PKT_REQUEST_SESSION_RESP,
    PKT_START_REQ, PKT_START_RESP, PKT_SVR_ID_REQ, PKT_SVR_ID_RESP,
};

pub(crate) fn opt_bytes(fields: &[p::Field], number: u32) -> Option<&[u8]> {
    fields
        .iter()
        .rev()
        .find_map(|f| match (f.number == number, &f.value) {
            (true, p::Value::Bytes(b)) => Some(b.as_slice()),
            _ => None,
        })
}

pub(crate) fn opt_str(fields: &[p::Field], number: u32) -> Option<String> {
    opt_bytes(fields, number)
        .and_then(|b| std::str::from_utf8(b).ok())
        .map(str::to_owned)
}

pub(crate) fn opt_u64(fields: &[p::Field], number: u32) -> Option<u64> {
    fields
        .iter()
        .rev()
        .find_map(|f| match (f.number == number, &f.value) {
            (true, p::Value::Varint(v)) => Some(*v),
            _ => None,
        })
}

pub(crate) fn opt_u32(fields: &[p::Field], number: u32) -> Option<u32> {
    opt_u64(fields, number).map(|v| v as u32)
}

pub(crate) fn opt_i64(fields: &[p::Field], number: u32) -> Option<i64> {
    opt_u64(fields, number).map(|v| v as i64)
}

pub(crate) fn repeated_bytes(fields: &[p::Field], number: u32) -> Vec<&[u8]> {
    fields
        .iter()
        .filter_map(|f| match (f.number == number, &f.value) {
            (true, p::Value::Bytes(b)) => Some(b.as_slice()),
            _ => None,
        })
        .collect()
}

pub(crate) fn check_base(fields: &[p::Field]) -> anyhow::Result<()> {
    ServiceRejected::check(Service::ChatMigration, p::base_code(fields)?)
}
