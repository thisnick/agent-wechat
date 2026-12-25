use super::*;
use wechat_error::codes;

#[test]
fn normalize_text_folds_fullwidth_ascii_ideographic_space_and_case() {
    assert_eq!(normalize_text("Hello World"), "hello world");
    assert_eq!(
        normalize_text("ＡＢＣ１２３！＠＃～\u{3000}中文测试"),
        "abc123!@#~ 中文测试"
    );
    assert_eq!(normalize_text("Ｒ＆Ｄ＜ｔａｇ＞"), "r&d<tag>");
    assert_eq!(normalize_text("发票"), "发票");
}

#[test]
fn parse_search_terms_validates_length_controls_and_empty_inputs() {
    assert_eq!(
        parse_search_terms("  发票\u{3000}ＡＢＣ\t发票 ", codes::INVALID_REQUEST).unwrap(),
        vec!["发票", "abc"]
    );
    assert_eq!(
        parse_search_terms("中", codes::INVALID_REQUEST).unwrap(),
        vec!["中"]
    );
    // Exact 256-byte boundary is accepted; 257 bytes is rejected.
    let at_limit = "a".repeat(MAX_SEARCH_BYTES);
    assert_eq!(
        parse_search_terms(&at_limit, codes::INVALID_REQUEST).unwrap(),
        vec![at_limit]
    );
    let over_limit = "a".repeat(MAX_SEARCH_BYTES + 1);
    assert!(codes::INVALID_REQUEST
        .is(&parse_search_terms(&over_limit, codes::INVALID_REQUEST).unwrap_err()));
    // Empty, whitespace-only (including tab and ideographic space), and controls are rejected.
    for bad in [
        "",
        "   ",
        "\t",
        "\u{3000}",
        " \t\u{3000} ",
        "a\nb",
        "a\rb",
        "a\0b",
        "a\x07b",
        "a\x7fb",
    ] {
        assert!(
            codes::INVALID_MOMENTS_REQUEST.is(&parse_search_terms(
                bad,
                codes::INVALID_MOMENTS_REQUEST
            )
            .unwrap_err()),
            "expected rejection for {bad:?}"
        );
    }
}

#[test]
fn xml_precheck_bypasses_xml_special_entities_split_cdata_comments_and_article_urls() {
    let xml = "<favitem><desc>R&amp;D &lt;team&gt;</desc>\
               <weburlitem><clean_url>http://mp.weixin.qq.com/s?pass_ticket=x&amp;__biz=abc&amp;sn=1</clean_url></weburlitem>\
               <title><![CDATA[ＡＢＣ１２３]]></title></favitem>";
    assert!(raw_xml_precheck_passes(xml, &["r&d"]));
    assert!(raw_xml_precheck_passes(xml, &["<team>"]));
    // All article-URL-normalized prefixes and query fragments pass pre-check.
    for term in [
        "https://mp.weixin.qq.com",
        "https",
        "https:",
        "https:/",
        "s://mp.weixin.qq.com",
        "/s?__biz=abc",
    ] {
        assert!(raw_xml_precheck_passes(xml, &[term]), "expected {term}");
    }
    // Ordinary single CDATA wrapping preserves fast pre-check rejections.
    assert!(raw_xml_precheck_passes(xml, &["abc123"]));
    assert!(!raw_xml_precheck_passes(xml, &["missing_token"]));
    assert!(!raw_xml_precheck_passes(xml, &["r&d", "missing_token"]));

    // Numeric character references, split CDATA, and XML comments fall through safely.
    assert!(raw_xml_precheck_passes(
        "<favitem><desc>发票&#50;026</desc></favitem>",
        &["2026"]
    ));
    assert!(raw_xml_precheck_passes(
        "<TimelineObject><contentDesc>&#x53D1;&#x7968;</contentDesc></TimelineObject>",
        &["发票"]
    ));
    assert!(raw_xml_precheck_passes(
        "<favitem><desc><![CDATA[foo]]><![CDATA[bar]]></desc></favitem>",
        &["foobar"]
    ));
    assert!(raw_xml_precheck_passes(
        "<favitem><desc>foo<![CDATA[bar]]></desc></favitem>",
        &["foobar"]
    ));
    assert!(raw_xml_precheck_passes(
        "<favitem><desc>foo<!--c-->bar</desc></favitem>",
        &["foobar"]
    ));
    // Percent-encoded mp.weixin.qq.com URL falls through for url::Url canonicalization.
    assert!(raw_xml_precheck_passes(
        "<TimelineObject><ContentObject><contentUrl>http://mp.weixin.qq.com/s?q=a%20b</contentUrl></ContentObject></TimelineObject>",
        &["a b"]
    ));
}
