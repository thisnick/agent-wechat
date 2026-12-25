//! Translate a message with WeChat's own translation, as the official client's
//! Translate menu does (CGI 631): the text of a text message, the reply text of
//! a quote, or the saved transcript of a voice note.
//!
//! The translation is saved with the message in the official profile, one per
//! message, and returned from there when the same language is asked for again.
//! When WeChat translates nothing, its language detection (CGI 15957) says
//! whether the text already is in the wanted language.
use super::*;
use crate::{
    app_subtypes,
    downloads::{MSG_TYPE_TEXT, MSG_TYPE_VOICE},
};
use anyhow::ensure;
use wechat_profile::{MessageResult, SavedTranscript, SavedTranslation};
use wechat_protocol::msg_translate::{
    TextLangDetectReply, TranslateReply, TranslateTextInput, MAX_TRANSLATE_TEXT_BYTES,
};

/// The language to translate a message to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MessageTranslationRequest {
    /// Language to translate to: `zh_CN`, `zh_TW`, `zh_HK`, `en`, `id`, `ms`, `es`, `ko`, `it`,
    /// `ja`, `pt`, `ru`, `th`, `vi`, `ar`, `tr`, `de` or `fr`. Any other is refused.
    pub to: String,
}

/// A message's text in another language, saved with the message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MessageTranslation {
    /// Who made the translation: `wechat` for WeChat's own. Accept values you don't know, because
    /// others may be added.
    #[schemars(with = "String")]
    #[ts(type = "\"wechat\" | (string & {})")]
    pub provider: MessageResultProvider,
    /// The translated text.
    pub text: String,
    /// Language of `text`, as WeChat names it, such as `en` or `zh_CN`. Empty when the saved
    /// message doesn't say.
    pub to: String,
}

impl From<SavedTranslation> for MessageTranslation {
    fn from(saved: SavedTranslation) -> Self {
        Self {
            provider: MessageResultProvider::Wechat,
            text: saved.text,
            to: saved.language,
        }
    }
}

/// A message whose translation was removed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MessageTranslationRemoval {
    /// ID of the message.
    pub message_id: String,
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
            && region.is_none_or(|part| letters(part, 2..=2) || letters(part, 4..=4))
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

/// The languages the official client translates to.
const LANGUAGES: [&str; 18] = [
    "zh_CN", "zh_TW", "zh_HK", "en", "id", "ms", "es", "ko", "it", "ja", "pt", "ru", "th", "vi",
    "ar", "tr", "de", "fr",
];

/// The language to translate to, as WeChat names it.
fn wanted_language(name: &str) -> Result<String> {
    let name = language(name)?;
    ensure!(
        LANGUAGES.contains(&name.as_str()),
        codes::INVALID_TRANSLATION_LANGUAGE
    );
    Ok(name)
}

/// Whether two names stand for the same written language. Chinese is only alike
/// in the same characters: `zh_TW` and `zh_HK` are, `zh_CN` is not.
fn written_alike(one: &str, other: &str) -> bool {
    let written = |name: &str| match name {
        "zh_CN" | "zh_SG" | "zh_Hans" => "zh_Hans".to_owned(),
        "zh_TW" | "zh_HK" | "zh_MO" | "zh_Hant" => "zh_Hant".to_owned(),
        // `zh` alone doesn't say which.
        name if name.starts_with("zh") => name.to_owned(),
        name => name.split('_').next().unwrap_or(name).to_owned(),
    };
    written(one) == written(other)
}

/// The text of a saved message that WeChat can translate: a text message, the
/// reply text of a quote, or the transcript of a voice note.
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
        MSG_TYPE_VOICE => match message.saved_transcript() {
            Some(SavedTranscript::Done(text)) => Some(text),
            _ => bail!(codes::VOICE_TRANSCRIPT_REQUIRED),
        },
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

/// The text of `input` in the language `target`.
fn translate(
    input: &TranslateTextInput,
    target: &str,
    remote: &mut impl Translator,
) -> Result<String> {
    let reply = remote.translate(input, target)?;
    // Asked for a language it doesn't know, WeChat answers in English, or with
    // the text as it was, and says so.
    if let Some(answered) = &reply.target_lang {
        ensure!(
            language(answered).is_ok_and(|answered| written_alike(&answered, target)),
            codes::INVALID_TRANSLATION_LANGUAGE
        );
    }
    let item = reply
        .items
        .into_iter()
        .find(|item| item.client_msg_id == input.client_msg_id)
        .context(codes::TRANSLATION_FAILED)?;
    let translated = item.ret == 0 && !item.text.is_empty();
    let source = match item.source_lang {
        Some(source) => Some(source),
        None if translated => None,
        // It only explains a failure, so its own failure is not one. A session
        // that ended is.
        None => match remote.detect(&input.text) {
            Ok(reply) => reply.detected_lang,
            Err(error) if session_ended(&error) => return Err(error),
            Err(_) => None,
        },
    };
    ensure!(
        source.and_then(|source| language(&source).ok()).as_deref() != Some(target),
        codes::TRANSLATION_NOT_NEEDED
    );
    ensure!(translated, codes::TRANSLATION_FAILED);
    Ok(item.text)
}

/// The account's own requests, with the account lock released during each.
struct Remote<'a> {
    core: &'a Core,
    account: &'a str,
    fence: &'a SessionFence,
    permit: crate::account_network::AccountNetworkPermit,
}

impl Remote<'_> {
    fn call<T>(
        &mut self,
        request: impl FnOnce(&dyn crate::upstream::Upstream, &mut AccountState) -> Result<T>,
    ) -> Result<T> {
        let (core, account, fence) = (self.core, self.account, self.fence);
        let mut state = core.session_state(account, fence)?;
        let expected = core
            .store
            .runtime(account, "account-state")?
            .context(codes::AUTH_REQUIRED)?;
        let desired = core.store.runtime(account, "desired")?;
        let reply = self
            .permit
            .transfer(core, account, || {
                request(core.account_upstream(account)?.as_ref(), &mut state)
            })
            .map_err(|error| {
                failed(core.interrupted_request_error(
                    account,
                    fence,
                    desired.as_deref(),
                    true,
                    error,
                ))
            })?;
        ensure!(
            !core.stopping.load(Ordering::Acquire),
            codes::SERVICE_STOPPING
        );
        // A reply on a session that ended meanwhile is not returned.
        core.save_network_state(account, &state, &expected, fence, desired.as_deref())?;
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

/// The text of a saved translation, when it has the language `target`.
fn saved_text(saved: wechat_profile::SavedTranslation, target: &str) -> Option<String> {
    let same = language(&saved.language).is_ok_and(|language| language == target);
    same.then_some(saved.text)
}

impl Core {
    /// Translate the message `message_id`: the translation saved with it when
    /// that has the wanted language, or else WeChat's, which then replaces it.
    /// An attempt that fails is saved too, and can be repeated.
    pub async fn translate_message(
        self: &Arc<Self>,
        account: &str,
        message_id: &str,
        request: &MessageTranslationRequest,
    ) -> Result<MessageTranslation> {
        if self.stopping.load(Ordering::Acquire) {
            bail!(codes::SERVICE_STOPPING);
        }
        // One spelling of the ID, for the lock.
        let message_id = &crate::message_id(&crate::source_message_id(message_id)?)?;
        let target = wanted_language(&request.to)?;
        let translation = |text| MessageTranslation {
            provider: MessageResultProvider::Wechat,
            text,
            to: target.clone(),
        };
        let (owned, id) = (account.to_owned(), message_id.to_owned());
        let saved = self
            .read_for_result(account, move |core| {
                let own = core.profile_username(&owned)?.unwrap_or_default();
                let message = core.unrecalled_message(&owned, &id, &own)?;
                Ok(message.saved_translation())
            })
            .await?;
        if let Some(text) = saved.and_then(|saved| saved_text(saved, &target)) {
            return Ok(translation(text));
        }
        ensure!(self.signed_in(account).await?, codes::AUTH_REQUIRED);
        let _gate = self.lock_message_result(account, message_id).await?;
        let text = self
            .session_request(account, "message_translation", |fence| async {
                let guard = self.lock_account(account).await?;
                let (core, account) = (self.clone(), account.to_owned());
                let (id, target) = (message_id.to_owned(), target.clone());
                blocking(move || core.new_translation(&account, &id, &target, &fence, guard)).await
            })
            .await?;
        Ok(translation(text))
    }

    /// Ask WeChat for a translation and save the outcome with the message, as
    /// the official client does. A request that this daemon or the account's
    /// session ended has no outcome. The caller gets its answer even if it
    /// can't be saved.
    fn new_translation(
        &self,
        account: &str,
        message_id: &str,
        target: &str,
        fence: &SessionFence,
        guard: tokio::sync::OwnedMutexGuard<()>,
    ) -> Result<String> {
        let own = self.session_state(account, fence)?.own_username.clone();
        let message = self.unrecalled_message(account, message_id, &own)?;
        // An earlier request for the same message may have saved it meanwhile.
        if let Some(text) = message
            .saved_translation()
            .and_then(|saved| saved_text(saved, target))
        {
            return Ok(text);
        }
        let input = TranslateTextInput {
            client_msg_id: 1,
            text: message_text(&message)?,
            chat_room_id: message.peer.filter(|peer| crate::pats::is_group(peer)),
        };
        let mut remote = Remote {
            core: self,
            account,
            fence,
            permit: crate::account_network::AccountNetworkPermit {
                guard: Some(guard),
                runtime: tokio::runtime::Handle::current(),
            },
        };
        let answer = translate(&input, target, &mut remote);
        let outcome = match &answer {
            Ok(text) => MessageResult::Translation {
                text,
                language: target,
            },
            Err(error) if codes::TRANSLATION_FAILED.is(error) => MessageResult::TranslationFailed,
            // Nothing was translated, or the session ended.
            Err(_) => return answer,
        };
        // It may have been recalled while WeChat translated it.
        self.unrecalled_message(account, message_id, &own)?;
        if let Err(error) = self.save_message_result(account, message_id, outcome) {
            eprintln!("[wechat-translate] translation outcome not saved: {error:#}");
        }
        answer
    }

    /// Remove the translation saved with a message. Removing none is no error.
    /// It is refused once the account signed out, because another program may
    /// have its profile then.
    pub async fn clear_message_translation(
        self: &Arc<Self>,
        account: &str,
        message_id: &str,
    ) -> Result<MessageTranslationRemoval> {
        // One spelling of the ID, for the lock.
        let message_id = &crate::message_id(&crate::source_message_id(message_id)?)?;
        let _gate = self.lock_message_result(account, message_id).await?;
        let guard = self.lock_account(account).await?;
        let (core, owned, id) = (self.clone(), account.to_owned(), message_id.to_owned());
        blocking(move || {
            let _guard = guard;
            ensure!(
                !core.stopping.load(Ordering::Acquire),
                codes::SERVICE_STOPPING
            );
            ensure!(
                core.store.runtime(&owned, "logged-out")?.is_none(),
                codes::AUTH_REQUIRED
            );
            let own = core.profile_username(&owned)?.unwrap_or_default();
            core.unrecalled_message(&owned, &id, &own)?;
            let cleared = MessageResult::TranslationCleared;
            ensure!(
                core.save_message_result(&owned, &id, cleared)?,
                codes::MESSAGE_RECALLED
            );
            Ok(MessageTranslationRemoval { message_id: id })
        })
        .await
    }
}

#[cfg(test)]
#[path = "message_translations_tests.rs"]
mod tests;
