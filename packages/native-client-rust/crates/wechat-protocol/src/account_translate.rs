//! Account-owned message translation and language detection RPCs.
use super::*;
use crate::msg_translate::{
    self, TextLangDetectReply, TranslateTextInput, TranslatedTextItem, WebTranslateH5Reply,
    GET_TRANS_TEXT_CGI, GET_TRANS_TEXT_PATH, TEXT_LANG_DETECT_CGI, TEXT_LANG_DETECT_PATH,
    WEB_TRANSLATION_H5_CGI, WEB_TRANSLATION_H5_PATH,
};

impl NativeClient {
    /// Translate a batch of text messages via `gettranstext` (CGI 631).
    pub async fn translate_texts(
        &self,
        items: &[TranslateTextInput<'_>],
        target_lang: &str,
    ) -> Result<Vec<TranslatedTextItem>> {
        let owned: Vec<(u32, String, Option<String>, u32)> = items
            .iter()
            .map(|item| {
                (
                    item.client_msg_id,
                    item.text.to_owned(),
                    item.chat_room_id.map(str::to_owned),
                    item.scene,
                )
            })
            .collect();
        let target_lang = target_lang.trim().to_owned();
        let fallback_lang = if target_lang.is_empty() {
            "zh_CN".to_owned()
        } else {
            target_lang.clone()
        };
        self.account_single_rpc(
            move |state| {
                let inputs: Vec<TranslateTextInput<'_>> = owned
                    .iter()
                    .map(|(cid, text, room, scene)| TranslateTextInput {
                        client_msg_id: *cid,
                        text,
                        chat_room_id: room.as_deref(),
                        scene: *scene,
                    })
                    .collect();
                let body = msg_translate::encode_get_trans_text(state, &inputs, &target_lang)
                    .map_err(|error| error.context(crate::NativeRequestNotSubmitted))?;
                Ok((GET_TRANS_TEXT_CGI, Cow::Borrowed(GET_TRANS_TEXT_PATH), body))
            },
            move |_, raw| msg_translate::decode_get_trans_text(&raw, &fallback_lang),
        )
        .await
    }

    /// Detect the language of a text snippet via `textlangdetect` (CGI 15957).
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

    /// Translate web page text segments via `webtranslationh5` (CGI 4653).
    pub async fn translate_web_text(
        &self,
        url: &str,
        sources: &[String],
        from_lang: &str,
        to_lang: &str,
    ) -> Result<WebTranslateH5Reply> {
        let url = url.to_owned();
        let sources = sources.to_vec();
        let from_lang = from_lang.to_owned();
        let to_lang = to_lang.to_owned();
        self.account_single_rpc(
            move |state| {
                let body = msg_translate::encode_web_translate_h5(
                    state, &url, &sources, &from_lang, &to_lang,
                )
                .map_err(|error| error.context(crate::NativeRequestNotSubmitted))?;
                Ok((
                    WEB_TRANSLATION_H5_CGI,
                    Cow::Borrowed(WEB_TRANSLATION_H5_PATH),
                    body,
                ))
            },
            |_, raw| msg_translate::decode_web_translate_h5(&raw),
        )
        .await
    }
}
