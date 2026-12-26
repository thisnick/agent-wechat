//! What a WeChat ClawBot (`@weclaw`) chat can be sent. Its send service takes
//! plain text, images, videos, files and voice notes, each on its own. Every
//! send checks this before it queues anything.
use crate::media_types::MAX_ORDINARY_SOURCE_BYTES;
use anyhow::{ensure, Result};
use wechat_error::codes;

/// Refuse a send to a ClawBot chat unless it is `supported` there. Other chats
/// always pass.
pub(crate) fn ensure_supported(thread: &str, supported: bool) -> Result<()> {
    ensure!(
        supported || !wechat_protocol::byp_sync::is_clawbot_chat(thread),
        codes::CLAWBOT_SEND_UNSUPPORTED
    );
    Ok(())
}

/// Whether the service takes a file of this size. A larger one needs a
/// reservation the service lacks.
pub(crate) fn file_fits(bytes: u64) -> bool {
    bytes <= MAX_ORDINARY_SOURCE_BYTES as u64
}
