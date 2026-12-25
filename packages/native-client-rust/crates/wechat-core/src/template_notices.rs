//! System notices worded by a template, such as a renamed group, an
//! invitation or a member who joined by QR code.
//!
//! One arrives as a type-10002 `<sysmsg type="sysmsgtemplate">`. Its template
//! holds `$name$` placeholders, and a list of links says what each stands
//! for: members, plain text, or an action such as undoing an invitation. The
//! official Linux 4.1.13.29 client fills the template in from that list.
use crate::quotes::{child, leaf};
use std::collections::BTreeMap;
use wechat_protocol::wire::AddMessage;

const SYSMSG_TYPE: &str = "sysmsgtemplate";
/// The template whose sentence for desktop clients is in `pc_plain`.
const QR_CODE_TEMPLATE: &str = "tmpl_type_profilewithrevokeqrcode";
const MAX_XML_BYTES: usize = 64 * 1024;
/// The longest sentence shown.
const MAX_TEXT_BYTES: usize = 16 * 1024;

/// The names of the members in a link, joined by its separator.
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
    let separator = child(link, "separator").and_then(leaf);
    Some(names.join(separator.as_deref().unwrap_or(", ")))
}

/// What a link's placeholder is replaced with. An action, such as undoing an
/// invitation, has no text here.
fn link_text(link: roxmltree::Node<'_, '_>) -> String {
    match link.attribute("type") {
        Some("link_plain") => child(link, "plain").and_then(leaf),
        Some("link_history") => child(link, "title").and_then(leaf),
        _ => members(link),
    }
    .unwrap_or_default()
}

/// Replace each `$name$` that `links` knows. Any other `$` stays. `None` when
/// the sentence is too long to show.
fn fill(template: &str, links: &BTreeMap<&str, String>) -> Option<String> {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find('$') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let known = after
            .find('$')
            .and_then(|end| Some((links.get(&after[..end])?, &after[end + 1..])));
        if let Some((text, next)) = known {
            out.push_str(text);
            rest = next;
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
    let xml = crate::readonly_summaries::strip_xml_prolog(content);
    let doc = crate::readonly_summaries::parse_xml_bounded(xml, MAX_XML_BYTES)?;
    let root = doc.root_element();
    if root.tag_name().name() != "sysmsg"
        || root.tag_name().namespace().is_some()
        || root.attribute("type") != Some(SYSMSG_TYPE)
    {
        return None;
    }
    let content = child(child(root, SYSMSG_TYPE)?, "content_template")?;
    let desktop = (content.attribute("type") == Some(QR_CODE_TEMPLATE))
        .then(|| child(content, "pc_plain").and_then(leaf))
        .flatten()
        .filter(|text| !text.trim().is_empty());
    let text = match desktop {
        Some(text) => text,
        None => {
            let links = child(content, "link_list")
                .into_iter()
                .flat_map(|list| list.children())
                .filter(|node| node.is_element() && node.tag_name().name() == "link")
                .filter_map(|link| Some((link.attribute("name")?, link_text(link))))
                .collect();
            fill(&child(content, "template").and_then(leaf)?, &links)?
        }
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

/// Whether a stored system notice's content is a template notice.
pub(crate) fn is_notice(content: &str) -> bool {
    parse(content).is_some()
}

/// The sentence of a stored template notice.
pub(crate) fn stored_notice(content: &str) -> Option<String> {
    parse(content)
}

#[cfg(test)]
mod tests {
    use super::*;

    // The elements and link types are those of notices WeChat sent; the names
    // and texts are made up.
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
    fn placeholders_are_filled_in_from_the_links() {
        let list = format!(
            "<link_list><link name=\"username\" type=\"link_profile\"><memberlist><member>\
             <username>eve</username><nickname><![CDATA[Eve]]></nickname></member></memberlist>\
             </link><link name=\"remark\" type=\"link_plain\"><plain><![CDATA[Book <club>]]></plain>\
             </link>{MEMBERS}<link name=\"revoke\" type=\"link_revoke\" hidden=\"1\">\
             <title><![CDATA[Undo]]></title></link></link_list>"
        );
        for (template, expected) in [
            (
                "\"$username$\"修改群名为“$remark$”",
                "\"Eve\"修改群名为“Book <club>”",
            ),
            // A name is not filled in again, and an action has no text.
            (
                "你邀请\"$names$\"加入了群聊  $revoke$",
                "你邀请\"Ada $x$ & co、bob\"加入了群聊",
            ),
            (
                "$5 and $unknown$ for $username$",
                "$5 and $unknown$ for Eve",
            ),
        ] {
            assert_eq!(
                stored_notice(&xml("tmpl_type_profile", template, &list)).as_deref(),
                Some(expected)
            );
        }
    }

    #[test]
    fn a_qr_code_notice_uses_its_desktop_sentence() {
        let plain = "<pc_plain><![CDATA[\"Eve\" joined by QR code]]></pc_plain>";
        assert_eq!(
            stored_notice(&xml(QR_CODE_TEMPLATE, "phone text", plain)).as_deref(),
            Some("\"Eve\" joined by QR code")
        );
        for (kind, rest) in [(QR_CODE_TEMPLATE, ""), ("tmpl_type_profile", plain)] {
            assert_eq!(
                stored_notice(&xml(kind, "phone text", rest)).as_deref(),
                Some("phone text")
            );
        }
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
            assert!(!is_notice(&content), "{content}");
        }
    }
}
