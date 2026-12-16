//! Sequential profile picture updates.
use super::*;
use crate::{protobuf as p, Service, ServiceRejected};

const CHUNK: usize = 60_000;

// The media decoder reports one preview frame even for APNG. Only allow stills.
fn static_png(bytes: &[u8]) -> bool {
    let Some(mut rest) = bytes.strip_prefix(b"\x89PNG\r\n\x1a\n") else {
        return false;
    };
    while rest.len() >= 12 {
        let len = u32::from_be_bytes(rest[..4].try_into().unwrap()) as usize;
        if len > rest.len() - 12 {
            return false;
        }
        match &rest[4..8] {
            b"acTL" | b"fcTL" | b"fdAT" => return false,
            b"IEND" => return rest.len() == 12 && len == 0,
            _ => rest = &rest[len + 12..],
        }
    }
    false
}

struct AvatarUpload {
    bytes: Vec<u8>,
    hash: String,
    offset: usize,
}

impl AvatarUpload {
    fn new(bytes: Vec<u8>) -> Result<Self> {
        ensure!(
            NativeClient::valid_own_avatar(&bytes),
            "invalid square avatar"
        );
        Ok(Self {
            hash: hex::encode(crate::crypto::md5(&bytes)),
            bytes,
            offset: 0,
        })
    }

    fn end(&self) -> usize {
        (self.offset + CHUNK).min(self.bytes.len())
    }

    fn encode(&self, base: &[u8]) -> Result<Vec<u8>> {
        ensure!(
            self.offset < self.bytes.len(),
            "avatar upload already complete"
        );
        p::message(&[
            p::bytes(1, base),
            p::uint(2, self.bytes.len() as u64),
            p::uint(3, self.offset as u64),
            p::uint(4, 1),
            p::bytes(5, &p::buffer(&self.bytes[self.offset..self.end()])),
            p::bytes(6, self.hash.as_bytes()),
        ])
    }

    fn accept(&mut self, reply: &[u8]) -> Result<bool> {
        let fields = p::decode(reply)?;
        let base = p::decode(p::data(&fields, 1)?)?;
        ServiceRejected::check_wide(Service::Avatar, p::scalar(&base, 1)? as i64)?;
        let end = self.end();
        ensure!(
            self.offset < end
                && p::scalar(&fields, 2)? == self.bytes.len() as u64
                && p::scalar(&fields, 3)? == end as u64,
            "avatar progress not confirmed"
        );
        self.offset = end;
        Ok(end == self.bytes.len())
    }
}

impl NativeClient {
    /// Local size limit for one profile image, independent of the request chunk size.
    pub const MAX_OWN_AVATAR_BYTES: usize = 8 * 1024 * 1024;

    /// Check the local image policy before starting an upload.
    pub fn valid_own_avatar(bytes: &[u8]) -> bool {
        bytes.len() <= Self::MAX_OWN_AVATAR_BYTES
            && wechat_media::inspect_image(bytes).is_ok_and(|info| {
                info.width == info.height
                    && info.width <= 2560
                    && (info.content_type == "image/jpeg"
                        || (info.content_type == "image/png" && static_png(bytes)))
            })
    }

    /// Submit a square JPEG or still PNG, checking the guard once before the first piece.
    /// Any error may follow submission. Inspect the current picture before any further attempt.
    pub async fn upload_own_avatar_guarded<F>(&self, image: Vec<u8>, before_submit: F) -> Result<()>
    where
        F: FnOnce() -> Result<()> + crate::transport::MaybeSend + 'static,
    {
        let mut upload = AvatarUpload::new(image)?;
        let mut guard = Some(before_submit);
        let transport = self.transport.clone();
        let options = self.options.clone();
        let runner = transport.clone();
        // Hold one account exchange throughout. Each step rechecks cancellation and ownership.
        self.run_account_exchange(&runner, move |mut parts| async move {
            let result = async {
                loop {
                    let base = crate::wire::base_request(&parts.state.device, parts.state.uin, 0)?;
                    let request = Zeroizing::new(upload.encode(&base)?);
                    let reply = Self::async_authenticated_rpc_step(
                        &options,
                        &transport,
                        &parts.owner.short_link,
                        &parts.exchange,
                        &parts.cancellation,
                        &mut parts.state,
                        &mut parts.prior_admission,
                        157,
                        "/cgi-bin/micromsg-bin/uploadhdheadimg",
                        &request,
                        || guard.take().map_or(Ok(()), |check| check()),
                    )
                    .await?;
                    if upload.accept(&reply)? {
                        return Ok(());
                    }
                }
            }
            .await;
            (parts, result)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpeg(w: u32, h: u32) -> Vec<u8> {
        let mut data = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut data)
            .encode_image(&image::RgbImage::new(w, h))
            .unwrap();
        data
    }

    #[test]
    fn avatar_envelope_is_self_only() {
        let bytes = jpeg(32, 32);
        let request = AvatarUpload::new(bytes.clone())
            .unwrap()
            .encode(b"base")
            .unwrap();
        let fields = p::decode(&request).unwrap();
        assert_eq!(fields.len(), 6);
        assert_eq!(p::data(&fields, 1).unwrap(), b"base");
        assert_eq!(p::scalar(&fields, 2).unwrap(), bytes.len() as u64);
        assert_eq!(p::scalar(&fields, 3).unwrap(), 0);
        assert_eq!(p::scalar(&fields, 4).unwrap(), 1);
        assert_eq!(p::unbuffer(p::data(&fields, 5).unwrap()).unwrap(), bytes);
        assert_eq!(
            p::data(&fields, 6).unwrap(),
            hex::encode(crate::crypto::md5(&bytes)).as_bytes()
        );
        for bad in [
            vec![],
            vec![0; NativeClient::MAX_OWN_AVATAR_BYTES + 1],
            jpeg(32, 31),
            b"fake".to_vec(),
        ] {
            assert!(AvatarUpload::new(bad).is_err());
        }
    }

    #[test]
    fn avatar_requires_complete_ack() {
        // Hand-written synthetic BaseResponse and offsets, no live captures.
        let ok = [10, 2, 8, 0, 16, 100, 24, 100];
        let mut upload = AvatarUpload {
            bytes: vec![0; 100],
            hash: String::new(),
            offset: 0,
        };
        for bad in [
            &ok[..6],
            &[10, 6, 8, 128, 128, 128, 128, 16, 16, 100, 24, 100],
            &[10, 2, 8, 1, 16, 100, 24, 100],
            &[10, 2, 8, 0, 16, 100, 24, 50],
            &[10, 2, 8, 0, 16, 99, 24, 100],
            &[10, 2, 8, 0, 16, 100, 24, 100, 24, 100],
        ] {
            assert!(upload.accept(bad).is_err());
            assert_eq!(upload.offset, 0);
        }
        assert!(upload.accept(&ok).unwrap());
        assert!(upload.accept(&ok).is_err());
    }

    fn large_jpeg() -> Vec<u8> {
        let mut bytes = jpeg(1254, 1254);
        // Pad with JPEG comment segments to exercise a short final piece.
        while bytes.len() < 239_236 {
            let size = (239_236 - bytes.len()).min(50_000);
            let mut comment = vec![0xff, 0xfe];
            comment.extend_from_slice(&((size - 2) as u16).to_be_bytes());
            comment.resize(size, 0x41);
            bytes.splice(2..2, comment);
        }
        bytes
    }

    fn ack(total: usize, next: usize) -> Vec<u8> {
        p::message(&[
            p::bytes(1, &[8, 0]),
            p::uint(2, total as u64),
            p::uint(3, next as u64),
        ])
        .unwrap()
    }

    #[test]
    fn avatar_png_preserves_bytes() {
        let mut data = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(24, 24)
            .write_to(&mut data, image::ImageFormat::Png)
            .unwrap();
        let mut image = data.into_inner();
        let mut upload = AvatarUpload::new(image.clone()).unwrap();
        let mut out = Vec::new();
        for part in image.chunks(CHUNK) {
            let encoded = upload.encode(b"base").unwrap();
            let fields = p::decode(&encoded).unwrap();
            let bytes = p::unbuffer(p::data(&fields, 5).unwrap()).unwrap();
            assert_eq!(bytes, part);
            out.extend_from_slice(&bytes);
            upload.accept(&ack(image.len(), out.len())).unwrap();
        }
        assert_eq!(out, image);
        image.push(0);
        assert!(!NativeClient::valid_own_avatar(&image));
        image.pop();
        image.splice(33..33, *b"\0\0\0\0acTL\0\0\0\0");
        assert!(!static_png(&image));
    }

    #[test]
    fn avatar_preserves_full_image_and_checks_each_offset() {
        let image = large_jpeg();
        let mut upload = AvatarUpload::new(image.clone()).unwrap();
        let mut decoded = Vec::new();
        for (index, expected) in image.chunks(CHUNK).enumerate() {
            let request = upload.encode(b"base").unwrap();
            let fields = p::decode(&request).unwrap();
            assert_eq!(p::scalar(&fields, 2).unwrap(), 239_236);
            assert_eq!(p::scalar(&fields, 3).unwrap(), (index * CHUNK) as u64);
            let bytes = p::unbuffer(p::data(&fields, 5).unwrap()).unwrap();
            assert_eq!(bytes, expected);
            decoded.extend_from_slice(&bytes);
            assert_eq!(
                p::data(&fields, 6).unwrap(),
                hex::encode(crate::crypto::md5(&image)).as_bytes()
            );
            assert_eq!(
                upload.accept(&ack(image.len(), decoded.len())).unwrap(),
                index == 3
            );
        }
        assert_eq!(decoded, image);
        assert!(upload.encode(b"base").is_err());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn avatar_guard_runs_once_and_bad_progress_stops_without_retry() {
        use super::super::tests::{
            client, synthetic_business_reply, synthetic_short_session, MockClock,
            ScriptedShortHttp, UnusedStreamTransport,
        };
        for fail_second in [false, true] {
            let image = large_jpeg();
            let initial = client().export_account_state().unwrap();
            let session = synthetic_short_session();
            let mut replies = std::collections::VecDeque::new();
            for i in 1..=4 {
                let next = if fail_second && i == 2 {
                    CHUNK
                } else {
                    (i * CHUNK).min(image.len())
                };
                replies.push_back(Ok(synthetic_business_reply(
                    &initial,
                    157,
                    b"test",
                    &ack(image.len(), next),
                )));
            }
            let http = Arc::new(ScriptedShortHttp {
                session: session.clone(),
                responses: Mutex::new(replies),
                seen_paths: Mutex::new(Vec::new()),
                seen_packets: Mutex::new(Vec::new()),
            });
            let transport = crate::transport::ProtocolTransport::new(
                Arc::new(UnusedStreamTransport),
                http.clone(),
                Arc::new(MockClock(AtomicU64::new(100))),
            );
            let native = NativeClient::from_account_with_transport(
                initial,
                NativeOptions::default(),
                transport,
            )
            .unwrap();
            native.owned_account().unwrap().short_link.put_at_ms(
                "long.weixin.qq.com",
                session,
                100,
            );
            let called = Arc::new(AtomicBool::new(false));
            let guard = called.clone();
            let result = native
                .upload_own_avatar_guarded(image, move || {
                    assert!(!guard.swap(true, Ordering::SeqCst));
                    Ok(())
                })
                .await;
            assert!(called.load(Ordering::SeqCst));
            assert_eq!(result.is_err(), fail_second, "{result:?}");
            assert_eq!(
                http.seen_packets.lock().unwrap().len(),
                if fail_second { 2 } else { 4 }
            );
        }
    }
}
