//! CLI argument definition for `wx messages send`.
use clap::Args;
use std::path::PathBuf;

#[derive(Args)]
pub(crate) struct MessageSendArgs {
    /// Chat ID to send to, from wx chats list.
    pub(crate) thread: String,
    /// Send this URL as a shared link card; --title is required.
    #[arg(long, groups = ["payload", "card"], requires = "title")]
    pub(crate) share: Option<String>,
    /// Title shown on the shared link card or music card.
    #[arg(long, requires = "card")]
    pub(crate) title: Option<String>,
    /// Description shown on the shared link card.
    #[arg(long, requires = "share")]
    pub(crate) description: Option<String>,
    /// Thumbnail image URL shown on the shared link card.
    #[arg(long, requires = "share")]
    pub(crate) thumbnail_url: Option<String>,
    #[command(flatten)]
    pub(crate) music: MusicCardArgs,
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

/// The music card flags of `wx messages send`. The low-bandwidth addresses a card can carry are
/// available through the HTTP API only.
#[derive(Args)]
pub(crate) struct MusicCardArgs {
    /// Send a music card that opens this URL; --title is required.
    #[arg(long, value_name = "URL", groups = ["payload", "card"], requires = "title")]
    pub(crate) music: Option<String>,
    /// Singer shown on the music card.
    #[arg(long, requires = "music")]
    pub(crate) singer: Option<String>,
    /// Album name carried on the music card.
    #[arg(long, requires = "music")]
    pub(crate) album: Option<String>,
    /// Audio stream URL the music card plays.
    #[arg(long, value_name = "URL", requires = "music")]
    pub(crate) audio_url: Option<String>,
    /// Cover image URL of the music card, without a port or fragment.
    #[arg(long, value_name = "URL", requires = "music")]
    pub(crate) cover_url: Option<String>,
    /// Lyrics carried on the music card.
    #[arg(long, requires = "music")]
    pub(crate) lyric: Option<String>,
    /// App ID whose registered icon and name WeChat shows below the music card.
    #[arg(long, requires = "music")]
    pub(crate) app_id: Option<String>,
    /// Send a music-video card instead of a song card; needs --video-object-id and --video-nonce-id.
    #[arg(long, requires_all = ["music", "video_object_id", "video_nonce_id"])]
    pub(crate) music_video: bool,
    /// Channels object ID of the music video.
    #[arg(long, value_name = "ID", requires = "music_video")]
    pub(crate) video_object_id: Option<String>,
    /// Channels nonce ID of the music video.
    #[arg(long, value_name = "ID", requires = "music_video")]
    pub(crate) video_nonce_id: Option<String>,
}

impl MusicCardArgs {
    /// The `kind: "music"` send these flags describe for `thread`, or `None` without `--music`.
    pub(crate) fn request(
        self,
        thread: &str,
        title: Option<String>,
    ) -> Option<wechat_core::ShareSendRequest> {
        let url = self.music?;
        Some(wechat_core::ShareSendRequest::Music(Box::new(
            wechat_core::MusicSendRequest {
                thread_id: thread.to_owned(),
                subtype: self.music_video.then_some(wechat_core::SUBTYPE_MUSIC_VIDEO),
                title: title.unwrap_or_default(),
                url,
                singer: self.singer,
                album: self.album,
                cover_url: self.cover_url,
                data_url: self.audio_url,
                low_data_url: None,
                low_url: None,
                app_id: self.app_id,
                mid: None,
                duration: None,
                lyric: self.lyric,
                mv_object_id: self.video_object_id,
                mv_nonce_id: self.video_nonce_id,
                mv_maker_nickname: None,
                mv_maker_username: None,
                mv_operation_url: None,
            },
        )))
    }
}

#[cfg(test)]
mod tests {
    use crate::{Cli, Command, MessageCommand};
    use clap::Parser;

    fn music_request(flags: &[&str]) -> Option<wechat_core::ShareSendRequest> {
        let argv = ["wx", "messages", "send", "peer"].iter().chain(flags);
        let Command::Messages {
            command: MessageCommand::Send(args),
        } = Cli::try_parse_from(argv).unwrap().command
        else {
            panic!("expected messages send");
        };
        let args = *args;
        args.music.request(&args.thread, args.title)
    }

    #[test]
    fn music_flags_build_a_music_send() {
        let song = music_request(&[
            "--music",
            "https://example.invalid/s",
            "--title",
            "Song",
            "--singer",
            "Singer",
            "--audio-url",
            "https://example.invalid/a.mp3",
            "--app-id",
            "wx_app",
        ])
        .unwrap();
        song.validate().unwrap();
        assert_eq!(
            serde_json::to_value(&song).unwrap(),
            serde_json::json!({
                "kind": "music", "threadId": "peer", "title": "Song",
                "url": "https://example.invalid/s", "singer": "Singer",
                "dataUrl": "https://example.invalid/a.mp3", "appId": "wx_app",
                "subtype": null, "album": null, "coverUrl": null, "lowDataUrl": null,
                "lowUrl": null, "mid": null, "duration": null, "lyric": null,
                "mvObjectId": null, "mvNonceId": null, "mvMakerNickname": null,
                "mvMakerUsername": null, "mvOperationUrl": null
            })
        );
        let video = music_request(&[
            "--music",
            "https://example.invalid/mv",
            "--title",
            "Video",
            "--music-video",
            "--video-object-id",
            "obj",
            "--video-nonce-id",
            "nonce",
        ])
        .unwrap();
        video.validate().unwrap();
        let body = serde_json::to_value(&video).unwrap();
        assert_eq!(body["subtype"], 76);
        assert_eq!(body["mvObjectId"], "obj");
        assert!(music_request(&["--text", "hi"]).is_none());
    }

    #[test]
    fn music_flags_need_their_partners() {
        for flags in [
            vec!["--music", "https://example.invalid/s"],
            vec!["--singer", "Singer", "--text", "hi"],
            vec![
                "--music",
                "https://example.invalid/s",
                "--title",
                "S",
                "--music-video",
            ],
            vec![
                "--music",
                "https://example.invalid/s",
                "--title",
                "S",
                "--video-object-id",
                "obj",
            ],
            vec![
                "--music",
                "https://example.invalid/s",
                "--title",
                "S",
                "--share",
                "https://example.invalid/",
            ],
            vec![
                "--music",
                "https://example.invalid/s",
                "--title",
                "S",
                "--app-name",
                "App",
            ],
            vec!["--title", "S", "--text", "hi"],
        ] {
            let argv = ["wx", "messages", "send", "peer"].into_iter().chain(flags);
            assert!(Cli::try_parse_from(argv).is_err());
        }
    }
}
