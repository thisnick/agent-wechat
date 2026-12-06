//! Pats (拍一拍, "Tickle" in the English desktop client): CGI 849 `sendpat`.
//!
//! A pat is one request naming the sender, the chat, the patted member and a
//! client ID. It is not an app message on the wire: the server replies with the
//! complete `<sysmsg type="pat">` XML, already worded, and the pat's server
//! message ID. The sender's own devices get no sync echo, so the caller keeps
//! the reply to show the pat. Recipients receive the same sysmsg as an AddMsg of
//! type 10002. The field layout follows the official Linux 4.1.13.26 client.
use crate::{protobuf as p, wire, AccountState};
use anyhow::{ensure, Context, Result};

pub(crate) const CGI: u16 = 849;
pub(crate) const PATH: &str = "/cgi-bin/micromsg-bin/sendpat";

/// Reply to `sendpat`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SendPatResponse {
    /// The service result code; 0 when the pat was accepted.
    pub service_code: i32,
    /// Whether the service accepted the pat.
    pub accepted: bool,
    /// The server-filled `<sysmsg type="pat">` XML, worded in the sender's
    /// client language. Empty when the service sent none.
    pub sysmsg: String,
    /// The pat's server message ID, as unsigned decimal, when present.
    pub server_message_id: Option<String>,
}

fn identity(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && !value.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// The client ID the official client sends: the chat, the stored create time
/// (seconds) and local ID of the message whose avatar was clicked, and the send
/// time in milliseconds, joined by `_`.
pub fn pat_client_id(
    chat: &str,
    anchor_created_at: u32,
    anchor_local_id: u32,
    sent_at_ms: u64,
) -> String {
    format!("{chat}_{anchor_created_at}_{anchor_local_id}_{sent_at_ms}")
}

/// Build the CGI 849 `sendpat` request: sender (this account), chat, patted
/// member, client ID and a zero field 6, as the official Linux client sends.
/// `chat` is the peer in a direct chat and the chatroom in a group.
pub fn send_pat_request(
    state: &AccountState,
    chat: &str,
    patted: &str,
    client_id: &str,
) -> Result<Vec<u8>> {
    state.validate()?;
    ensure!(
        identity(&state.own_username, 512) && identity(chat, 512) && identity(patted, 512),
        "Invalid pat identity"
    );
    ensure!(
        !client_id.is_empty()
            && client_id.len() <= 1024
            && !client_id.chars().any(char::is_control),
        "Invalid pat client ID"
    );
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, state.own_username.as_bytes()),
        p::bytes(3, chat.as_bytes()),
        p::bytes(4, patted.as_bytes()),
        p::bytes(5, client_id.as_bytes()),
        p::uint(6, 0),
    ])
}

/// Read the result code, the server-filled pat sysmsg XML and the pat's server
/// message ID from a `sendpat` reply. Fields 4 and 6, whose meaning is unknown,
/// are checked for type and otherwise ignored.
pub fn decode_send_pat_response(reply: &[u8]) -> Result<SendPatResponse> {
    let fields = p::decode(reply)?;
    let base = p::decode(p::data(&fields, 1)?)?;
    let raw = p::scalar(&base, 1)?;
    let service_code = raw as u32 as i32;
    ensure!(
        raw <= u64::from(u32::MAX) || raw == service_code as i64 as u64,
        "Invalid pat response status"
    );
    let sysmsg = match p::optional_data(&fields, 3)? {
        Some(bytes) => {
            ensure!(bytes.len() <= 64 * 1024, "Pat response XML too large");
            String::from_utf8(bytes.to_vec()).context("Invalid pat response XML")?
        }
        None => String::new(),
    };
    p::optional_data(&fields, 4)?;
    let server_message_id = match p::optional(&fields, 5)? {
        Some(p::Value::Varint(0)) | None => None,
        Some(p::Value::Varint(id)) => Some(id.to_string()),
        Some(_) => anyhow::bail!("Invalid pat server ID"),
    };
    if let Some(value) = p::optional(&fields, 6)? {
        ensure!(matches!(value, p::Value::Varint(_)), "Invalid pat field 6");
    }
    Ok(SendPatResponse {
        service_code,
        accepted: service_code == 0,
        sysmsg,
        server_message_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AuthSnapshot, DeviceProfile};

    fn state() -> AccountState {
        AccountState {
            schema: 1,
            device: DeviceProfile {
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
            auth_snapshot: AuthSnapshot::default(),
            long_host: "long.weixin.qq.com".into(),
            short_host: "short.weixin.qq.com".into(),
        }
    }

    // Expected bytes are written out field by field from the layout of a
    // captured official 4.1.13.26 direct-chat `sendpat` request (field order,
    // wire types, the sign-extended client version and the zero field 6), with
    // synthetic identities in place of the captured ones.
    #[test]
    fn request_matches_the_official_field_layout() {
        let client_id = pat_client_id("synthetic_peer", 1_800_000_000, 77, 1_800_000_000_123);
        assert_eq!(client_id, "synthetic_peer_1800000000_77_1800000000123");
        let expected: &[u8] = b"\x0a\x3b\
            \x0a\x01\x00\
            \x10\x2a\
            \x1a\x100123456789abcdef\
            \x20\x9a\xba\xd0\x93\xff\xff\xff\xff\xff\x01\
            \x2a\x15UnifiedPCLinux x86_64\
            \x30\x00\
            \x12\x0esynthetic_self\
            \x1a\x0esynthetic_peer\
            \x22\x0esynthetic_peer\
            \x2a\x2asynthetic_peer_1800000000_77_1800000000123\
            \x30\x00";
        let built =
            send_pat_request(&state(), "synthetic_peer", "synthetic_peer", &client_id).unwrap();
        assert_eq!(built, expected);
    }

    #[test]
    fn group_request_names_the_room_as_chat_and_the_member_as_patted() {
        let built = send_pat_request(
            &state(),
            "1234@chatroom",
            "synthetic_peer",
            "1234@chatroom_1_2_3",
        )
        .unwrap();
        let fields = p::decode(&built).unwrap();
        assert_eq!(p::data(&fields, 3).unwrap(), b"1234@chatroom");
        assert_eq!(p::data(&fields, 4).unwrap(), b"synthetic_peer");
        assert_eq!(p::data(&fields, 5).unwrap(), b"1234@chatroom_1_2_3");
        for (chat, patted, client) in [
            ("", "peer", "id"),
            ("chat", "two words", "id"),
            ("chat", "peer", ""),
            ("chat", "peer", "line\nbreak"),
        ] {
            assert!(send_pat_request(&state(), chat, patted, client).is_err());
        }
    }

    // A reply laid out as the captured official response: BaseResponse
    // {ret 0, errmsg ""}, the sysmsg string (field 3), an empty field 4, the
    // server ID varint (field 5) and a zero field 6. The XML keeps the captured
    // shape, including the blank lines around <template>; values are synthetic.
    // 9000000000000000001 is the varint 81 80 90 94 8e 8a 9b f3 7c.
    #[test]
    fn response_reads_code_sysmsg_and_server_id() {
        let xml = "<sysmsg type=\"pat\">\n<pat>\n  <fromusername>synthetic_self</fromusername>\n  <chatusername>synthetic_peer</chatusername>\n  <pattedusername>synthetic_peer</pattedusername>\n  <patsuffix><![CDATA[]]></patsuffix>\n  <patsuffixversion>0</patsuffixversion>\n\n\n\n\n  <template><![CDATA[I tickled ${synthetic_peer}]]></template>\n\n\n\n\n</pat>\n</sysmsg>";
        assert_eq!(xml.len(), 334);
        let mut reply = b"\x0a\x06\x08\x00\x12\x02\x0a\x00\x1a\xce\x02".to_vec();
        reply.extend_from_slice(xml.as_bytes());
        reply.extend_from_slice(b"\x22\x00\x28\x81\x80\x90\x94\x8e\x8a\x9b\xf3\x7c\x30\x00");
        let decoded = decode_send_pat_response(&reply).unwrap();
        assert_eq!(
            decoded,
            SendPatResponse {
                service_code: 0,
                accepted: true,
                sysmsg: xml.into(),
                server_message_id: Some("9000000000000000001".into()),
            }
        );
    }

    #[test]
    fn rejected_response_has_no_server_id() {
        // ret -1 as a sign-extended ten-byte varint, no fields 3 to 6.
        let reply =
            b"\x0a\x0f\x08\xff\xff\xff\xff\xff\xff\xff\xff\xff\x01\x12\x02\x0a\x00".to_vec();
        let decoded = decode_send_pat_response(&reply).unwrap();
        assert_eq!(decoded.service_code, -1);
        assert!(!decoded.accepted);
        assert!(decoded.sysmsg.is_empty() && decoded.server_message_id.is_none());
        assert!(decode_send_pat_response(b"\x0a\x02\x08\x00\x28\x0a\x28\x0b").is_err());
        assert!(decode_send_pat_response(b"\x0a\x02\x08\x00\x1a\x02\xff\xfe").is_err());
    }
}
