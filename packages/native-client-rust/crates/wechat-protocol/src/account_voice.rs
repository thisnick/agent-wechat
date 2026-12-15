//! Account-owned voice upload requests (CGI 127 `uploadvoice`).
use super::*;

impl NativeClient {
    /// Upload and submit one encoded voice note.
    pub async fn send_voice(
        &self,
        destination: &str,
        client_id: &str,
        created_at: u32,
        duration_ms: u32,
        encoded: &[u8],
    ) -> Result<crate::media_send::MediaSendResult> {
        self.send_voice_with_quote(
            destination,
            client_id,
            created_at,
            duration_ms,
            encoded,
            None,
        )
        .await
    }

    /// Upload and submit one encoded voice note, optionally carrying a compact reply reference
    /// (`<extcommoninfo><refermsg>`) in CGI 127 field 24 on every upload piece.
    pub async fn send_voice_with_quote(
        &self,
        destination: &str,
        client_id: &str,
        created_at: u32,
        duration_ms: u32,
        encoded: &[u8],
        quote: Option<crate::media_send::MediaQuote>,
    ) -> Result<crate::media_send::MediaSendResult> {
        let transport = self.transport.clone();
        let options = self.options.clone();
        let (destination, client_id) = (destination.to_owned(), client_id.to_owned());
        let encoded = encoded.to_vec();
        let runner = transport.clone();
        self.run_account_exchange(&runner, move |mut parts| async move {
            let result = async {
                let mut upload = crate::media_send::VoiceUpload::new(
                    &destination,
                    &client_id,
                    created_at,
                    duration_ms,
                    &encoded,
                )?;
                if let Some(quote) = quote {
                    upload = upload.with_quote(quote);
                }
                loop {
                    let request = Zeroizing::new(upload.request(&parts.state)?);
                    let reply = Self::async_authenticated_rpc_step(
                        &options,
                        &transport,
                        &parts.owner.short_link,
                        &parts.exchange,
                        &parts.cancellation,
                        &mut parts.state,
                        &mut parts.prior_admission,
                        127,
                        "/cgi-bin/micromsg-bin/uploadvoice",
                        &request,
                        || Ok(()),
                    )
                    .await?;
                    if let Some(done) = upload.accept_reply(&reply)? {
                        return Ok(done);
                    }
                }
            }
            .await;
            (parts, result)
        })
        .await
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::super::tests::{
        client, synthetic_business_reply, synthetic_short_session, MockClock, ScriptedShortHttp,
        UnusedStreamTransport,
    };
    use super::*;
    use crate::{
        media_send::{MediaQuote, SendStatus, VOICE_UPLOAD_CHUNK_BYTES},
        protobuf as p,
    };
    use std::io::Read;

    fn decode_request_body(packet: &[u8], request_key: &[u8]) -> Vec<u8> {
        let env = crate::business::split(packet).unwrap();
        assert_eq!(env.cgi, 127);
        let body = crate::crypto::envelope_open(&env.payload, request_key, b"").unwrap();
        if env.compression == 1 {
            let mut plain = Vec::new();
            flate2::read::ZlibDecoder::new(body.as_slice())
                .read_to_end(&mut plain)
                .unwrap();
            plain
        } else {
            body
        }
    }

    #[tokio::test]
    async fn multichunk_send_voice_with_quote_sends_field_24_on_every_piece() {
        let initial = client().export_account_state().unwrap();
        let short_session = synthetic_short_session();
        let quote = MediaQuote::new(1_234_567_890_123_456_789, 1_765_785_600).unwrap();
        let expected_xml = quote.to_string();

        let make_reply = |offset: u64, length: u64, end_flag: u64, cookie: &[u8]| {
            let plain = p::message(&[
                p::bytes(1, b"synthetic_self"),
                p::bytes(2, b"peer_user"),
                p::uint(3, offset),
                p::uint(4, length),
                p::uint(5, 1_700_000_020),
                p::bytes(6, b"voice-client-id-q1"),
                p::uint(7, 101),
                p::uint(8, 2_000),
                p::uint(9, end_flag),
                p::bytes(10, &p::uint(1, 0)),
                p::uint(12, 9_000_000_055),
            ])
            .unwrap();
            synthetic_business_reply(&initial, 127, cookie, &plain)
        };

        let chunk2_len = 8_000u64;
        let mut encoded = b"\x02#!SILK_V3".to_vec();
        encoded.resize(VOICE_UPLOAD_CHUNK_BYTES + chunk2_len as usize, 0x33);

        let http = Arc::new(ScriptedShortHttp {
            session: short_session.clone(),
            responses: Mutex::new(
                [
                    Ok(make_reply(0, VOICE_UPLOAD_CHUNK_BYTES as u64, 0, b"vq1")),
                    Ok(make_reply(
                        VOICE_UPLOAD_CHUNK_BYTES as u64,
                        chunk2_len,
                        1,
                        b"vq2",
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
        let client = NativeClient::from_account_with_transport(
            initial.clone(),
            NativeOptions::default(),
            transport,
        )
        .unwrap();
        client.owned_account().unwrap().short_link.put_at_ms(
            "long.weixin.qq.com",
            short_session,
            100,
        );

        let result = client
            .request(async |scoped| {
                scoped
                    .send_voice_with_quote(
                        "peer_user",
                        "voice-client-id-q1",
                        1_700_000_020,
                        2_000,
                        &encoded,
                        Some(quote),
                    )
                    .await
            })
            .await
            .unwrap();
        assert_eq!(result.status, SendStatus::ServerAccepted);
        assert_eq!(result.server_message_id.as_deref(), Some("9000000055"));

        let paths = http.seen_paths.lock().unwrap();
        assert_eq!(
            *paths,
            vec![
                "/cgi-bin/micromsg-bin/uploadvoice",
                "/cgi-bin/micromsg-bin/uploadvoice",
            ]
        );
        let packets = http.seen_packets.lock().unwrap();
        assert_eq!(packets.len(), 2);
        for (idx, expected_end) in [(0usize, 0u64), (1, 1)] {
            let body = decode_request_body(&packets[idx], &initial.request_key);
            let fields = p::decode(&body).unwrap();
            assert_eq!(p::scalar(&fields, 9).unwrap(), expected_end);
            assert_eq!(p::data(&fields, 24).unwrap(), expected_xml.as_bytes());
        }
    }
}
