//! `wx messages article`, `wx favorites article`, and `wx moments article`, which print
//! the Official Account article a message, favorite, or Moments post links to.
use super::*;
use wechat_core::{ArticleMedia, ArticleMediaKind, ArticleMediaSourceKind, MessageArticle};

#[derive(Args)]
pub(crate) struct MessageArticleArgs {
    /// Message ID from wx messages list (the id field).
    pub(crate) id: String,
    /// Zero-based article index within a multi-article Official Account push (0 is the cover article).
    #[arg(long, default_value_t = 0)]
    pub(crate) item: u32,
}

/// Fetch the article at account-relative `path`.
pub(crate) async fn fetch_path(r: &Remote, path: &str) -> Result<MessageArticle> {
    // The daemon asks WeChat to authorize the page and then fetches it, per redirect.
    let response = r
        .response_with_timeout(
            reqwest::Method::GET,
            &r.path(path)?,
            None,
            None,
            Duration::from_secs(180),
        )
        .await?;
    Ok(serde_json::from_slice(
        &bounded_bytes(response, 32 * 1024 * 1024).await?,
    )?)
}

/// Fetch the article at account-relative `path` and print it: the whole result with
/// `--json`, otherwise a Markdown document with the title as its heading.
pub(crate) async fn run_path(r: &Remote, path: &str, output: Output) -> Result<()> {
    let article = fetch_path(r, path).await?;
    if output.is_json() {
        return output.print(&article);
    }
    print!("{}", document(&article));
    Ok(())
}

/// Fetch the article a message links to and print it: the whole result with `--json`,
/// otherwise a Markdown document with the title as its heading.
pub(crate) async fn run(r: &Remote, id: &str, item: u32, output: Output) -> Result<()> {
    if id.is_empty() || id.len() > 8192 {
        bail!("invalid message ID");
    }
    let path = if item == 0 {
        format!("messages/{}/article", encode(id))
    } else {
        format!("messages/{}/article?item={item}", encode(id))
    };
    run_path(r, &path, output).await
}

/// Text from a web page, safe to print: control characters other than a new line are
/// shown escaped, so a page cannot send commands to the terminal.
pub(crate) fn printable(text: &str) -> String {
    let mut safe = String::with_capacity(text.len());
    for c in text.chars() {
        if c != '\n' && (c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')) {
            safe.extend(c.escape_debug());
        } else {
            safe.push(c);
        }
    }
    safe
}

fn media_line(item: &ArticleMedia) -> String {
    let one_line = |text: &str| printable(text).replace('\n', " ");
    let kind = match item.kind {
        ArticleMediaKind::Image => "image",
        ArticleMediaKind::Video => "video",
        ArticleMediaKind::Audio => "audio",
    };
    let label = match item.source_kind {
        ArticleMediaSourceKind::Direct => kind.to_owned(),
        ArticleMediaSourceKind::Player => format!("{kind} player"),
        ArticleMediaSourceKind::Reference => format!("{kind} reference"),
    };
    let mut parts = Vec::new();
    if let Some(title) = item.title.as_deref().or(item.alt.as_deref()) {
        parts.push(one_line(title));
    }
    if let Some(url) = &item.url {
        parts.push(one_line(url));
    } else if let Some(media_id) = &item.media_id {
        parts.push(format!("id: {}", one_line(media_id)));
    }
    if parts.is_empty() {
        format!("- [{label}]")
    } else {
        format!("- [{label}] {}", parts.join(" — "))
    }
}

fn document(article: &MessageArticle) -> String {
    let one_line = |text: &str| printable(text).replace('\n', " ");
    let mut text = String::new();
    if !article.title.is_empty() {
        text.push_str(&format!("# {}\n\n", one_line(&article.title)));
    }
    let details: Vec<String> = [
        &article.account_name,
        &article.author,
        &article.published_at,
    ]
    .into_iter()
    .flatten()
    .map(|detail| one_line(detail))
    .collect();
    if !details.is_empty() {
        text.push_str(&format!("{}\n\n", details.join(" · ")));
    }
    if !article.markdown.is_empty() {
        text.push_str(&printable(&article.markdown));
        text.push('\n');
    } else if !article.media.is_empty() {
        for item in &article.media {
            text.push_str(&media_line(item));
            text.push('\n');
        }
    } else if text.ends_with("\n\n") {
        text.pop();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn article(title: &str, markdown: &str) -> MessageArticle {
        MessageArticle {
            url: "https://mp.weixin.qq.com/s/a".into(),
            title: title.into(),
            author: None,
            account_name: None,
            published_at: None,
            markdown: markdown.into(),
            media: Vec::new(),
        }
    }

    #[test]
    fn the_printed_article_is_one_markdown_document() {
        let full = MessageArticle {
            account_name: Some("Synthetic Account".into()),
            published_at: Some("2026-01-01T00:00:00+00:00".into()),
            ..article("Synthetic title", "First.\n\nSecond.")
        };
        assert_eq!(
            document(&full),
            "# Synthetic title\n\nSynthetic Account · 2026-01-01T00:00:00+00:00\n\nFirst.\n\nSecond.\n"
        );
        assert_eq!(document(&article("", "Only.")), "Only.\n");
    }

    #[test]
    fn media_only_articles_print_media_lines_safely() {
        let media_only = MessageArticle {
            account_name: Some("Synthetic Account".into()),
            media: vec![
                ArticleMedia {
                    kind: ArticleMediaKind::Video,
                    source_kind: ArticleMediaSourceKind::Player,
                    url: Some("https://v.example.invalid/player?vid=demo".into()),
                    format: None,
                    poster_url: None,
                    alt: None,
                    title: Some("Clip\u{1b}[2J".into()),
                    width: None,
                    height: None,
                    duration_seconds: None,
                    media_id: Some("demo".into()),
                },
                ArticleMedia {
                    kind: ArticleMediaKind::Audio,
                    source_kind: ArticleMediaSourceKind::Reference,
                    url: None,
                    format: None,
                    poster_url: None,
                    alt: None,
                    title: Some("Episode 1".into()),
                    width: None,
                    height: None,
                    duration_seconds: Some(65),
                    media_id: Some("voice_1".into()),
                },
            ],
            ..article("Video post", "")
        };
        assert_eq!(
            document(&media_only),
            "# Video post\n\nSynthetic Account\n\n- [video player] Clip\\u{1b}[2J — https://v.example.invalid/player?vid=demo\n- [audio reference] Episode 1 — id: voice_1\n"
        );
    }

    #[test]
    fn control_characters_from_the_page_are_shown_not_sent() {
        let printed = document(&article("a\u{1b}]0;x\u{7}\nb", "c\u{1b}[2J\nd\u{2028}e"));
        assert_eq!(
            printed,
            "# a\\u{1b}]0;x\\u{7} b\n\nc\\u{1b}[2J\nd\\u{2028}e\n"
        );
    }
}
