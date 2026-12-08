//! `wx moments`: list the feed or one person's album, read one post, save a
//! post's photo or video, and publish links, articles, Channels, music, or
//! other content cards.
use super::*;
use clap::{Args, ValueEnum};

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
    /// Publish a Moments post (links, articles, Channels, music, and more).
    Post {
        /// Kind of Moments post to publish.
        #[command(subcommand)]
        command: Box<MomentsPostCommand>,
    },
}

/// Visibility of a published Moments post.
#[derive(Clone, Copy, ValueEnum)]
pub enum PostVisibilityArg {
    /// Visible to all friends.
    Public,
    /// Visible only to the author.
    Private,
    /// Visible only to the listed users and tags.
    Include,
    /// Hidden from the listed users and tags.
    Exclude,
}

/// Common options shared by `wx moments post` subcommands.
#[derive(Args)]
pub struct MomentPostCommonArgs {
    /// Post caption text.
    #[arg(long)]
    caption: Option<String>,
    /// Post visibility.
    #[arg(long, value_enum, default_value_t = PostVisibilityArg::Public)]
    visibility: PostVisibilityArg,
    /// Friend WeChat IDs to allow (with --visibility include) or block (with --visibility exclude).
    #[arg(long = "user")]
    users: Vec<String>,
    /// Contact tag IDs to allow (with --visibility include) or block (with --visibility exclude).
    #[arg(long = "tag-id")]
    tag_ids: Vec<u32>,
    /// Friend WeChat IDs to mention.
    #[arg(long = "mention")]
    mentions: Vec<String>,
    /// Location city name.
    #[arg(long)]
    city: Option<String>,
    /// Location place name.
    #[arg(long)]
    poi_name: Option<String>,
    /// Location street address.
    #[arg(long)]
    poi_address: Option<String>,
    /// Location latitude.
    #[arg(long)]
    latitude: Option<f64>,
    /// Location longitude.
    #[arg(long)]
    longitude: Option<f64>,
    /// Client deduplication ID; generated automatically when omitted.
    #[arg(long)]
    client_id: Option<String>,
}

/// Subcommands for `wx moments post`.
#[derive(Subcommand)]
pub enum MomentsPostCommand {
    /// Publish a shared web page link.
    Link {
        /// Link URL (http or https).
        #[arg(long)]
        url: String,
        /// Link title.
        #[arg(long)]
        title: String,
        /// Optional description.
        #[arg(long)]
        description: Option<String>,
        /// Optional thumbnail URL.
        #[arg(long)]
        thumb_url: Option<String>,
        /// Optional source display name.
        #[arg(long)]
        source_name: Option<String>,
        #[command(flatten)]
        common: MomentPostCommonArgs,
    },
    /// Publish a shared Official Account article.
    Article {
        /// Article URL (http or https).
        #[arg(long)]
        url: String,
        /// Article title.
        #[arg(long)]
        title: String,
        /// Optional article digest.
        #[arg(long)]
        digest: Option<String>,
        /// Optional cover image URL.
        #[arg(long)]
        cover_url: Option<String>,
        /// Optional Official Account username.
        #[arg(long)]
        source_username: Option<String>,
        /// Optional Official Account display name.
        #[arg(long)]
        source_name: Option<String>,
        #[command(flatten)]
        common: MomentPostCommonArgs,
    },
    /// Publish a Channels (视频号) video card.
    ChannelsVideo {
        /// Channels object ID.
        #[arg(long)]
        object_id: String,
        /// Channels object nonce ID.
        #[arg(long)]
        object_nonce_id: String,
        /// Channels author nickname.
        #[arg(long)]
        nickname: Option<String>,
        /// Channels author username.
        #[arg(long)]
        username: Option<String>,
        /// Channels author avatar URL.
        #[arg(long)]
        avatar: Option<String>,
        /// Channels post description.
        #[arg(long)]
        desc: Option<String>,
        /// Cover image URL.
        #[arg(long)]
        cover_url: Option<String>,
        /// Media URL.
        #[arg(long)]
        media_url: Option<String>,
        #[command(flatten)]
        common: MomentPostCommonArgs,
    },
    /// Publish a Channels (视频号) live stream card.
    ChannelsLive {
        /// Channels live ID.
        #[arg(long)]
        live_id: String,
        /// Channels object ID.
        #[arg(long)]
        object_id: String,
        /// Channels object nonce ID.
        #[arg(long)]
        nonce_id: String,
        /// Channels host username.
        #[arg(long)]
        finder_username: String,
        /// Host nickname.
        #[arg(long)]
        nickname: Option<String>,
        /// Live description.
        #[arg(long)]
        desc: Option<String>,
        /// Cover image URL.
        #[arg(long)]
        cover_url: Option<String>,
        /// Emit finderLiveInvite instead of finderLive.
        #[arg(long)]
        invite: bool,
        #[command(flatten)]
        common: MomentPostCommonArgs,
    },
    /// Publish a classic music card.
    Music {
        /// Song title.
        #[arg(long)]
        title: String,
        /// Singer name.
        #[arg(long)]
        singer: Option<String>,
        /// Web page URL.
        #[arg(long)]
        web_url: Option<String>,
        /// Audio stream URL.
        #[arg(long)]
        data_url: Option<String>,
        /// Low-bandwidth audio stream URL.
        #[arg(long)]
        low_band_url: Option<String>,
        /// Cover image URL.
        #[arg(long)]
        cover_url: Option<String>,
        /// Source app ID.
        #[arg(long)]
        app_id: Option<String>,
        #[command(flatten)]
        common: MomentPostCommonArgs,
    },
    /// Publish a music share card (`musicShareItem`).
    MusicShare {
        /// Song title.
        #[arg(long)]
        title: String,
        /// Singer name.
        #[arg(long)]
        singer: Option<String>,
        /// Album name.
        #[arg(long)]
        album: Option<String>,
        /// Web page URL.
        #[arg(long)]
        web_url: Option<String>,
        /// Audio stream URL.
        #[arg(long)]
        data_url: Option<String>,
        /// Cover image URL.
        #[arg(long)]
        cover_url: Option<String>,
        /// Music ID (`mid`).
        #[arg(long)]
        mid: Option<String>,
        /// MV Channels object ID.
        #[arg(long)]
        mv_object_id: Option<String>,
        /// MV Channels nonce ID.
        #[arg(long)]
        mv_nonce_id: Option<String>,
        /// Song duration.
        #[arg(long)]
        duration: Option<u32>,
        /// App ID for source display.
        #[arg(long)]
        app_id: Option<String>,
        #[command(flatten)]
        common: MomentPostCommonArgs,
    },
    /// Publish a Ting audio card (`tingListenItem`).
    TingListen {
        /// Listen ID.
        #[arg(long)]
        listen_id: String,
        /// Serialized `listenItem` payload.
        #[arg(long)]
        listen_item: Option<String>,
        /// Ting item type.
        #[arg(long)]
        item_type: Option<u32>,
        /// Optional display title.
        #[arg(long)]
        title: Option<String>,
        /// Optional web URL.
        #[arg(long)]
        url: Option<String>,
        #[command(flatten)]
        common: MomentPostCommonArgs,
    },
    /// Publish a Ting category/playlist card (`tingCategoryItem`).
    TingCategory {
        /// Category ID.
        #[arg(long)]
        category_id: String,
        /// Serialized `categoryItem` payload.
        #[arg(long)]
        category_item: Option<String>,
        /// Ting category type.
        #[arg(long)]
        item_type: Option<u32>,
        /// Optional display title.
        #[arg(long)]
        title: Option<String>,
        /// Optional web URL.
        #[arg(long)]
        url: Option<String>,
        #[command(flatten)]
        common: MomentPostCommonArgs,
    },
    /// Publish any Moments post JSON payload from a file.
    Raw {
        /// Path to a JSON file matching POST /moments request schema.
        #[arg(short, long)]
        file: PathBuf,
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
        MomentsCommand::Post { command } => {
            let body = build_post_body(*command)?;
            r.post(&r.path("moments")?, body).await
        }
    }
}

fn build_post_content(command: MomentsPostCommand) -> (MomentPostCommonArgs, Value) {
    match command {
        MomentsPostCommand::Link {
            url,
            title,
            description,
            thumb_url,
            source_name,
            common,
        } => (
            common,
            json!({
                "kind": "link",
                "title": title,
                "description": description,
                "url": url,
                "thumbUrl": thumb_url,
                "sourceName": source_name,
            }),
        ),
        MomentsPostCommand::Article {
            url,
            title,
            digest,
            cover_url,
            source_username,
            source_name,
            common,
        } => (
            common,
            json!({
                "kind": "article",
                "title": title,
                "digest": digest,
                "url": url,
                "coverUrl": cover_url,
                "sourceUsername": source_username,
                "sourceName": source_name,
            }),
        ),
        MomentsPostCommand::ChannelsVideo {
            object_id,
            object_nonce_id,
            nickname,
            username,
            avatar,
            desc,
            cover_url,
            media_url,
            common,
        } => (
            common,
            json!({
                "kind": "channels_video",
                "objectId": object_id,
                "objectNonceId": object_nonce_id,
                "nickname": nickname,
                "username": username,
                "avatar": avatar,
                "desc": desc,
                "coverUrl": cover_url,
                "mediaUrl": media_url,
            }),
        ),
        MomentsPostCommand::ChannelsLive {
            live_id,
            object_id,
            nonce_id,
            finder_username,
            nickname,
            desc,
            cover_url,
            invite,
            common,
        } => (
            common,
            json!({
                "kind": "channels_live",
                "liveId": live_id,
                "objectId": object_id,
                "nonceId": nonce_id,
                "finderUsername": finder_username,
                "nickname": nickname,
                "desc": desc,
                "coverUrl": cover_url,
                "asInvite": invite,
            }),
        ),
        other => build_post_audio_content(other),
    }
}

fn build_post_audio_content(command: MomentsPostCommand) -> (MomentPostCommonArgs, Value) {
    match command {
        MomentsPostCommand::Music {
            title,
            singer,
            web_url,
            data_url,
            low_band_url,
            cover_url,
            app_id,
            common,
        } => (
            common,
            json!({
                "kind": "music",
                "title": title,
                "singer": singer,
                "webUrl": web_url,
                "dataUrl": data_url,
                "lowBandUrl": low_band_url,
                "coverUrl": cover_url,
                "appId": app_id,
            }),
        ),
        MomentsPostCommand::MusicShare {
            title,
            singer,
            album,
            web_url,
            data_url,
            cover_url,
            mid,
            mv_object_id,
            mv_nonce_id,
            duration,
            app_id,
            common,
        } => (
            common,
            json!({
                "kind": "music_share",
                "title": title,
                "singer": singer,
                "album": album,
                "webUrl": web_url,
                "dataUrl": data_url,
                "coverUrl": cover_url,
                "mid": mid,
                "mvObjectId": mv_object_id,
                "mvNonceId": mv_nonce_id,
                "duration": duration,
                "appId": app_id,
            }),
        ),
        MomentsPostCommand::TingListen {
            listen_id,
            listen_item,
            item_type,
            title,
            url,
            common,
        } => (
            common,
            json!({
                "kind": "ting_listen",
                "listenId": listen_id,
                "listenItem": listen_item,
                "itemType": item_type,
                "title": title,
                "url": url,
            }),
        ),
        MomentsPostCommand::TingCategory {
            category_id,
            category_item,
            item_type,
            title,
            url,
            common,
        } => (
            common,
            json!({
                "kind": "ting_category",
                "categoryId": category_id,
                "categoryItem": category_item,
                "itemType": item_type,
                "title": title,
                "url": url,
            }),
        ),
        _ => unreachable!(),
    }
}

fn build_post_body(command: MomentsPostCommand) -> Result<Value> {
    if let MomentsPostCommand::Raw { file } = command {
        let meta = std::fs::metadata(&file)?;
        if meta.len() > 2 * 1024 * 1024 {
            anyhow::bail!("Moments post JSON file exceeds 2 MiB limit");
        }
        let text = std::fs::read_to_string(&file)?;
        return Ok(serde_json::from_str(&text)?);
    }

    let (common, content) = build_post_content(command);
    let visibility = match common.visibility {
        PostVisibilityArg::Public => json!({"kind": "public"}),
        PostVisibilityArg::Private => json!({"kind": "private"}),
        PostVisibilityArg::Include => {
            json!({"kind": "include", "users": common.users, "tagIds": common.tag_ids})
        }
        PostVisibilityArg::Exclude => {
            json!({"kind": "exclude", "users": common.users, "tagIds": common.tag_ids})
        }
    };
    let location = if common.city.is_some()
        || common.poi_name.is_some()
        || common.poi_address.is_some()
        || common.latitude.is_some()
        || common.longitude.is_some()
    {
        Some(json!({
            "city": common.city,
            "name": common.poi_name,
            "address": common.poi_address,
            "latitude": common.latitude,
            "longitude": common.longitude,
        }))
    } else {
        None
    };

    Ok(json!({
        "caption": common.caption,
        "content": content,
        "location": location,
        "visibility": visibility,
        "mentions": (!common.mentions.is_empty()).then_some(common.mentions),
        "clientId": common.client_id,
    }))
}
