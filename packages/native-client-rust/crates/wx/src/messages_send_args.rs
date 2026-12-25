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
    /// Title shown on the shared link card or music card, or the place name of a location.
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
    #[command(flatten)]
    pub(crate) location: LocationArgs,
    /// Send this text message.
    #[arg(long, group = "payload")]
    pub(crate) text: Option<String>,
    /// Start a new Group Note with this title; --text is your first entry.
    #[arg(long, value_name = "TITLE", requires = "text", conflicts_with_all = ["group_note_join", "quote_message_id", "quote_server_id", "mention", "mention_all"])]
    pub(crate) group_note_title: Option<String>,
    /// Example line for entries of a new Group Note.
    #[arg(long, value_name = "FORMAT", requires = "group_note_title")]
    pub(crate) group_note_format: Option<String>,
    /// Additional text shown after the entries of a new Group Note.
    #[arg(long, value_name = "TEXT", requires = "group_note_title")]
    pub(crate) group_note_extra: Option<String>,
    /// Add --text as your entry to this Group Note.
    #[arg(long, value_name = "MESSAGE_ID", requires = "text", conflicts_with_all = ["quote_message_id", "quote_server_id", "mention", "mention_all"])]
    pub(crate) group_note_join: Option<String>,
    /// Stored message ID to reply to (with --text, --image, --video or --voice); give this,
    /// --quote-server-id, or both to cross-check.
    #[arg(long, requires = "quotable", conflicts_with_all = ["share", "music", "contact_card", "location", "file", "pat"])]
    pub(crate) quote_message_id: Option<String>,
    /// Exact server ID of the message to reply to (with --text, --image, --video or --voice);
    /// give this, --quote-message-id, or both to cross-check.
    #[arg(long, requires = "quotable", conflicts_with_all = ["share", "music", "contact_card", "location", "file", "pat"])]
    pub(crate) quote_server_id: Option<String>,
    /// Exact substring of the quoted message to quote partially (with --text, --image or
    /// --video; not supported with --voice).
    #[arg(long, value_name = "TEXT", requires = "quote_target", conflicts_with_all = ["voice", "share", "music", "contact_card", "file", "pat"])]
    pub(crate) quote_text: Option<String>,
    /// 1-based occurrence number of --quote-text when it appears more than once in the quoted
    /// message.
    #[arg(long, value_name = "N", requires = "quote_text", value_parser = clap::value_parser!(u32).range(1..))]
    pub(crate) quote_occurrence: Option<u32>,
    /// Mention a group member by account ID; repeat for multiple members.
    #[arg(long, requires = "text", conflicts_with_all = ["mention_all", "share", "contact_card", "image", "file", "video", "voice"])]
    pub(crate) mention: Vec<String>,
    /// Mention all group members (WeChat enforces the account's permissions).
    #[arg(long, requires = "text", conflicts_with_all = ["mention", "share", "contact_card", "image", "file", "video", "voice"])]
    pub(crate) mention_all: bool,
    #[command(flatten)]
    pub(crate) media: MediaArgs,
    /// Show three or more --image and --video files together as one set in the chat, as
    /// WeChat's option to show photos merged after sending does.
    #[arg(long, requires = "media", conflicts_with = "payload")]
    pub(crate) as_set: bool,
    /// Send this file as an attachment.
    #[arg(long, group = "payload")]
    pub(crate) file: Option<PathBuf>,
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

/// The location flags of `wx messages send`.
#[derive(Args)]
pub(crate) struct LocationArgs {
    /// Send a location pin at these degrees, such as 37.7749,-122.4194; --title is the place name.
    #[arg(
        long,
        value_name = "LAT,LON",
        groups = ["payload", "card"],
        requires = "title",
        value_parser = coordinates,
        allow_hyphen_values = true
    )]
    pub(crate) location: Option<(f64, f64)>,
    /// The system the --location degrees are in: wgs84 for GPS and most tools, gcj02 for numbers
    /// copied from WeChat, Tencent Maps or Amap.
    #[arg(
        long,
        value_name = "SYSTEM",
        value_enum,
        default_value_t = CoordinateSystem::Wgs84,
        requires = "location"
    )]
    pub(crate) coordinate_system: CoordinateSystem,
    /// Address line shown below the place name of a location.
    #[arg(long, requires = "location")]
    pub(crate) address: Option<String>,
}

/// The `--coordinate-system` values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum CoordinateSystem {
    Wgs84,
    Gcj02,
}

impl From<CoordinateSystem> for wechat_core::LocationCoordinateSystem {
    fn from(system: CoordinateSystem) -> Self {
        match system {
            CoordinateSystem::Wgs84 => Self::Wgs84,
            CoordinateSystem::Gcj02 => Self::Gcj02,
        }
    }
}

/// Reads `LAT,LON` in degrees. The ranges are checked with the rest of the request.
fn coordinates(value: &str) -> Result<(f64, f64), String> {
    let number = |part: &str| part.trim().parse::<f64>().ok();
    value
        .split_once(',')
        .and_then(|(latitude, longitude)| Some((number(latitude)?, number(longitude)?)))
        .ok_or_else(|| "expected latitude and longitude, such as 37.7749,-122.4194".to_owned())
}

impl LocationArgs {
    /// The `kind: "location"` send these flags describe, or `None` without `--location`.
    pub(crate) fn request(
        self,
        thread: &str,
        title: Option<String>,
    ) -> Option<wechat_core::LocationSendRequest> {
        let (latitude, longitude) = self.location?;
        Some(wechat_core::LocationSendRequest::Location {
            thread_id: thread.to_owned(),
            latitude,
            longitude,
            coordinate_system: self.coordinate_system.into(),
            name: title.unwrap_or_default(),
            address: self.address,
        })
    }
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

/// The `--image` and `--video` files of `wx messages send`, in the order they were given. One
/// file is a single send; two or more are sent as one batch.
pub(crate) struct MediaArgs {
    /// Each file with its kind, in command-line order.
    pub(crate) items: Vec<(wechat_core::MediaKind, PathBuf)>,
}

const MEDIA_FLAGS: [(&str, wechat_core::MediaKind, &str); 2] = [
    (
        "image",
        wechat_core::MediaKind::Image,
        "Send this image file. Repeat --image and --video to send several, in the order given.",
    ),
    (
        "video",
        wechat_core::MediaKind::Video,
        "Send this MP4 video file. Repeat --image and --video to send several, in the order given.",
    ),
];

impl clap::Args for MediaArgs {
    fn augment_args(command: clap::Command) -> clap::Command {
        MEDIA_FLAGS
            .iter()
            .fold(command, |command, (id, _, help)| {
                command.arg(
                    clap::Arg::new(*id)
                        .long(*id)
                        .value_name("PATH")
                        .action(clap::ArgAction::Append)
                        .value_parser(clap::value_parser!(PathBuf))
                        .conflicts_with("payload")
                        .help(*help),
                )
            })
            .group(
                clap::ArgGroup::new("media")
                    .args(["image", "video"])
                    .multiple(true),
            )
            .group(
                clap::ArgGroup::new("quotable")
                    .args(["text", "image", "video", "voice"])
                    .multiple(true),
            )
            .group(
                clap::ArgGroup::new("quote_target")
                    .args(["quote_message_id", "quote_server_id"])
                    .multiple(true),
            )
    }
    fn augment_args_for_update(command: clap::Command) -> clap::Command {
        Self::augment_args(command)
    }
}

impl clap::FromArgMatches for MediaArgs {
    fn from_arg_matches(matches: &clap::ArgMatches) -> Result<Self, clap::Error> {
        let mut items = Vec::new();
        for (id, kind, _) in MEDIA_FLAGS {
            if let (Some(indices), Some(paths)) =
                (matches.indices_of(id), matches.get_many::<PathBuf>(id))
            {
                items.extend(
                    indices
                        .zip(paths)
                        .map(|(at, path)| (at, kind, path.clone())),
                );
            }
        }
        items.sort_by_key(|(at, ..)| *at);
        Ok(Self {
            items: items
                .into_iter()
                .map(|(_, kind, path)| (kind, path))
                .collect(),
        })
    }
    fn update_from_arg_matches(&mut self, matches: &clap::ArgMatches) -> Result<(), clap::Error> {
        *self = Self::from_arg_matches(matches)?;
        Ok(())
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

    fn send_args(flags: &[&str]) -> Result<crate::MessageSendArgs, clap::Error> {
        let argv = ["wx", "messages", "send", "peer"].iter().chain(flags);
        let Command::Messages {
            command: MessageCommand::Send(args),
        } = Cli::try_parse_from(argv)?.command
        else {
            panic!("expected messages send");
        };
        Ok(*args)
    }

    #[test]
    fn image_and_video_flags_keep_their_order() {
        use wechat_core::MediaKind::{Image, Video};
        let args = send_args(&[
            "--image", "a.jpg", "--video", "b.mp4", "--image", "c.png", "--as-set",
        ])
        .unwrap();
        let items: Vec<_> = args
            .media
            .items
            .iter()
            .map(|(kind, path)| (*kind, path.to_str().unwrap()))
            .collect();
        assert_eq!(
            items,
            [(Image, "a.jpg"), (Video, "b.mp4"), (Image, "c.png")]
        );
        assert!(args.as_set);
        for other in [["--text", "hi"], ["--file", "d.txt"], ["--voice", "e.wav"]] {
            let flags = ["--image", "a.jpg", other[0], other[1]];
            assert!(send_args(&flags).is_err(), "{other:?}");
        }
        // `--as-set` requires at least one `--image` or `--video` and rejects other payloads.
        for bad in [
            vec!["--as-set"],
            vec!["--text", "hi", "--as-set"],
            vec!["--pat", "alice", "--as-set"],
            vec![
                "--music",
                "https://example.invalid/s",
                "--title",
                "Song",
                "--as-set",
            ],
            vec!["--file", "d.txt", "--as-set"],
            vec!["--voice", "e.wav", "--as-set"],
        ] {
            assert!(send_args(&bad).is_err(), "{bad:?}");
        }
        assert!(send_args(&["--video", "a.mp4", "--as-set"]).is_ok());
        assert!(send_args(&["--text", "hi"]).is_ok());
        assert!(send_args(&["--pat", "alice"]).is_ok());
    }

    #[test]
    fn quote_flags_apply_to_text_image_video_voice_and_batches_only() {
        let quote_cases: [(&[&str], Option<&str>, Option<&str>); 3] = [
            (
                &["--quote-message-id", "msg_1", "--quote-server-id", "42"],
                Some("msg_1"),
                Some("42"),
            ),
            (&["--quote-message-id", "msg_1"], Some("msg_1"), None),
            (&["--quote-server-id", "42"], None, Some("42")),
        ];
        for ok in [
            vec!["--text", "hi"],
            vec!["--image", "a.jpg"],
            vec!["--video", "b.mp4"],
            vec!["--voice", "a.wav"],
            vec!["--image", "a.jpg", "--video", "b.mp4"],
            vec![
                "--image", "a.jpg", "--image", "b.jpg", "--image", "c.jpg", "--as-set",
            ],
        ] {
            for (quote, expected_msg, expected_srv) in quote_cases {
                let flags: Vec<&str> = ok.iter().copied().chain(quote.iter().copied()).collect();
                let parsed = send_args(&flags).unwrap_or_else(|e| panic!("{flags:?}: {e}"));
                assert_eq!(parsed.quote_message_id.as_deref(), expected_msg);
                assert_eq!(parsed.quote_server_id.as_deref(), expected_srv);
            }
        }
        for bad_base in [
            vec![],
            vec!["--file", "a.txt"],
            vec!["--contact-card", "wxid_1"],
            vec!["--pat", "alice"],
            vec!["--share", "https://example.invalid", "--title", "Link"],
            vec!["--music", "https://example.invalid/s", "--title", "Song"],
            vec!["--text", "entry", "--group-note-title", "Dinner"],
            vec!["--text", "entry", "--group-note-join", "msg_2"],
        ] {
            for (quote, _, _) in quote_cases {
                let bad: Vec<&str> = bad_base
                    .iter()
                    .copied()
                    .chain(quote.iter().copied())
                    .collect();
                assert!(send_args(&bad).is_err(), "{bad:?}");
            }
        }

        // Partial quote flags work with text/image/video, require a quote target, and reject voice.
        let partial_text = send_args(&[
            "--text",
            "reply",
            "--quote-message-id",
            "msg_1",
            "--quote-text",
            "Tuesday",
            "--quote-occurrence",
            "2",
        ])
        .unwrap();
        assert_eq!(partial_text.quote_text.as_deref(), Some("Tuesday"));
        assert_eq!(partial_text.quote_occurrence, Some(2));
        assert!(send_args(&[
            "--image",
            "a.jpg",
            "--quote-server-id",
            "42",
            "--quote-text",
            "Tuesday",
        ])
        .is_ok());
        assert!(send_args(&["--text", "reply", "--quote-text", "Tuesday"]).is_err());
        assert!(send_args(&[
            "--text",
            "reply",
            "--quote-message-id",
            "msg_1",
            "--quote-occurrence",
            "1",
        ])
        .is_err());
        assert!(send_args(&[
            "--text",
            "reply",
            "--quote-message-id",
            "msg_1",
            "--quote-text",
            "Tuesday",
            "--quote-occurrence",
            "0",
        ])
        .is_err());
        assert!(send_args(&[
            "--voice",
            "a.wav",
            "--quote-message-id",
            "msg_1",
            "--quote-text",
            "Tuesday",
        ])
        .is_err());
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
    fn location_flags_build_a_location_send() {
        let body = |flags: &[&str]| {
            let args = send_args(flags).unwrap();
            let request = args.location.request(&args.thread, args.title).unwrap();
            request.validate().unwrap();
            serde_json::to_value(&request).unwrap()
        };
        assert_eq!(
            body(&["--location", "-33.8568, 151.2153", "--title", "Opera House"]),
            serde_json::json!({
                "kind": "location", "threadId": "peer", "latitude": -33.8568,
                "longitude": 151.2153, "coordinateSystem": "wgs84", "name": "Opera House",
                "address": null
            })
        );
        let from_a_chinese_map = body(&[
            "--location",
            "39.913345,116.384047",
            "--title",
            "Palace",
            "--coordinate-system",
            "gcj02",
        ]);
        assert_eq!(from_a_chinese_map["coordinateSystem"], "gcj02");
        assert!(send_args(&["--text", "hi", "--coordinate-system", "gcj02"]).is_err());
        let with_address = body(&[
            "--location",
            "1,2",
            "--title",
            "Pier",
            "--address",
            "1 Main St",
        ]);
        assert_eq!(with_address["address"], "1 Main St");
        for bad in [
            vec!["--location", "1,2"],
            vec!["--location", "1", "--title", "Pier"],
            vec!["--location", "north,2", "--title", "Pier"],
            vec!["--location", "1,2", "--title", "Pier", "--text", "hi"],
            vec!["--location", "1,2", "--title", "Pier", "--image", "a.jpg"],
            vec![
                "--location",
                "1,2",
                "--title",
                "Pier",
                "--quote-server-id",
                "42",
            ],
            vec!["--text", "hi", "--address", "1 Main St"],
        ] {
            assert!(send_args(&bad).is_err(), "{bad:?}");
        }
    }
}
