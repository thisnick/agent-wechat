//! Saving a committed message's chat session.
use anyhow::Result;
use wechat_profile::{KeyFile, MessageSessionProjection, ProfileLocation, WriteOptions};

/// Save a committed message's session with
/// [`wechat_profile::apply_message_session_projection`], or, for a message
/// saved already recalled (`recalled`), with
/// [`wechat_profile::apply_recalled_message_session_projection`], which shows
/// the recall notice and leaves the folded-chats holder row alone.
pub(crate) fn project_message_session(
    (location, keys, options): (&ProfileLocation, &KeyFile, &WriteOptions),
    recalled: bool,
    input: &MessageSessionProjection,
) -> Result<()> {
    if recalled {
        wechat_profile::apply_recalled_message_session_projection(location, keys, input, options)?;
    } else {
        wechat_profile::apply_message_session_projection(location, keys, input, options)?;
    }
    Ok(())
}
