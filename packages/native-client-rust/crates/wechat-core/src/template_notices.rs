//! System notices worded by a template, such as a renamed group, an
//! invitation or a member who joined by QR code.
//!
//! One arrives as a type-10002 `<sysmsg type="sysmsgtemplate">`. The official
//! desktop client expands `<template>` and `<link_list>` only for three
//! template types (`tmpl_type_profile`, `tmpl_type_profilewithrevoke` and
//! `tmpl_type_profilewithrevokeqrcode`). For any other template type it uses
//! `<pc_plain>` when present and otherwise drops the notice.
use crate::quotes::{child, leaf};
use std::collections::BTreeMap;
use wechat_protocol::wire::AddMessage;

const SYSMSG_TYPE: &str = "sysmsgtemplate";
/// The three `content_template/@type` values whose `<template>` and
/// `<link_list>` the official desktop client expands.
const EXPANDED_TEMPLATES: [&str; 3] = [
    "tmpl_type_profile",
    "tmpl_type_profilewithrevoke",
    "tmpl_type_profilewithrevokeqrcode",
];
const MAX_XML_BYTES: usize = 64 * 1024;
/// The longest sentence shown.
const MAX_TEXT_BYTES: usize = 16 * 1024;

/// Whether `name` has the form of a `$placeholder$` name inside a template.
fn is_placeholder_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// Whether `text` contains an unexpanded `$placeholder$` token.
fn contains_placeholder(text: &str) -> bool {
    let mut rest = text;
    while let Some(start) = rest.find('$') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('$') else {
            return false;
        };
        if is_placeholder_name(&after[..end]) {
            return true;
        }
        rest = after;
    }
    false
}

/// Whether `text` contains XML-like markup such as `<a ...>`, `</link>`,
/// `<_wc_custom_link_ ...>` or `<!...>`. Plain comparisons or arrows such as
/// `a < b` or `v1 -> v2` are not markup.
fn contains_xml_tag(text: &str) -> bool {
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        let after = &rest[start + 1..];
        if after
            .starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '_' | '!' | '?'))
            && after.contains('>')
        {
            return true;
        }
        rest = after;
    }
    false
}

/// Whether `text` contains raw template markup that must not leak into a
/// readable chat notice. Applied to `<template>` and `<pc_plain>`, never to
/// user-typed names substituted from CDATA.
fn has_leaked_markup(text: &str) -> bool {
    text.contains("_wc_custom_link_") || contains_xml_tag(text)
}

/// The names of the members in a `link_profile` element, joined by its
/// `<separator>` verbatim (empty when omitted, matching the official client).
fn members(link: roxmltree::Node<'_, '_>) -> Option<String> {
    let list = child(link, "memberlist")?;
    let names: Vec<String> = list
        .children()
        .filter(|node| node.is_element() && node.tag_name().name() == "member")
        .filter_map(|member| {
            ["nickname", "username"]
                .into_iter()
                .filter_map(|name| child(member, name).and_then(leaf))
                .find(|name| !name.trim().is_empty())
        })
        .collect();
    let separator = child(link, "separator").and_then(leaf).unwrap_or_default();
    Some(names.join(&separator))
}

/// What a link's placeholder is replaced with. Interactive actions such as
/// undoing an invitation (`link_revoke`, `link_revoke_qrcode`) and unknown
/// link types have no non-interactive text here.
fn link_text(link: roxmltree::Node<'_, '_>) -> String {
    match link.attribute("type") {
        Some("link_plain") => child(link, "plain").and_then(leaf),
        Some("link_profile") => members(link),
        Some("link_history") => child(link, "title").and_then(leaf),
        _ => None,
    }
    .unwrap_or_default()
}

/// Replace each `$name$` from `links` in one pass. Fails with `None` if an
/// unexpanded `$placeholder$` remains, if `<template>` itself contains raw
/// markup, or if the sentence grows past `MAX_TEXT_BYTES`. Substituted link
/// values come from CDATA and are kept as plain text even when they contain
/// user-typed angle brackets such as `Book <club>` or `<Ada>`.
fn fill(template: &str, links: &BTreeMap<&str, String>) -> Option<String> {
    if has_leaked_markup(template) || template.contains(['<', '>']) {
        return None;
    }
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find('$') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('$') {
            let name = &after[..end];
            if let Some(text) = links.get(name) {
                out.push_str(text);
                rest = &after[end + 1..];
            } else if is_placeholder_name(name) {
                return None;
            } else {
                out.push('$');
                rest = after;
            }
        } else {
            out.push('$');
            rest = after;
        }
        // Checked at each step: a short template can repeat a long name.
        if out.len() > MAX_TEXT_BYTES {
            return None;
        }
    }
    out.push_str(rest);
    Some(out)
}

fn parse(content: &str) -> Option<String> {
    if !content.contains(SYSMSG_TYPE) {
        return None;
    }
    let xml = crate::system_notices::strip_envelope(content)?;
    let xml = crate::readonly_summaries::strip_xml_prolog(xml);
    let doc = crate::readonly_summaries::parse_xml_bounded(xml, MAX_XML_BYTES)?;
    let root = doc.root_element();
    if root.tag_name().name() != "sysmsg"
        || root.tag_name().namespace().is_some()
        || root.attribute("type") != Some(SYSMSG_TYPE)
    {
        return None;
    }
    let content = child(child(root, SYSMSG_TYPE)?, "content_template")?;
    let kind = content.attribute("type")?;
    let text = if EXPANDED_TEMPLATES.contains(&kind) {
        let links = child(content, "link_list")
            .into_iter()
            .flat_map(|list| list.children())
            .filter(|node| node.is_element() && node.tag_name().name() == "link")
            .filter_map(|link| {
                let name = link.attribute("name")?;
                (!name.is_empty()).then(|| (name, link_text(link)))
            })
            .collect();
        fill(&child(content, "template").and_then(leaf)?, &links)?
    } else {
        let plain = child(content, "pc_plain").and_then(leaf)?;
        if has_leaked_markup(&plain) || contains_placeholder(&plain) {
            return None;
        }
        plain
    };
    let text = text.trim();
    let readable = !text.is_empty()
        && text.len() <= MAX_TEXT_BYTES
        && !text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'));
    readable.then(|| text.to_owned())
}

/// The XML to store for a received template notice.
pub(crate) fn incoming(message: &AddMessage) -> Option<String> {
    let xml = crate::system_notices::control_xml(message)?;
    parse(xml)?;
    Some(xml.to_owned())
}

/// The sentence of a stored template notice.
pub(crate) fn stored_notice(content: &str) -> Option<String> {
    parse(content)
}

#[cfg(test)]
#[path = "template_notices_tests.rs"]
mod sync_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn xml(kind: &str, template: &str, rest: &str) -> String {
        format!(
            "<sysmsg type=\"sysmsgtemplate\"><sysmsgtemplate><content_template type=\"{kind}\">\
             <plain><![CDATA[]]></plain><template><![CDATA[{template}]]></template>{rest}\
             </content_template></sysmsgtemplate></sysmsg>"
        )
    }

    const MEMBERS: &str = "<link name=\"names\" type=\"link_profile\"><memberlist>\
        <member><username>ada</username><nickname><![CDATA[Ada $x$ & co]]></nickname></member>\
        <member><username>bob</username><nickname></nickname></member></memberlist>\
        <separator><![CDATA[、]]></separator></link>";

    #[test]
    fn expanded_templates_fill_known_links_and_keep_official_separator_behavior() {
        let list = format!(
            "<link_list><link name=\"username\" type=\"link_profile\"><memberlist><member>\
             <username>eve</username><nickname><![CDATA[Eve]]></nickname></member></memberlist>\
             </link><link name=\"remark\" type=\"link_plain\"><plain><![CDATA[Sprint -> Q2]]></plain>\
             </link>{MEMBERS}<link name=\"revoke\" type=\"link_revoke\" hidden=\"1\">\
             <title><![CDATA[Undo]]></title></link><link name=\"qr_revoke\" \
             type=\"link_revoke_qrcode\" hidden=\"1\"><title><![CDATA[Undo]]></title></link>\
             <link name=\"history\" type=\"link_history\"><title><![CDATA[Chat History]]></title>\
             </link><link name=\"no_sep\" type=\"link_profile\"><memberlist>\
             <member><username>u1</username><nickname><![CDATA[Ada]]></nickname></member>\
             <member><username>u2</username><nickname><![CDATA[Bob]]></nickname></member>\
             </memberlist></link></link_list>"
        );
        for (kind, template, expected) in [
            (
                "tmpl_type_profile",
                "\"$username$\"修改群名为“$remark$”",
                "\"Eve\"修改群名为“Sprint -> Q2”",
            ),
            // A name is not filled in again, and an action link has no text.
            (
                "tmpl_type_profilewithrevoke",
                "你邀请\"$names$\"加入了群聊  $revoke$",
                "你邀请\"Ada $x$ & co、bob\"加入了群聊",
            ),
            (
                "tmpl_type_profilewithrevokeqrcode",
                "\"$username$\" joined the group via QR code  $qr_revoke$",
                "\"Eve\" joined the group via QR code",
            ),
            (
                "tmpl_type_profile",
                "\"$username$\" shared $history$ for $5 and $10",
                "\"Eve\" shared Chat History for $5 and $10",
            ),
            // No invented `, ` separator when `<separator>` is absent.
            ("tmpl_type_profile", "Members: $no_sep$", "Members: AdaBob"),
        ] {
            assert_eq!(
                stored_notice(&xml(kind, template, &list)).as_deref(),
                Some(expected),
                "{kind}: {template}"
            );
        }
    }

    #[test]
    fn non_expanded_templates_use_pc_plain_or_drop() {
        let plain = "<pc_plain><![CDATA[View this notice on your phone.]]></pc_plain>";
        assert_eq!(
            stored_notice(&xml("tmpl_type_other_feature", "phone $action$", plain)).as_deref(),
            Some("View this notice on your phone.")
        );
        // Without non-empty `<pc_plain>`, unsupported template types are dropped.
        assert_eq!(
            stored_notice(&xml("tmpl_type_other_feature", "phone text", "")),
            None
        );
        assert_eq!(
            stored_notice(&xml(
                "tmpl_type_other_feature",
                "phone text",
                "<pc_plain><![CDATA[   ]]></pc_plain>"
            )),
            None
        );
        // The three expanded types expand `<template>` rather than preferring `<pc_plain>`.
        assert_eq!(
            stored_notice(&xml(
                "tmpl_type_profilewithrevokeqrcode",
                "Template sentence",
                plain
            ))
            .as_deref(),
            Some("Template sentence")
        );
    }

    #[test]
    fn official_linux_prefixed_group_notice_fixture_parses() {
        // Structure observed in WeChat Linux 4.1.13.26 `message_0.db` for a
        // stored group-rename `sysmsgtemplate` row (synthetic room/member names).
        let official_stored = concat!(
            "synthetic_room@chatroom:\n",
            "<sysmsg type=\"sysmsgtemplate\">\n",
            "\t<sysmsgtemplate>\n",
            "\t\t<content_template type=\"tmpl_type_profile\">\n",
            "\t\t\t<plain><![CDATA[]]></plain>\n",
            "\t\t\t<template><![CDATA[\"$username$\" changed the group name to \"$remark$\"]]></template>\n",
            "\t\t\t<link_list>\n",
            "\t\t\t\t<link name=\"username\" type=\"link_profile\">\n",
            "\t\t\t\t\t<memberlist>\n",
            "\t\t\t\t\t\t<member>\n",
            "\t\t\t\t\t\t\t<username><![CDATA[wxid_synthetic_member]]></username>\n",
            "\t\t\t\t\t\t\t<nickname><![CDATA[Synthetic Member]]></nickname>\n",
            "\t\t\t\t\t\t</member>\n",
            "\t\t\t\t\t</memberlist>\n",
            "\t\t\t\t</link>\n",
            "\t\t\t\t<link name=\"remark\" type=\"link_plain\">\n",
            "\t\t\t\t\t<plain><![CDATA[Project Sync]]></plain>\n",
            "\t\t\t\t</link>\n",
            "\t\t\t</link_list>\n",
            "\t\t</content_template>\n",
            "\t</sysmsgtemplate>\n",
            "</sysmsg>\n",
        );
        assert_eq!(
            stored_notice(official_stored).as_deref(),
            Some("\"Synthetic Member\" changed the group name to \"Project Sync\"")
        );
    }

    #[test]
    fn substituted_user_names_with_angle_brackets_and_tag_like_text_are_preserved() {
        let list = "<link_list>\
            <link name=\"username\" type=\"link_profile\"><memberlist>\
            <member><username>ada</username><nickname><![CDATA[<Ada>]]></nickname></member>\
            </memberlist></link>\
            <link name=\"group\" type=\"link_plain\"><plain><![CDATA[Book <club>]]></plain></link>\
            <link name=\"arrow\" type=\"link_plain\"><plain><![CDATA[Sprint -> Q2]]></plain></link>\
            </link_list>";
        assert_eq!(
            stored_notice(&xml(
                "tmpl_type_profile",
                "\"$username$\" changed the group name to \"$group$\"",
                list
            ))
            .as_deref(),
            Some("\"<Ada>\" changed the group name to \"Book <club>\"")
        );
        assert_eq!(
            stored_notice(&xml(
                "tmpl_type_profile",
                "\"$username$\" changed the group name to \"$arrow$\"",
                list
            ))
            .as_deref(),
            Some("\"<Ada>\" changed the group name to \"Sprint -> Q2\"")
        );
        // Official-written group-prefixed row carrying tag-like member and group names.
        let prefixed = format!(
            "synthetic_room@chatroom:\n{}",
            xml(
                "tmpl_type_profile",
                "\"$username$\" changed the group name to \"$group$\"",
                list
            )
        );
        assert_eq!(
            stored_notice(&prefixed).as_deref(),
            Some("\"<Ada>\" changed the group name to \"Book <club>\"")
        );
    }

    #[test]
    fn leaked_placeholders_and_xml_markup_are_rejected() {
        let list = "<link_list>\
            <link name=\"username\" type=\"link_profile\"><memberlist>\
            <member><username>eve</username><nickname><![CDATA[Eve]]></nickname></member>\
            </memberlist></link>\
            <link name=\"unknown_link\" type=\"link_unknown\"><memberlist>\
            <member><username>eve</username><nickname>Eve</nickname></member>\
            </memberlist></link>\
            </link_list>";
        for case in [
            xml("tmpl_type_profile", "$5 and $unknown$ for $username$", list),
            xml("tmpl_type_profile", "$5$unknown$ for $username$", list),
            xml(
                "tmpl_type_profile",
                "See <a href=\"https://example.invalid\">details</a>",
                list,
            ),
            xml(
                "tmpl_type_profile",
                "<_wc_custom_link_ href=\"x\">Tap</_wc_custom_link_>",
                list,
            ),
            xml(
                "tmpl_type_other_feature",
                "",
                "<pc_plain><![CDATA[Click <a href=\"x\">here</a>]]></pc_plain>",
            ),
            xml(
                "tmpl_type_other_feature",
                "",
                "<pc_plain><![CDATA[See $missing_token$]]></pc_plain>",
            ),
            xml(
                "tmpl_type_other_feature",
                "",
                "<pc_plain><![CDATA[_wc_custom_link_]]></pc_plain>",
            ),
        ] {
            assert_eq!(stored_notice(&case), None, "{case}");
        }
        // Unknown link type never falls back to reading `<memberlist>`.
        assert_eq!(
            stored_notice(&xml("tmpl_type_profile", "Hi $unknown_link$", list)).as_deref(),
            Some("Hi")
        );
    }

    #[test]
    fn a_sentence_that_repeats_a_long_name_is_refused_early() {
        let links = BTreeMap::from([("a", "x".repeat(8 * 1024))]);
        assert_eq!(fill("$a$!", &links).unwrap().len(), 8 * 1024 + 1);
        assert_eq!(fill(&"$a$".repeat(10_000), &links), None);
    }

    #[test]
    fn other_controls_and_empty_sentences_are_not_notices() {
        for content in [
            "sysmsgtemplate".to_owned(),
            "<sysmsg type=\"paymsg\"><sysmsgtemplate/></sysmsg>".to_owned(),
            "<sysmsg type=\"sysmsgtemplate\"><sysmsgtemplate/></sysmsg>".to_owned(),
            xml("tmpl_type_profile", "  ", ""),
        ] {
            assert_eq!(stored_notice(&content), None, "{content}");
        }
    }
}
