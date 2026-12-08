//! A joined group's invite QR code, fetched live as the official Linux Group
//! Info dialog fetches it (CGI 168). Like Linux, nothing is stored: each call
//! asks WeChat again, and the code is valid for about 7 days.
use super::*;

impl Core {
    /// Fetch the invite QR code of a group this account has joined. The live
    /// read holds the account guard and session fence like other interactive
    /// reads, and saves renewed credentials only if nothing replaced them.
    pub(crate) async fn group_qr_code(
        self: &Arc<Self>,
        account: &str,
        group: &str,
    ) -> Result<crate::GroupQrImage> {
        ensure!(group.ends_with("@chatroom"), codes::INVALID_GROUP_IDENTITY);
        self.session_request(account, "group_qr_code", |fence| async move {
            let guard = self.lock_account(account).await?;
            let core = self.clone();
            let (account, group) = (account.to_owned(), group.to_owned());
            blocking(move || {
                core.ensure_joined_group(&account, &group)?;
                let mut permit = crate::account_network::AccountNetworkPermit {
                    guard: Some(guard),
                    runtime: tokio::runtime::Handle::current(),
                };
                let mut state = core.session_state(&account, &fence)?;
                let expected = core
                    .store
                    .runtime(&account, "account-state")?
                    .context(codes::AUTH_REQUIRED)?;
                let desired = core.store.runtime(&account, "desired")?;
                let raw = permit.transfer(&core, &account, || {
                    core.account_upstream(&account)?
                        .group_qr_code_raw(&mut state, &group)
                })?;
                core.save_network_state(&account, &state, &expected, &fence, desired.as_deref())?;
                qr_image(&raw)
            })
            .await
        })
        .await
    }
    fn ensure_joined_group(&self, account: &str, group: &str) -> Result<()> {
        let contact = self.group_contact(account, group)?;
        ensure!(
            contact.is_group
                && matches!(contact.local_type, Some(1..=3))
                && contact_not_deleted(&contact.raw_fields)
                && integer(&contact.raw_fields, "is_in_chat_room") == Some(1),
            codes::ORDINARY_GROUP_REQUIRED
        );
        Ok(())
    }
}

/// Turn a CGI 168 reply into an image to show: WeChat's own image when it
/// sent one, or a PNG drawn from the code's text.
fn qr_image(raw: &[u8]) -> Result<crate::GroupQrImage> {
    let code = wechat_protocol::decode_group_qr_code(raw).map_err(|error| {
        if wechat_protocol::ServiceRejected::find(&error).is_some() {
            error.context(codes::GROUP_QR_CODE_UNAVAILABLE)
        } else {
            error
        }
    })?;
    let (bytes, media_type) = if code.image.is_empty() {
        let url = code
            .url
            .as_deref()
            .context(codes::GROUP_QR_CODE_UNAVAILABLE)?;
        (crate::qr_png(url)?, "image/png")
    } else {
        let media_type = match code.image.as_slice() {
            [0x89, b'P', b'N', b'G', ..] => "image/png",
            [0xff, 0xd8, 0xff, ..] => "image/jpeg",
            [b'G', b'I', b'F', b'8', ..] => "image/gif",
            _ => bail!(codes::GROUP_QR_CODE_UNAVAILABLE),
        };
        (code.image, media_type)
    };
    Ok(crate::GroupQrImage {
        bytes,
        media_type,
        url: code.url,
    })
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

    #[tokio::test(flavor = "multi_thread")]
    async fn a_url_only_reply_is_drawn_and_a_rejection_has_its_own_code() {
        let (_temp, mut core) = fixture();
        assert!(codes::GROUP_CONTACT_UNAVAILABLE
            .is(&core.group_qr_code("one", ROOM).await.unwrap_err()));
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
        let image = core.group_qr_code("one", ROOM).await.unwrap();
        assert!(image.bytes.starts_with(b"\x89PNG"));
        assert_eq!(image.media_type, "image/png");
        assert_eq!(image.url.as_deref(), Some("https://example.invalid/g"));

        let shared = Arc::get_mut(&mut Arc::get_mut(&mut core).unwrap().shared).unwrap();
        shared.upstream = Arc::new(QrReply(-1));
        let error = core.group_qr_code("one", ROOM).await.unwrap_err();
        assert!(codes::GROUP_QR_CODE_UNAVAILABLE.is(&error));
    }
}
