//! `wx messages article`, which prints the Official Account article a message links to.
use super::*;

/// Fetch the article and print it: the whole result with `--json`, otherwise a Markdown
/// document with the title as its heading.
pub(crate) async fn run(r: &Remote, id: &str, output: Output) -> Result<()> {
    if id.is_empty() || id.len() > 8192 {
        bail!("invalid message ID");
    }
    // The daemon asks WeChat to authorize the page and then fetches it, per redirect.
    let response = r
        .response_with_timeout(
            reqwest::Method::GET,
            &r.path(&format!("messages/{}/article", encode(id)))?,
            None,
            None,
            Duration::from_secs(180),
        )
        .await?;
    let article: Value = serde_json::from_slice(&bounded_bytes(response, 32 * 1024 * 1024).await?)?;
    if output.is_json() {
        return output.print(&article);
    }
    print!("{}", document(&article));
    Ok(())
}

fn document(article: &Value) -> String {
    let field = |name: &str| article[name].as_str().filter(|text| !text.is_empty());
    let mut text = String::new();
    if let Some(title) = field("title") {
        text.push_str(&format!("# {title}\n\n"));
    }
    let details: Vec<&str> = ["accountName", "author", "publishedAt"]
        .into_iter()
        .filter_map(field)
        .collect();
    if !details.is_empty() {
        text.push_str(&format!("{}\n\n", details.join(" · ")));
    }
    text.push_str(field("markdown").unwrap_or_default());
    text.push('\n');
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_printed_article_is_one_markdown_document() {
        let article = json!({
            "url": "https://mp.weixin.qq.com/s/a",
            "title": "Synthetic title",
            "accountName": "Synthetic Account",
            "publishedAt": "2026-01-01T00:00:00+00:00",
            "markdown": "First.\n\nSecond.",
        });
        assert_eq!(
            document(&article),
            "# Synthetic title\n\nSynthetic Account · 2026-01-01T00:00:00+00:00\n\nFirst.\n\nSecond.\n"
        );
        assert_eq!(
            document(&json!({"title": "", "markdown": "Only."})),
            "Only.\n"
        );
    }
}
