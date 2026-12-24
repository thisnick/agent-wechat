//! Account-owned message translation and language detection RPCs.
use super::*;
use crate::msg_translate::{
    self, TextLangDetectReply, TranslateReply, TranslateTextInput, GET_TRANS_TEXT_CGI,
    GET_TRANS_TEXT_PATH, TEXT_LANG_DETECT_CGI, TEXT_LANG_DETECT_PATH,
};

impl NativeClient {
    /// Translate up to [`msg_translate::MAX_TRANSLATE_BATCH`] texts to `target_lang`
    /// (`gettranstext`).
    pub async fn translate_texts(
        &self,
        items: &[TranslateTextInput],
        target_lang: &str,
    ) -> Result<TranslateReply> {
        let (items, target_lang) = (items.to_vec(), target_lang.to_owned());
        self.account_single_rpc(
            move |state| {
                let body = msg_translate::encode_get_trans_text(state, &items, &target_lang)
                    .map_err(|error| error.context(crate::NativeRequestNotSubmitted))?;
                Ok((GET_TRANS_TEXT_CGI, Cow::Borrowed(GET_TRANS_TEXT_PATH), body))
            },
            |_, raw| msg_translate::decode_get_trans_text(&raw),
        )
        .await
    }

    /// Detect the language of a text (`textlangdetect`).
    pub async fn detect_text_language(&self, text: &str) -> Result<TextLangDetectReply> {
        let text = text.to_owned();
        self.account_single_rpc(
            move |state| {
                let body = msg_translate::encode_text_lang_detect(state, &text)
                    .map_err(|error| error.context(crate::NativeRequestNotSubmitted))?;
                Ok((
                    TEXT_LANG_DETECT_CGI,
                    Cow::Borrowed(TEXT_LANG_DETECT_PATH),
                    body,
                ))
            },
            |_, raw| msg_translate::decode_text_lang_detect(&raw),
        )
        .await
    }
}
