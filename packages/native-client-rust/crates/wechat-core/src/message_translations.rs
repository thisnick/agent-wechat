//! Translate a text message with WeChat's own translation, as the official
//! client's Translate menu does (CGI 631).
//!
//! WeChat names the language it translated from. Its language detection (CGI
//! 15957) is asked only for what a translation leaves open: the source
//! language when it is missing, and whether a text WeChat didn't translate is
//! already in the wanted language. The translation is returned and not stored:
//! nothing here writes to the profile or a sidecar.
use super::*;
use crate::{app_subtypes, downloads::MSG_TYPE_TEXT};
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

/// Check a language name and write it as WeChat does: `zh-cn` becomes `zh_CN`
/// and `zh-hans` becomes `zh_Hans`.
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
        Some(script) => {
            let (first, rest) = script.split_at(1);
            let (first, rest) = (first.to_ascii_uppercase(), rest.to_ascii_lowercase());
            format!("{base}_{first}{rest}")
        }
        None => base,
    })
}

/// The text of a saved message that WeChat can translate: a text message, or
/// the reply text of a quote.
fn message_text(message: &wechat_profile::Message) -> Result<String> {
    let text = match message.message_type {
        MSG_TYPE_TEXT => {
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
        app_subtypes::MESSAGE_TYPE => crate::quotes::message_app(message)
            .filter(|app| app.subtype == app_subtypes::QUOTE)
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

/// One network step of a translation.
trait Translator {
    fn translate(&mut self, input: &TranslateTextInput, target: &str) -> Result<TranslateReply>;
    fn detect(&mut self, text: &str) -> Result<TextLangDetectReply>;
}

/// Whether an error shows that the session ended, so its other results can't be used.
fn session_ended(error: &anyhow::Error) -> bool {
    authentication_required(error)
        || codes::SESSION_SUPERSEDED.is_in(error)
        || codes::SERVICE_STOPPING.is_in(error)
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
        // A session that ended is.
        None => match remote.detect(&input.text) {
            Ok(reply) => reply.detected_lang,
            Err(error) if session_ended(&error) => return Err(error),
            Err(_) => None,
        },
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
        source_language
            .as_deref()
            .and_then(|source| language(source).ok())
            .is_some_and(|source| source == target),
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
        let reply = self
            .permit
            .transfer(core, account, || {
                request(core.account_upstream(account)?.as_ref(), state)
            })
            .map_err(|error| failed(core.interrupted_request_error(account, self.fence, error)))?;
        ensure!(
            !core.stopping.load(Ordering::Acquire),
            codes::SERVICE_STOPPING
        );
        // A reply on a session that ended meanwhile is not returned.
        core.session_state(account, self.fence)?;
        Ok(reply)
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

/// Give a refusal, a reply that can't be read or a failed connection its own
/// code. A sign-in problem and an error that has a code keep the one they have.
fn failed(error: anyhow::Error) -> anyhow::Error {
    if wechat_error::ErrorCode::of(&error).is_some() || wechat_protocol::is_session_rejected(&error)
    {
        return error;
    }
    error.context(codes::TRANSLATION_FAILED)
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
        crate::source_message_id(message_id)?;
        let target = language(&request.to)?;
        let (core, name) = (self.clone(), account.to_owned());
        let status = blocking(move || core.account_status(&name)).await?;
        ensure!(status["authenticated"] == true, codes::AUTH_REQUIRED);
        self.session_request(account, "message_translation", |fence| async move {
            let guard = self.lock_account(account).await?;
            let (core, account) = (self.clone(), account.to_owned());
            let message_id = message_id.to_owned();
            blocking(move || {
                let state = core.session_state(&account, &fence)?;
                let own = state.own_username.clone();
                let message = core.unrecalled_message(&account, &message_id, &own)?;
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
                let saved = core.save_network_state(
                    &account,
                    &remote.state,
                    &expected,
                    &fence,
                    desired.as_deref(),
                );
                let translation = translation?;
                saved?;
                // It may have been recalled while WeChat translated it.
                core.unrecalled_message(&account, &message_id, &own)?;
                Ok(translation)
            })
            .await
        })
        .await
    }
}

#[cfg(test)]
#[path = "message_translations_tests.rs"]
mod tests;
