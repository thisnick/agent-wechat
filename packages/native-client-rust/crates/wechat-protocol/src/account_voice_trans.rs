//! Account-owned voice-to-text transcription RPCs (CGIs 546, 547, and 548).
use super::*;
use crate::voice_trans::{
    self, CheckVoiceReply, UploadVoiceTransReply, VoiceTransInput, VoiceTransResult,
    CHECK_VOICE_TRANS_CGI, CHECK_VOICE_TRANS_PATH, GET_VOICE_TRANS_RES_CGI,
    GET_VOICE_TRANS_RES_PATH, UPLOAD_VOICE_FOR_TRANS_CGI, UPLOAD_VOICE_FOR_TRANS_PATH,
};

impl NativeClient {
    /// Submit a `checkvoicetrans` (CGI 546) request for one voice message.
    pub async fn check_voice_trans(&self, input: &VoiceTransInput<'_>) -> Result<CheckVoiceReply> {
        let voice_id = input.voice_id.to_owned();
        let msg_id = input.msg_id;
        let new_msg_id = input.new_msg_id;
        let from_user = input.from_user.to_owned();
        let to_user = input.to_user.to_owned();
        let scene = input.scene;
        let sample_rate = input.sample_rate;
        let encoded_bytes = input.encoded_bytes.map(|b| b.to_vec());
        self.account_single_rpc(
            move |state| {
                let req = VoiceTransInput {
                    voice_id: &voice_id,
                    msg_id,
                    new_msg_id,
                    from_user: &from_user,
                    to_user: &to_user,
                    scene,
                    sample_rate,
                    encoded_bytes: encoded_bytes.as_deref(),
                };
                let body = voice_trans::encode_check_voice_trans(state, &req)
                    .map_err(|error| error.context(crate::NativeRequestNotSubmitted))?;
                Ok((
                    CHECK_VOICE_TRANS_CGI,
                    Cow::Borrowed(CHECK_VOICE_TRANS_PATH),
                    body,
                ))
            },
            |_, raw| voice_trans::decode_check_voice_trans(&raw),
        )
        .await
    }

    /// Upload one encoded audio chunk via `uploadvoicefortrans` (CGI 547).
    pub async fn upload_voice_for_trans(
        &self,
        input: &VoiceTransInput<'_>,
        total_len: u32,
        start_pos: u32,
        chunk: &[u8],
    ) -> Result<UploadVoiceTransReply> {
        let voice_id = input.voice_id.to_owned();
        let msg_id = input.msg_id;
        let new_msg_id = input.new_msg_id;
        let from_user = input.from_user.to_owned();
        let to_user = input.to_user.to_owned();
        let scene = input.scene;
        let sample_rate = input.sample_rate;
        let encoded_bytes = input.encoded_bytes.map(|b| b.to_vec());
        let chunk = chunk.to_vec();
        self.account_single_rpc(
            move |state| {
                let req = VoiceTransInput {
                    voice_id: &voice_id,
                    msg_id,
                    new_msg_id,
                    from_user: &from_user,
                    to_user: &to_user,
                    scene,
                    sample_rate,
                    encoded_bytes: encoded_bytes.as_deref(),
                };
                let body = voice_trans::encode_upload_voice_for_trans(
                    state, &req, total_len, start_pos, &chunk,
                )
                .map_err(|error| error.context(crate::NativeRequestNotSubmitted))?;
                Ok((
                    UPLOAD_VOICE_FOR_TRANS_CGI,
                    Cow::Borrowed(UPLOAD_VOICE_FOR_TRANS_PATH),
                    body,
                ))
            },
            |_, raw| voice_trans::decode_upload_voice_for_trans(&raw),
        )
        .await
    }

    /// Poll a `getvoicetransres` (CGI 548) transcription job by `voice_id`.
    pub async fn get_voice_trans_result(&self, voice_id: &str) -> Result<VoiceTransResult> {
        let voice_id = voice_id.to_owned();
        self.account_single_rpc(
            move |state| {
                let body = voice_trans::encode_get_voice_trans_res(state, &voice_id)
                    .map_err(|error| error.context(crate::NativeRequestNotSubmitted))?;
                Ok((
                    GET_VOICE_TRANS_RES_CGI,
                    Cow::Borrowed(GET_VOICE_TRANS_RES_PATH),
                    body,
                ))
            },
            |_, raw| voice_trans::decode_get_voice_trans_res(&raw),
        )
        .await
    }
}
