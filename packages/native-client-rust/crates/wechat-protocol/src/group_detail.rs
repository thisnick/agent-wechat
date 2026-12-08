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
/// Largest QR image accepted from CGI 168.
const MAX_GROUP_QR_IMAGE_BYTES: usize = 2 * 1024 * 1024;

/// A group's invite QR code as WeChat returned it. Linux shows `image` when it
/// has bytes and otherwise draws a code from `url`; it stores neither.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct GroupQrCode {
    /// The finished image (response field 2). Empty when WeChat sent only `url`.
    pub image: Vec<u8>,
    /// The text the code holds (response field 9), when WeChat sent it.
    pub url: Option<String>,
}

/// Build the CGI 168 (`getqrcode`) request the Linux Group Info dialog sends
/// for a group's invite code: the group as an `SKBuiltinString` in field 2,
/// the constant 994 in field 3 and an explicit 0 in field 4.
pub fn group_qr_code_request(state: &AccountState, group: &str) -> Result<Vec<u8>> {
    ordinary_identity(group)?;
    ensure!(
        group.ends_with("@chatroom") && group.len() > 9,
        "invalid_group_identity"
    );
    p::message(&[
        p::bytes(1, &wire::base_request(&state.device, state.uin, 0)?),
        p::bytes(2, &p::bytes(1, group.as_bytes())),
        p::uint(3, 994),
        p::uint(4, 0),
    ])
}

/// Decode a CGI 168 reply. Linux reads only fields 2 (image) and 9 (URL)
/// besides the base response; a reply with neither is an error.
pub fn decode_group_qr_code(raw: &[u8]) -> Result<GroupQrCode> {
    let f = p::decode(raw)?;
    ServiceRejected::check(Service::GroupQrCode, p::base_code(&f)?)?;
    let image = match p::optional_data(&f, 2)? {
        Some(buffer) => p::unbuffer(buffer)?,
        None => vec![],
    };
    ensure!(
        image.len() <= MAX_GROUP_QR_IMAGE_BYTES,
        "group_qr_code_unavailable"
    );
    let url = p::optional_data(&f, 9)?
        .map(|raw| std::str::from_utf8(raw).map(str::to_owned))
        .transpose()?
        .filter(|url| !url.is_empty());
    ensure!(
        !image.is_empty() || url.is_some(),
        "group_qr_code_unavailable"
    );
    Ok(GroupQrCode { image, url })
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

    /// Hand-written CGI 168 replies (not produced by our encoder).
    #[test]
    fn group_qr_code_replies_keep_the_image_or_the_url() {
        // base {1: 0}, field 2 = buffer {1: 4, 2: PNG magic}, field 5 = 1,
        // field 12 = 0 (status): Linux ignores 5 and 12.
        let image = [
            0x0a, 0x02, 0x08, 0x00, 0x12, 0x08, 0x08, 0x04, 0x12, 0x04, 0x89, b'P', b'N', b'G',
            0x28, 0x01, 0x60, 0x00,
        ];
        let qr = decode_group_qr_code(&image).unwrap();
        assert_eq!(qr.image, b"\x89PNG");
        assert_eq!(qr.url, None);
        // An empty buffer with a URL in field 9.
        let url = [
            0x0a, 0x02, 0x08, 0x00, 0x12, 0x02, 0x08, 0x00, 0x4a, 0x05, b'h', b't', b't', b'p',
            b's',
        ];
        let qr = decode_group_qr_code(&url).unwrap();
        assert!(qr.image.is_empty());
        assert_eq!(qr.url.as_deref(), Some("https"));
        // Neither, a rejection (base code -1), and a buffer whose length lies.
        for bad in [
            &[0x0a, 0x02, 0x08, 0x00][..],
            &[
                0x0a, 0x0b, 0x08, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01,
            ][..],
            &[0x0a, 0x02, 0x08, 0x00, 0x12, 0x04, 0x08, 0x05, 0x12, 0x00][..],
        ] {
            assert!(decode_group_qr_code(bad).is_err());
        }
    }
}
