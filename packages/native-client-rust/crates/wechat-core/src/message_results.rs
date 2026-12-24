//! The transcript and the translation a message has. They are saved with the
//! message, in the official profile row where the official client keeps them.
use super::*;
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

/// The fields of a message's API payload that hold what is saved with it. A
/// recalled message has none.
pub(crate) const RESULT_FIELDS: [&str; 2] = ["transcript", "translation"];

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
    Ok(results)
}

impl Core {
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
