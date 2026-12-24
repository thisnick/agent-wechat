//! Translate a text message with WeChat's own translation, as the official
//! client's Translate menu does (CGI 631).
//!
//! WeChat names the language it translated from. Its language detection (CGI
//! 15957) is asked only for what a translation leaves open: the source
//! language when it is missing, and whether a text WeChat didn't translate is
//! already in the wanted language. The translation is returned and not stored:
//! nothing here writes to the profile or a sidecar.
use super::*;
use anyhow::ensure;
use wechat_protocol::msg_translate::{
    TextLangDetectReply, TranslateReply, TranslateTextInput, MAX_TRANSLATE_TEXT_BYTES,
};

/// The language to translate a message to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MessageTranslationRequest {
    /// Language to translate to, as WeChat names it, such as `en`, `zh_CN` or `ja`.
    pub to: String,
}

/// A message's text in another language.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MessageTranslation {
    /// ID of the message.
    pub message_id: String,
    /// The translated text. The message's own text when it already is in the wanted language.
    pub text: String,
    /// Language WeChat found the message to be in, or null when it didn't say.
    pub source_language: Option<String>,
    /// Language of `text`.
    pub target_language: String,
    /// WeChat's credit for the translation, such as "Translated by Weixin". Show it with the
    /// text. Null when nothing was translated.
    pub credit: Option<String>,
}

/// Check a language name and write it as WeChat does: `zh-cn` becomes `zh_CN`.
fn language(name: &str) -> Result<String> {
    let mut parts = name.trim().split(['-', '_']);
    let base = parts.next().unwrap_or_default();
    let region = parts.next();
    let letters = |part: &str, len: std::ops::RangeInclusive<usize>| {
        len.contains(&part.len()) && part.bytes().all(|b| b.is_ascii_alphabetic())
    };
    ensure!(
        letters(base, 2..=3)
            && region.is_none_or(|region| letters(region, 2..=4))
            && parts.next().is_none(),
        codes::INVALID_TRANSLATION_LANGUAGE
    );
    let base = base.to_ascii_lowercase();
    Ok(match region {
        Some(region) if region.len() == 2 => format!("{base}_{}", region.to_ascii_uppercase()),
        Some(region) => format!("{base}_{region}"),
        None => base,
    })
}

/// The text of a saved message that WeChat can translate: a text message, or
/// the reply text of a quote.
fn message_text(message: &wechat_profile::Message) -> Result<String> {
    let text = match message.message_type {
        1 => {
            let content = message.content.text.as_deref().unwrap_or_default();
            let text = if message.outgoing == Some(true) {
                content
            } else {
                crate::message_summary::strip_group_sender_prefix(
                    message.peer.as_deref(),
                    message.sender.as_deref(),
                    content,
                )
            };
            Some(text.to_owned())
        }
        49 => crate::quotes::message_app(message)
            .filter(|app| app.subtype == QUOTE_SUBTYPE)
            .and_then(|app| app.text),
        _ => None,
    };
    let text = text
        .filter(|text| !text.trim().is_empty())
        .context(codes::TRANSLATION_TEXT_REQUIRED)?;
    ensure!(
        text.len() <= MAX_TRANSLATE_TEXT_BYTES,
        codes::TRANSLATION_TEXT_TOO_LONG
    );
    Ok(text)
}

/// App message subtype of a reply that quotes another message.
const QUOTE_SUBTYPE: i32 = 57;

/// One network step of a translation.
trait Translator {
    fn translate(&mut self, input: &TranslateTextInput, target: &str) -> Result<TranslateReply>;
    fn detect(&mut self, text: &str) -> Result<TextLangDetectReply>;
}

fn translate(
    message_id: &str,
    input: &TranslateTextInput,
    target: &str,
    remote: &mut impl Translator,
) -> Result<MessageTranslation> {
    let reply = remote.translate(input, target)?;
    let item = reply
        .items
        .into_iter()
        .find(|item| item.client_msg_id == input.client_msg_id)
        .context(codes::TRANSLATION_FAILED)?;
    let translated = item.ret == 0 && !item.text.is_empty();
    let source_language = match item.source_lang {
        Some(source) => Some(source),
        // Only a detail when there is a translation, so a failure is not one.
        None => remote
            .detect(&input.text)
            .ok()
            .and_then(|reply| reply.detected_lang),
    };
    if translated {
        return Ok(MessageTranslation {
            message_id: message_id.to_owned(),
            text: item.text,
            source_language,
            target_language: reply.target_lang.unwrap_or_else(|| target.to_owned()),
            credit: item.credit,
        });
    }
    ensure!(
        source_language.as_deref() == Some(target),
        codes::TRANSLATION_FAILED
    );
    Ok(MessageTranslation {
        message_id: message_id.to_owned(),
        text: input.text.clone(),
        source_language,
        target_language: target.to_owned(),
        credit: None,
    })
}

/// The account's own requests, with the account lock released during each.
struct Remote<'a> {
    core: &'a Core,
    account: &'a str,
    fence: &'a SessionFence,
    state: AccountState,
    permit: crate::account_network::AccountNetworkPermit,
}

impl Remote<'_> {
    fn call<T>(
        &mut self,
        request: impl FnOnce(&dyn crate::upstream::Upstream, &mut AccountState) -> Result<T>,
    ) -> Result<T> {
        self.core.session_state(self.account, self.fence)?;
        let (core, account, state) = (self.core, self.account, &mut self.state);
        self.permit
            .transfer(core, account, || {
                request(core.account_upstream(account)?.as_ref(), state)
            })
            .map_err(refused)
    }
}

impl Translator for Remote<'_> {
    fn translate(&mut self, input: &TranslateTextInput, target: &str) -> Result<TranslateReply> {
        self.call(|upstream, state| {
            upstream.translate_texts(state, std::slice::from_ref(input), target)
        })
    }
    fn detect(&mut self, text: &str) -> Result<TextLangDetectReply> {
        self.call(|upstream, state| upstream.detect_text_language(state, text))
    }
}

/// Give a refusal by the translation service its own code. A sign-in problem
/// keeps the one it has.
fn refused(error: anyhow::Error) -> anyhow::Error {
    match wechat_protocol::ServiceRejected::find(&error) {
        Some(rejected)
            if rejected.service == wechat_protocol::Service::Translation
                && !wechat_protocol::is_session_rejected(&error) =>
        {
            error.context(codes::TRANSLATION_FAILED)
        }
        _ => error,
    }
}

impl Core {
    /// Translate the text of the message `message_id` with WeChat's own
    /// translation. Asking again translates it again.
    pub async fn translate_message(
        self: &Arc<Self>,
        account: &str,
        message_id: &str,
        request: &MessageTranslationRequest,
    ) -> Result<MessageTranslation> {
        if self.stopping.load(Ordering::Acquire) {
            bail!(codes::SERVICE_STOPPING);
        }
        let source = crate::source_message_id(message_id)?;
        let target = language(&request.to)?;
        if self.account_status(account)?["authenticated"] != true {
            bail!(codes::AUTH_REQUIRED);
        }
        self.session_request(account, "message_translation", |fence| async move {
            let guard = self.lock_account(account).await?;
            let (core, account) = (self.clone(), account.to_owned());
            let message_id = message_id.to_owned();
            blocking(move || {
                let state = core.session_state(&account, &fence)?;
                let own = state.own_username.clone();
                let message = core
                    .profile_reader(&account)?
                    .message(&source, Some(&own))?;
                let input = TranslateTextInput {
                    client_msg_id: 1,
                    text: message_text(&message)?,
                    chat_room_id: message.peer.filter(|peer| crate::pats::is_group(peer)),
                };
                let expected = core
                    .store
                    .runtime(&account, "account-state")?
                    .context(codes::AUTH_REQUIRED)?;
                let desired = core.store.runtime(&account, "desired")?;
                let mut remote = Remote {
                    core: &core,
                    account: &account,
                    fence: &fence,
                    state,
                    permit: crate::account_network::AccountNetworkPermit {
                        guard: Some(guard),
                        runtime: tokio::runtime::Handle::current(),
                    },
                };
                let translation = translate(&message_id, &input, &target, &mut remote);
                let _ = core.save_network_state(
                    &account,
                    &remote.state,
                    &expected,
                    &fence,
                    desired.as_deref(),
                );
                translation
            })
            .await
        })
        .await
    }
}

#[cfg(test)]
#[path = "message_translations_tests.rs"]
mod tests;
