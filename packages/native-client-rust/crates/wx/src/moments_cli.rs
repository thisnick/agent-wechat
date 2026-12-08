//! `wx moments`: list the feed or one person's album, read one post and save a
//! post's photo or video.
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
    /// Like one Moments post.
    Like {
        /// Post ID from wx moments list.
        id: String,
    },
    /// Remove your like from one Moments post.
    Unlike {
        /// Post ID from wx moments list.
        id: String,
    },
    /// Post a comment or reply on a Moments post.
    Comment {
        /// Post ID from wx moments list.
        id: String,
        /// Comment text.
        content: String,
        /// Optional comment ID to reply to on the same post.
        #[arg(long)]
        reply_to: Option<i32>,
    },
    /// Delete one of your own comments on a Moments post.
    DeleteComment {
        /// Post ID from wx moments list.
        id: String,
        /// Comment ID to delete.
        comment_id: i32,
    },
    /// Delete one of your own Moments posts.
    Delete {
        /// Post ID from wx moments list.
        id: String,
    },
    /// Sync Moments interaction notifications and post updates.
    Sync {
        /// Base64-encoded Moments sync cursor from a previous sync batch.
        #[arg(long)]
        cursor: Option<String>,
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
        MomentsCommand::Like { id } => {
            r.request(
                reqwest::Method::POST,
                &r.path(&format!("moments/{}/like", encode(&id)))?,
                None,
                None,
            )
            .await
        }
        MomentsCommand::Unlike { id } => {
            r.request(
                reqwest::Method::DELETE,
                &r.path(&format!("moments/{}/like", encode(&id)))?,
                None,
                None,
            )
            .await
        }
        MomentsCommand::Comment {
            id,
            content,
            reply_to,
        } => {
            let body = json!({
                "content": content,
                "replyToCommentId": reply_to,
            });
            r.post(&r.path(&format!("moments/{}/comments", encode(&id)))?, body)
                .await
        }
        MomentsCommand::DeleteComment { id, comment_id } => {
            r.request(
                reqwest::Method::DELETE,
                &r.path(&format!("moments/{}/comments/{comment_id}", encode(&id)))?,
                None,
                None,
            )
            .await
        }
        MomentsCommand::Delete { id } => {
            r.response(
                reqwest::Method::DELETE,
                &r.path(&format!("moments/{}", encode(&id)))?,
                None,
                None,
            )
            .await?;
            Ok(json!({"deleted": true, "id": id}))
        }
        MomentsCommand::Sync { cursor } => {
            let body = json!({ "cursor": cursor });
            r.post(&r.path("moments/sync")?, body).await
        }
    }
}
