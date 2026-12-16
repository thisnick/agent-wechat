//! The fixtures follow the element structure of real article pages fetched from
//! `mp.weixin.qq.com` (the title and account elements, the script that carries the publish
//! time, the hidden body element, the editor's nested sections, `leaf` spans, `data-src`
//! images, Mini Program image links, video frames and code blocks). All text, names and
//! addresses in them are synthetic; no article text is reproduced.
use super::*;

const PAGE: &str = r#"<!DOCTYPE html>
<html>
<head>
<meta name="author" content="" />
<meta property="og:title" content="Synthetic title from meta" />
<style>.rich_media_content { color: red; }</style>
<script>var tracked = "<p>not content</p>";</script>
</head>
<body>
<h1 class="rich_media_title " id="activity-name">
<span class="js_title_inner">Synthetic   article title</span></h1>
<div id="meta_content" class="rich_media_meta_list">
  <span class="rich_media_meta rich_media_meta_nickname" id="profileBt">
    <a role="button" tabindex="0" class="wx_tap_link" id="js_name">
      Synthetic Account
    </a>
    <div id="js_profile_card"></div>
  </span>
  <span id="meta_content_hide_info">
    <em id="publish_time" class="rich_media_meta rich_media_meta_text"></em>
  </span>
</div>
<div class="rich_media_content js_underline_content
            autoTypeSetting24psection
     "
     id="js_content" style="visibility: hidden; opacity: 0; "><section data-cacheurl="" style="margin: 0px;">
<section style="display: flex;"><section class="wx-image">
<a linktype="image" data-miniprogram-appid="wx0000000000000000" data-miniprogram-type="image" href=""
   style="width: 100%;"><span leaf=""><img class="rich_pages wxw-img"
   data-src="https://img.example.invalid/cover/640?wx_fmt=png&amp;from=appmsg"
   src="data:image/svg+xml,%3Csvg%3E%3C/svg%3E" style="width: 100%;"></span></a>
</section></section>
<section><p style="text-align: center;"><span leaf=""><br  /></span></p></section>
<h2 style="font-size: 20px;"><span leaf="">First   heading</span></h2>
<section><section>
<p><font face="SimSun"><span leaf="" style="font-size: 16px;"><span textstyle=""
  style="font-size: 16px;">Opening sentence,</span></span></font><span leaf=""><span
  textstyle=""> with a second part</span></span><font face="Calibri"><span
  leaf=""> and 2 * 3 [note].</span></font></p>
<p><span leaf="">Plain start </span><strong style="color: rgb(0, 0, 0);"><span
  style="font-size: 15px;"><span leaf="">bold wor</span></span></strong><strong><span
  leaf="">ds</span></strong><span leaf=""> then </span><em>stressed</em><span
  leaf=""> then </span><a href="https://example.invalid/read?a=1&amp;b=(2)"
  data-linktype="2">a link</a><span leaf="">.</span></p>
<p><span leaf="">First line</span><br><span leaf="">second line</span></p>
<p style="display: none;">hidden tracking text</p>
<p><span leaf="">1. not a list</span></p></section></section>
<section nodeleaf=""><iframe data-src="https://v.example.invalid/player?vid=synthetic" class="video_iframe rich_pages"></iframe></section>
<mp-common-profile class="js_uneditable" data-nickname="Synthetic Account"></mp-common-profile>
<section><section nodeleaf=""><img data-src="//img.example.invalid/body/1?wx_fmt=jpeg" class="rich_pages wxw-img" alt="A [chart]" width="100%" /></section></section>
<ul class="list-paddingleft-1"><li><p><span leaf="">First item</span></p></li>
<li><section><span leaf="">Second item</span></section>
<ol><li><span leaf="">Nested one</span></li><li><span leaf="">Nested two</span></li></ol></li>
<li></li></ul>
<blockquote class="js_blockquote_wrap"><section class="js_blockquote_digest"><p><span leaf="">Quoted line one</span></p><p><span leaf="">Quoted line two</span></p></section></blockquote>
<section class="code-snippet__fix code-snippet__js">
<ul class="code-snippet__line-index code-snippet__js"><li></li><li></li><li></li></ul>
<pre class="code-snippet__js" data-lang="python"><code><span leaf=""><span
  class="code-snippet_outer">def greet(name):</span></span></code><code><span leaf=""><span
  class="code-snippet_outer">    return f"hi {name}" * 2</span></span></code><code><span leaf=""><span
  class="code-snippet_outer">print(greet("a"))</span></span></code></pre></section>
<table><tbody><tr><td><span leaf="">Name</span></td><td><span leaf="">Value</span></td></tr><tr><td><span leaf="">alpha</span></td><td><span leaf="">1 | 2</span></td></tr></tbody></table>
<table><tbody>
<tr><td colspan="2"><section nodeleaf=""><img data-src="https://img.example.invalid/layout/1"
  class="rich_pages wxw-img" /></section></td></tr>
<tr><td><p><span leaf="">Left cell</span></p></td><td><p><span leaf="">Right cell</span></p></td></tr>
</tbody></table>
<hr />
<p><span leaf="">Inline </span><code>let x = 1;</code><span leaf=""> ends.</span></p>
<p><a href="javascript:void(0);"><span leaf="">Not a real link</span></a></p>
<script type="text/javascript">document.write("<p>injected</p>");</script>
</section></div>
<script type="text/javascript" nonce="synthetic">
var nickname = htmlDecode("Synthetic Account");
var ct = "1767225600";
var createTime = '2026-01-01 08:00';
</script>
</body>
</html>"#;

const MARKDOWN: &str = r#"![](https://img.example.invalid/cover/640?wx_fmt=png&from=appmsg)

## First heading

Opening sentence, with a second part and 2 \* 3 \[note\].

Plain start **bold words** then *stressed* then [a link](https://example.invalid/read?a=1&b=%282%29).

First line
second line

1\. not a list

![A \[chart\]](https://img.example.invalid/body/1?wx_fmt=jpeg)

- First item
- Second item

  1. Nested one
  2. Nested two

> Quoted line one
>
> Quoted line two

```python
def greet(name):
    return f"hi {name}" * 2
print(greet("a"))
```

| Name | Value |
| --- | --- |
| alpha | 1 \| 2 |

![](https://img.example.invalid/layout/1)

Left cell

Right cell

---

Inline `let x = 1;` ends.

Not a real link"#;

#[test]
fn an_article_page_becomes_markdown_with_its_details() {
    let page = convert(PAGE).unwrap();
    assert_eq!(page.title.as_deref(), Some("Synthetic article title"));
    assert_eq!(page.account_name.as_deref(), Some("Synthetic Account"));
    assert_eq!(page.author, None);
    assert_eq!(page.published_at, Some(1_767_225_600));
    assert_eq!(page.markdown, MARKDOWN);
    assert_eq!(page.media.len(), 4);
    assert_eq!(
        page.media[0].url.as_deref(),
        Some("https://img.example.invalid/cover/640?wx_fmt=png&from=appmsg")
    );
    assert_eq!(page.media[0].format.as_deref(), Some("png"));
    assert_eq!(
        page.media[1].url.as_deref(),
        Some("https://v.example.invalid/player?vid=synthetic")
    );
    assert_eq!(
        page.media[1].kind,
        crate::article_media::ArticleMediaKind::Video
    );
    assert_eq!(
        page.media[1].source_kind,
        crate::article_media::ArticleMediaSourceKind::Player
    );
    assert_eq!(page.media[1].media_id.as_deref(), Some("synthetic"));
    assert_eq!(
        page.media[2].url.as_deref(),
        Some("https://img.example.invalid/body/1?wx_fmt=jpeg")
    );
    assert_eq!(page.media[2].format.as_deref(), Some("jpeg"));
    assert_eq!(page.media[2].alt.as_deref(), Some("A [chart]"));
    assert_eq!(
        page.media[3].url.as_deref(),
        Some("https://img.example.invalid/layout/1")
    );
}

#[test]
fn scripts_styles_players_and_hidden_text_are_left_out() {
    let markdown = convert(PAGE).unwrap().markdown;
    for absent in [
        "injected",
        "not content",
        "hidden tracking",
        "player",
        "javascript",
        "data:image",
        "wx0000000000000000",
        "color",
    ] {
        assert!(!markdown.contains(absent), "{absent}");
    }
}

#[test]
fn the_named_author_and_meta_title_are_used_when_present() {
    let page = convert(
        r#"<html><head><meta property="og:title" content="Meta title">
        <meta name="author" content="Meta Author"></head><body>
        <span id="js_author_name"> Named Author </span>
        <div id="js_content"><p>Body</p></div></body></html>"#,
    )
    .unwrap();
    assert_eq!(page.title.as_deref(), Some("Meta title"));
    assert_eq!(page.author.as_deref(), Some("Named Author"));
    assert_eq!(page.account_name, None);
    assert_eq!(page.published_at, None);
    assert_eq!(page.markdown, "Body");
}

#[test]
fn a_page_without_an_article_body_is_not_an_article() {
    for page in [
        "",
        "<html><body><h1 id=\"activity-name\">Title</h1></body></html>",
        "<html><body><div class=\"weui-msg\">Verify to continue</div></body></html>",
    ] {
        assert_eq!(convert(page), Err(ArticleParseError::BodyMissing), "{page}");
    }
    for page in [
        "<html><body><div id=\"js_content\">  <script>var a = 1;</script> </div></body></html>",
        "<html><body><div id=\"js_content\"><p style=\"display: none;\">hidden</p></div></body></html>",
        "<html><body><div id=\"js_content\"><div style=\"display: none;\"><iframe class=\"video_iframe\" data-src=\"https://v.example.invalid/player?vid=hidden\"></iframe></div></div></body></html>",
    ] {
        assert_eq!(convert(page), Err(ArticleParseError::BodyEmpty), "{page}");
    }
}

#[test]
fn mpvideo_fallback_content_does_not_leak_into_markdown() {
    let html = r#"<div id="js_content"><p>Intro</p><mpvideo data-mpvid="vid_1"><p>Fallback text</p><img data-src="https://img.example.invalid/fallback.png" /></mpvideo></div>"#;
    let page = convert(html).unwrap();
    assert_eq!(page.markdown, "Intro");
    assert_eq!(page.media.len(), 1);
    assert_eq!(
        page.media[0].kind,
        crate::article_media::ArticleMediaKind::Video
    );
    assert_eq!(
        page.media[0].source_kind,
        crate::article_media::ArticleMediaSourceKind::Reference
    );
    assert_eq!(page.media[0].media_id.as_deref(), Some("vid_1"));
}

#[test]
fn media_only_articles_succeed_with_empty_markdown_and_structured_media() {
    for (html, expected_kind, expected_source) in [
        (
            r#"<h1 id="activity-name">Video post</h1><div id="js_content"><iframe class="video_iframe" data-src="https://v.example.invalid/player?vid=demo"></iframe></div>"#,
            crate::article_media::ArticleMediaKind::Video,
            crate::article_media::ArticleMediaSourceKind::Player,
        ),
        (
            r#"<h1 id="activity-name">Voice post</h1><div id="js_content"><mpvoice voice_encode_fileid="voice_1" name="Clip" play_length="45000"></mpvoice></div>"#,
            crate::article_media::ArticleMediaKind::Audio,
            crate::article_media::ArticleMediaSourceKind::Reference,
        ),
        (
            r#"<h1 id="activity-name">Direct video</h1><div id="js_content"><video src="https://v.example.invalid/a.mp4"></video></div>"#,
            crate::article_media::ArticleMediaKind::Video,
            crate::article_media::ArticleMediaSourceKind::Direct,
        ),
        (
            r#"<h1 id="activity-name">Direct audio</h1><div id="js_content"><audio src="https://a.example.invalid/a.mp3"></audio></div>"#,
            crate::article_media::ArticleMediaKind::Audio,
            crate::article_media::ArticleMediaSourceKind::Direct,
        ),
    ] {
        let page = convert(html).expect(html);
        assert!(page.markdown.is_empty(), "{html}");
        assert_eq!(page.media.len(), 1, "{html}");
        assert_eq!(page.media[0].kind, expected_kind, "{html}");
        assert_eq!(page.media[0].source_kind, expected_source, "{html}");
    }
}

#[test]
fn text_that_looks_like_markdown_keeps_its_meaning() {
    let page = convert(
        "<div id=\"js_content\"><p># not a heading</p><p>&gt; not a quote</p>\
         <p>- not an item</p><p>a &lt;b&gt; `c`</p><p><strong> </strong>x</p></div>",
    )
    .unwrap();
    assert_eq!(
        page.markdown,
        "\\# not a heading\n\n\\> not a quote\n\n\\- not an item\n\na \\<b> \\`c\\`\n\nx"
    );
}

#[test]
fn very_deep_nesting_is_read_as_text() {
    let depth = MAX_DEPTH * 3;
    let html = format!(
        "<div id=\"js_content\">{}deep text{}</div>",
        "<section>".repeat(depth),
        "</section>".repeat(depth)
    );
    assert_eq!(convert(&html).unwrap().markdown, "deep text");
}

#[test]
fn later_lines_and_rules_stay_text() {
    let page = convert(
        "<div id=\"js_content\"><p>Summary<br>- point one<br># tag<br>2. two</p>\
         <p>Notes<br>---</p><p>a\u{1b}[2Jb\u{7}</p></div>",
    )
    .unwrap();
    assert_eq!(
        page.markdown,
        "Summary\n\\- point one\n\\# tag\n2\\. two\n\nNotes\n\\---\n\na\\[2Jb"
    );
}

#[test]
fn asterisks_in_code_and_addresses_are_kept() {
    let page = convert(
        "<div id=\"js_content\"><p>Mask <code>sk-****</code> at \
         <a href=\"https://example.invalid/a****b\">x</a> <b>one</b><b>two</b></p></div>",
    )
    .unwrap();
    assert_eq!(
        page.markdown,
        "Mask `sk-****` at [x](https://example.invalid/a****b) **onetwo**"
    );
}

#[test]
fn a_code_block_with_line_breaks_keeps_its_lines() {
    let page = convert(
        "<div id=\"js_content\"><pre><code>def&nbsp;f():<br>&nbsp;&nbsp;return&nbsp;1<br>\
         print(f())</code></pre></div>",
    )
    .unwrap();
    assert_eq!(page.markdown, "```\ndef f():\n  return 1\nprint(f())\n```");
}

#[test]
fn content_placed_straight_inside_a_list_is_kept() {
    let page = convert(
        "<div id=\"js_content\"><ul><li>Parent</li><ul><li>Child one</li><li>Child two</li></ul>\
         <p>Loose text</p><li>Next</li></ul><ol><p>Lead</p><li>First</li></ol></div>",
    )
    .unwrap();
    assert_eq!(
        page.markdown,
        "- Parent\n  - Child one\n  - Child two\n  Loose text\n- Next\n\n1. Lead\n2. First"
    );
}
