use super::*;

/// Extract only the proved field-control IDs. Version ordering is deliberately
/// not guessed: callers preserve these fields and retain the unresolved update.
pub fn controlled_contact_fields(raw: &[u8]) -> Result<Vec<u32>> {
    let f = p::decode(raw)?;
    let Some(raw) = p::optional_data(&f, 89)? else {
        return Ok(vec![]);
    };
    let list = p::decode(raw)?;
    let mut controls = 0u32;
    let mut ids = std::collections::BTreeSet::new();
    for field in list.iter().filter(|f| f.number == 2) {
        controls += 1;
        ensure!(controls <= 256, "contact_control_limit");
        let p::Value::Bytes(raw) = &field.value else {
            bail!("invalid_contact_control");
        };
        let info = p::decode(raw)?;
        for n in [1, 3] {
            if let Some(value) = p::optional(&info, n)? {
                let p::Value::Varint(v) = value else {
                    bail!("invalid_contact_control");
                };
                u32::try_from(*v)?;
            }
        }
        if let Some(value) = p::optional(&info, 2)? {
            ensure!(
                matches!(value, p::Value::Varint(_)),
                "invalid_contact_control"
            );
        }
        let mut count = 0u32;
        for field in info.iter().filter(|f| f.number == 4) {
            count += 1;
            ensure!(count <= 256, "contact_control_limit");
            let p::Value::Bytes(raw) = &field.value else {
                bail!("invalid_contact_control");
            };
            let field = p::decode(raw)?;
            let id = u32::try_from(p::scalar(&field, 1)?)?;
            ensure!(
                field.len() == 1
                    && matches!(
                        id,
                        8 | 10 | 11 | 12 | 27 | 59 | 60 | 61 | 62 | 68 | 83 | 84 | 87
                    ),
                "unsupported_contact_update_control"
            );
            ids.insert(id);
        }
        if let Some(p::Value::Varint(n)) = p::optional(&info, 3)? {
            ensure!(*n == u64::from(count), "contact_control_count_mismatch");
        }
    }
    match p::optional(&list, 1)? {
        None => {}
        Some(p::Value::Varint(n)) => {
            ensure!(*n == u64::from(controls), "contact_control_count_mismatch")
        }
        _ => bail!("invalid_contact_control"),
    }
    Ok(ids.into_iter().collect())
}

#[derive(Clone, Serialize, Deserialize)]
pub struct GroupDetail {
    pub group_id: String,
    pub version: u32,
    pub announcement: String,
    pub editor: String,
    pub published_at: u32,
    pub status: u32,
    pub xml: String,
}

/// Group QR code image and metadata returned by `/cgi-bin/micromsg-bin/getqrcode`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupQrCode {
    /// Raw PNG/JPEG QR code image bytes.
    pub image_bytes: Vec<u8>,
    /// Server-reported QR code style identifier.
    pub style: u32,
    /// Optional footer text displayed beneath the QR code.
    pub footer_wording: Option<String>,
    /// Optional revoke token identifier.
    pub revoke_id: Option<String>,
    /// Optional revoke action wording.
    pub revoke_wording: Option<String>,
}

const MAX_QR_IMAGE_BYTES: usize = 2 * 1024 * 1024;
const MAX_ANNOUNCEMENT_BYTES: usize = 16_384;

fn qr_optional_utf8(fields: &[p::Field], number: u32) -> Result<Option<String>> {
    Ok(p::optional_data(fields, number)?
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .map(str::trim)
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 1024
                && !s.chars().any(|c| {
                    c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                })
        })
        .map(str::to_owned))
}

/// Build a CGI `168` (`/cgi-bin/micromsg-bin/getqrcode`) request for a `@chatroom`.
pub fn group_qr_code_request(state: &AccountState, group: &str, style: u32) -> Result<Vec<u8>> {
    ordinary_identity(group)?;
    ensure!(group.ends_with("@chatroom"), "invalid_group_identity");
    let user = p::message(&[p::bytes(1, group.as_bytes())])?;
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, &user),
        p::uint(3, style.into()),
        p::uint(4, 0),
    ])
}

/// Decode a CGI `168` (`/cgi-bin/micromsg-bin/getqrcode`) response into [`GroupQrCode`].
pub fn decode_group_qr_code(raw: &[u8]) -> Result<GroupQrCode> {
    ensure!(
        raw.len() <= crate::MAX_MESSAGE_BYTES,
        "group_qr_response_exceeds_bound"
    );
    let f = p::decode(raw)?;
    ensure!(p::base_code(&f)? == 0, "group_qr_rejected");

    let qr_buf_raw =
        p::optional_data(&f, 2)?.ok_or_else(|| anyhow::anyhow!("missing_qrcode_buffer"))?;
    let qr_buf = p::decode(qr_buf_raw)?;
    let image_bytes = p::optional_data(&qr_buf, 2)?
        .ok_or_else(|| anyhow::anyhow!("missing_qrcode_image_bytes"))?
        .to_vec();
    ensure!(
        !image_bytes.is_empty() && image_bytes.len() <= MAX_QR_IMAGE_BYTES,
        "invalid_qrcode_image_size"
    );

    let style = match p::optional(&f, 5)? {
        Some(p::Value::Varint(v)) => u32::try_from(*v)?,
        None => 0,
        _ => bail!("invalid_qrcode_style"),
    };

    Ok(GroupQrCode {
        image_bytes,
        style,
        footer_wording: qr_optional_utf8(&f, 6)?,
        revoke_id: qr_optional_utf8(&f, 7)?,
        revoke_wording: qr_optional_utf8(&f, 8)?,
    })
}

/// Build a CGI `993` (`/cgi-bin/micromsg-bin/setchatroomannouncement`) request.
pub fn set_group_announcement_request(
    state: &AccountState,
    group: &str,
    announcement: &str,
) -> Result<Vec<u8>> {
    ordinary_identity(group)?;
    ensure!(group.ends_with("@chatroom"), "invalid_group_identity");
    let trimmed = announcement.trim();
    ensure!(
        !trimmed.is_empty() && trimmed.len() <= MAX_ANNOUNCEMENT_BYTES,
        "invalid_group_announcement"
    );
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, group.as_bytes()),
        p::bytes(3, trimmed.as_bytes()),
        p::uint(4, 0),
        p::bytes(5, b""),
        p::uint(8, 0),
    ])
}

/// Decode a CGI `993` (`/cgi-bin/micromsg-bin/setchatroomannouncement`) base response code.
pub fn decode_set_group_announcement(raw: &[u8]) -> Result<i32> {
    ensure!(
        raw.len() <= crate::MAX_MESSAGE_BYTES,
        "group_announcement_response_exceeds_bound"
    );
    let f = p::decode(raw)?;
    p::base_code(&f)
}
pub fn group_detail_request(state: &AccountState, group: &str) -> Result<Vec<u8>> {
    ordinary_identity(group)?;
    ensure!(group.ends_with("@chatroom"), "invalid_group_identity");
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, group.as_bytes()),
    ])
}
pub fn decode_group_detail(raw: &[u8], group: &str) -> Result<GroupDetail> {
    let f = p::decode(raw)?;
    ensure!(p::base_code(&f)? == 0, "group_detail_rejected");
    let text = |n| -> Result<String> {
        Ok(std::str::from_utf8(p::optional_data(&f, n)?.unwrap_or_default())?.into())
    };
    let number = |n| -> Result<u32> {
        match p::optional(&f, n)? {
            None => Ok(0),
            Some(p::Value::Varint(n)) => Ok(u32::try_from(*n)?),
            _ => bail!("invalid_group_detail"),
        }
    };
    // The successful detail read uses generated defaults. Omission here means
    // an empty announcement, unlike omission in a sparse ModContact patch.
    Ok(GroupDetail {
        group_id: group.into(),
        version: number(3)?,
        announcement: text(2)?,
        editor: text(4)?,
        published_at: number(5)?,
        status: number(6)?,
        xml: text(12)?,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn contact_controls_preserve_ids_without_guessing_version_order() {
        let info = |count, id| {
            p::message(&[
                p::uint(1, 1),
                p::uint(2, u64::MAX),
                p::uint(3, count),
                p::bytes(4, &p::uint(1, id)),
            ])
            .unwrap()
        };
        let wrap = |entries: Vec<Vec<u8>>| {
            let mut list = vec![p::uint(1, entries.len() as u64)];
            list.extend(entries.iter().map(|e| p::bytes(2, e)));
            p::bytes(89, &p::message(&list).unwrap())
        };
        assert_eq!(
            controlled_contact_fields(&wrap(vec![info(1, 68), info(1, 10), info(1, 10)])).unwrap(),
            [10, 68]
        );
        assert!(controlled_contact_fields(&wrap(vec![info(2, 10)])).is_err());
        assert!(controlled_contact_fields(&wrap(vec![info(1, 999)])).is_err());
        assert!(controlled_contact_fields(&p::bytes(89, &p::bytes(1, b"wrong type"))).is_err());
    }
    #[test]
    fn successful_omission_clears_but_failure_and_wrong_types_do_not() {
        let raw = p::message(&[
            p::bytes(1, &p::int32(1, 0)),
            p::uint(3, 5),
            p::bytes(4, b"editor"),
            p::uint(5, 100),
        ])
        .unwrap();
        let detail = decode_group_detail(&raw, "room@chatroom").unwrap();
        assert_eq!(detail.announcement, "");
        assert_eq!(detail.xml, "");
        assert_eq!(detail.editor, "editor");
        assert_eq!(detail.published_at, 100);
        assert!(decode_group_detail(&p::bytes(1, &p::int32(1, -1)), "room@chatroom").is_err());
        assert!(decode_group_detail(
            &p::message(&[p::bytes(1, &p::uint(1, 0)), p::bytes(5, b"bad")]).unwrap(),
            "room@chatroom"
        )
        .is_err());
    }

    #[test]
    fn group_qr_and_set_announcement_encode_and_decode() {
        let state = AccountState {
            schema: 1,
            device: crate::DeviceProfile {
                device_id: vec![1; 16],
                device_type: "UnifiedPCLinux x86_64".into(),
                client_version: -227271398,
            },
            uin: 1,
            own_username: "wxid_self".into(),
            cookie: vec![],
            session_key: vec![2; 16],
            request_key: vec![],
            response_key: vec![],
            auto_auth_key: vec![],
            key_info: vec![],
            database_password: vec![],
            auth_snapshot: Default::default(),
            long_host: "long.weixin.qq.com".into(),
            short_host: "short.weixin.qq.com".into(),
        };
        let qr_req = group_qr_code_request(&state, "123@chatroom", 0).unwrap();
        assert!(!qr_req.is_empty());

        let base_ok = p::message(&[p::int32(1, 0)]).unwrap();
        let qr_buf = p::message(&[p::uint(1, 4), p::bytes(2, b"\x89PNG")]).unwrap();
        let qr_resp = p::message(&[
            p::bytes(1, &base_ok),
            p::bytes(2, &qr_buf),
            p::uint(5, 1),
            p::bytes(6, b"Valid for 7 days"),
        ])
        .unwrap();
        let qr = decode_group_qr_code(&qr_resp).unwrap();
        assert_eq!(qr.image_bytes, b"\x89PNG");
        assert_eq!(qr.style, 1);
        assert_eq!(qr.footer_wording.as_deref(), Some("Valid for 7 days"));

        let ann_req = set_group_announcement_request(&state, "123@chatroom", "Welcome").unwrap();
        let ann_fields = p::decode(&ann_req).unwrap();
        assert_eq!(p::data(&ann_fields, 2).unwrap(), b"123@chatroom");
        assert_eq!(p::data(&ann_fields, 3).unwrap(), b"Welcome");
        assert_eq!(
            decode_set_group_announcement(&p::bytes(1, &base_ok)).unwrap(),
            0
        );
    }
}
