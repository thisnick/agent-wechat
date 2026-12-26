//! The transcript and the translation a message has. They are saved with the
//! message, in the official profile row where the official client keeps them.
use super::*;
use anyhow::ensure;
use serde_json::Map;
use wechat_profile::{MessageResult, SavedTranscript};

/// Who made a text. Only WeChat's own results are saved in the official
/// profile, so a result read from there is WeChat's.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum MessageResultProvider {
    /// WeChat's own service.
    Wechat,
}

/// How a transcription ended.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptStatus {
    /// `text` is what the note says.
    Done,
    /// There is no text: no speech was heard, or the last attempt failed. It can be asked for
    /// again.
    Failed,
}

/// The text of a voice note, saved with its message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MessageTranscript {
    /// Who made the transcript: `wechat` for WeChat's own transcription. Accept values you don't
    /// know, because others may be added.
    #[schemars(with = "String")]
    #[ts(type = "\"wechat\" | (string & {})")]
    pub provider: MessageResultProvider,
    /// `done` when `text` is what the note says. `failed` when there is no text: no speech was
    /// heard, or the last attempt failed. It can be asked for again.
    pub status: TranscriptStatus,
    /// The recognised text. Empty when `status` is `failed`.
    pub text: String,
}

impl From<SavedTranscript> for MessageTranscript {
    fn from(saved: SavedTranscript) -> Self {
        let (status, text) = match saved {
            SavedTranscript::Done(text) => (TranscriptStatus::Done, text),
            _ => (TranscriptStatus::Failed, String::new()),
        };
        Self {
            provider: MessageResultProvider::Wechat,
            status,
            text,
        }
    }
}

/// The result of WeChat's safety check of a message. The numbers are WeChat's own: 0 means no
/// restriction, and other values are passed on as they came.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MessageSecurityCheck {
    /// WeChat's `fold-reduce` value. It is 1 for a shared link that WeChat wants shown folded.
    /// Omitted when WeChat sent none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub fold_reduce: Option<i32>,
    /// WeChat's `block-range` value. Omitted when WeChat sent none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub block_range: Option<i32>,
    /// WeChat's `risk-file-flag` value, set for a file WeChat flags as risky. Only 0 has been seen
    /// live; omitted when WeChat sent none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub risk_file_flag: Option<i32>,
    /// Page with WeChat's warning about the message. Only empty values have been seen live;
    /// omitted when empty or absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub risk_warning_url: Option<String>,
}

impl MessageSecurityCheck {
    /// What the API shows of a saved check, or `None` when it has none of it.
    pub(crate) fn shown(saved: wechat_profile::MessageSecurity) -> Option<Self> {
        let shown = Self {
            fold_reduce: saved.fold_reduce,
            block_range: saved.block_range,
            risk_file_flag: saved.risk_file_flag,
            risk_warning_url: saved.risk_warning_url.filter(|url| !url.trim().is_empty()),
        };
        let known = shown.fold_reduce.is_some()
            || shown.block_range.is_some()
            || shown.risk_file_flag.is_some()
            || shown.risk_warning_url.is_some();
        known.then_some(shown)
    }
}

/// The fields of a message's API payload that hold what is saved with it. A
/// recalled message has none.
pub(crate) const RESULT_FIELDS: [&str; 3] = ["transcript", "translation", "security"];

/// The saved results of `message`, by the field of its API payload.
pub(crate) fn saved_results(message: &wechat_profile::Message) -> Result<Map<String, Value>> {
    let mut results = Map::new();
    if let Some(saved) = message.saved_transcript() {
        let transcript = serde_json::to_value(MessageTranscript::from(saved))?;
        results.insert("transcript".into(), transcript);
    }
    if let Some(saved) = message.saved_translation() {
        let translation = serde_json::to_value(MessageTranslation::from(saved))?;
        results.insert("translation".into(), translation);
    }
    let security = message
        .saved_security()
        .and_then(MessageSecurityCheck::shown);
    if let Some(security) = security {
        results.insert("security".into(), serde_json::to_value(security)?);
    }
    Ok(results)
}

/// The kind of operation that gets a result of one message, before its ID.
const RESULT_OPERATION: &str = "message-result:";

impl Core {
    pub(crate) async fn signed_in(self: &Arc<Self>, account: &str) -> Result<bool> {
        let (core, name) = (self.clone(), account.to_owned());
        blocking(move || Ok(core.account_status(&name)?["authenticated"] == true)).await
    }

    /// Read a message and what is saved with it. An account that has never
    /// signed in has no profile, and says that it isn't signed in.
    pub(crate) async fn read_for_result<T: Send + 'static>(
        self: &Arc<Self>,
        account: &str,
        read: impl FnOnce(&Core) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let error = match self.read(account, read).await {
            Err(error) if codes::PROFILE_KEYS_MISSING.is_in(&error) => error,
            answer => return answer,
        };
        ensure!(self.signed_in(account).await?, codes::AUTH_REQUIRED);
        Err(error)
    }

    /// Get one result of a message at a time: a request for the same message
    /// waits, and then finds what the first one saved.
    pub(crate) async fn lock_message_result(
        &self,
        account: &str,
        message_id: &str,
    ) -> Result<tokio::sync::OwnedMutexGuard<()>> {
        self.operation_gates
            .lock()
            .map_err(|_| anyhow::anyhow!("operation manager unavailable"))?
            // Drop the gates of messages that nobody holds or waits for.
            .retain(|(_, kind), gate| {
                !kind.starts_with(RESULT_OPERATION) || Arc::strong_count(gate) > 1
            });
        self.lock_operation(account, &format!("{RESULT_OPERATION}{message_id}"))
            .await
    }

    /// Save `result` with the message `message_id`. Returns `false`, and saves
    /// nothing, when the message is gone or was recalled. Call it with the
    /// account lock held.
    pub(crate) fn save_message_result(
        &self,
        account: &str,
        message_id: &str,
        result: MessageResult<'_>,
    ) -> Result<bool> {
        let source = crate::source_message_id(message_id)?;
        let (location, keys) = self.profile_location_keys(account)?;
        let options = self.write_options(account, &format!("message-result:{message_id}"))?;
        Ok(wechat_profile::apply_message_result(
            &location, &keys, &source, result, &options,
        )?)
    }
}
