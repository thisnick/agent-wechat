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
