//! Account-owned voice-to-text transcription RPCs (CGIs 546, 547, and 548).
use super::*;
use crate::voice_trans::{
    self, CheckVoiceReply, UploadVoiceTransReply, VoiceTransInput, VoiceTransResult,
    CHECK_VOICE_TRANS_CGI, CHECK_VOICE_TRANS_PATH, GET_VOICE_TRANS_RES_CGI,
    GET_VOICE_TRANS_RES_PATH, UPLOAD_VOICE_FOR_TRANS_CGI, UPLOAD_VOICE_FOR_TRANS_PATH,
};

impl NativeClient {
    /// Ask whether the service has the text of a voice note or wants its audio (`checkvoicetrans`).
    pub async fn check_voice_trans(&self, input: &VoiceTransInput) -> Result<CheckVoiceReply> {
        let input = input.clone();
        self.voice_trans_rpc(
            CHECK_VOICE_TRANS_CGI,
            CHECK_VOICE_TRANS_PATH,
            move |state| voice_trans::encode_check_voice_trans(state, &input),
            voice_trans::decode_check_voice_trans,
        )
        .await
    }

    /// Upload `len` bytes of a voice note from byte `start` (`uploadvoicefortrans`).
    pub async fn upload_voice_for_trans(
        &self,
        input: &VoiceTransInput,
        start: u32,
        len: u32,
    ) -> Result<UploadVoiceTransReply> {
        let input = input.clone();
        self.voice_trans_rpc(
            UPLOAD_VOICE_FOR_TRANS_CGI,
            UPLOAD_VOICE_FOR_TRANS_PATH,
            move |state| voice_trans::encode_upload_voice_for_trans(state, &input, start, len),
            voice_trans::decode_upload_voice_for_trans,
        )
        .await
    }

    /// Read the text recognised so far for `voice_id` (`getvoicetransres`).
    pub async fn get_voice_trans_result(&self, voice_id: &str) -> Result<VoiceTransResult> {
        let voice_id = voice_id.to_owned();
        self.voice_trans_rpc(
            GET_VOICE_TRANS_RES_CGI,
            GET_VOICE_TRANS_RES_PATH,
            move |state| voice_trans::encode_get_voice_trans_res(state, &voice_id),
            voice_trans::decode_get_voice_trans_res,
        )
        .await
    }

    async fn voice_trans_rpc<T: crate::transport::MaybeSend + 'static>(
        &self,
        cgi: u16,
        path: &'static str,
        encode: impl FnOnce(&AccountState) -> Result<Vec<u8>> + crate::transport::MaybeSend + 'static,
        decode: fn(&[u8]) -> Result<T>,
    ) -> Result<T> {
        self.account_single_rpc(
            move |state| {
                let body = encode(state)
                    .map_err(|error| error.context(crate::NativeRequestNotSubmitted))?;
                Ok((cgi, Cow::Borrowed(path), body))
            },
            move |_, raw| decode(&raw),
        )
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
    use crate::voice_trans::{VoiceTransScene, VoiceTransUpload};

    #[tokio::test]
    async fn a_transcription_checks_uploads_and_polls_over_its_own_services() {
        let initial = client().export_account_state().unwrap();
        let session = synthetic_short_session();
        // Replies written out by hand from the field layout.
        let reply = |cgi, plain: &[u8]| Ok(synthetic_business_reply(&initial, cgi, b"c", plain));
        let http = Arc::new(ScriptedShortHttp {
            session: session.clone(),
            responses: Mutex::new(
                [
                    reply(546, b"\x0a\x02\x08\x00\x10\x01\x22\x05\x10\x00\x18\x80\x08"),
                    reply(547, b"\x0a\x02\x08\x00\x12\x04\x10\x00\x18\x00"),
                    reply(548, b"\x0a\x02\x08\x00\x12\x06\x10\x01\x1a\x02hi"),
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
        client
            .owned_account()
            .unwrap()
            .short_link
            .put_at_ms("long.weixin.qq.com", session, 100);
        let mut note = VoiceTransInput {
            voice_id: "v1".into(),
            msg_id: 1,
            new_msg_id: 2,
            from_user: "a".into(),
            to_user: "b".into(),
            scene: VoiceTransScene::Direct,
            audio: b"\x02#!SILK_V3abc".as_slice().into(),
        };
        let check = client.check_voice_trans(&note).await.unwrap();
        assert_eq!(
            check.upload,
            Some(VoiceTransUpload {
                start: 0,
                chunk_len: 1024
            })
        );
        let sent = client.upload_voice_for_trans(&note, 0, 13).await.unwrap();
        assert_eq!((sent.next_start_pos, sent.next_len), (Some(0), Some(0)));
        let text = client.get_voice_trans_result("v1").await.unwrap();
        assert_eq!(text.result.text, "hi");
        assert_eq!(
            *http.seen_paths.lock().unwrap(),
            [
                CHECK_VOICE_TRANS_PATH,
                UPLOAD_VOICE_FOR_TRANS_PATH,
                GET_VOICE_TRANS_RES_PATH
            ]
        );
        for (packet, cgi) in http
            .seen_packets
            .lock()
            .unwrap()
            .iter()
            .zip([546, 547, 548])
        {
            assert_eq!(crate::business::split(packet).unwrap().cgi, cgi);
        }
        // Audio WeChat doesn't take is refused before anything is sent.
        note.audio = b"RIFF".as_slice().into();
        let error = client.check_voice_trans(&note).await.unwrap_err();
        assert!(error
            .downcast_ref::<crate::NativeRequestNotSubmitted>()
            .is_some());
    }
}
