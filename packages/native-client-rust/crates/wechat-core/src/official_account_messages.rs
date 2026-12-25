//! Parsing Official Account `<mmreader>` multi-article pushes and template
//! notification cards from stored app messages (`type = 49, subtype = 5`).

use crate::links::text;
use crate::message_summary::{
    MessageSummary, OfficialAccountArticleItem, TemplateNotificationField,
};
use crate::quotes::{child, leaf};
use url::Url;

const MAX_ARTICLES: usize = 20;
const MAX_TEMPLATE_FIELDS: usize = 32;
const ARTICLE_HOST: &str = "mp.weixin.qq.com";

fn is_readable_article_url(raw: &str) -> bool {
    let Ok(url) = Url::parse(raw) else {
        return false;
    };
    matches!(url.scheme(), "http" | "https")
        && url.host_str() == Some(ARTICLE_HOST)
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && raw.len() <= 8192
}

fn validated_url(node: roxmltree::Node<'_, '_>, tag: &str) -> Option<String> {
    text(node, tag, 8192).filter(|s| wechat_protocol::media::validate_shared_link_url(s).is_ok())
}

fn unix_rfc3339(node: roxmltree::Node<'_, '_>, tag: &str) -> Option<String> {
    let raw = text(node, tag, 32)?;
    let secs = raw.parse::<i64>().ok()?;
    (secs > 0)
        .then(|| chrono::DateTime::from_timestamp(secs, 0).map(|dt| dt.to_rfc3339()))
        .flatten()
}

fn parse_articles(
    app: roxmltree::Node<'_, '_>,
    reader: roxmltree::Node<'_, '_>,
) -> Option<MessageSummary> {
    let category = child(reader, "category")?;
    let mut items = Vec::new();
    for node in category.children().filter(|n| {
        n.is_element() && n.tag_name().name() == "item" && n.tag_name().namespace().is_none()
    }) {
        if items.len() >= MAX_ARTICLES {
            break;
        }
        let title = text(node, "title", 4096).unwrap_or_default();
        let digest = text(node, "digest", 8192).filter(|d| d != &title);
        let url = validated_url(node, "url");
        let cover_url = validated_url(node, "cover")
            .or_else(|| validated_url(node, "cover_235_1"))
            .or_else(|| validated_url(node, "cover_1_1"));
        if title.is_empty() && url.is_none() && digest.is_none() {
            continue;
        }
        let article_readable = url.as_deref().is_some_and(is_readable_article_url);
        let published_at = unix_rfc3339(node, "pub_time");
        items.push(OfficialAccountArticleItem {
            index: items.len() as u32,
            title,
            digest,
            url,
            cover_url,
            published_at,
            article_readable,
        });
    }
    if items.is_empty() {
        return None;
    }
    let publisher = child(reader, "publisher");
    let account_name = publisher
        .and_then(|p| text(p, "nickname", 1024))
        .or_else(|| text(app, "sourcedisplayname", 1024));
    let account_id = publisher
        .and_then(|p| text(p, "username", 256))
        .or_else(|| text(app, "sourceusername", 256))
        .filter(|id| !id.chars().any(|c| c.is_control() || c.is_whitespace()));
    Some(MessageSummary::OfficialAccountArticles {
        account_name,
        account_id,
        total_count: None,
        items,
    })
}

fn line_word(node: roxmltree::Node<'_, '_>, tag: &str) -> Option<String> {
    let sub = child(node, tag)?;
    text(sub, "word", 4096).or_else(|| {
        leaf(sub).and_then(|v| {
            let trimmed = v.trim();
            (!trimmed.is_empty()
                && trimmed.len() <= 4096
                && !trimmed
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\n' | '\t')))
            .then(|| trimmed.to_owned())
        })
    })
}

fn parse_template(
    app: roxmltree::Node<'_, '_>,
    reader: roxmltree::Node<'_, '_>,
) -> Option<MessageSummary> {
    let header = child(reader, "template_header");
    let detail = child(reader, "template_detail");
    if header.is_none() && detail.is_none() {
        return None;
    }
    let title = header
        .and_then(|h| text(h, "title", 4096))
        .or_else(|| text(app, "title", 4096));
    let publisher = child(reader, "publisher");
    let account_name = publisher
        .and_then(|p| text(p, "nickname", 1024))
        .or_else(|| header.and_then(|h| text(h, "display_name", 1024)))
        .or_else(|| text(app, "sourcedisplayname", 1024));
    let mut fields = Vec::new();
    if let Some(detail) = detail {
        if let Some(line_content) = child(detail, "line_content") {
            if let Some(topline) = child(line_content, "topline") {
                if let (Some(label), Some(value)) =
                    (line_word(topline, "key"), line_word(topline, "value"))
                {
                    fields.push(TemplateNotificationField { label, value });
                }
            }
            if let Some(lines) = child(line_content, "lines") {
                for line in lines.children().filter(|n| {
                    n.is_element()
                        && n.tag_name().name() == "line"
                        && n.tag_name().namespace().is_none()
                }) {
                    if fields.len() >= MAX_TEMPLATE_FIELDS {
                        break;
                    }
                    let label = line_word(line, "key").unwrap_or_default();
                    let value = line_word(line, "value").unwrap_or_default();
                    if !label.is_empty() || !value.is_empty() {
                        fields.push(TemplateNotificationField { label, value });
                    }
                }
            }
        }
    }
    let subtitle = text(app, "des", 8192).filter(|d| Some(d.as_str()) != title.as_deref());
    let url = validated_url(app, "url");
    if title.is_none() && subtitle.is_none() && fields.is_empty() {
        return None;
    }
    Some(MessageSummary::TemplateNotification {
        title,
        subtitle,
        account_name,
        fields,
        url,
    })
}

/// Parse `<mmreader>` multi-article pushes or template notification cards from a
/// subtype-5 app message. Plain shared links without `<mmreader>` return `None`.
pub(crate) fn parse_mmreader_summary(
    app: roxmltree::Node<'_, '_>,
    subtype: i32,
) -> Option<MessageSummary> {
    if subtype != crate::app_subtypes::LINK {
        return None;
    }
    let reader = child(app, "mmreader")?;
    // Check template cards before `<category><item>`: WeChat service template
    // cards often carry a fallback `<category><item>` summary without an
    // article URL alongside `<template_header>` / `<template_detail>`.
    parse_template(app, reader).or_else(|| parse_articles(app, reader))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quotes::app_message;

    #[test]
    fn parses_multi_article_push_with_all_items_and_preserves_link() {
        let xml = r#"<msg><appmsg>
            <title>Lead Story</title>
            <des>Lead summary</des>
            <type>5</type>
            <url>https://mp.weixin.qq.com/s?__biz=a&amp;mid=1&amp;idx=1&amp;sn=s1</url>
            <sourcedisplayname>Daily Tech</sourcedisplayname>
            <sourceusername>gh_daily_tech</sourceusername>
            <mmreader>
                <publisher><username>gh_daily_tech</username><nickname>Daily Tech</nickname></publisher>
                <category count="3">
                    <item>
                        <title>Lead Story</title>
                        <digest>Lead summary</digest>
                        <url>https://mp.weixin.qq.com/s?__biz=a&amp;mid=1&amp;idx=1&amp;sn=s1</url>
                        <cover>https://mmbiz.qpic.cn/c1</cover>
                        <pub_time>1735000000</pub_time>
                    </item>
                    <item>
                        <title>Second Article</title>
                        <digest>Second digest</digest>
                        <url>http://mp.weixin.qq.com/s?__biz=a&amp;mid=1&amp;idx=2&amp;sn=s2</url>
                        <cover_1_1>https://mmbiz.qpic.cn/c2</cover_1_1>
                        <pub_time>1735000000</pub_time>
                    </item>
                    <item>
                        <title>External Link</title>
                        <url>https://example.com/news</url>
                    </item>
                </category>
            </mmreader>
        </appmsg></msg>"#;
        let parsed = app_message(xml).expect("parsed app message");
        assert_eq!(
            parsed.link.as_ref().unwrap().card.title.as_deref(),
            Some("Lead Story")
        );
        let body = parsed.summary.as_ref().expect("summary").fallback_body();
        assert!(
            body.contains("Lead Story"),
            "body missing cover title: {body}"
        );
        assert!(
            body.contains("Lead summary"),
            "body missing cover digest: {body}"
        );
        assert!(
            body.contains("https://mp.weixin.qq.com/s?__biz=a&mid=1&idx=1&sn=s1"),
            "body missing cover url: {body}"
        );
        assert!(
            body.contains("http://mp.weixin.qq.com/s?__biz=a&mid=1&idx=2&sn=s2"),
            "body missing secondary url: {body}"
        );
        assert!(
            body.contains("https://example.com/news"),
            "body missing external url: {body}"
        );
        let Some(MessageSummary::OfficialAccountArticles {
            account_name,
            account_id,
            items,
            ..
        }) = parsed.summary
        else {
            panic!("expected OfficialAccountArticles summary");
        };
        let preview = MessageSummary::OfficialAccountArticles {
            account_name: account_name.clone(),
            account_id: account_id.clone(),
            total_count: None,
            items: items.clone(),
        }
        .bounded_for_thread_preview();
        let MessageSummary::OfficialAccountArticles {
            total_count: preview_total,
            items: preview_items,
            ..
        } = preview
        else {
            panic!("expected bounded OfficialAccountArticles");
        };
        assert_eq!(preview_total, Some(3));
        assert_eq!(preview_items.len(), 1);
        assert_eq!(preview_items[0].url, None);
        assert_eq!(preview_items[0].cover_url, None);
        assert_eq!(account_name.as_deref(), Some("Daily Tech"));
        assert_eq!(account_id.as_deref(), Some("gh_daily_tech"));
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].index, 0);
        assert!(items[0].article_readable);
        assert_eq!(
            items[0].cover_url.as_deref(),
            Some("https://mmbiz.qpic.cn/c1")
        );
        assert_eq!(items[1].index, 1);
        assert_eq!(items[1].title, "Second Article");
        assert!(items[1].article_readable);
        assert_eq!(
            items[1].cover_url.as_deref(),
            Some("https://mmbiz.qpic.cn/c2")
        );
        assert_eq!(items[2].index, 2);
        assert!(!items[2].article_readable);
    }

    #[test]
    fn parses_template_notification_card_and_leaves_plain_links_alone() {
        let xml = r#"<msg><appmsg>
            <title>Order shipped</title>
            <des>Tracking available</des>
            <type>5</type>
            <url>https://example.com/orders/1</url>
            <sourcedisplayname>Shop Service</sourcedisplayname>
            <mmreader>
                <template_header>
                    <title>Order shipped</title>
                    <display_name>Shop Service</display_name>
                </template_header>
                <template_detail>
                    <line_content>
                        <topline><key><word>Amount</word></key><value><word>$12.00</word></value></topline>
                        <lines>
                            <line><key><word>Order</word></key><value><word>#9941</word></value></line>
                            <line><key><word>Carrier</word></key><value><word>Express</word></value></line>
                        </lines>
                    </line_content>
                </template_detail>
            </mmreader>
        </appmsg></msg>"#;
        let parsed = app_message(xml).expect("parsed template");
        let body = parsed.summary.as_ref().expect("summary").fallback_body();
        assert!(
            body.contains("https://example.com/orders/1"),
            "template body missing url: {body}"
        );
        let Some(MessageSummary::TemplateNotification {
            title,
            subtitle,
            account_name,
            fields,
            url,
        }) = parsed.summary
        else {
            panic!("expected TemplateNotification summary");
        };
        assert_eq!(title.as_deref(), Some("Order shipped"));
        assert_eq!(subtitle.as_deref(), Some("Tracking available"));
        assert_eq!(account_name.as_deref(), Some("Shop Service"));
        assert_eq!(url.as_deref(), Some("https://example.com/orders/1"));
        assert_eq!(fields.len(), 3);
        assert_eq!(fields[0].label, "Amount");
        assert_eq!(fields[0].value, "$12.00");
        assert_eq!(fields[1].label, "Order");
        assert_eq!(fields[1].value, "#9941");

        let plain = app_message(
            "<msg><appmsg><title>Plain link</title><type>5</type><url>https://example.com</url></appmsg></msg>",
        )
        .unwrap();
        assert!(plain.summary.is_none());
    }

    #[test]
    fn prefers_template_notification_when_category_fallback_is_also_present() {
        let xml = r#"<msg><appmsg>
            <title>Account security notice</title>
            <des>Sign-in verified</des>
            <type>5</type>
            <sourcedisplayname>Service Helper</sourcedisplayname>
            <mmreader>
                <category type="0">
                    <item>
                        <title>Account security notice</title>
                        <digest>Sign-in verified</digest>
                        <pub_time>1735000000</pub_time>
                    </item>
                </category>
                <template_header>
                    <title>Account security notice</title>
                    <display_name>Service Helper</display_name>
                </template_header>
                <template_detail>
                    <line_content>
                        <lines>
                            <line><key><word>Device</word></key><value><word>Linux Desktop</word></value></line>
                        </lines>
                    </line_content>
                </template_detail>
            </mmreader>
        </appmsg></msg>"#;
        let parsed = app_message(xml).expect("parsed template with category fallback");
        let Some(MessageSummary::TemplateNotification {
            title,
            account_name,
            fields,
            ..
        }) = parsed.summary
        else {
            panic!("expected TemplateNotification rather than OfficialAccountArticles");
        };
        assert_eq!(title.as_deref(), Some("Account security notice"));
        assert_eq!(account_name.as_deref(), Some("Service Helper"));
        assert_eq!(fields.len(), 1);
        assert_eq!(fields[0].label, "Device");
        assert_eq!(fields[0].value, "Linux Desktop");
    }
}
