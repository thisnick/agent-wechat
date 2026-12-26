//! `wx moments`: list the feed or one person's album, read one post, save or
//! download a post's photos or videos, list and mark notices read, like,
//! unlike, comment on and delete a comment of a post, publish a post, and pin
//! or delete your own post.
use super::*;
use moments_share_cli::ShareArgs;
use sha2::{Digest, Sha256};
use wechat_store::MomentPostJob;

#[path = "moments_download_cli.rs"]
pub(crate) mod download;
#[path = "moments_share_cli.rs"]
mod moments_share_cli;

/// Subcommands under `wx moments notices`.
#[derive(Subcommand, Debug, PartialEq, Eq)]
pub enum MomentNoticesCommand {
    /// Mark all stored Moments notices read and notify other devices.
    Read,
}

#[derive(Subcommand)]
pub enum MomentsCommand {
    /// List the Moments feed, or one person's album, newest first, or search saved Moments locally with --search without contacting WeChat.
    List {
        /// List this WeChat ID's album (your own included) instead of the feed.
        #[arg(long)]
        author: Option<String>,
        /// List only the posts this person pinned to the top of their album.
        #[arg(long, requires = "author")]
        pinned: bool,
        /// Search only saved Moments on this computer without contacting WeChat (whitespace-separated terms must all match).
        #[arg(long, value_name = "TEXT", conflicts_with_all = ["refresh", "pinned"])]
        search: Option<String>,
        /// Continue below this post ID: the previous page's `next`.
        #[arg(long)]
        before: Option<String>,
        /// Return at most this many posts (1-100, default 20).
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=100))]
        limit: Option<u32>,
        /// Read this page from WeChat again even when its posts are stored
        /// (the first page always is).
        #[arg(long)]
        refresh: bool,
    },
    /// Show one Moments post with its likes and comments.
    Get {
        /// Post ID from wx moments list.
        id: String,
        /// Read the post from WeChat again even when it is stored.
        #[arg(long)]
        refresh: bool,
    },
    /// Print the Official Account article a Moments post links to, as Markdown.
    /// The daemon fetches the page with the account's web session; only mp.weixin.qq.com
    /// links are read.
    Article {
        /// Post ID from wx moments list.
        #[arg(value_name = "POST_ID")]
        id: String,
    },
    /// Save one photo or video of a post to a new file.
    Media {
        /// Post ID from wx moments list.
        id: String,
        /// Position of the photo or video in the post, from 0.
        index: u32,
        /// Save the thumbnail (a video's cover) instead of the photo or video.
        #[arg(long)]
        thumb: bool,
        /// File to create; an existing file is never replaced.
        #[arg(short, long)]
        output: PathBuf,
    },
    /// Download all photos or videos from one or more Moments posts as a raw
    /// file, ZIP archive or extracted directory.
    Download(Box<download::MomentDownloadArgs>),
    /// Show local Moments feed update indicator and unread interaction notice
    /// count from the profile without querying WeChat.
    Status,
    /// Mark the Moments feed indicator read locally in the profile.
    Read {
        /// Optional read-through cutoff in Unix seconds; omit to mark up to the
        /// latest observed friend post.
        #[arg(long, value_name = "UNIX_SECONDS")]
        up_to: Option<u32>,
    },
    /// List the likes, comments, replies and mentions on your posts and
    /// comments that the Moments sync stored, newest first, or mark all stored
    /// notices read with `read`.
    Notices {
        #[command(subcommand)]
        command: Option<MomentNoticesCommand>,
        /// Only unread notices.
        #[arg(long)]
        unread: bool,
        /// Continue below this notice ID: the previous page's `next`.
        #[arg(long)]
        before: Option<String>,
        /// Return at most this many notices (1-100, default 20).
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=100))]
        limit: Option<u32>,
    },
    /// Like a post. Liking a post you already like changes nothing.
    Like {
        /// Post ID from wx moments list.
        id: String,
    },
    /// Take your like of a post back.
    Unlike {
        /// Post ID from wx moments list.
        id: String,
    },
    /// Comment on a post, or reply to one of its comments. It is sent once:
    /// retry with the printed idempotency key, never without it.
    Comment {
        /// Post ID from wx moments list.
        id: String,
        /// Comment text.
        text: String,
        /// Reply to this comment ID, from the post's comments.
        #[arg(long)]
        reply_to: Option<String>,
        #[command(flatten)]
        options: MutationOptions,
    },
    /// Delete one of your comments on a post.
    Uncomment {
        /// Post ID from wx moments list.
        id: String,
        /// Comment ID, from the post's comments.
        comment: String,
    },
    /// Pin one of your own posts to the top of your album.
    Pin {
        /// Post ID from wx moments list.
        id: String,
    },
    /// Take the pin of one of your own posts away.
    Unpin {
        /// Post ID from wx moments list.
        id: String,
    },
    /// Publish a post. It is sent once: when its outcome is unknown it is
    /// not sent again; check your album before posting again.
    Post(Box<PostArgs>),
    /// Delete one of your own posts. Deleting it again leaves it deleted.
    Delete {
        /// Post ID from wx moments list.
        id: String,
    },
}

/// What to post and who may see it.
#[derive(clap::Args)]
pub struct PostArgs {
    /// The post text; optional with photos, a video or a shared post.
    #[arg(long, value_name = "TEXT")]
    text: Option<String>,
    #[command(flatten)]
    share: ShareArgs,
    /// Post this photo (JPEG, PNG or BMP); repeat for up to 9 photos, in order.
    #[arg(long, value_name = "FILE")]
    image: Vec<PathBuf>,
    /// Post this video (MP4, MOV or 3GP, more than 1 and at most 30 seconds).
    #[arg(long, value_name = "FILE", conflicts_with = "image")]
    video: Option<PathBuf>,
    /// Show the post only to you.
    #[arg(long, conflicts_with_all = ["visible_to", "visible_to_label", "hidden_from", "hidden_from_label", "mention"])]
    only_me: bool,
    /// Show the post only to this WeChat ID; repeat for more people.
    #[arg(long, value_name = "WXID", conflicts_with_all = ["hidden_from", "hidden_from_label"])]
    visible_to: Vec<String>,
    /// Show the post only to contacts with this label ID (from wx labels); repeat for more labels.
    #[arg(long, value_name = "ID", conflicts_with_all = ["hidden_from", "hidden_from_label"])]
    visible_to_label: Vec<u32>,
    /// Hide the post from this WeChat ID; repeat for more people.
    #[arg(long, value_name = "WXID")]
    hidden_from: Vec<String>,
    /// Hide the post from contacts with this label ID (from wx labels); repeat for more labels.
    #[arg(long, value_name = "ID")]
    hidden_from_label: Vec<u32>,
    /// Mention this WeChat ID; repeat for up to 10 people.
    #[arg(long, value_name = "WXID")]
    mention: Vec<String>,
    /// Reuse this key when retrying so the daemon publishes the post only once.
    #[arg(long, value_name = "KEY")]
    idempotency_key: Option<String>,
    /// Return as soon as the post job is queued instead of waiting for it.
    #[arg(long)]
    detach: bool,
    /// Seconds to wait for the post job; it keeps running after the wait ends.
    #[arg(
        long,
        default_value_t = 60,
        conflicts_with = "detach",
        value_name = "SECONDS"
    )]
    wait: u64,
}

impl PostArgs {
    /// The files to upload, in post order.
    fn files(&self) -> Vec<PathBuf> {
        if self.share.sharing() {
            return self.share.files();
        }
        self.video
            .clone()
            .map_or_else(|| self.image.clone(), |video| vec![video])
    }

    /// The request body: content (with `sources`, the uploads' IDs or, for
    /// the receipt, the files' digests), visibility and mentions.
    fn body(&self, sources: &[String]) -> Result<Value> {
        let text = self.text.clone().unwrap_or_default();
        let content = if let Some(shared) = self.share.content(&text, sources)? {
            shared
        } else if self.video.is_some() {
            json!({"kind": "video", "text": text, "source": sources.first()})
        } else if !self.image.is_empty() {
            json!({"kind": "images", "text": text, "sources": sources})
        } else {
            json!({"kind": "text", "text": text})
        };
        let visibility = if self.only_me {
            json!({"kind": "only_me"})
        } else if !self.visible_to.is_empty() || !self.visible_to_label.is_empty() {
            json!({"kind": "visible_to", "users": self.visible_to, "labelIds": self.visible_to_label})
        } else if !self.hidden_from.is_empty() || !self.hidden_from_label.is_empty() {
            json!({"kind": "hidden_from", "users": self.hidden_from, "labelIds": self.hidden_from_label})
        } else {
            json!({"kind": "everyone"})
        };
        Ok(json!({
            "content": content,
            "visibility": visibility,
            "mentions": self.mention,
        }))
    }
}

/// Largest Moments file uploaded when publishing a post: the daemon's upload limit.
const MAX_UPLOAD_MEDIA_BYTES: usize = wechat_core::MAX_SOURCE_BYTES;

/// Largest Moments file streamed to disk by `wx moments media` / `wx moments download`.
/// Content streams directly to a private temporary file without buffering in RAM.
pub(crate) const MAX_DOWNLOAD_MEDIA_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// Verified Moments media content streamed directly into a private temporary file.
pub(crate) struct StreamedMomentMedia {
    pub temp: tempfile::NamedTempFile,
    pub byte_length: u64,
    pub media_type: String,
}

/// Streams a media content endpoint at `path` (account path + optional query)
/// directly to a private temporary file in `parent`, verifying content length
/// and SHA-256 ETag when provided without buffering the payload in memory.
pub(crate) async fn fetch_media_content_to_tempfile(
    r: &Remote,
    path: &str,
    parent: &Path,
) -> Result<StreamedMomentMedia> {
    let response = r
        .response_with_timeout(
            reqwest::Method::GET,
            path,
            None,
            None,
            Duration::from_secs(3600),
        )
        .await?;
    let size = response.content_length();
    let digest = response
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .map(|v| {
            v.strip_prefix("W/")
                .unwrap_or(v)
                .trim_matches('"')
                .to_owned()
        });
    let media_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let (temp, byte_length) = stream_moment_media_to_tempfile(
        parent,
        response,
        MAX_DOWNLOAD_MEDIA_BYTES,
        size,
        digest.as_deref(),
    )
    .await?;
    Ok(StreamedMomentMedia {
        temp,
        byte_length,
        media_type,
    })
}

/// Streams `GET /v1/accounts/{a}/moments/{id}/media/{index}/content` directly
/// to a private temporary file in `parent`, verifying content length and SHA-256
/// ETag without buffering the payload in memory.
pub(crate) async fn fetch_moment_media_to_tempfile(
    r: &Remote,
    id: &str,
    index: u32,
    thumb: bool,
    parent: &Path,
) -> Result<StreamedMomentMedia> {
    let variant = if thumb { "thumb" } else { "full" };
    let path = query(
        r.path(&format!("moments/{}/media/{index}/content", encode(id)))?,
        &[("variant", Some(variant.to_owned()))],
    );
    fetch_media_content_to_tempfile(r, &path, parent).await
}

/// Streams a Moments media response directly into a private temporary file in `parent`.
/// Verifies SHA-256 when `etag` is a 64-hex digest; streamed Channels and large cached
/// videos use opaque ETags (and may omit `Content-Length`), so those still enforce
/// `0 < size <= limit` and exact `Content-Length` match when provided.
async fn stream_moment_media_to_tempfile(
    parent: &Path,
    response: reqwest::Response,
    limit: u64,
    expected_bytes: Option<u64>,
    etag: Option<&str>,
) -> Result<(tempfile::NamedTempFile, u64)> {
    use futures_util::StreamExt;
    use sha2::{Digest, Sha256};
    use std::io::Write;
    let expected = match expected_bytes {
        Some(n) if n > 0 && n <= limit => Some(n),
        Some(_) => bail!("invalid media size"),
        None => None,
    };
    let expected_sha256 =
        etag.filter(|hash| hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()));
    let mut temp = wechat_platform::private_tempfile_in(parent, ".wx-media-output-")?;
    let mut stream = response.bytes_stream();
    let mut hash = expected_sha256.map(|_| Sha256::new());
    let mut size = 0u64;
    let max_bytes = expected.unwrap_or(limit);
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        size = size
            .checked_add(chunk.len() as u64)
            .context("media size overflow")?;
        if size > max_bytes {
            bail!("media integrity check failed");
        }
        if let Some(hasher) = hash.as_mut() {
            hasher.update(&chunk);
        }
        temp.write_all(&chunk)?;
    }
    if size == 0 || expected.is_some_and(|n| size != n) {
        bail!("media integrity check failed");
    }
    if let (Some(expected_hex), Some(hasher)) = (expected_sha256, hash) {
        if !format!("{:x}", hasher.finalize()).eq_ignore_ascii_case(expected_hex) {
            bail!("media integrity check failed");
        }
    }
    temp.as_file().sync_all()?;
    Ok((temp, size))
}

pub(super) async fn run(
    r: &Remote,
    settings: &settings::File,
    command: MomentsCommand,
) -> Result<Value> {
    match command {
        MomentsCommand::Post(args) => post(r, settings, *args).await,
        MomentsCommand::Delete { id } => {
            r.request(
                reqwest::Method::DELETE,
                &r.path(&format!("moments/{}", encode(&id)))?,
                None,
                None,
            )
            .await
        }
        MomentsCommand::List {
            author,
            pinned,
            search,
            before,
            limit,
            refresh,
        } => {
            r.get(&query(
                r.path("moments")?,
                &[
                    ("author", author),
                    ("pinned", pinned.then(|| "true".to_owned())),
                    ("search", search),
                    ("before", before),
                    ("limit", limit.map(|n| n.to_string())),
                    ("refresh", refresh.then(|| "true".to_owned())),
                ],
            ))
            .await
        }
        MomentsCommand::Get { id, refresh } => {
            r.get(&query(
                r.path(&format!("moments/{}", encode(&id)))?,
                &[("refresh", refresh.then(|| "true".to_owned()))],
            ))
            .await
        }
        MomentsCommand::Article { id } => {
            if id.is_empty() || id.len() > 8192 {
                bail!("invalid moment ID");
            }
            let article =
                article_cli::fetch_path(r, &format!("moments/{}/article", encode(&id))).await?;
            Ok(serde_json::to_value(article)?)
        }
        MomentsCommand::Media {
            id,
            index,
            thumb,
            output,
        } => save_media(r, &id, index, thumb, output).await,
        MomentsCommand::Download(args) => download::run_download(r, *args).await,
        MomentsCommand::Status => status(r).await,
        MomentsCommand::Read { up_to } => read_feed(r, up_to).await,
        MomentsCommand::Notices {
            command,
            unread,
            before,
            limit,
        } => notices(r, command, unread, before, limit).await,
        MomentsCommand::Like { id } => {
            let path = r.path(&format!("moments/{}/like", encode(&id)))?;
            r.request(reqwest::Method::PUT, &path, None, None).await
        }
        MomentsCommand::Unlike { id } => {
            let path = r.path(&format!("moments/{}/like", encode(&id)))?;
            r.request(reqwest::Method::DELETE, &path, None, None).await
        }
        MomentsCommand::Pin { id } => set_pinned(r, &id, true).await,
        MomentsCommand::Unpin { id } => set_pinned(r, &id, false).await,
        MomentsCommand::Comment {
            id,
            text,
            reply_to,
            options,
        } => comment(r, &id, text, reply_to, options).await,
        MomentsCommand::Uncomment { id, comment } => {
            let path = r.path(&format!(
                "moments/{}/comments/{}",
                encode(&id),
                encode(&comment)
            ))?;
            r.request(reqwest::Method::DELETE, &path, None, None).await
        }
    }
}

async fn set_pinned(r: &Remote, id: &str, pinned: bool) -> Result<Value> {
    let path = r.path(&format!("moments/{}", encode(id)))?;
    let body = json!({"pinned": pinned});
    r.request(reqwest::Method::PATCH, &path, Some(body), None)
        .await
}

pub(crate) async fn save_media(
    r: &Remote,
    id: &str,
    index: u32,
    thumb: bool,
    output: PathBuf,
) -> Result<Value> {
    downloads_cli::check_output_noclobber(&output)?;
    let parent = downloads_cli::parent_dir(&output);
    let streamed = fetch_moment_media_to_tempfile(r, id, index, thumb, parent).await?;
    downloads_cli::persist_tempfile_noclobber(streamed.temp, &output, parent)?;
    Ok(json!({
        "output": output,
        "byteLength": streamed.byte_length,
        "mediaType": streamed.media_type,
    }))
}

pub(crate) async fn status(r: &Remote) -> Result<Value> {
    let raw = r.get(&r.path("moments/status")?).await?;
    let status: wechat_core::MomentsStatus =
        serde_json::from_value(raw).context("invalid moments status response")?;
    Ok(serde_json::to_value(status)?)
}

pub(crate) async fn read_feed(r: &Remote, up_to: Option<u32>) -> Result<Value> {
    if up_to.is_some_and(|cutoff| cutoff == 0 || cutoff > wechat_core::MAX_MOMENT_FEED_READ_UP_TO) {
        return Err(outcome::failure(
            2,
            "invalid_configuration_or_input",
            "--up-to must be a Unix timestamp in seconds between 1 and 2147483646",
        ));
    }
    let body = up_to.map(|value| json!({"upTo": value}));
    let raw = r
        .request(reqwest::Method::POST, &r.path("moments/read")?, body, None)
        .await?;
    let read: wechat_core::MomentFeedRead =
        serde_json::from_value(raw).context("invalid moments feed read response")?;
    Ok(serde_json::to_value(read)?)
}

pub(crate) async fn notices(
    r: &Remote,
    command: Option<MomentNoticesCommand>,
    unread: bool,
    before: Option<String>,
    limit: Option<u32>,
) -> Result<Value> {
    match command {
        Some(MomentNoticesCommand::Read) => {
            if unread || before.is_some() || limit.is_some() {
                return Err(outcome::failure(
                    2,
                    "invalid_configuration_or_input",
                    "list options (--unread, --before, --limit) cannot be used with `wx moments notices read`",
                ));
            }
            let raw = r
                .request(
                    reqwest::Method::POST,
                    &r.path("moment-notices/read")?,
                    None,
                    None,
                )
                .await?;
            let read: wechat_core::MomentNoticesRead =
                serde_json::from_value(raw).context("invalid moment notices read response")?;
            Ok(serde_json::to_value(read)?)
        }
        None => {
            r.get(&query(
                r.path("moment-notices")?,
                &[
                    ("unread", unread.then(|| "true".to_owned())),
                    ("before", before),
                    ("limit", limit.map(|n| n.to_string())),
                ],
            ))
            .await
        }
    }
}

async fn comment(
    r: &Remote,
    id: &str,
    text: String,
    reply_to: Option<String>,
    options: MutationOptions,
) -> Result<Value> {
    let key = options
        .idempotency_key
        .clone()
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let path = r.path(&format!("moments/{}/comments", encode(id)))?;
    let body = json!({"text": text, "replyTo": reply_to});
    // A retry must reuse this key, or the comment may be posted twice.
    eprintln!("Idempotency key: {key}");
    let retry = || {
        format!(
            "comment outcome unavailable; retry only with --idempotency-key {key} and the same text"
        )
    };
    let op = match r
        .request(reqwest::Method::POST, &path, Some(body), Some(&key))
        .await
    {
        Ok(op) => op,
        // The daemon refused the request, so no comment job exists.
        Err(error) if refused_before_job(&error) => return Err(error),
        Err(error) => return Err(error.context(retry())),
    };
    let wait = if options.detach { 0 } else { options.wait };
    let mut op = wait_operation(r, op, wait).await.with_context(retry)?;
    op["idempotencyKey"] = key.into();
    Ok(op)
}

/// Whether the daemon answered a comment request with a refusal: a request,
/// sign-in or account error, given before any comment job exists. Any other
/// failure (no answer, or a server error) leaves the outcome unknown.
fn refused_before_job(error: &anyhow::Error) -> bool {
    matches!(crate::outcome::describe(error).exit, 4 | 5 | 9)
}

/// Publish a post with a receipt beside the client config, as other sends
/// do: a retry with the same key and body returns the same job.
async fn post(r: &Remote, settings: &settings::File, args: PostArgs) -> Result<Value> {
    if args.wait > 900 {
        bail!("wait must be at most 900 seconds");
    }
    let files = args.files();
    if files.is_empty() && !args.share.sharing() && args.text.as_deref().is_none_or(str::is_empty) {
        bail!("give --text, --image, --video, --link, --article or --card");
    }
    if files.len() > 9 {
        bail!("a post holds at most 9 photos");
    }
    let mut contents = Vec::new();
    for file in &files {
        let length = std::fs::metadata(file)?.len();
        if length == 0 || length > MAX_UPLOAD_MEDIA_BYTES as u64 {
            bail!("{} is empty or too large", file.display());
        }
        contents.push(std::fs::read(file)?);
    }
    // The receipt names the files by digest: a retry uploads nothing again
    // and sends the same request.
    let digests: Vec<String> = contents
        .iter()
        .map(|bytes| format!("{:x}", Sha256::digest(bytes)))
        .collect();
    let hash = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&args.body(&digests)?)?)
    );
    let key = args
        .idempotency_key
        .clone()
        .unwrap_or_else(|| format!("moment-{}", uuid::Uuid::new_v4()));
    let (path, saved) = client_actions::receipt(
        settings,
        r,
        "moments",
        wechat_store::MOMENT_POST_KIND,
        &hash,
        &key,
        None,
    )?;
    let mut saved: PostReceipt =
        serde_json::from_value(saved).context("invalid Moments post receipt")?;
    eprintln!("Moments post receipt: {}", path.display());
    let job = if let Some(id) = saved.operation_id.clone() {
        r.get(&r.path(&format!("account-operations/{}", encode(&id)))?)
            .await?
    } else {
        let sources = match saved.source_ids.clone() {
            Some(ids) => ids,
            None => {
                let mut ids = Vec::new();
                for (file, bytes) in files.iter().zip(contents) {
                    let name = file
                        .file_name()
                        .and_then(|n| n.to_str())
                        .context("invalid file name")?;
                    let source: wechat_store::OwnedMediaSource =
                        serde_json::from_value(r.upload(bytes, name).await?)
                            .context("upload identity missing")?;
                    ids.push(source.id);
                }
                saved.source_ids = Some(ids.clone());
                saved.write(&path)?;
                ids
            }
        };
        let body = args.body(&sources)?;
        saved.set_state(ReceiptState::Submitting);
        saved.write(&path)?;
        let job = r
            .request(
                reqwest::Method::POST,
                &r.path("moments")?,
                Some(body),
                Some(&key),
            )
            .await
            .with_context(|| {
                format!(
                    "post response unavailable; retry with the same post and --idempotency-key {key} (receipt {})",
                    path.display()
                )
            })?;
        saved.operation_id = Some(check_job(r, &job, None)?.id);
        saved.set_state(ReceiptState::AcceptedByDaemon);
        saved.write(&path)?;
        job
    };
    let id = saved
        .operation_id
        .clone()
        .context("invalid Moments post receipt")?;
    let wait = if args.detach { 0 } else { args.wait };
    let mut result = wait_operation_checked(r, job, wait, |value| {
        check_job(r, value, Some(&id)).map(|_| ())
    })
    .await?;
    result["receiptPath"] = json!(path);
    Ok(result)
}

/// The daemon returned this account's post job, the one expected.
fn check_job(r: &Remote, job: &Value, expected: Option<&str>) -> Result<MomentPostJob> {
    let job: MomentPostJob = serde_json::from_value(job.clone())
        .context("daemon returned an unexpected Moments post job")?;
    if job.account_id != r.account()?
        || job.kind != wechat_store::MOMENT_POST_KIND
        || job.id.is_empty()
        || expected.is_some_and(|id| job.id != id)
    {
        bail!("daemon returned an unexpected Moments post job");
    }
    Ok(job)
}

/// The Moments post receipt beside the client config, as `client_actions`
/// keeps receipts: the uploads' IDs once uploaded, the job's ID once the
/// daemon accepted it, and the other fields kept as they are.
#[derive(serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct PostReceipt {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    operation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_ids: Option<Vec<String>>,
    #[serde(flatten)]
    rest: serde_json::Map<String, Value>,
}

impl PostReceipt {
    fn set_state(&mut self, state: ReceiptState) {
        self.rest
            .insert("state".into(), Value::String(state.name().into()));
    }

    fn write(&self, path: &std::path::Path) -> Result<()> {
        client_actions::write_replace(path, &serde_json::to_value(self)?)
    }
}

/// Where a receipt's request stands, as the other send receipts name it.
#[derive(Clone, Copy)]
enum ReceiptState {
    Submitting,
    AcceptedByDaemon,
}

impl ReceiptState {
    fn name(self) -> &'static str {
        match self {
            Self::Submitting => "submitting",
            Self::AcceptedByDaemon => "accepted_by_daemon",
        }
    }
}

#[cfg(test)]
#[path = "moments_pins_cli_tests.rs"]
mod pins_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn post_args(args: &[&str]) -> PostArgs {
        let mut argv = vec!["wx", "moments", "post"];
        argv.extend(args);
        match Cli::try_parse_from(argv).unwrap().command {
            Command::Moments {
                command: MomentsCommand::Post(args),
            } => *args,
            _ => panic!("moments post expected"),
        }
    }

    #[test]
    fn post_flags_build_the_request_body() {
        let body = post_args(&["--text", "hi", "--only-me"]).body(&[]).unwrap();
        assert_eq!(body["visibility"], json!({"kind": "only_me"}));
        assert_eq!(body["content"], json!({"kind": "text", "text": "hi"}));
        let body = post_args(&[
            "--text",
            "hi",
            "--visible-to",
            "wxid_a",
            "--visible-to-label",
            "3",
            "--mention",
            "wxid_m",
        ])
        .body(&[])
        .unwrap();
        assert_eq!(
            body["visibility"],
            json!({"kind": "visible_to", "users": ["wxid_a"], "labelIds": [3]})
        );
        assert_eq!(body["mentions"], json!(["wxid_m"]));
        let body = post_args(&["--text", "hi", "--hidden-from-label", "7"])
            .body(&[])
            .unwrap();
        assert_eq!(
            body["visibility"],
            json!({"kind": "hidden_from", "users": [], "labelIds": [7]})
        );
        assert_eq!(
            post_args(&["--text", "hi"]).body(&[]).unwrap()["visibility"]["kind"],
            "everyone"
        );
        let photos = post_args(&["--image", "a.jpg", "--image", "b.png"]);
        assert_eq!(photos.files().len(), 2);
        assert_eq!(
            photos.body(&["s1".into(), "s2".into()]).unwrap()["content"],
            json!({"kind": "images", "text": "", "sources": ["s1", "s2"]})
        );
        let video = post_args(&["--video", "clip.mp4", "--text", "clip"]);
        assert_eq!(
            video.body(&["s".into()]).unwrap()["content"],
            json!({"kind": "video", "text": "clip", "source": "s"})
        );
        let link = post_args(&[
            "--link",
            "https://example.com/a",
            "--title",
            "A page",
            "--cover",
            "cover.png",
        ]);
        assert_eq!(link.files(), [PathBuf::from("cover.png")]);
        assert_eq!(
            link.body(&["c".into()]).unwrap()["content"],
            json!({"kind": "link", "text": "", "url": "https://example.com/a",
                   "title": "A page", "cover": {"source": "c"}})
        );
        let article = post_args(&[
            "--article",
            "https://mp.weixin.qq.com/s/x",
            "--title",
            "Photos",
            "--account",
            "gh_x",
            "--account-name",
            "X",
            "--brand-type",
            "6",
            "--cover",
            "https://example.com/c.jpg",
            "--photo-count",
            "5",
            "--photo-cover",
            "set.jpg",
            "--text",
            "look",
        ]);
        assert_eq!(article.files(), [PathBuf::from("set.jpg")]);
        assert_eq!(
            article.body(&["s".into()]).unwrap()["content"],
            json!({"kind": "article", "text": "look", "url": "https://mp.weixin.qq.com/s/x",
                   "title": "Photos", "account": "gh_x", "accountName": "X", "brandType": 6,
                   "cover": {"url": "https://example.com/c.jpg"},
                   "photoSet": {"count": 5, "cover": {"source": "s"}}})
        );
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(
            file.path(),
            br#"{"kind": "channels_live", "liveId": "1", "username": "u@finder",
                 "objectId": "2", "nonceId": "n"}"#,
        )
        .unwrap();
        let path = file.path().to_str().unwrap();
        let card = post_args(&["--card", path, "--text", "live"])
            .body(&[])
            .unwrap();
        assert_eq!(card["content"]["kind"], "channels_live");
        assert_eq!(card["content"]["text"], "live");
        assert_eq!(card["content"]["liveId"], "1");
        // A Channels card has no cover: refused before anything is uploaded.
        assert!(post_args(&["--card", path, "--cover", "c.png"])
            .body(&[])
            .is_err());
        std::fs::write(file.path(), br#"{"kind": "text", "text": "x"}"#).unwrap();
        assert!(post_args(&["--card", path]).body(&[]).is_err());
        assert!(post_args(&["--link", "https://e.com/"]).body(&[]).is_err());
        // Only me takes no list or mention, the two lists exclude each other,
        // and photos exclude a video.
        for argv in [
            vec![
                "wx",
                "moments",
                "post",
                "--text",
                "x",
                "--only-me",
                "--mention",
                "wxid_m",
            ],
            vec![
                "wx",
                "moments",
                "post",
                "--text",
                "x",
                "--visible-to",
                "a",
                "--hidden-from",
                "b",
            ],
            vec![
                "wx", "moments", "post", "--image", "a.jpg", "--video", "b.mp4",
            ],
            vec![
                "wx",
                "moments",
                "post",
                "--link",
                "https://e.com/",
                "--image",
                "a.jpg",
            ],
            vec!["wx", "moments", "post", "--account", "gh_x"],
            // A cover or title needs something shared to belong to.
            vec!["wx", "moments", "post", "--text", "x", "--cover", "c.png"],
            vec!["wx", "moments", "post", "--text", "x", "--title", "T"],
            vec!["wx", "moments", "post", "--card", "c.json", "--title", "T"],
        ] {
            assert!(Cli::try_parse_from(argv).is_err());
        }
    }
}
