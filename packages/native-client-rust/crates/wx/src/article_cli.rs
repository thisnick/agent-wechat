//! `wx messages article`, `wx favorites article`, and `wx moments article`, which print
//! the Official Account article a message, favorite, or Moments post links to.
use super::*;
use wechat_core::MessageArticle;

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
pub(crate) async fn run(r: &Remote, id: &str, output: Output) -> Result<()> {
    if id.is_empty() || id.len() > 8192 {
        bail!("invalid message ID");
    }
    run_path(r, &format!("messages/{}/article", encode(id)), output).await
}

/// Text from a web page, safe to print: control characters other than a new line are
/// shown escaped, so a page cannot send commands to the terminal.
fn printable(text: &str) -> String {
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
    text.push_str(&printable(&article.markdown));
    text.push('\n');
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
    fn control_characters_from_the_page_are_shown_not_sent() {
        let printed = document(&article("a\u{1b}]0;x\u{7}\nb", "c\u{1b}[2J\nd\u{2028}e"));
        assert_eq!(
            printed,
            "# a\\u{1b}]0;x\\u{7} b\n\nc\\u{1b}[2J\nd\\u{2028}e\n"
        );
    }
}
