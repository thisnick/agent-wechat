//! A joined group's invite QR code, fetched live as the official Linux Group
//! Info dialog fetches it (CGI 168). Like Linux, nothing is stored: each call
//! asks WeChat again, and the code is valid for about 7 days.
use super::*;

impl Core {
    /// Fetch the invite QR code of a group this account has joined.
    pub fn group_qr_code(&self, account: &str, group: &str) -> Result<crate::GroupQrImage> {
        ensure!(group.ends_with("@chatroom"), codes::INVALID_GROUP_IDENTITY);
        let contact = self.group_contact(account, group)?;
        ensure!(
            contact.is_group
                && matches!(contact.local_type, Some(1..=3))
                && contact_not_deleted(&contact.raw_fields)
                && integer(&contact.raw_fields, "is_in_chat_room") == Some(1),
            codes::ORDINARY_GROUP_REQUIRED
        );
        let mut state = self.account_state(account)?;
        let capture = |state: &mut AccountState| -> Result<wechat_protocol::GroupQrCode> {
            let raw = self
                .account_upstream(account)?
                .group_qr_code_raw(state, group)?;
            self.save_state(account, state)?;
            wechat_protocol::decode_group_qr_code(&raw)
        };
        let code = match capture(&mut state) {
            Err(error) if auth_rejected(&error) => {
                state = self
                    .account_upstream(account)?
                    .renew_session(&state, "agent-wechat group QR code")?;
                capture(&mut state)
            }
            other => other,
        }
        .map_err(|error| {
            if wechat_protocol::ServiceRejected::find(&error).is_some() {
                error.context(codes::GROUP_QR_CODE_UNAVAILABLE)
            } else {
                error
            }
        })?;
        let png = if code.image.is_empty() {
            let url = code
                .url
                .as_deref()
                .context(codes::GROUP_QR_CODE_UNAVAILABLE)?;
            crate::qr_png(url)?
        } else {
            code.image
        };
        Ok(crate::GroupQrImage { png, url: code.url })
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::fixture;
    use super::*;
    use wechat_profile::{ContactProjection, SqlValue};

    const ROOM: &str = "synthetic@chatroom";

    /// Replies with a URL only, or with a rejection.
    struct QrReply(i32);
    impl crate::upstream::Upstream for QrReply {
        fn kind(&self) -> crate::upstream::UpstreamKind {
            crate::upstream::UpstreamKind::Native
        }
        fn group_qr_code_raw(&self, _: &mut AccountState, room: &str) -> Result<Vec<u8>> {
            assert_eq!(room, ROOM);
            let base = p::bytes(1, &p::int32(1, self.0));
            p::message(&[base, p::bytes(9, b"https://example.invalid/g")])
        }
    }

    #[test]
    fn a_url_only_reply_is_drawn_and_a_rejection_has_its_own_code() {
        let (_temp, mut core) = fixture();
        assert!(codes::GROUP_CONTACT_UNAVAILABLE.is(&core.group_qr_code("one", ROOM).unwrap_err()));
        let (location, keys) = core.profile_location_keys("one").unwrap();
        let joined = [
            ("local_type", "1"),
            ("flag", "3"),
            ("delete_flag", "0"),
            ("is_in_chat_room", "1"),
        ];
        wechat_profile::apply_contact_patch(
            &location,
            &keys,
            &ContactProjection {
                username: ROOM.into(),
                fields: joined
                    .into_iter()
                    .map(|(k, v)| (k.into(), SqlValue::Integer(v.into())))
                    .collect(),
            },
            &core.write_options("one", "room-fixture").unwrap(),
        )
        .unwrap();
        let shared = Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared).unwrap();
        shared.upstream = Arc::new(QrReply(0));
        let image = core.group_qr_code("one", ROOM).unwrap();
        assert!(image.png.starts_with(b"\x89PNG"));
        assert_eq!(image.url.as_deref(), Some("https://example.invalid/g"));

        let shared = Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared).unwrap();
        shared.upstream = Arc::new(QrReply(-1));
        let error = core.group_qr_code("one", ROOM).unwrap_err();
        assert!(codes::GROUP_QR_CODE_UNAVAILABLE.is(&error));
    }
}
