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
    }
}
