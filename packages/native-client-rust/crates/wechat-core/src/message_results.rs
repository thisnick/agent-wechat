//! Save what WeChat returned for a message with the message, in the official
//! profile row where the official client keeps it.
use super::*;
use wechat_profile::MessageResult;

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
