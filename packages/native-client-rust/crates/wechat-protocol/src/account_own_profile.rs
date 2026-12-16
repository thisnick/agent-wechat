//! Account-owned personal-profile requests (`getprofile`, profile oplogs,
//! `uploadhdheadimg`, and own `getqrcode`).
use super::*;
use crate::own_profile::{
    self, AvatarUploadChunk, OwnProfile, OwnProfileOplog, OwnProfileOplogReply, OwnQrCode,
    OwnQrCodeStyle, UploadedAvatar, AVATAR_UPLOAD_CHUNK_BYTES, GET_PROFILE_CGI, GET_PROFILE_PATH,
    MAX_AVATAR_UPLOAD_BYTES, OPLOG_CGI, OPLOG_PATH, OWN_QR_CODE_CGI, OWN_QR_CODE_PATH,
    UPLOAD_HD_HEAD_IMG_CGI, UPLOAD_HD_HEAD_IMG_PATH,
};

impl NativeClient {
    /// Fetch the logged-in account's raw `getprofile` (CGI 302) protobuf bytes.
    pub async fn own_profile_raw(&self) -> Result<Vec<u8>> {
        self.account_single_rpc(
            |state| {
                let body = own_profile::get_profile_request(state)
                    .map_err(|error| error.context(crate::NativeRequestNotSubmitted))?;
                Ok((GET_PROFILE_CGI, Cow::Borrowed(GET_PROFILE_PATH), body))
            },
            |_, raw| Ok(raw),
        )
        .await
    }

    /// Fetch and decode the logged-in account's personal profile (CGI 302).
    pub async fn own_profile(&self) -> Result<OwnProfile> {
        let raw = self.own_profile_raw().await?;
        own_profile::decode_get_profile(&raw)
    }

    /// Submit one or more personal-profile oplog operations via CGI 681 (`oplog`)
    /// and return the raw protobuf reply bytes.
    pub async fn own_profile_oplog_raw(&self, ops: &[OwnProfileOplog]) -> Result<Vec<u8>> {
        let body = own_profile::own_profile_oplog_request(ops)
            .map_err(|error| error.context(crate::NativeRequestNotSubmitted))?;
        self.account_single_rpc(
            move |_| Ok((OPLOG_CGI, Cow::Borrowed(OPLOG_PATH), body)),
            |_, raw| Ok(raw),
        )
        .await
    }

    /// Submit one or more personal-profile oplog operations via CGI 681 (`oplog`)
    /// and decode the per-operation server results.
    pub async fn update_own_profile_oplogs(
        &self,
        ops: &[OwnProfileOplog],
    ) -> Result<OwnProfileOplogReply> {
        let raw = self.own_profile_oplog_raw(ops).await?;
        own_profile::decode_own_profile_oplog(&raw, ops.len())
    }

    /// Upload a prepared JPEG or PNG avatar via CGI 157 (`uploadhdheadimg`, direct
    /// chunked `UploadMode = 0`) and return the final server-assigned URLs.
    pub async fn upload_own_avatar(&self, image_bytes: &[u8]) -> Result<UploadedAvatar> {
        ensure!(
            !image_bytes.is_empty() && image_bytes.len() <= MAX_AVATAR_UPLOAD_BYTES,
            "image_size_limit"
        );
        let total_len = u32::try_from(image_bytes.len())?;
        let md5_hex = hex::encode(crate::crypto::md5(image_bytes));
        let payload = image_bytes.to_vec();
        let transport = self.transport.clone();
        let options = self.options.clone();
        let runner = transport.clone();

        self.run_account_exchange(&runner, move |mut parts| async move {
            let result = async {
                let mut start_pos: u32 = 0;
                let mut last_reply: Option<UploadedAvatar> = None;

                while (start_pos as usize) < payload.len() {
                    let start = start_pos as usize;
                    let end = (start + AVATAR_UPLOAD_CHUNK_BYTES).min(payload.len());
                    let chunk = AvatarUploadChunk {
                        total_len,
                        start_pos,
                        data: payload[start..end].to_vec(),
                        md5_hex: md5_hex.clone(),
                    };
                    let request = Zeroizing::new(
                        own_profile::upload_hd_head_img_request(&parts.state, &chunk)
                            .map_err(|error| error.context(crate::NativeRequestNotSubmitted))?,
                    );
                    let raw = Self::async_authenticated_rpc_step(
                        &options,
                        &transport,
                        &parts.owner.short_link,
                        &parts.exchange,
                        &parts.cancellation,
                        &mut parts.state,
                        &mut parts.prior_admission,
                        UPLOAD_HD_HEAD_IMG_CGI,
                        UPLOAD_HD_HEAD_IMG_PATH,
                        &request,
                        || Ok(()),
                    )
                    .await?;
                    let reply = own_profile::decode_upload_hd_head_img(&raw)?;
                    let finished =
                        reply.start_pos >= total_len || !reply.big_head_img_url.is_empty();
                    let next_pos = reply.start_pos;
                    last_reply = Some(reply);
                    if finished {
                        break;
                    }
                    ensure!(
                        next_pos > start_pos,
                        "Avatar upload made no progress from offset {start_pos}"
                    );
                    start_pos = next_pos;
                }

                let final_reply = last_reply.context("Empty avatar payload")?;
                ensure!(
                    !final_reply.big_head_img_url.is_empty() || final_reply.start_pos >= total_len,
                    "Avatar upload did not complete"
                );
                Ok(final_reply)
            }
            .await;
            (parts, result)
        })
        .await
    }

    /// Fetch or reset (`reset = true`) the logged-in account's own QR code via
    /// CGI 168 (`getqrcode`), returning the raw protobuf reply bytes.
    pub async fn own_qr_code_raw(
        &self,
        style: OwnQrCodeStyle,
        reset: bool,
        current_url: Option<&str>,
    ) -> Result<Vec<u8>> {
        let current_url = current_url.map(str::to_owned);
        self.account_single_rpc(
            move |state| {
                let body =
                    own_profile::own_qr_code_request(state, style, reset, current_url.as_deref())
                        .map_err(|error| error.context(crate::NativeRequestNotSubmitted))?;
                Ok((OWN_QR_CODE_CGI, Cow::Borrowed(OWN_QR_CODE_PATH), body))
            },
            |_, raw| Ok(raw),
        )
        .await
    }

    /// Fetch or reset (`reset = true`) and decode the logged-in account's own QR
    /// code via CGI 168 (`getqrcode`).
    pub async fn own_qr_code(
        &self,
        style: OwnQrCodeStyle,
        reset: bool,
        current_url: Option<&str>,
    ) -> Result<OwnQrCode> {
        let raw = self.own_qr_code_raw(style, reset, current_url).await?;
        own_profile::decode_own_qr_code(&raw)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::super::tests::{
        client, synthetic_business_reply, synthetic_short_session, MockClock, ScriptedShortHttp,
        UnusedStreamTransport,
    };
    use super::*;
    use crate::protobuf as p;

    #[tokio::test]
    async fn multichunk_upload_own_avatar_succeeds_inside_scoped_request() {
        let initial = client().export_account_state().unwrap();
        let short_session = synthetic_short_session();
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe0];
        jpeg.resize(AVATAR_UPLOAD_CHUNK_BYTES + 1234, 0x5a);
        let total = jpeg.len() as u64;
        let expected_md5 = hex::encode(crate::crypto::md5(&jpeg));

        let make_reply = |next_pos: u64, big: &str, small: &str, cookie: &[u8]| {
            let mut fields = vec![
                p::bytes(1, &p::uint(1, 0)),
                p::uint(2, total),
                p::uint(3, next_pos),
            ];
            if !big.is_empty() {
                fields.push(p::bytes(4, expected_md5.as_bytes()));
                fields.push(p::bytes(5, big.as_bytes()));
                fields.push(p::bytes(6, small.as_bytes()));
            }
            let plain = p::message(&fields).unwrap();
            synthetic_business_reply(&initial, UPLOAD_HD_HEAD_IMG_CGI.into(), cookie, &plain)
        };

        let http = Arc::new(ScriptedShortHttp {
            session: short_session.clone(),
            responses: Mutex::new(
                [
                    Ok(make_reply(AVATAR_UPLOAD_CHUNK_BYTES as u64, "", "", b"av1")),
                    Ok(make_reply(
                        total,
                        "https://mmhead.c2c.wechat.com/big/0",
                        "https://mmhead.c2c.wechat.com/small/132",
                        b"av2",
                    )),
                ]
                .into_iter()
                .collect(),
            ),
            seen_paths: Mutex::new(Vec::new()),
            seen_packets: Mutex::new(Vec::new()),
        });
        let transport = crate::transport::ProtocolTransport::new(
            Arc::new(UnusedStreamTransport),
            http.clone(),
            Arc::new(MockClock(AtomicU64::new(100))),
        );
        let client =
            NativeClient::from_account_with_transport(initial, NativeOptions::default(), transport)
                .unwrap();
        client.owned_account().unwrap().short_link.put_at_ms(
            "long.weixin.qq.com",
            short_session,
            100,
        );

        let reply = client
            .request(async |scoped| scoped.upload_own_avatar(&jpeg).await)
            .await
            .unwrap();
        assert_eq!(
            reply.big_head_img_url,
            "https://mmhead.c2c.wechat.com/big/0"
        );
        assert_eq!(
            reply.small_head_img_url,
            "https://mmhead.c2c.wechat.com/small/132"
        );
        assert_eq!(http.seen_paths.lock().unwrap().len(), 2);
    }
}
