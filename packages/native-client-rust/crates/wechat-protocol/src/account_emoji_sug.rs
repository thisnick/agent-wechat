//! Account-owned recommend-panel emoji and keyboard suggestion RPC helpers.

use super::*;
use crate::emoji_sug as em;

impl NativeClient {
    /// Fetch recommended stickers for a chat input query (`mmrecommendpanelemoji`, CGI 3793).
    pub async fn recommend_panel_emoji(
        &self,
        query: &str,
        chat_id: &str,
        session_id: &str,
        page_buff: Option<&[u8]>,
        scene: u32,
        source: u32,
    ) -> Result<em::RecommendPanelEmojiReply> {
        let q = query.to_owned();
        let cid = chat_id.to_owned();
        let sid = session_id.to_owned();
        let buf = page_buff.map(<[u8]>::to_vec);
        self.account_single_rpc(
            move |_| {
                Ok((
                    em::RECOMMEND_PANEL_EMOJI_CGI,
                    Cow::Borrowed(em::RECOMMEND_PANEL_EMOJI_PATH),
                    em::encode_recommend_panel_emoji_request(
                        &q,
                        &cid,
                        &sid,
                        buf.as_deref(),
                        scene,
                        source,
                    )?,
                ))
            },
            |_, raw| em::decode_recommend_panel_emoji_response(&raw),
        )
        .await
    }

    /// Fetch keyboard search suggestions (`keyboardsug`, CGI 4591).
    pub async fn keyboard_sug(&self, query: &str) -> Result<Vec<String>> {
        let q = query.to_owned();
        self.account_single_rpc(
            move |state| {
                Ok((
                    em::KEYBOARD_SUG_CGI,
                    Cow::Borrowed(em::KEYBOARD_SUG_PATH),
                    em::encode_keyboard_sug_request(state, &q)?,
                ))
            },
            |_, raw| em::decode_keyboard_sug_response(&raw),
        )
        .await
    }
}
