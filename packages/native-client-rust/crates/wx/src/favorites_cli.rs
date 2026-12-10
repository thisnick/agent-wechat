//! Read saved Favorites and their tags; add chat messages, text or notes
//! (plain text or ordered blocks with pictures, videos and files), edit notes,
//! remove favorites and change tags.
use super::*;
use clap::{ArgMatches, Args, Command, Error as ClapError, FromArgMatches};
use std::path::PathBuf;
use wechat_core::{FavoriteNoteBlock, FavoriteNoteInput};

#[path = "favorites_download_cli.rs"]
pub(crate) mod download;
#[path = "favorites_media_cli.rs"]
pub(crate) mod media;

/// One ordered block passed on the command line for a Favorites note.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoteBlockArg {
    Text(String),
    Image(PathBuf),
    Video(PathBuf),
    File(PathBuf),
    Message(String),
    Existing(String),
}

#[derive(Args)]
struct RawAddNoteArgs {
    /// Add text to the note: each line is a paragraph. Repeat with media flags in the order they appear in the note. Each add makes a new note.
    #[arg(long, value_name = "NOTE", action = clap::ArgAction::Append)]
    note: Vec<String>,
    /// Upload this local picture and insert it into the note in argument order. Repeat for more.
    #[arg(long, value_name = "PATH", action = clap::ArgAction::Append)]
    image: Vec<PathBuf>,
    /// Upload this local video and insert it into the note in argument order. Repeat for more.
    #[arg(long, value_name = "PATH", action = clap::ArgAction::Append)]
    video: Vec<PathBuf>,
    /// Upload this local file and insert it into the note in argument order. Repeat for more.
    #[arg(long, value_name = "PATH", action = clap::ArgAction::Append)]
    file: Vec<PathBuf>,
    /// Insert a picture, video or file from this chat message ID into the note in argument order. Repeat for more.
    #[arg(long = "from-message", value_name = "MESSAGE_ID", action = clap::ArgAction::Append)]
    from_message: Vec<String>,
}

/// Ordered note blocks parsed for `wx favorites add`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AddNoteArgs {
    pub blocks: Vec<NoteBlockArg>,
}

impl Args for AddNoteArgs {
    fn augment_args(cmd: Command) -> Command {
        RawAddNoteArgs::augment_args(cmd)
    }

    fn augment_args_for_update(cmd: Command) -> Command {
        RawAddNoteArgs::augment_args_for_update(cmd)
    }
}

impl FromArgMatches for AddNoteArgs {
    fn from_arg_matches(matches: &ArgMatches) -> std::result::Result<Self, ClapError> {
        let raw = RawAddNoteArgs::from_arg_matches(matches)?;
        Ok(Self {
            blocks: collect_ordered_blocks(
                matches,
                raw.note,
                raw.image,
                raw.video,
                raw.file,
                raw.from_message,
                vec![],
            ),
        })
    }

    fn update_from_arg_matches(
        &mut self,
        matches: &ArgMatches,
    ) -> std::result::Result<(), ClapError> {
        *self = Self::from_arg_matches(matches)?;
        Ok(())
    }
}

#[derive(Args)]
struct RawSetNoteArgs {
    /// Replace the note's text (when only --note flags are given, they are joined with newlines and stored pictures, videos and files are kept), or add a text block in argument order with --keep or media flags. Not together with tags. Exit 0 also covers outcome conflict_copy, where the note changed elsewhere and the edit was saved as a new note instead: check outcome.
    #[arg(
        long,
        value_name = "NOTE",
        action = clap::ArgAction::Append,
        conflicts_with_all = ["add_tags", "remove_tags"]
    )]
    note: Vec<String>,
    /// Upload this local picture and insert it into the note in argument order. Repeat for more. Not together with tags.
    #[arg(
        long,
        value_name = "PATH",
        action = clap::ArgAction::Append,
        conflicts_with_all = ["add_tags", "remove_tags"]
    )]
    image: Vec<PathBuf>,
    /// Upload this local video and insert it into the note in argument order. Repeat for more. Not together with tags.
    #[arg(
        long,
        value_name = "PATH",
        action = clap::ArgAction::Append,
        conflicts_with_all = ["add_tags", "remove_tags"]
    )]
    video: Vec<PathBuf>,
    /// Upload this local file and insert it into the note in argument order. Repeat for more. Not together with tags.
    #[arg(
        long,
        value_name = "PATH",
        action = clap::ArgAction::Append,
        conflicts_with_all = ["add_tags", "remove_tags"]
    )]
    file: Vec<PathBuf>,
    /// Insert a picture, video or file from this chat message ID into the note in argument order. Repeat for more. Not together with tags.
    #[arg(
        long = "from-message",
        value_name = "MESSAGE_ID",
        action = clap::ArgAction::Append,
        conflicts_with_all = ["add_tags", "remove_tags"]
    )]
    from_message: Vec<String>,
    /// Keep this existing attachment from the note in argument order, by its dataId from wx favorites get --json. Repeat for more. Not together with tags.
    #[arg(
        long,
        value_name = "DATA_ID",
        action = clap::ArgAction::Append,
        conflicts_with_all = ["add_tags", "remove_tags"]
    )]
    keep: Vec<String>,
}

/// Ordered note blocks parsed for `wx favorites set`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SetNoteArgs {
    pub blocks: Vec<NoteBlockArg>,
}

impl Args for SetNoteArgs {
    fn augment_args(cmd: Command) -> Command {
        RawSetNoteArgs::augment_args(cmd)
    }

    fn augment_args_for_update(cmd: Command) -> Command {
        RawSetNoteArgs::augment_args_for_update(cmd)
    }
}

impl FromArgMatches for SetNoteArgs {
    fn from_arg_matches(matches: &ArgMatches) -> std::result::Result<Self, ClapError> {
        let raw = RawSetNoteArgs::from_arg_matches(matches)?;
        Ok(Self {
            blocks: collect_ordered_blocks(
                matches,
                raw.note,
                raw.image,
                raw.video,
                raw.file,
                raw.from_message,
                raw.keep,
            ),
        })
    }

    fn update_from_arg_matches(
        &mut self,
        matches: &ArgMatches,
    ) -> std::result::Result<(), ClapError> {
        *self = Self::from_arg_matches(matches)?;
        Ok(())
    }
}

fn collect_ordered_blocks(
    matches: &ArgMatches,
    notes: Vec<String>,
    images: Vec<PathBuf>,
    videos: Vec<PathBuf>,
    files: Vec<PathBuf>,
    messages: Vec<String>,
    keeps: Vec<String>,
) -> Vec<NoteBlockArg> {
    let mut indexed: Vec<(usize, NoteBlockArg)> = Vec::new();
    push_indexed(matches, "note", notes, NoteBlockArg::Text, &mut indexed);
    push_indexed(matches, "image", images, NoteBlockArg::Image, &mut indexed);
    push_indexed(matches, "video", videos, NoteBlockArg::Video, &mut indexed);
    push_indexed(matches, "file", files, NoteBlockArg::File, &mut indexed);
    push_indexed(
        matches,
        "from_message",
        messages,
        NoteBlockArg::Message,
        &mut indexed,
    );
    push_indexed(matches, "keep", keeps, NoteBlockArg::Existing, &mut indexed);
    indexed.sort_by_key(|(index, _)| *index);
    indexed.into_iter().map(|(_, block)| block).collect()
}

fn push_indexed<T>(
    matches: &ArgMatches,
    id: &str,
    values: Vec<T>,
    wrap: fn(T) -> NoteBlockArg,
    out: &mut Vec<(usize, NoteBlockArg)>,
) {
    if values.is_empty() {
        return;
    }
    let indices: Vec<usize> = matches
        .indices_of(id)
        .map(|iter| iter.collect())
        .unwrap_or_default();
    for (idx, value) in values.into_iter().enumerate() {
        let position = indices.get(idx).copied().unwrap_or(usize::MAX);
        out.push((position, wrap(value)));
    }
}

#[derive(Subcommand)]
pub enum FavoriteCommand {
    /// List favorites, newest change first, and start reading changes from WeChat in the background.
    List {
        /// Only favorites of this type, such as text, image, link, file, location or chat_history.
        #[arg(long = "type", value_name = "TYPE")]
        favorite_type: Option<String>,
        /// Only favorites with this tag, by name or ID.
        #[arg(long)]
        tag: Option<String>,
        /// How many favorites to show, from 1 to 200 (default 50).
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=200))]
        limit: Option<u32>,
        /// Continue from the nextCursor of the previous page.
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Get one favorite with the fields of its type.
    Get {
        /// Favorite ID from favorites list.
        id: u32,
    },
    /// Print the Official Account article a link favorite points to, as Markdown.
    /// The daemon fetches the page with the account's web session; only mp.weixin.qq.com
    /// links are read.
    Article {
        /// Favorite ID from wx favorites list.
        #[arg(value_name = "FAVORITE_ID")]
        id: u32,
    },
    /// Retrieve one favorite attachment, note body, or Channels cover/video, or report its availability.
    Media(Box<media::FavoriteMediaArgs>),
    /// Download all attachments and Channels media from one or more stored favorites as a raw file,
    /// ZIP archive or extracted directory (for a note, includes its pictures, videos, files and
    /// note body). Use wx favorites media for a single attachment; --detach is not available here
    /// yet (use wx favorites media --detach for one attachment).
    Download(Box<download::FavoriteDownloadArgs>),
    /// Add a chat message (a text, link, location, picture or video) or a piece of text with --text to Favorites on WeChat, or make a note with --note, --image, --video, --file or --from-message (files up to 200 MiB; large files can make the request take minutes). Adding the same message or text again moves its favorite to the top; each note is new.
    Add {
        /// Message ID from wx messages list --json (the id field). Leave out when giving --text or note flags.
        #[arg(
            required_unless_present_any = ["text", "note", "image", "video", "file", "from_message"],
            conflicts_with_all = ["text", "note", "image", "video", "file", "from_message"]
        )]
        message_id: Option<String>,
        /// Save this text as a favorite of its own, from no chat.
        #[arg(long, conflicts_with_all = ["note", "image", "video", "file", "from_message"])]
        text: Option<String>,
        #[command(flatten)]
        note_args: AddNoteArgs,
    },
    /// Add tags to a favorite and remove tags from it on WeChat, in one request, or edit a note with --note, --keep, --image, --video, --file or --from-message (files up to 200 MiB; large files can make the request take minutes).
    Set {
        /// Favorite ID from favorites list.
        id: u32,
        #[command(flatten)]
        note_args: SetNoteArgs,
        /// Add this tag, by name or ID; a name no tag has creates the tag (at most 28 characters). Repeat for more.
        #[arg(long = "add-tag", value_name = "NAME_OR_ID")]
        add_tags: Vec<String>,
        /// Remove this tag, by name or ID; removing a tag from its last favorite deletes it. Repeat for more.
        #[arg(long = "remove-tag", value_name = "NAME_OR_ID")]
        remove_tags: Vec<String>,
    },
    /// Remove favorites on WeChat, one request each, stopping at the first that fails.
    Remove {
        /// Favorite IDs from favorites list.
        #[arg(required = true)]
        ids: Vec<u32>,
    },
    /// Read, rename and remove Favorites tags.
    Tags {
        #[command(subcommand)]
        command: FavoriteTagCommand,
    },
}

#[derive(Subcommand)]
pub enum FavoriteTagCommand {
    /// List Favorites tags with how many favorites carry each.
    List,
    /// Rename a Favorites tag on WeChat.
    Rename {
        /// Tag ID from favorites tags list.
        id: u32,
        /// The new name, at most 28 characters.
        name: String,
    },
    /// Remove a Favorites tag on WeChat, which removes it from every favorite.
    Remove {
        /// Tag ID from favorites tags list.
        id: u32,
    },
}

pub async fn run(remote: &Remote, command: FavoriteCommand) -> Result<Value> {
    match command {
        FavoriteCommand::List {
            favorite_type,
            tag,
            limit,
            cursor,
        } => {
            let tag = match tag {
                Some(tag) => Some(tag_id(remote, &tag).await?.to_string()),
                None => None,
            };
            remote
                .get(&query(
                    remote.path("favorites")?,
                    &[
                        ("type", favorite_type),
                        ("tag", tag),
                        ("limit", limit.map(|n| n.to_string())),
                        ("cursor", cursor),
                    ],
                ))
                .await
        }
        FavoriteCommand::Get { id } => remote.get(&remote.path(&format!("favorites/{id}"))?).await,
        FavoriteCommand::Article { id } => {
            let article =
                article_cli::fetch_path(remote, &format!("favorites/{id}/article")).await?;
            Ok(serde_json::to_value(article)?)
        }
        FavoriteCommand::Media(args) => media::run_media(remote, *args).await,
        FavoriteCommand::Download(args) => download::run_download(remote, *args).await,
        FavoriteCommand::Add {
            message_id,
            text,
            note_args,
        } => run_add(remote, message_id, text, note_args.blocks).await,
        FavoriteCommand::Set {
            id,
            note_args,
            add_tags,
            remove_tags,
        } if !note_args.blocks.is_empty() => {
            if !add_tags.is_empty() || !remove_tags.is_empty() {
                bail!(
                    "invalid input: note flags cannot be combined with --add-tag or --remove-tag"
                );
            }
            run_set_note(remote, id, note_args.blocks).await
        }
        FavoriteCommand::Set {
            id,
            add_tags,
            remove_tags,
            ..
        } => {
            if add_tags.is_empty() && remove_tags.is_empty() {
                bail!("invalid input: give --add-tag, --remove-tag or note flags");
            }
            let body = json!({
                "addTags": tag_names(remote, &add_tags).await?,
                "removeTags": tag_names(remote, &remove_tags).await?,
            });
            let value = change(
                remote,
                reqwest::Method::PATCH,
                &format!("favorites/{id}"),
                Some(body),
            )
            .await?;
            if let Some(exit) = tags_exit(&value)? {
                outcome::set_exit(exit);
            }
            Ok(value)
        }
        FavoriteCommand::Remove { ids } => remove(remote, &ids).await,
        FavoriteCommand::Tags { command } => run_tags(remote, command).await,
    }
}

/// Timeout for Favorites add/edit requests that may upload media up to 200 MiB.
const FAVORITE_UPLOAD_TIMEOUT: Duration = Duration::from_secs(3600);
/// Read chunk size when streaming a local file to `POST /uploads`.
const UPLOAD_STREAM_CHUNK: usize = 256 * 1024;

async fn run_add(
    remote: &Remote,
    message_id: Option<String>,
    text: Option<String>,
    note_blocks: Vec<NoteBlockArg>,
) -> Result<Value> {
    let (body, uploaded) = match (message_id, text, note_blocks.is_empty()) {
        (Some(message_id), None, true) => (json!({ "messageId": message_id }), vec![]),
        (None, Some(text), true) => (json!({ "text": text }), vec![]),
        (None, None, false) => {
            let (note, uploaded) = stage_note_input(remote, note_blocks).await?;
            (json!({ "note": note }), uploaded)
        }
        _ => bail!("invalid input: give a message ID, --text or note flags"),
    };
    let result = change_with_timeout(
        remote,
        reqwest::Method::POST,
        "favorites",
        Some(body),
        FAVORITE_UPLOAD_TIMEOUT,
    )
    .await;
    release_uploads(remote, &uploaded).await;
    let value = result?;
    if let Some(exit) = add_exit(&value)? {
        outcome::set_exit(exit);
    }
    Ok(value)
}

async fn run_set_note(remote: &Remote, id: u32, note_blocks: Vec<NoteBlockArg>) -> Result<Value> {
    let (note, uploaded) = stage_note_input(remote, note_blocks).await?;
    let result = change_with_timeout(
        remote,
        reqwest::Method::PUT,
        &format!("favorites/{id}/note"),
        Some(serde_json::to_value(note)?),
        FAVORITE_UPLOAD_TIMEOUT,
    )
    .await;
    release_uploads(remote, &uploaded).await;
    let value = result?;
    if let Some(exit) = note_exit(&value)? {
        outcome::set_exit(exit);
    }
    Ok(value)
}

/// Build the API [`FavoriteNoteInput`] for CLI note blocks, uploading any local
/// files through `POST /uploads` and returning their upload IDs for cleanup.
/// When every block is `--note` text (no `--keep` or media flags), the blocks
/// are joined with `\n` into the `{"text": ...}` form so `wx favorites set`
/// keeps stored media attachments.
async fn stage_note_input(
    remote: &Remote,
    blocks: Vec<NoteBlockArg>,
) -> Result<(FavoriteNoteInput, Vec<String>)> {
    if !blocks.is_empty() && blocks.iter().all(|b| matches!(b, NoteBlockArg::Text(_))) {
        let text = blocks
            .into_iter()
            .filter_map(|b| match b {
                NoteBlockArg::Text(t) => Some(t),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        return Ok((
            FavoriteNoteInput {
                text: Some(text),
                blocks: None,
            },
            vec![],
        ));
    }
    for block in &blocks {
        if let NoteBlockArg::Image(path) | NoteBlockArg::Video(path) | NoteBlockArg::File(path) =
            block
        {
            check_local_file_size(path)?;
        }
    }
    let mut out = Vec::with_capacity(blocks.len());
    let mut uploaded = Vec::new();
    for block in blocks {
        let converted = match block {
            NoteBlockArg::Text(text) => Ok(FavoriteNoteBlock::Text { text }),
            NoteBlockArg::Message(message_id) => Ok(FavoriteNoteBlock::Message { message_id }),
            NoteBlockArg::Existing(data_id) => Ok(FavoriteNoteBlock::Existing { data_id }),
            NoteBlockArg::Image(path) => upload_local_file(remote, &path).await.map(|source_id| {
                uploaded.push(source_id.clone());
                FavoriteNoteBlock::Image { source_id }
            }),
            NoteBlockArg::Video(path) => upload_local_file(remote, &path).await.map(|source_id| {
                uploaded.push(source_id.clone());
                FavoriteNoteBlock::Video { source_id }
            }),
            NoteBlockArg::File(path) => upload_local_file(remote, &path).await.map(|source_id| {
                uploaded.push(source_id.clone());
                FavoriteNoteBlock::File { source_id }
            }),
        };
        match converted {
            Ok(item) => out.push(item),
            Err(error) => {
                release_uploads(remote, &uploaded).await;
                return Err(error);
            }
        }
    }
    Ok((
        FavoriteNoteInput {
            text: None,
            blocks: Some(out),
        },
        uploaded,
    ))
}

fn check_local_file_size(path: &std::path::Path) -> Result<()> {
    let length = std::fs::metadata(path)
        .with_context(|| format!("failed to read {}", path.display()))?
        .len();
    if length == 0 {
        bail!("file {} is empty", path.display());
    }
    if length > wechat_core::FAVORITE_NOTE_FILE_SIZE_LIMIT {
        bail!(
            "file {} exceeds the 200 MiB Favorites file limit",
            path.display()
        );
    }
    Ok(())
}

async fn upload_local_file(remote: &Remote, path: &std::path::Path) -> Result<String> {
    let file =
        std::fs::File::open(path).with_context(|| format!("failed to read {}", path.display()))?;
    let length = file
        .metadata()
        .with_context(|| format!("failed to read {}", path.display()))?
        .len();
    if length == 0 {
        bail!("file {} is empty", path.display());
    }
    if length > wechat_core::FAVORITE_NOTE_FILE_SIZE_LIMIT {
        bail!(
            "file {} exceeds the 200 MiB Favorites file limit",
            path.display()
        );
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .context("invalid file name")?
        .to_owned();
    let stream = futures_util::stream::try_unfold(file, |mut file| async move {
        tokio::task::spawn_blocking(
            move || -> std::io::Result<Option<(Vec<u8>, std::fs::File)>> {
                use std::io::Read;
                let mut buf = vec![0u8; UPLOAD_STREAM_CHUNK];
                let n = file.read(&mut buf)?;
                if n == 0 {
                    return Ok(None);
                }
                buf.truncate(n);
                Ok(Some((buf, file)))
            },
        )
        .await
        .map_err(std::io::Error::other)?
    });
    let part =
        reqwest::multipart::Part::stream_with_length(reqwest::Body::wrap_stream(stream), length)
            .file_name(name)
            .mime_str("application/octet-stream")?;
    let response = remote
        .http
        .post(remote.base.join(&remote.path("uploads")?)?)
        .bearer_auth(remote.bearer_token())
        .timeout(FAVORITE_UPLOAD_TIMEOUT)
        .multipart(reqwest::multipart::Form::new().part("file", part))
        .send()
        .await?;
    if !response.status().is_success() {
        let status = response.status();
        let value: Value = response.json().await.unwrap_or(Value::Null);
        bail!(
            "upload failed({status}): {}",
            value["error"]["code"].as_str().unwrap_or("request_failed")
        );
    }
    let source: wechat_store::OwnedMediaSource =
        serde_json::from_value(response.json().await?).context("upload identity missing")?;
    Ok(source.id)
}

async fn release_uploads(remote: &Remote, ids: &[String]) {
    for id in ids {
        if let Ok(path) = remote.path(&format!("uploads/{}", encode(id))) {
            let _ = remote
                .request(reqwest::Method::DELETE, &path, None, None)
                .await;
        }
    }
}

async fn run_tags(remote: &Remote, command: FavoriteTagCommand) -> Result<Value> {
    match command {
        FavoriteTagCommand::List => remote.get(&remote.path("favorite-tags")?).await,
        FavoriteTagCommand::Rename { id, name } => {
            let body = json!({ "name": name });
            single(
                remote,
                reqwest::Method::PATCH,
                &format!("favorite-tags/{id}"),
                Some(body),
            )
            .await
        }
        FavoriteTagCommand::Remove { id } => {
            single(
                remote,
                reqwest::Method::DELETE,
                &format!("favorite-tags/{id}"),
                None,
            )
            .await
        }
    }
}

/// Send one change to one favorite or tag and exit as `removal_exit` says
/// when WeChat did not apply it.
async fn single(
    remote: &Remote,
    method: reqwest::Method,
    suffix: &str,
    body: Option<Value>,
) -> Result<Value> {
    let value = change(remote, method, suffix, body).await?;
    if let Some(exit) = removal_exit(&value)? {
        outcome::set_exit(exit);
    }
    Ok(value)
}

/// Send one change. It is sent once; after an unknown outcome, check the
/// favorite or tag before sending it again.
async fn change(
    remote: &Remote,
    method: reqwest::Method,
    suffix: &str,
    body: Option<Value>,
) -> Result<Value> {
    remote
        .request(method, &remote.path(suffix)?, body, None)
        .await
}

/// Send one change with an explicit request timeout, for Favorites routes that
/// may upload media up to 200 MiB.
async fn change_with_timeout(
    remote: &Remote,
    method: reqwest::Method,
    suffix: &str,
    body: Option<Value>,
    timeout: Duration,
) -> Result<Value> {
    let response = remote
        .response_with_revision(method, &remote.path(suffix)?, body, None, timeout, None)
        .await?;
    let bytes = bounded_bytes(response, 32 * 1024 * 1024).await?;
    Ok(serde_json::from_slice(&bytes)?)
}

/// Remove each favorite in turn, stopping at the first request that fails
/// or whose favorite WeChat did not remove.
async fn remove(remote: &Remote, ids: &[u32]) -> Result<Value> {
    let mut results = vec![];
    for id in ids {
        let result = change(
            remote,
            reqwest::Method::DELETE,
            &format!("favorites/{id}"),
            None,
        )
        .await;
        let value = result.map_err(|error| after_earlier(error, *id, &results))?;
        let stop = removal_exit(&value)?;
        results.push(value);
        if let Some(exit) = stop {
            outcome::set_exit(exit);
            break;
        }
    }
    Ok(if ids.len() > 1 {
        Value::Array(results)
    } else {
        results.pop().unwrap_or_default()
    })
}

/// The exit status to stop with when WeChat did not remove the favorite: 9
/// when it refused, 8 when it did not say, as for failed and unknown results.
fn removal_exit(value: &Value) -> Result<Option<i32>> {
    let change: wechat_core::FavoriteChange = serde_json::from_value(value.clone())?;
    Ok(outcome_exit(change.outcome))
}

/// The exit status for a note edit: 9 when WeChat refused, 8 when it did not
/// say; none when it applied the edit or saved a conflict copy.
fn note_exit(value: &Value) -> Result<Option<i32>> {
    let change: wechat_core::FavoriteNoteChange = serde_json::from_value(value.clone())?;
    Ok(match change.outcome {
        wechat_core::FavoriteNoteChangeOutcome::Applied
        | wechat_core::FavoriteNoteChangeOutcome::ConflictCopy => None,
        wechat_core::FavoriteNoteChangeOutcome::Refused => Some(9),
        wechat_core::FavoriteNoteChangeOutcome::Unconfirmed => Some(8),
    })
}

/// The exit status for an add: 9 when WeChat refused, 8 when it did not say.
fn add_exit(value: &Value) -> Result<Option<i32>> {
    let add: wechat_core::FavoriteAdd = serde_json::from_value(value.clone())?;
    Ok(outcome_exit(add.outcome))
}

/// The exit status for a tag change: the most serious outcome among its
/// tags, refused before unconfirmed; none when every tag was applied.
fn tags_exit(value: &Value) -> Result<Option<i32>> {
    let change: wechat_core::FavoriteTagsChange = serde_json::from_value(value.clone())?;
    Ok(change
        .tags
        .iter()
        .filter_map(|tag| outcome_exit(tag.outcome))
        .max())
}

/// 9 when WeChat refused, 8 when it did not say, as for failed and unknown
/// results; none when it applied the change.
fn outcome_exit(outcome: wechat_core::FavoriteChangeOutcome) -> Option<i32> {
    match outcome {
        wechat_core::FavoriteChangeOutcome::Applied => None,
        wechat_core::FavoriteChangeOutcome::Refused => Some(9),
        wechat_core::FavoriteChangeOutcome::Unconfirmed => Some(8),
    }
}

/// A failed removal's error, naming the favorites handled before it when
/// there were any.
fn after_earlier(error: anyhow::Error, id: u32, earlier: &[Value]) -> anyhow::Error {
    if earlier.is_empty() {
        return error;
    }
    let handled = Value::Array(earlier.to_vec());
    error.context(format!("favorites before {id} were handled: {handled}"))
}

/// Each argument as the API takes it: a stored tag's name as that name, else
/// a stored tag's ID as that ID, else a name.
async fn tag_names(remote: &Remote, tags: &[String]) -> Result<Vec<wechat_core::FavoriteTagName>> {
    if tags.is_empty() {
        return Ok(vec![]);
    }
    let stored: wechat_core::FavoriteTags =
        serde_json::from_value(remote.get(&remote.path("favorite-tags")?).await?)?;
    Ok(tags
        .iter()
        .map(|tag| {
            if stored.tags.iter().any(|candidate| candidate.name == *tag) {
                return wechat_core::FavoriteTagName::Name(tag.clone());
            }
            match tag.parse::<u32>() {
                Ok(id) if stored.tags.iter().any(|candidate| candidate.id == id) => {
                    wechat_core::FavoriteTagName::Id(id)
                }
                _ => wechat_core::FavoriteTagName::Name(tag.clone()),
            }
        })
        .collect())
}

/// The ID of the tag named `tag`, or `tag` itself when it is an ID.
async fn tag_id(remote: &Remote, tag: &str) -> Result<u32> {
    let tags: wechat_core::FavoriteTags =
        serde_json::from_value(remote.get(&remote.path("favorite-tags")?).await?)?;
    if let Some(found) = tags.tags.iter().find(|candidate| candidate.name == tag) {
        return Ok(found.id);
    }
    tag.parse()
        .with_context(|| format!("No Favorites tag is named {tag}"))
}

#[cfg(test)]
#[path = "favorites_cli_tests.rs"]
mod tests;
