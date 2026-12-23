//! Messages pinned in a group. The list comes with the group's details
//! (CGI 223); pinning and unpinning is a request of its own (CGI 11965).
use super::*;

/// One message pinned in a group, as the group's details list it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct GroupPin {
    /// The pin's own number in the group.
    pub id: i32,
    /// Username of the member who pinned the message.
    pub pinned_by: String,
    /// Server ID of the pinned message.
    pub server_id: u64,
    /// The pinned message's WeChat type; 1 is text.
    pub message_type: i32,
    /// The text WeChat shows for the pin.
    pub summary: String,
    /// Username of the member who sent the message.
    pub sender: String,
}

/// Whether a request pins the message or removes its pin.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupPinAction {
    /// Pin the message for every member.
    Pin,
    /// Remove the message's pin for every member.
    Unpin,
}

/// One pin or unpin request: the action and the message it is about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct GroupPinChange {
    /// Pin or unpin.
    pub action: GroupPinAction,
    /// Server ID of the message.
    pub server_id: u64,
    /// The message's WeChat type; 1 is text.
    pub message_type: i32,
    /// The text to show for the pin.
    pub summary: String,
    /// Username of the member who sent the message.
    pub sender: String,
    /// When the message was sent, in Unix seconds; 0 when it is not known.
    pub created_at: u32,
}

impl GroupPinChange {
    /// Pin a message.
    pub fn pin(
        server_id: u64,
        message_type: i32,
        summary: String,
        sender: String,
        created_at: u32,
    ) -> Self {
        Self {
            action: GroupPinAction::Pin,
            server_id,
            message_type,
            summary,
            sender,
            created_at,
        }
    }

    /// Remove a listed pin. `created_at` is the message's own time, or 0 when
    /// it is not known: the list does not carry it.
    pub fn unpin(pin: &GroupPin, created_at: u32) -> Self {
        Self {
            action: GroupPinAction::Unpin,
            server_id: pin.server_id,
            message_type: pin.message_type,
            summary: pin.summary.clone(),
            sender: pin.sender.clone(),
            created_at,
        }
    }
}

/// Build the CGI 11965 (`chatroomtopmsg`) request that pins or unpins a message.
pub fn group_pin_change_request(
    state: &AccountState,
    group: &str,
    change: &GroupPinChange,
) -> Result<Vec<u8>> {
    ordinary_identity(group)?;
    ensure!(
        group.ends_with("@chatroom") && group.len() > 9,
        "invalid_group_identity"
    );
    ensure!(change.server_id != 0, "invalid_group_pin");
    let action = match change.action {
        GroupPinAction::Pin => {
            ordinary_identity(&change.sender)?;
            1
        }
        // Sent back as the list gave it, also without a sender.
        GroupPinAction::Unpin => 2,
    };
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, group.as_bytes()),
        p::uint(3, action),
        p::uint(4, change.server_id),
        p::int32(5, change.message_type),
        p::bytes(6, change.summary.as_bytes()),
        p::bytes(7, change.sender.as_bytes()),
        // An opaque client buffer, sent empty.
        p::bytes(8, &p::buffer(&[])),
        p::uint(9, change.created_at.into()),
    ])
}

/// Check a CGI 11965 reply. A refusal is a [`ServiceRejected`]. The reply's
/// only other field is the pin's number, which the group's list also gives.
pub fn decode_group_pin_change(raw: &[u8]) -> Result<()> {
    ServiceRejected::check(Service::GroupPins, p::base_code(&p::decode(raw)?)?)
}

/// Read the pinned messages from a group's details (CGI 223), in the order
/// WeChat lists them. The list is a length-prefixed buffer in field 14, absent
/// or empty when nothing is pinned.
pub fn decode_group_pins(raw: &[u8]) -> Result<Vec<GroupPin>> {
    let fields = p::decode(raw)?;
    ServiceRejected::check(Service::GroupPins, p::base_code(&fields)?)?;
    let list = match p::optional_data(&fields, 14)? {
        Some(buffer) if !buffer.is_empty() => p::unbuffer(buffer)?,
        _ => return Ok(vec![]),
    };
    p::decode(&list)?
        .iter()
        .filter(|field| field.number == 1)
        .map(|field| match &field.value {
            p::Value::Bytes(item) => decode_group_pin(item),
            _ => bail!("invalid_group_pin"),
        })
        .collect()
}

fn decode_group_pin(raw: &[u8]) -> Result<GroupPin> {
    let fields = p::decode(raw)?;
    let text = |number| -> Result<String> {
        let data = p::optional_data(&fields, number)?.unwrap_or_default();
        Ok(std::str::from_utf8(data)?.to_owned())
    };
    let server_id = p::scalar(&fields, 3)?;
    ensure!(server_id != 0, "invalid_group_pin");
    let message_type = match p::optional(&fields, 4)? {
        None => 0,
        Some(p::Value::Varint(value)) => *value as i32,
        _ => bail!("invalid_group_pin"),
    };
    Ok(GroupPin {
        id: p::scalar(&fields, 1)? as i32,
        pinned_by: text(2)?,
        server_id,
        message_type,
        summary: text(5)?,
        sender: text(6)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> AccountState {
        AccountState {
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
            auth_snapshot: Default::default(),
            long_host: "long.weixin.qq.com".into(),
            short_host: "short.weixin.qq.com".into(),
        }
    }

    /// Hand-written CGI 223 reply (not produced by our encoder), with synthetic
    /// names in the layout a live reply had: base {1: 0}, the announcement
    /// version in field 3, then field 14 = buffer {1: length, 2: {1: pin, 1: pin}}.
    #[rustfmt::skip]
    const TWO_PINS: &[u8] = &[
        0x0a, 0x02, 0x08, 0x00,
        0x18, 0x07,
        0x72, 0x3a,
          0x08, 0x36,
          0x12, 0x36,
            0x0a, 0x19,
              0x08, 0x04,
              0x12, 0x03, b'a', b'd', b'a',
              0x18, 0x81, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x40,
              0x20, 0x01,
              0x2a, 0x02, b'h', b'i',
              0x32, 0x00,
            0x0a, 0x19,
              0x08, 0x05,
              0x12, 0x03, b'b', b'o', b'b',
              0x18, 0x2a,
              0x20, 0x31,
              0x2a, 0x04, b'l', b'i', b'n', b'k',
              0x32, 0x04, b'c', b'a', b't', b'h',
              0x3a, 0x00,
    ];

    #[test]
    fn pins_are_read_through_their_length_prefixed_buffer() {
        let pins = decode_group_pins(TWO_PINS).unwrap();
        assert_eq!(
            pins,
            [
                GroupPin {
                    id: 4,
                    pinned_by: "ada".into(),
                    server_id: (1 << 62) + 1,
                    message_type: 1,
                    summary: "hi".into(),
                    sender: String::new(),
                },
                GroupPin {
                    id: 5,
                    pinned_by: "bob".into(),
                    server_id: 42,
                    message_type: 49,
                    summary: "link".into(),
                    sender: "cath".into(),
                },
            ]
        );
    }

    #[test]
    fn no_pins_is_an_absent_or_empty_buffer() {
        // Hand-written: base only; then field 14 = {1: 0}; then field 14 empty.
        for raw in [
            &[0x0a, 0x02, 0x08, 0x00][..],
            &[0x0a, 0x02, 0x08, 0x00, 0x72, 0x02, 0x08, 0x00][..],
            &[0x0a, 0x02, 0x08, 0x00, 0x72, 0x00][..],
        ] {
            assert_eq!(decode_group_pins(raw).unwrap(), []);
        }
    }

    #[test]
    fn a_refusal_and_a_malformed_list_are_errors() {
        // Base code -1.
        let refused = [
            0x0a, 0x0b, 0x08, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01,
        ];
        for error in [
            decode_group_pins(&refused).unwrap_err(),
            decode_group_pin_change(&refused).unwrap_err(),
        ] {
            let rejected = ServiceRejected::find(&error).unwrap();
            assert_eq!((rejected.service, rejected.code), (Service::GroupPins, -1));
        }
        for bad in [
            // A buffer whose length lies.
            &[0x0a, 0x02, 0x08, 0x00, 0x72, 0x02, 0x08, 0x05][..],
            // A pin without a message: {1: {1: 4}}.
            &[
                0x0a, 0x02, 0x08, 0x00, 0x72, 0x08, 0x08, 0x04, 0x12, 0x04, 0x0a, 0x02, 0x08, 0x04,
            ][..],
        ] {
            assert!(decode_group_pins(bad).is_err());
        }
    }

    #[test]
    fn a_change_carries_the_message_after_the_base_request() {
        let state = state();
        let pin = GroupPinChange::pin(300, 1, "hi".into(), "ada".into(), 5);
        let raw = group_pin_change_request(&state, "g@chatroom", &pin).unwrap();
        // Hand-written fields 2 to 9.
        #[rustfmt::skip]
        let expected = [
            0x12, 0x0a, b'g', b'@', b'c', b'h', b'a', b't', b'r', b'o', b'o', b'm',
            0x18, 0x01,
            0x20, 0xac, 0x02,
            0x28, 0x01,
            0x32, 0x02, b'h', b'i',
            0x3a, 0x03, b'a', b'd', b'a',
            0x42, 0x04, 0x08, 0x00, 0x12, 0x00,
            0x48, 0x05,
        ];
        assert!(raw.ends_with(&expected));
        assert_eq!(raw[0], 0x0a);
        assert_eq!(usize::from(raw[1]) + 2 + expected.len(), raw.len());

        let listed = decode_group_pins(TWO_PINS).unwrap();
        let no_sender = GroupPinChange::unpin(&listed[0], 0);
        assert!(group_pin_change_request(&state, "g@chatroom", &no_sender).is_ok());
        let unpin = GroupPinChange::unpin(&listed[1], 0);
        let raw = group_pin_change_request(&state, "g@chatroom", &unpin).unwrap();
        assert!(raw
            .windows(6)
            .any(|w| w == [0x18, 0x02, 0x20, 0x2a, 0x28, 0x31]));

        for group in ["ada", "@chatroom", "1@im.chatroom"] {
            assert!(group_pin_change_request(&state, group, &pin).is_err());
        }
    }

    #[test]
    fn a_change_reply_with_a_pin_number_is_accepted() {
        // Hand-written: base {1: 0}, field 2 = 4.
        assert!(decode_group_pin_change(&[0x0a, 0x02, 0x08, 0x00, 0x10, 0x04]).is_ok());
    }
}
