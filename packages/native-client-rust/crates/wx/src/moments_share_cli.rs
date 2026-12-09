//! `wx moments post` flags for shared posts: a link, an Official Account
//! article, or any shared kind from a JSON file, with an optional cover.
use super::*;

/// What to share instead of text, photos or a video.
#[derive(clap::Args, Default)]
pub struct ShareArgs {
    /// Share this web page as a link card (with --title and optionally --cover).
    #[arg(
        long,
        value_name = "URL",
        groups = ["shared", "titled"],
        conflicts_with_all = ["image", "video", "article", "card"]
    )]
    link: Option<String>,
    /// Share this Official Account article (with --title, and --account and --account-name when known).
    #[arg(
        long,
        value_name = "URL",
        groups = ["shared", "titled"],
        conflicts_with_all = ["image", "video", "card"]
    )]
    article: Option<String>,
    /// The title of the --link or --article card.
    #[arg(long, value_name = "TITLE", requires = "titled")]
    title: Option<String>,
    /// The article's Official Account WeChat ID (gh_…).
    #[arg(long, value_name = "ID", requires = "article")]
    account: Option<String>,
    /// The article's Official Account name.
    #[arg(long, value_name = "NAME", requires = "article")]
    account_name: Option<String>,
    /// The account's brand type as the article view reports it; 6 is a public photo account.
    #[arg(long, value_name = "TYPE", requires = "article")]
    brand_type: Option<u32>,
    /// For a photo-set article, how many photos it has (with --photo-cover).
    #[arg(long, value_name = "N", requires_all = ["article", "photo_cover"])]
    photo_count: Option<u32>,
    /// For a photo-set article, the photo set's cover: an image file or an https:// address.
    #[arg(long, value_name = "FILE|URL", requires = "photo_count")]
    photo_cover: Option<String>,
    /// Share the post this JSON file describes: an HTTP API `content` object of kind link, article, channels_video, channels_live, lite_app or note. --text replaces its text, and --cover its cover (not for Channels posts and live streams, which have none).
    #[arg(long, value_name = "FILE", group = "shared", conflicts_with_all = ["image", "video"])]
    card: Option<PathBuf>,
    /// The cover of the --link, --article or --card post: an image file (JPEG, PNG or BMP) or an https:// address the daemon downloads.
    #[arg(long, value_name = "FILE|URL", requires = "shared")]
    cover: Option<String>,
}

fn is_address(value: &str) -> bool {
    value.starts_with("https://") || value.starts_with("http://")
}

/// A cover as the request names it: its address, or the next upload's ID.
fn cover(value: &str, sources: &mut std::slice::Iter<'_, String>) -> Value {
    if is_address(value) {
        json!({"url": value})
    } else {
        json!({"source": sources.next()})
    }
}

impl ShareArgs {
    /// True when the post shares something.
    pub(super) fn sharing(&self) -> bool {
        self.link.is_some() || self.article.is_some() || self.card.is_some()
    }

    /// The cover files to upload, in post order.
    pub(super) fn files(&self) -> Vec<PathBuf> {
        [&self.cover, &self.photo_cover]
            .into_iter()
            .flatten()
            .filter(|value| !is_address(value))
            .map(PathBuf::from)
            .collect()
    }

    /// The shared post's `content`, with `sources` the cover uploads' IDs
    /// (or their digests) in post order; `None` when nothing is shared.
    pub(super) fn content(&self, text: &str, sources: &[String]) -> Result<Option<Value>> {
        let mut sources = sources.iter();
        let mut content = if let Some(url) = &self.link {
            json!({"kind": "link", "text": text, "url": url, "title": self.title()?})
        } else if let Some(url) = &self.article {
            let mut article = json!({
                "kind": "article",
                "text": text,
                "url": url,
                "title": self.title()?,
            });
            if let Some(account) = &self.account {
                article["account"] = json!(account);
            }
            if let Some(name) = &self.account_name {
                article["accountName"] = json!(name);
            }
            if let Some(brand) = self.brand_type {
                article["brandType"] = json!(brand);
            }
            article
        } else if let Some(file) = &self.card {
            let card: wechat_core::MomentContent = serde_json::from_slice(&std::fs::read(file)?)
                .with_context(|| format!("{} is not a Moments content object", file.display()))?;
            if matches!(
                card,
                wechat_core::MomentContent::Text { .. }
                    | wechat_core::MomentContent::Images { .. }
                    | wechat_core::MomentContent::Video { .. }
            ) {
                bail!("--card takes a shared kind; use --text, --image or --video otherwise");
            }
            if self.cover.is_some()
                && matches!(
                    card,
                    wechat_core::MomentContent::ChannelsVideo { .. }
                        | wechat_core::MomentContent::ChannelsLive { .. }
                )
            {
                bail!("a Channels post or live stream has no cover; leave out --cover");
            }
            let mut card = serde_json::to_value(card)?;
            if !text.is_empty() {
                card["text"] = json!(text);
            }
            card
        } else {
            return Ok(None);
        };
        if let Some(value) = &self.cover {
            content["cover"] = cover(value, &mut sources);
        }
        if let (Some(count), Some(value)) = (self.photo_count, &self.photo_cover) {
            content["photoSet"] = json!({"count": count, "cover": cover(value, &mut sources)});
        }
        Ok(Some(content))
    }

    fn title(&self) -> Result<&str> {
        self.title
            .as_deref()
            .context("--link and --article need --title")
    }
}
