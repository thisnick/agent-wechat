//! Account-owned personal-profile requests (`getprofile`, profile oplogs,
//! `uploadhdheadimg`, and own `getqrcode`).
use super::*;
use crate::own_profile::{
    self, AvatarUploadChunk, OwnProfile, OwnProfileOplog, OwnProfileOplogReply, OwnQrCode,
    OwnQrCodeStyle, UploadedAvatar, AVATAR_UPLOAD_CHUNK_BYTES, GET_PROFILE_CGI, GET_PROFILE_PATH,
    MAX_AVATAR_UPLOAD_BYTES, OPLOG_CGI, OPLOG_PATH, OWN_QR_CODE_CGI, OWN_QR_CODE_PATH,
    UPLOAD_HD_HEAD_IMG_CGI, UPLOAD_HD_HEAD_IMG_PATH,
};

/// Chunk-size ladder for `upload_own_avatar` chunk-0 fallback:
/// 256 KiB (multi-record short-link) -> 60 KiB (single MMTLS record, < 64 KiB
/// on wire) -> 8 KiB (legacy baseline).
const AVATAR_UPLOAD_FALLBACK_CHUNKS: &[usize] = &[AVATAR_UPLOAD_CHUNK_BYTES, 60 * 1024, 8 * 1024];

fn next_fallback_chunk_size(
    start_pos: u32,
    sent_len: usize,
    submitted: bool,
    error: &anyhow::Error,
    can_continue: bool,
) -> Option<usize> {
    if start_pos != 0 || !submitted || !can_continue {
        return None;
    }
    if crate::errors::is_session_rejected(error)
        || crate::errors::AccountInterrupted::find(error).is_some()
        || crate::errors::find::<crate::NativeRequestNotSubmitted>(error).is_some()
        || crate::errors::find::<crate::transport::CertificateNameMismatch>(error).is_some()
        || matches!(
            crate::transport::find_transport_error(error),
            Some(
                crate::transport::TransportError::DestinationNotAllowed
                    | crate::transport::TransportError::TlsUnsupported
                    | crate::transport::TransportError::ResponseTooLarge
            )
        )
    {
        return None;
    }
    AVATAR_UPLOAD_FALLBACK_CHUNKS
        .iter()
        .copied()
        .find(|&size| size < sent_len)
}

struct AvatarUploadState<'a> {
    payload: &'a [u8],
    total_len: u32,
    md5_hex: String,
    start_pos: u32,
    chunk_size: usize,
    last_reply: Option<UploadedAvatar>,
}

impl<'a> AvatarUploadState<'a> {
    fn new(payload: &'a [u8], total_len: u32, md5_hex: String) -> Self {
        Self {
            payload,
            total_len,
            md5_hex,
            start_pos: 0,
            chunk_size: AVATAR_UPLOAD_CHUNK_BYTES,
            last_reply: None,
        }
    }

    fn next_chunk(&self) -> Option<AvatarUploadChunk> {
        let start = self.start_pos as usize;
        if start >= self.payload.len() {
            return None;
        }
        let end = (start + self.chunk_size).min(self.payload.len());
        Some(AvatarUploadChunk {
            total_len: self.total_len,
            start_pos: self.start_pos,
            data: self.payload[start..end].to_vec(),
            md5_hex: self.md5_hex.clone(),
        })
    }

    fn try_step_down(
        &mut self,
        sent_len: usize,
        submitted: bool,
        error: &anyhow::Error,
        can_continue: bool,
    ) -> bool {
        let Some(smaller) =
            next_fallback_chunk_size(self.start_pos, sent_len, submitted, error, can_continue)
        else {
            return false;
        };
        self.chunk_size = smaller;
        true
    }

    fn accept_reply(&mut self, reply: UploadedAvatar) -> Result<bool> {
        let finished = reply.start_pos >= self.total_len || !reply.big_head_img_url.is_empty();
        let next_pos = reply.start_pos;
        self.last_reply = Some(reply);
        if finished {
            return Ok(true);
        }
        ensure!(
            next_pos > self.start_pos,
            "Avatar upload made no progress from offset {}",
            self.start_pos
        );
        self.start_pos = next_pos;
        Ok(false)
    }

    fn finish(self) -> Result<UploadedAvatar> {
        let final_reply = self.last_reply.context("Empty avatar payload")?;
        ensure!(
            !final_reply.big_head_img_url.is_empty() || final_reply.start_pos >= self.total_len,
            "Avatar upload did not complete"
        );
        Ok(final_reply)
    }
}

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
    pub async fn upload_own_avatar(&self, jpeg_bytes: &[u8]) -> Result<UploadedAvatar> {
        ensure!(
            !jpeg_bytes.is_empty() && jpeg_bytes.len() <= MAX_AVATAR_UPLOAD_BYTES,
            "image_size_limit"
        );
        let total_len = u32::try_from(jpeg_bytes.len())?;
        let md5_hex = hex::encode(crate::crypto::md5(jpeg_bytes));
        let payload = jpeg_bytes.to_vec();
        let transport = self.transport.clone();
        let options = self.options.clone();
        let runner = transport.clone();

        self.run_account_exchange(&runner, move |mut parts| async move {
            let result = async {
                let mut upload = AvatarUploadState::new(&payload, total_len, md5_hex);
                while let Some(chunk) = upload.next_chunk() {
                    let sent_len = chunk.data.len();
                    let request = Zeroizing::new(
                        own_profile::upload_hd_head_img_request(&parts.state, &chunk)
                            .map_err(|error| error.context(crate::NativeRequestNotSubmitted))?,
                    );
                    let mut submitted = false;
                    let step = Self::async_authenticated_rpc_step(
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
                        || {
                            submitted = true;
                            Ok(())
                        },
                    )
                    .await
                    .and_then(|raw| own_profile::decode_upload_hd_head_img(&raw));
                    let reply = match step {
                        Ok(reply) => reply,
                        Err(error) => {
                            let can_continue = !parts.cancellation.load(Ordering::Acquire)
                                && parts.exchange.check().is_ok();
                            if upload.try_step_down(sent_len, submitted, &error, can_continue) {
                                continue;
                            }
                            return Err(error);
                        }
                    };
                    if upload.accept_reply(reply)? {
                        break;
                    }
                }
                upload.finish()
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

    fn decode_avatar_request(packet: &[u8], request_key: &[u8]) -> (u64, u64, Vec<u8>, String) {
        let env = crate::business::split(packet).unwrap();
        assert_eq!(env.cgi, u64::from(UPLOAD_HD_HEAD_IMG_CGI));
        let body = crate::crypto::envelope_open(&env.payload, request_key, b"").unwrap();
        let plain = if env.compression == 1 {
            crate::crypto::inflate(&body).unwrap()
        } else {
            body
        };
        let fields = p::decode(&plain).unwrap();
        let total = p::scalar(&fields, 2).unwrap();
        let start_pos = p::scalar(&fields, 3).unwrap();
        assert_eq!(p::scalar(&fields, 4).unwrap(), 1);
        let data = p::unbuffer(p::data(&fields, 5).unwrap()).unwrap();
        let md5_hex = std::str::from_utf8(p::data(&fields, 6).unwrap())
            .unwrap()
            .to_owned();
        assert_eq!(
            std::str::from_utf8(p::data(&fields, 10).unwrap()).unwrap(),
            md5_hex
        );
        assert_eq!(p::scalar(&fields, 11).unwrap(), 0);
        (total, start_pos, data, md5_hex)
    }

    fn make_avatar_reply(
        state: &AccountState,
        total: u64,
        next_pos: u64,
        md5_hex: &str,
        big: &str,
        small: &str,
        cookie: &[u8],
    ) -> Vec<u8> {
        let mut fields = vec![
            p::bytes(1, &p::uint(1, 0)),
            p::uint(2, total),
            p::uint(3, next_pos),
        ];
        if !big.is_empty() {
            fields.push(p::bytes(4, md5_hex.as_bytes()));
            fields.push(p::bytes(5, big.as_bytes()));
            fields.push(p::bytes(6, small.as_bytes()));
        }
        let plain = p::message(&fields).unwrap();
        synthetic_business_reply(state, UPLOAD_HD_HEAD_IMG_CGI.into(), cookie, &plain)
    }

    fn make_avatar_rejection(state: &AccountState, code: i32, cookie: &[u8]) -> Vec<u8> {
        let plain = p::message(&[p::bytes(1, &p::uint(1, code as i64 as u64))]).unwrap();
        synthetic_business_reply(state, UPLOAD_HD_HEAD_IMG_CGI.into(), cookie, &plain)
    }

    fn scripted_avatar_client(
        initial: AccountState,
        responses: Vec<Result<Vec<u8>>>,
        seed_short_session: bool,
    ) -> (NativeClient, Arc<ScriptedShortHttp>) {
        let short_session = synthetic_short_session();
        let http = Arc::new(ScriptedShortHttp {
            session: short_session.clone(),
            responses: Mutex::new(responses.into_iter().collect()),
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
        if seed_short_session {
            client.owned_account().unwrap().short_link.put_at_ms(
                "long.weixin.qq.com",
                short_session,
                100,
            );
        }
        (client, http)
    }

    fn synthetic_incompressible_jpeg(len: usize) -> Vec<u8> {
        let mut out = vec![0xff, 0xd8, 0xff, 0xe0];
        let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
        while out.len() < len {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            out.extend_from_slice(&state.to_le_bytes());
        }
        out.truncate(len);
        out
    }

    #[tokio::test]
    async fn multichunk_upload_own_avatar_succeeds_inside_scoped_request() {
        let initial = client().export_account_state().unwrap();
        let jpeg = synthetic_incompressible_jpeg(256 * 1024 + 1234);
        let total = jpeg.len() as u64;
        let expected_md5 = hex::encode(crate::crypto::md5(&jpeg));

        let (client, http) = scripted_avatar_client(
            initial.clone(),
            vec![
                Ok(make_avatar_reply(
                    &initial,
                    total,
                    256 * 1024,
                    &expected_md5,
                    "",
                    "",
                    b"av1",
                )),
                Ok(make_avatar_reply(
                    &initial,
                    total,
                    total,
                    &expected_md5,
                    "https://mmhead.c2c.wechat.com/big/0",
                    "https://mmhead.c2c.wechat.com/small/132",
                    b"av2",
                )),
            ],
            true,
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

        let packets = http.seen_packets.lock().unwrap();
        assert_eq!(packets.len(), 2);
        // Incompressible 256 KiB chunk exceeds a single 65,519-byte MMTLS record.
        assert!(packets[0].len() > 256 * 1024);
        let (total0, pos0, data0, md5_0) = decode_avatar_request(&packets[0], &initial.request_key);
        assert_eq!((total0, pos0, data0.len()), (total, 0, 256 * 1024));
        assert_eq!(data0, jpeg[..256 * 1024]);
        assert_eq!(md5_0, expected_md5);

        let (total1, pos1, data1, md5_1) = decode_avatar_request(&packets[1], &initial.request_key);
        assert_eq!((total1, pos1, data1.len()), (total, 256 * 1024, 1234));
        assert_eq!(data1, jpeg[256 * 1024..]);
        assert_eq!(md5_1, expected_md5);
    }

    #[tokio::test]
    async fn upload_own_avatar_steps_down_256k_to_60k_to_8k_on_chunk0_rejection() {
        let initial = client().export_account_state().unwrap();
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe0];
        jpeg.resize(256 * 1024 + 1234, 0x5a);
        let total = jpeg.len() as u64;
        let expected_md5 = hex::encode(crate::crypto::md5(&jpeg));

        let (client, http) = scripted_avatar_client(
            initial.clone(),
            vec![
                Ok(make_avatar_rejection(&initial, -1, b"r1")),
                Ok(make_avatar_rejection(&initial, -1, b"r2")),
                Ok(make_avatar_reply(
                    &initial,
                    total,
                    8 * 1024,
                    &expected_md5,
                    "",
                    "",
                    b"av1",
                )),
                Ok(make_avatar_reply(
                    &initial,
                    total,
                    total,
                    &expected_md5,
                    "https://mmhead.c2c.wechat.com/big/8k",
                    "https://mmhead.c2c.wechat.com/small/8k",
                    b"av2",
                )),
            ],
            true,
        );

        let reply = client.upload_own_avatar(&jpeg).await.unwrap();
        assert_eq!(
            reply.big_head_img_url,
            "https://mmhead.c2c.wechat.com/big/8k"
        );

        let packets = http.seen_packets.lock().unwrap();
        let observed: Vec<(u64, usize)> = packets
            .iter()
            .map(|pkt| {
                let (_, pos, data, _) = decode_avatar_request(pkt, &initial.request_key);
                (pos, data.len())
            })
            .collect();
        assert_eq!(
            observed,
            vec![
                (0, 256 * 1024),
                (0, 60 * 1024),
                (0, 8 * 1024),
                (8 * 1024, 8 * 1024),
            ]
        );
    }

    #[tokio::test]
    async fn upload_own_avatar_steps_down_midsize_payload_to_60k_and_keeps_it() {
        let initial = client().export_account_state().unwrap();
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe0];
        jpeg.resize(100 * 1024, 0x5a);
        let total = jpeg.len() as u64;
        let expected_md5 = hex::encode(crate::crypto::md5(&jpeg));

        let (client, http) = scripted_avatar_client(
            initial.clone(),
            vec![
                Ok(make_avatar_rejection(&initial, -1, b"r1")),
                Ok(make_avatar_reply(
                    &initial,
                    total,
                    60 * 1024,
                    &expected_md5,
                    "",
                    "",
                    b"av1",
                )),
                Ok(make_avatar_reply(
                    &initial,
                    total,
                    total,
                    &expected_md5,
                    "https://mmhead.c2c.wechat.com/big/60k",
                    "https://mmhead.c2c.wechat.com/small/60k",
                    b"av2",
                )),
            ],
            true,
        );

        let reply = client.upload_own_avatar(&jpeg).await.unwrap();
        assert_eq!(
            reply.big_head_img_url,
            "https://mmhead.c2c.wechat.com/big/60k"
        );

        let packets = http.seen_packets.lock().unwrap();
        let observed: Vec<(u64, usize)> = packets
            .iter()
            .map(|pkt| {
                let (_, pos, data, _) = decode_avatar_request(pkt, &initial.request_key);
                (pos, data.len())
            })
            .collect();
        assert_eq!(
            observed,
            vec![(0, 100 * 1024), (0, 60 * 1024), (60 * 1024, 40 * 1024)]
        );
    }

    #[tokio::test]
    async fn upload_own_avatar_skips_fallback_for_session_small_later_or_unsent_errors() {
        let initial = client().export_account_state().unwrap();
        let mut large = vec![0xff, 0xd8, 0xff, 0xe0];
        large.resize(256 * 1024 + 1234, 0x5a);
        let total = large.len() as u64;
        let expected_md5 = hex::encode(crate::crypto::md5(&large));

        // 1. Session rejection (-13) must fail immediately without fallback.
        let (session_client, session_http) = scripted_avatar_client(
            initial.clone(),
            vec![Ok(make_avatar_rejection(
                &initial,
                crate::errors::ServiceRejected::SESSION_REJECTED,
                b"r1",
            ))],
            true,
        );
        let err = session_client.upload_own_avatar(&large).await.unwrap_err();
        assert!(crate::errors::is_session_rejected(&err));
        assert_eq!(session_http.seen_packets.lock().unwrap().len(), 1);

        // 2. Small payload (<= 8 KiB) must not retry the same bytes.
        let small = vec![0x5a; 4096];
        let (small_client, small_http) = scripted_avatar_client(
            initial.clone(),
            vec![Ok(make_avatar_rejection(&initial, -1, b"r1"))],
            true,
        );
        assert!(small_client.upload_own_avatar(&small).await.is_err());
        assert_eq!(small_http.seen_packets.lock().unwrap().len(), 1);

        // 3. Failure after chunk 0 succeeded must not step down or retry.
        let (later_client, later_http) = scripted_avatar_client(
            initial.clone(),
            vec![
                Ok(make_avatar_reply(
                    &initial,
                    total,
                    256 * 1024,
                    &expected_md5,
                    "",
                    "",
                    b"av1",
                )),
                Ok(make_avatar_rejection(&initial, -1, b"r2")),
            ],
            true,
        );
        assert!(later_client.upload_own_avatar(&large).await.is_err());
        assert_eq!(later_http.seen_packets.lock().unwrap().len(), 2);

        // 4. Exhausting all three rungs (256 -> 60 -> 8 KiB) returns the error and retains the verified cookie.
        let (exhaust_client, exhaust_http) = scripted_avatar_client(
            initial.clone(),
            vec![
                Ok(make_avatar_rejection(&initial, -1, b"e1")),
                Ok(make_avatar_rejection(&initial, -1, b"e2")),
                Ok(make_avatar_rejection(&initial, -2, b"e3")),
            ],
            true,
        );
        let err = exhaust_client.upload_own_avatar(&large).await.unwrap_err();
        assert_eq!(
            crate::errors::ServiceRejected::find(&err),
            Some(&crate::errors::ServiceRejected::new(
                crate::errors::Service::UploadAvatar,
                -2
            ))
        );
        let exhaust_sizes: Vec<(u64, usize)> = exhaust_http
            .seen_packets
            .lock()
            .unwrap()
            .iter()
            .map(|pkt| {
                let (_, pos, data, _) = decode_avatar_request(pkt, &initial.request_key);
                (pos, data.len())
            })
            .collect();
        assert_eq!(
            exhaust_sizes,
            vec![(0, 256 * 1024), (0, 60 * 1024), (0, 8 * 1024)]
        );
        assert_eq!(exhaust_client.export_account_state().unwrap().cookie, b"e3");

        // 5. Pre-submit short-session failure must not enter fallback.
        let (unsent_client, unsent_http) = scripted_avatar_client(initial, vec![], false);
        assert!(unsent_client.upload_own_avatar(&large).await.is_err());
        assert_eq!(unsent_http.seen_packets.lock().unwrap().len(), 0);
    }

    #[test]
    fn avatar_upload_state_falls_back_on_transport_error_and_stops_on_non_retryable() {
        let payload = vec![0x5a; 256 * 1024 + 512];
        let total = payload.len() as u32;
        let md5_hex = hex::encode(crate::crypto::md5(&payload));

        // Transport disconnect on 256 KiB chunk 0 steps down to 60 KiB and completes.
        let mut upload = AvatarUploadState::new(&payload, total, md5_hex.clone());
        let first = upload.next_chunk().unwrap();
        assert_eq!((first.start_pos, first.data.len()), (0, 256 * 1024));
        assert!(upload.try_step_down(
            first.data.len(),
            true,
            &crate::transport::TransportError::Disconnected.into(),
            true,
        ));
        let second = upload.next_chunk().unwrap();
        assert_eq!((second.start_pos, second.data.len()), (0, 60 * 1024));
        assert!(!upload
            .accept_reply(UploadedAvatar::new(
                total,
                60 * 1024,
                String::new(),
                String::new(),
                String::new(),
            ))
            .unwrap());
        let third = upload.next_chunk().unwrap();
        assert_eq!((third.start_pos, third.data.len()), (60 * 1024, 60 * 1024));

        // Policy, interruption, unsent, or cancelled errors refuse fallback.
        for (submitted, can_continue, err) in [
            (
                true,
                true,
                anyhow::Error::new(crate::transport::TransportError::DestinationNotAllowed),
            ),
            (
                true,
                true,
                anyhow::Error::new(crate::transport::TransportError::TlsUnsupported),
            ),
            (
                true,
                true,
                anyhow::Error::new(crate::transport::TransportError::ResponseTooLarge),
            ),
            (
                true,
                true,
                anyhow::Error::new(crate::errors::AccountInterrupted::Stopped),
            ),
            (
                false,
                true,
                anyhow::Error::new(crate::transport::TransportError::Disconnected),
            ),
            (
                true,
                false,
                anyhow::Error::new(crate::transport::TransportError::Disconnected),
            ),
        ] {
            let mut state = AvatarUploadState::new(&payload, total, md5_hex.clone());
            let chunk = state.next_chunk().unwrap();
            assert!(!state.try_step_down(chunk.data.len(), submitted, &err, can_continue));
        }
    }
}
