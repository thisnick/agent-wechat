//! `wx moments`: list the feed or one person's album, read one post, save a
//! post's photo or video, list notices, and like, unlike, comment on and
//! delete a comment of a post.
use super::*;

#[derive(Subcommand)]
pub enum MomentsCommand {
    /// List the Moments feed, or one person's album, newest first.
    List {
        /// List this WeChat ID's album (your own included) instead of the feed.
        #[arg(long)]
        author: Option<String>,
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
    /// List the likes, comments, replies and mentions on your posts and
    /// comments that the Moments sync stored, newest first.
    Notices {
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
}

/// Largest Moments file saved: the daemon's video limit.
const MAX_MEDIA_BYTES: usize = 512 * 1024 * 1024;

pub(super) async fn run(r: &Remote, command: MomentsCommand) -> Result<Value> {
    match command {
        MomentsCommand::List {
            author,
            before,
            limit,
            refresh,
        } => {
            r.get(&query(
                r.path("moments")?,
                &[
                    ("author", author),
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
        MomentsCommand::Media {
            id,
            index,
            thumb,
            output,
        } => {
            let path = query(
                r.path(&format!("moments/{}/media/{index}/content", encode(&id)))?,
                &[("variant", thumb.then(|| "thumb".to_owned()))],
            );
            let response = r
                .response_with_timeout(
                    reqwest::Method::GET,
                    &path,
                    None,
                    None,
                    Duration::from_secs(900),
                )
                .await?;
            let size = response.content_length();
            let digest = response
                .headers()
                .get("etag")
                .and_then(|v| v.to_str().ok())
                .map(|v| v.trim_matches('"').to_owned());
            let media_type = response
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_owned();
            private_media_output(&output, response, MAX_MEDIA_BYTES, size, digest.as_deref())
                .await?;
            Ok(json!({"output": output, "byteLength": size, "mediaType": media_type}))
        }
        MomentsCommand::Notices {
            unread,
            before,
            limit,
        } => {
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
        MomentsCommand::Like { id } => {
            let path = r.path(&format!("moments/{}/like", encode(&id)))?;
            r.request(reqwest::Method::PUT, &path, None, None).await
        }
        MomentsCommand::Unlike { id } => {
            let path = r.path(&format!("moments/{}/like", encode(&id)))?;
            r.request(reqwest::Method::DELETE, &path, None, None).await
        }
        MomentsCommand::Comment {
            id,
            text,
            reply_to,
            options,
        } => {
            let key = options
                .idempotency_key
                .clone()
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            let path = r.path(&format!("moments/{}/comments", encode(&id)))?;
            let body = json!({"text": text, "replyTo": reply_to});
            // A retry must reuse this key, or the comment may be posted twice.
            eprintln!("Idempotency key: {key}");
            let retry = || {
                format!("comment outcome unavailable; retry only with --idempotency-key {key} and the same text")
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

/// Whether the daemon answered a comment request with a refusal: a request,
/// sign-in or account error, given before any comment job exists. Any other
/// failure (no answer, or a server error) leaves the outcome unknown.
fn refused_before_job(error: &anyhow::Error) -> bool {
    matches!(crate::outcome::describe(error).exit, 4 | 5 | 9)
}
