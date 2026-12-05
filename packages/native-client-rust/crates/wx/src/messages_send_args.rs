//! CLI argument definition for `wx messages send`.
use clap::Args;
use std::path::PathBuf;

#[derive(Args)]
pub(crate) struct MessageSendArgs {
    /// Chat ID to send to, from wx chats list.
    pub(crate) thread: String,
    /// Send this URL as a shared link card; --title is required.
    #[arg(long, group = "payload", requires = "title")]
    pub(crate) share: Option<String>,
    /// Title shown on the shared link card.
    #[arg(long, requires = "share")]
    pub(crate) title: Option<String>,
    /// Description shown on the shared link card.
    #[arg(long, requires = "share")]
    pub(crate) description: Option<String>,
    /// Thumbnail image URL shown on the shared link card.
    #[arg(long, requires = "share")]
    pub(crate) thumbnail_url: Option<String>,
    /// Send a contact card for a contact ID, Official Account ID, or "self".
    #[arg(long, group = "payload", value_name = "CONTACT_ID")]
    pub(crate) contact_card: Option<String>,
    /// Send this text message.
    #[arg(long, group = "payload")]
    pub(crate) text: Option<String>,
    /// Start a new Group Note with this title; --text is your first entry.
    #[arg(long, value_name = "TITLE", requires = "text", conflicts_with_all = ["group_note_join", "quote_message_id", "mention", "mention_all"])]
    pub(crate) group_note_title: Option<String>,
    /// Example line for entries of a new Group Note.
    #[arg(long, value_name = "FORMAT", requires = "group_note_title")]
    pub(crate) group_note_format: Option<String>,
    /// Additional text shown after the entries of a new Group Note.
    #[arg(long, value_name = "TEXT", requires = "group_note_title")]
    pub(crate) group_note_extra: Option<String>,
    /// Add --text as your entry to this Group Note.
    #[arg(long, value_name = "MESSAGE_ID", requires = "text", conflicts_with_all = ["quote_message_id", "mention", "mention_all"])]
    pub(crate) group_note_join: Option<String>,
    /// Quote a stored message in this chat; also supply its exact server ID.
    #[arg(long, requires_all = ["text", "quote_server_id"], conflicts_with_all = ["share", "contact_card", "image", "file", "video", "voice"])]
    pub(crate) quote_message_id: Option<String>,
    /// Exact server ID of the quoted message; use it with --quote-message-id.
    #[arg(long, requires_all = ["text", "quote_message_id"], conflicts_with_all = ["share", "contact_card", "image", "file", "video", "voice"])]
    pub(crate) quote_server_id: Option<String>,
    /// Mention a group member by account ID; repeat for multiple members.
    #[arg(long, requires = "text", conflicts_with_all = ["mention_all", "share", "contact_card", "image", "file", "video", "voice"])]
    pub(crate) mention: Vec<String>,
    /// Mention all group members (WeChat enforces the account's permissions).
    #[arg(long, requires = "text", conflicts_with_all = ["mention", "share", "contact_card", "image", "file", "video", "voice"])]
    pub(crate) mention_all: bool,
    /// Send this image file.
    #[arg(long, group = "payload")]
    pub(crate) image: Option<PathBuf>,
    /// Send this file as an attachment.
    #[arg(long, group = "payload")]
    pub(crate) file: Option<PathBuf>,
    /// Send this MP4 video file.
    #[arg(long, group = "payload")]
    pub(crate) video: Option<PathBuf>,
    /// Prepare normal playback, or include the unchanged original video too.
    #[arg(long, requires = "video", value_parser = ["normal", "original"])]
    pub(crate) video_quality: Option<String>,
    /// Send a compressed image (default), or include its full-resolution original.
    #[arg(long, requires = "image", value_parser = ["standard", "original"])]
    pub(crate) image_quality: Option<String>,
    /// Send this audio file as a voice message.
    #[arg(long, group = "payload")]
    pub(crate) voice: Option<PathBuf>,
    /// Pat this member of the chat.
    #[arg(long, group = "payload", value_name = "USER_ID")]
    pub(crate) pat: Option<String>,
    /// Message whose sender you pat; defaults to their latest message.
    #[arg(long, requires = "pat", value_name = "MESSAGE_ID")]
    pub(crate) pat_message: Option<String>,
    /// Reuse this key when retrying so the daemon applies the request only once.
    #[arg(long)]
    pub(crate) idempotency_key: Option<String>,
    /// Return as soon as the work is queued instead of waiting for it.
    #[arg(long)]
    pub(crate) detach: bool,
    /// Seconds to wait for the send to finish (up to 3600 for attachments, 900 otherwise).
    #[arg(long, default_value_t = 30, conflicts_with = "detach")]
    pub(crate) wait: u64,
}
