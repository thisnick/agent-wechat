//! Shared complete Saved reads and receipt-derived reconciliation.
use super::*;
use wechat_error::codes;
use wechat_protocol::{custom_stickers as wire, protobuf as pb};
impl Core {
    fn saved_read_with(
        &self,
        account: &str,
        id: &str,
        fence: &MediaAuthorizationFence,
        retain: &mut dyn FnMut(&[u8]) -> Result<()>,
        permit: &mut MediaAccountPermit,
        request: &[u8],
    ) -> Result<wire::CustomStickerPage> {
        self.resume_media_state(account, id, fence)?;
        let mut state = self.account_state(account)?;
        let raw = permit.transfer(self, account, || {
            self.native_request(account, &mut state, async |ctx| {
                ctx.custom_stickers_raw(request).await
            })
        })?;
        ensure!(raw.len() <= 2 * 1024 * 1024, codes::STICKER_RECEIPT_LIMIT);
        retain(&raw)?;
        self.resume_media_state(account, id, fence)?;
        let fields = pb::decode(&raw)?;
        let code = pb::base_code(&fields)?;
        if code != 0 {
            return Err(anyhow::Error::new(StickerServiceRejected {
                stage: "custom_stickers",
                code,
            })
            .context(codes::CUSTOM_STICKERS_REJECTED));
        }
        wire::decode_custom_stickers(&raw)
    }
    pub(super) fn read_saved_order_with(
        &self,
        account: &str,
        id: &str,
        fence: &MediaAuthorizationFence,
        retain: &mut dyn FnMut(&[u8]) -> Result<()>,
        permit: &mut MediaAccountPermit,
    ) -> Result<(Vec<String>, Option<String>)> {
        read_saved_order_pages(&mut |request| {
            self.saved_read_with(account, id, fence, retain, permit, request)
        })
    }
    #[allow(clippy::too_many_arguments)] // Receipt sink and network permit have independent lifetimes.
    pub(super) fn reconcile_saved_order_with(
        &self,
        account: &str,
        id: &str,
        fence: &MediaAuthorizationFence,
        retain: &mut dyn FnMut(&[u8]) -> Result<()>,
        permit: &mut MediaAccountPermit,
        order: Vec<String>,
    ) -> Result<()> {
        let before = self.saved_stickers(account)?;
        let reader = self.profile_reader_owned(account)?;
        let mut missing = Vec::new();
        for item in &order {
            match reader.saved_sticker_record(item) {
                Ok(_) => {}
                Err(wechat_profile::ProfileError::NotCached) => missing.push(item.clone()),
                Err(error) => return Err(error.into()),
            }
        }
        let mut records = Vec::new();
        for batch in missing.chunks(100) {
            let page = self.saved_read_with(
                account,
                id,
                fence,
                retain,
                permit,
                &wire::custom_sticker_metadata_request(batch)?,
            )?;
            for item in page.metadata {
                ensure!(
                    batch.contains(&item.id),
                    codes::UNREQUESTED_STICKER_METADATA
                );
                let fields = pb::decode(&item.raw)?;
                let string = |n| -> Result<String> {
                    Ok(
                        std::str::from_utf8(pb::optional_data(&fields, n)?.unwrap_or_default())?
                            .into(),
                    )
                };
                records.push(wechat_profile::SavedStickerRecord {
                    id: item.id,
                    cdn_url: string(2)?,
                    thumb_url: string(3)?,
                    encrypt_url: string(5)?,
                    aes_key: string(6)?,
                    product_id: string(7)?,
                    extern_url: string(8)?,
                    extern_md5: string(9)?,
                    ..Default::default()
                });
            }
        }
        ensure!(
            records.len() == missing.len(),
            codes::STICKER_METADATA_INCOMPLETE
        );
        let removed_metadata = before
            .items
            .iter()
            .filter(|item| !order.contains(&item.id))
            .map(|item| item.id.clone())
            .collect();
        self.resume_media_state(account, id, fence)?;
        self.apply_saved_sticker_receipt(
            account,
            before.revision,
            wechat_profile::SavedStickerProjection {
                order,
                removed_metadata,
                records,
            },
        )?;
        Ok(())
    }
}

fn read_saved_order_pages(
    fetch: &mut dyn FnMut(&[u8]) -> Result<wire::CustomStickerPage>,
) -> Result<(Vec<String>, Option<String>)> {
    let mut order = Vec::new();
    let mut cursor = (0, Vec::new());
    for _ in 0..100 {
        let page = fetch(&wire::custom_sticker_list_request(cursor.0, &cursor.1)?)?;
        for item in &page.ids {
            ensure!(
                order.len() < 10000 && !order.contains(item),
                codes::STICKER_LIST_INVALID
            );
            order.push(item.clone());
        }
        if page.complete {
            return Ok((order, page.version));
        }
        // The service may paginate with an opaque continuation buffer while omitting
        // field 2 (Index). Official clients read the protobuf default (0) in that case;
        // keep sticker_cursor_missing when both fields are absent.
        let next_index = match page.next_index {
            Some(index) => index,
            None if !page.next_data.is_empty() => 0,
            None => bail!(codes::STICKER_CURSOR_MISSING),
        };
        let next = (next_index, page.next_data);
        ensure!(next != cursor, codes::STICKER_CURSOR_NOT_ADVANCING);
        cursor = next;
    }
    bail!(codes::STICKER_PAGE_LIMIT)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID_1: &str = "00000000000000000000000000000001";
    const ID_2: &str = "00000000000000000000000000000002";

    #[test]
    fn saved_order_paginates_when_next_index_is_omitted_with_opaque_cursor() {
        let base_ok = pb::bytes(1, &pb::uint(1, 0));
        let token = b"opaque-next-page-token";
        let page1 = pb::message(&[
            base_ok.clone(),
            pb::bytes(3, ID_1.as_bytes()),
            pb::uint(4, 0),
            pb::bytes(6, token),
        ])
        .unwrap();
        let page2 = pb::message(&[
            base_ok,
            pb::bytes(3, ID_2.as_bytes()),
            pb::uint(4, 1),
            pb::bytes(8, b"v2"),
        ])
        .unwrap();

        let mut seen_requests = Vec::new();
        let (order, version) = read_saved_order_pages(&mut |request| {
            let decoded = pb::decode(request)?;
            let index = pb::scalar(&decoded, 1)?;
            let data = pb::optional_data(&decoded, 5)?.unwrap_or_default().to_vec();
            seen_requests.push((index, data));
            let raw = if seen_requests.len() == 1 {
                &page1
            } else {
                &page2
            };
            wire::decode_custom_stickers(raw)
        })
        .unwrap();

        assert_eq!(order, vec![ID_1.to_string(), ID_2.to_string()]);
        assert_eq!(version.as_deref(), Some("v2"));
        assert_eq!(seen_requests, vec![(0, Vec::new()), (0, token.to_vec())]);
    }

    #[test]
    fn saved_order_paginates_with_numeric_index_and_empty_cursor() {
        let base_ok = pb::bytes(1, &pb::uint(1, 0));
        let page1 = pb::message(&[
            base_ok.clone(),
            pb::uint(2, 100),
            pb::bytes(3, ID_1.as_bytes()),
            pb::uint(4, 0),
        ])
        .unwrap();
        let page2 = pb::message(&[base_ok, pb::bytes(3, ID_2.as_bytes()), pb::uint(4, 1)]).unwrap();

        let mut seen_requests = Vec::new();
        let (order, version) = read_saved_order_pages(&mut |request| {
            let decoded = pb::decode(request)?;
            let index = pb::scalar(&decoded, 1)?;
            let data = pb::optional_data(&decoded, 5)?.unwrap_or_default().to_vec();
            seen_requests.push((index, data));
            let raw = if seen_requests.len() == 1 {
                &page1
            } else {
                &page2
            };
            wire::decode_custom_stickers(raw)
        })
        .unwrap();

        assert_eq!(order, vec![ID_1.to_string(), ID_2.to_string()]);
        assert_eq!(version, None);
        assert_eq!(seen_requests, vec![(0, Vec::new()), (100, Vec::new())]);
    }

    #[test]
    fn saved_order_rejects_missing_and_repeating_cursors() {
        let base_ok = pb::bytes(1, &pb::uint(1, 0));
        // Neither next_index nor next_data on a non-final page -> sticker_cursor_missing.
        let missing = pb::message(&[
            base_ok.clone(),
            pb::bytes(3, ID_1.as_bytes()),
            pb::uint(4, 0),
        ])
        .unwrap();
        let err =
            read_saved_order_pages(&mut |_| wire::decode_custom_stickers(&missing)).unwrap_err();
        assert_eq!(err.to_string(), "sticker_cursor_missing");

        // Explicit next_index=0 with empty next_data matches initial cursor -> not advancing.
        let zero = pb::message(&[
            base_ok.clone(),
            pb::uint(2, 0),
            pb::bytes(3, ID_1.as_bytes()),
            pb::uint(4, 0),
        ])
        .unwrap();
        let err = read_saved_order_pages(&mut |_| wire::decode_custom_stickers(&zero)).unwrap_err();
        assert_eq!(err.to_string(), "sticker_cursor_not_advancing");

        // Repeated opaque token across pages -> sticker_cursor_not_advancing.
        let page1 = pb::message(&[
            base_ok.clone(),
            pb::bytes(3, ID_1.as_bytes()),
            pb::uint(4, 0),
            pb::bytes(6, b"same-token"),
        ])
        .unwrap();
        let page2 = pb::message(&[
            base_ok,
            pb::bytes(3, ID_2.as_bytes()),
            pb::uint(4, 0),
            pb::bytes(6, b"same-token"),
        ])
        .unwrap();
        let mut calls = 0usize;
        let err = read_saved_order_pages(&mut |_| {
            calls += 1;
            wire::decode_custom_stickers(if calls == 1 { &page1 } else { &page2 })
        })
        .unwrap_err();
        assert_eq!(calls, 2);
        assert_eq!(err.to_string(), "sticker_cursor_not_advancing");
    }
}
