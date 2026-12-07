use super::*;

/// Maximum IDs in a single reviewed batch-delete request.
pub const BATCH_DELETE_LIMIT: usize = 10;

/// Maximum items in one reviewed, non-atomic tag addition workflow.
pub const BATCH_TAG_LIMIT: usize = 10;
const MAX_TAGS: usize = 12;

/// Outcome of updating tags for one item in a batch tag addition workflow.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FavoriteTagBatchStatus {
    /// Server confirmed the updated tag set.
    Confirmed,
    /// Item already had the requested tags.
    Unchanged,
    /// Server rejected the update cleanly.
    Rejected,
    /// Skipped because a preceding item stopped the batch.
    NotSubmitted,
    /// Outcome is uncertain after transport/timeout; manual reconciliation needed.
    NeedsReview,
}

/// The only supported cloud favorite changes. Every request is scoped to
/// the owning account and called with a pre-handoff confirmation fence.
pub enum Write {
    /// Delete a single favorite item by identifier.
    Delete {
        /// Target favorite item identifier.
        id: u32,
    },
    /// Replace or append tags on an existing favorite item.
    Tags {
        /// Target favorite item identifier.
        id: u32,
        /// Full tag list to persist on the item.
        tags: Vec<String>,
    },
    /// Update an existing text favorite item.
    EditText {
        /// Target favorite item identifier.
        id: u32,
        /// Updated `<favitem>` XML payload.
        revised_xml: String,
    },
    /// Update an existing link favorite item.
    EditLink {
        /// Target favorite item identifier.
        id: u32,
        /// Updated `<favitem>` XML payload.
        revised_xml: String,
    },
    /// Register a text-only note after its separate body upload completed.
    SaveNote(std::sync::Arc<UploadedTextNote>),
    /// Create a new link favorite item.
    SaveLink {
        /// Caller-supplied idempotency client identifier.
        client_id: String,
        /// Link title.
        title: String,
        /// Normalized web URL.
        address: String,
        /// Creation timestamp in Unix seconds.
        created: u32,
    },
    /// Create a new plain-text favorite item.
    SaveText {
        /// Caller-supplied idempotency client identifier.
        client_id: String,
        /// Plain-text body content.
        text: String,
        /// Creation timestamp in Unix seconds.
        created: u32,
    },
}

impl Write {
    pub(crate) const DELETE_CGI: u16 = 403;
    pub(crate) const DELETE_PATH: &str = "/cgi-bin/micromsg-bin/batchdelfavitem";

    pub(crate) fn is_inline_save(&self) -> bool {
        matches!(self, Self::SaveText { .. } | Self::SaveLink { .. })
    }

    pub(crate) fn existing_update_id(&self) -> Option<u32> {
        match self {
            Self::Tags { id, .. } | Self::EditText { id, .. } | Self::EditLink { id, .. }
                if *id > 0 =>
            {
                Some(*id)
            }
            _ => None,
        }
    }

    pub(crate) fn matches_existing_update(&self, detail: &Detail, sequence: u32) -> bool {
        if self.existing_update_id() != Some(detail.id)
            || detail.deleted
            || detail.sequence <= sequence
        {
            return false;
        }
        match self {
            Self::Tags { tags, .. } => exact_batch_tags(&detail.content).as_ref() == Some(tags),
            Self::EditText { revised_xml, .. } | Self::EditLink { revised_xml, .. } => {
                super::note_revision::same_update_xml(revised_xml, &detail.content)
            }
            _ => false,
        }
    }

    /// Confirm just the new item acknowledged for this intent. An ID alone
    /// does not prove the service retained the reviewed content and owner.
    pub fn matches_inline_readback(&self, detail: &Detail, id: u32, owner: &str) -> bool {
        self.inline_readback(detail, id, owner).is_some()
    }

    fn inline_readback(&self, detail: &Detail, id: u32, owner: &str) -> Option<()> {
        use roxmltree::{Document, ParsingOptions};
        let (kind, source_id, created) = match self {
            Self::SaveText {
                client_id, created, ..
            } => ("1", client_id, created),
            Self::SaveLink {
                client_id, created, ..
            } => ("5", client_id, created),
            _ => return None,
        };
        if id == 0
            || detail.id != id
            || detail.deleted
            || detail.sequence == 0
            || !(1..=64 * 1024).contains(&detail.content.len())
        {
            return None;
        }
        let doc = Document::parse_with_options(
            std::str::from_utf8(&detail.content).ok()?,
            ParsingOptions {
                allow_dtd: false,
                nodes_limit: 1024,
                ..Default::default()
            },
        )
        .ok()?;
        let root = doc.root_element();
        if root.tag_name().namespace().is_some()
            || !root.has_tag_name("favitem")
            || scope_attribute(root, "type")? != kind
        {
            return None;
        }
        let source = inline_child(root, "source")?;
        if scope_attribute(source, "sourcetype")? != "6"
            || inline_source_id(source)? != source_id.as_str()
            || inline_scalar(source, "fromusr")? != owner
            || inline_scalar(source, "tousr")? != owner
            || inline_scalar(source, "createtime")? != created.to_string()
        {
            return None;
        }
        match self {
            Self::SaveText { text, .. } => {
                normalized_xml_eq(inline_scalar(root, "desc")?, text).then_some(())
            }
            Self::SaveLink { title, address, .. } => {
                let web = inline_child(root, "weburlitem")?;
                (normalized_xml_eq(inline_scalar(root, "title")?, title)
                    && normalized_xml_eq(inline_scalar(web, "pagetitle")?, title)
                    && inline_scalar(source, "link")? == address.as_str()
                    && inline_scalar(web, "clean_url")? == address.as_str())
                .then_some(())
            }
            _ => None,
        }
    }

    pub(crate) fn route(&self) -> (u16, &'static str) {
        match self {
            Self::Delete { .. } => (Self::DELETE_CGI, Self::DELETE_PATH),
            Self::Tags { .. } | Self::EditText { .. } | Self::EditLink { .. } => {
                (426, "/cgi-bin/micromsg-bin/modfavitem")
            }
            Self::SaveText { .. } | Self::SaveLink { .. } | Self::SaveNote(_) => {
                (401, "/cgi-bin/micromsg-bin/addfavitem")
            }
        }
    }

    pub(crate) fn encode(&self, base: &[u8], own: &str) -> Result<Vec<u8>> {
        let base = p::bytes(1, base);
        match self {
            Self::Delete { id } => batch_request_bytes(base, &[*id]),
            Self::Tags { id, tags } => {
                ensure!(*id != 0, "Invalid favorite id");
                let mut unique = BTreeSet::new();
                ensure!(
                    tags.len() <= MAX_TAGS && tags.iter().all(|t| tag_value(t) && unique.insert(t)),
                    "Invalid favorite tags"
                );
                let mut value = String::new();
                for tag in tags {
                    value.push_str("<tag>");
                    value.push_str(&escape(tag));
                    value.push_str("</tag>");
                }
                let index = p::message(&[p::uint(1, 4), p::uint(2, 0)])?;
                let object = p::message(&[
                    p::bytes(1, b"favitem.taglist"),
                    p::bytes(3, value.as_bytes()),
                    p::uint(4, 1),
                ])?;
                p::message(&[
                    base,
                    p::uint(2, (*id).into()),
                    p::uint(3, 1),
                    p::bytes(4, &index),
                    p::uint(5, 1),
                    p::bytes(6, &object),
                ])
            }
            Self::EditText { id, revised_xml } | Self::EditLink { id, revised_xml } => {
                ensure!(
                    *id != 0
                        && revised_xml.len() <= 32 * 1024
                        && revised_xml.starts_with("<favitem"),
                    "Invalid favorite edit"
                );
                let index = p::message(&[p::uint(1, 1), p::uint(2, 0)])?;
                p::message(&[
                    base,
                    p::uint(2, (*id).into()),
                    p::uint(3, 1),
                    p::bytes(4, &index),
                    p::uint(5, 0),
                    p::bytes(7, revised_xml.as_bytes()),
                ])
            }
            Self::SaveNote(note) => note.encode(base, own),
            Self::SaveText {
                client_id,
                text,
                created,
            } => {
                ensure!(
                    text.len() <= 8192 && !text.trim().is_empty() && safe_xml_text(text),
                    "Invalid favorite text"
                );
                save_request(
                    base,
                    client_id,
                    own,
                    *created,
                    FavoriteXmlParts {
                        kind: 1,
                        header: &format!("<desc>{}</desc>", escape(text)),
                        source_content: "",
                        footer: "",
                    },
                )
            }
            Self::SaveLink {
                client_id,
                title,
                address,
                created,
            } => {
                ensure!(
                    !title.trim().is_empty() && title.len() <= 256 && safe_xml_text(title),
                    "Invalid favorite title"
                );
                let address = favorite_web_address(address)?;
                let title = escape(title);
                let address = escape(&address);
                save_request(
                    base,
                    client_id,
                    own,
                    *created,
                    FavoriteXmlParts {
                        kind: 5,
                        header: &format!("<title>{title}</title>"),
                        source_content: &format!("<link>{address}</link>"),
                        footer: &format!("<weburlitem><pagetitle>{title}</pagetitle><clean_url>{address}</clean_url></weburlitem>"),
                    },
                )
            }
        }
    }

    pub(crate) fn decode(&self, raw: &[u8]) -> Result<u32> {
        let f = favorite_write_fields(raw)?;
        match self {
            Self::Delete { id } => {
                let codes = delete_receipt_codes(&f, &[*id])?;
                let code = *codes
                    .get(id)
                    .ok_or_else(|| anyhow::anyhow!("Missing favorite delete result"))?;
                ServiceRejected::check(Service::Favorites, code)?;
                Ok(*id)
            }
            Self::Tags { id, .. } | Self::EditText { id, .. } | Self::EditLink { id, .. } => {
                Ok(*id)
            }
            Self::SaveText { .. } | Self::SaveLink { .. } | Self::SaveNote(_) => {
                new_favorite_id(&f)
            }
        }
    }

    /// Decode only a complete receipt for the exact requested selection.
    /// Individual failures are distinguishable from malformed replies or
    /// a nonzero common service return.
    pub(crate) fn decode_batch_delete(raw: &[u8], ids: &[u32]) -> Result<Vec<(u32, bool)>> {
        let fields = favorite_write_fields(raw)?;
        let codes = delete_receipt_codes(&fields, ids)?;
        ids.iter()
            .map(|id| {
                let code = *codes
                    .get(id)
                    .ok_or_else(|| anyhow::anyhow!("Missing favorite delete result"))?;
                Ok((*id, code == 0))
            })
            .collect()
    }
}

fn tag_value(value: &str) -> bool {
    (1..=80).contains(&value.len())
        && value.trim() == value
        && safe_xml_text(value)
        && !value.contains(['\n', '\r', '\t', ',', '，'])
}

fn exact_batch_tag(value: &str) -> bool {
    tag_value(value)
        && !value.chars().any(|ch| {
            ch.is_control()
                || matches!(
                    ch,
                    '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{206f}' | '\u{feff}'
                )
        })
}

pub(crate) fn valid_batch_tag_additions(tags: &[String]) -> bool {
    (1..=MAX_TAGS).contains(&tags.len()) && tags.iter().all(|tag| exact_batch_tag(tag))
}

pub(crate) fn additive_tags(mut tags: Vec<String>, additions: &[String]) -> Option<Vec<String>> {
    for addition in additions {
        if !tags.contains(addition) {
            if tags.len() >= MAX_TAGS {
                return None;
            }
            tags.push(addition.clone());
        }
    }
    Some(tags)
}

/// Prove the exact existing ordered tag strings before using the native
/// full taglist replacement operation. Never treat unsupported metadata as
/// an empty list (notably unresolved tag IDs).
pub(crate) fn exact_batch_tags(raw: &[u8]) -> Option<Vec<String>> {
    use roxmltree::{Document, Node, ParsingOptions};
    if !(1..=2 * 1024 * 1024).contains(&raw.len()) {
        return None;
    }
    let doc = Document::parse_with_options(
        std::str::from_utf8(raw).ok()?,
        ParsingOptions {
            allow_dtd: false,
            nodes_limit: 16_384,
            ..Default::default()
        },
    )
    .ok()?;
    let root = doc.root_element();
    if root.tag_name().namespace().is_some() || !root.has_tag_name("favitem") {
        return None;
    }
    fn whitespace(node: Node<'_, '_>) -> bool {
        node.is_text()
            && node.text().is_some_and(|text| {
                text.bytes()
                    .all(|b| matches!(b, b' ' | b'\r' | b'\n' | b'\t'))
            })
    }
    let mut list = None;
    let mut id_list = None;
    for node in root.descendants().filter(Node::is_element) {
        let name = node.tag_name().name();
        if name.eq_ignore_ascii_case("tagidlist") {
            if name != "tagidlist"
                || node.tag_name().namespace().is_some()
                || node.parent() != Some(root)
                || node.attributes().len() != 0
                || !node.children().all(whitespace)
                || id_list.replace(node).is_some()
            {
                return None;
            }
        } else if name.eq_ignore_ascii_case("taglist") {
            if name != "taglist"
                || node.tag_name().namespace().is_some()
                || node.parent() != Some(root)
                || node.attributes().len() != 0
                || list.replace(node).is_some()
            {
                return None;
            }
        } else if name.eq_ignore_ascii_case("tag") && node.parent() == Some(root) {
            return None;
        }
    }
    let mut tags = Vec::new();
    let Some(list) = list else {
        return Some(tags);
    };
    let mut seen = BTreeSet::new();
    for node in list.children() {
        if whitespace(node) {
            continue;
        }
        if tags.len() >= MAX_TAGS
            || !node.is_element()
            || node.tag_name().namespace().is_some()
            || !node.has_tag_name("tag")
            || node.attributes().len() != 0
        {
            return None;
        }
        let mut children = node.children();
        let text = children.next().filter(Node::is_text)?.text()?;
        if children.next().is_some() || !exact_batch_tag(text) || !seen.insert(text) {
            return None;
        }
        tags.push(text.to_owned());
    }
    Some(tags)
}

fn favorite_write_fields(raw: &[u8]) -> Result<Vec<p::Field>> {
    let fields = p::decode(raw)?;
    let base = p::decode(p::data(&fields, 1)?)?;
    ServiceRejected::check(Service::Favorites, i32_field(&base, 1)?)?;
    Ok(fields)
}

fn delete_receipt_codes(fields: &[p::Field], ids: &[u32]) -> Result<BTreeMap<u32, i32>> {
    ensure!(
        opt_u32(fields, 2)? == Some(u32::try_from(ids.len())?),
        "Incomplete favorite delete reply"
    );
    let expected = ids.iter().copied().collect::<BTreeSet<_>>();
    ensure!(
        expected.len() == ids.len() && !expected.contains(&0),
        "Invalid favorite delete selection"
    );
    let mut returned = BTreeMap::new();
    for blob in records(fields, 3) {
        let item = p::decode(blob?)?;
        let id = u32::try_from(p::scalar(&item, 2)?)?;
        ensure!(expected.contains(&id), "Unexpected favorite delete result");
        let code = i32_field(&item, 1)?;
        ensure!(
            returned.insert(id, code).is_none(),
            "Duplicate favorite delete result"
        );
    }
    ensure!(
        returned.len() == expected.len(),
        "Incomplete favorite delete reply"
    );
    Ok(returned)
}

pub(super) fn scope_attribute<'a>(node: roxmltree::Node<'a, '_>, name: &str) -> Option<&'a str> {
    let mut matches = node.attributes().filter(|attr| attr.name() == name);
    let attr = matches.next()?;
    (attr.namespace().is_none() && matches.next().is_none()).then(|| attr.value())
}

pub(super) fn inline_child<'a, 'i: 'a>(
    parent: roxmltree::Node<'a, 'i>,
    name: &str,
) -> Option<roxmltree::Node<'a, 'i>> {
    let mut matches = parent
        .children()
        .filter(|node| node.is_element() && node.tag_name().name() == name);
    let node = matches.next()?;
    (node.tag_name().namespace().is_none() && matches.next().is_none()).then_some(node)
}

pub(super) fn inline_scalar<'a>(parent: roxmltree::Node<'a, '_>, name: &str) -> Option<&'a str> {
    let node = inline_child(parent, name)?;
    let mut children = node.children();
    let text = children.next()?;
    (node.attributes().len() == 0 && text.is_text() && children.next().is_none())
        .then(|| text.text())
        .flatten()
}

pub(super) fn inline_source_id<'a>(source: roxmltree::Node<'a, '_>) -> Option<&'a str> {
    // The standalone request uses a child; the native XML writer can
    // serialize the identity as an attribute. Never accept both or pick a
    // value from a namespaced/duplicate field.
    let has_attribute = source.attributes().any(|attr| attr.name() == "sourceid");
    let has_child = source
        .children()
        .any(|node| node.is_element() && node.tag_name().name() == "sourceid");
    match (has_attribute, has_child) {
        (true, false) => scope_attribute(source, "sourceid"),
        (false, true) => inline_scalar(source, "sourceid"),
        _ => None,
    }
}

fn normalized_xml_eq(read: &str, authored: &str) -> bool {
    read == authored
        || authored.contains('\r') && read == authored.replace("\r\n", "\n").replace('\r', "\n")
}

pub(crate) fn add_reply(raw: &[u8]) -> Result<u32> {
    let fields = p::decode(raw)?;
    let base = p::decode(p::data(&fields, 1)?)?;
    ServiceRejected::check(Service::Favorites, i32_field(&base, 1)?)?;
    new_favorite_id(&fields)
}

fn new_favorite_id(fields: &[p::Field]) -> Result<u32> {
    opt_u32(fields, 2)?
        .filter(|id| *id != 0)
        .ok_or_else(|| anyhow::anyhow!("Missing new favorite id"))
}

// Only used to encode a receipt-bound type-18 note declaration. This helper
// neither enqueues a write nor assigns a transport to an offline declaration.
pub(super) fn add_note_request(
    base: Vec<u8>,
    client_id: &str,
    source_id: &str,
    xml: &[u8],
) -> Result<Vec<u8>> {
    p::message(&[
        base,
        p::bytes(2, client_id.as_bytes()),
        p::uint(3, 18),
        p::uint(4, 6),
        p::bytes(5, source_id.as_bytes()),
        p::bytes(6, xml),
    ])
}

struct FavoriteXmlParts<'a> {
    kind: u64,
    header: &'a str,
    source_content: &'a str,
    footer: &'a str,
}

fn save_request(
    base: Vec<u8>,
    client_id: &str,
    own: &str,
    created: u32,
    parts: FavoriteXmlParts<'_>,
) -> Result<Vec<u8>> {
    let FavoriteXmlParts {
        kind,
        header,
        source_content,
        footer,
    } = parts;
    ensure!(
        !client_id.is_empty()
            && client_id.len() <= 32
            && client_id.bytes().all(|b| b.is_ascii_digit()),
        "Invalid favorite client id"
    );
    ensure!(
        !own.is_empty() && own.len() <= 256 && safe_xml_text(own) && created != 0,
        "Invalid favorite source"
    );
    let user = escape(own);
    let xml = format!(
        "<favitem type=\"{kind}\" version=\"1\">{header}<source sourcetype=\"6\"><sourceid>{client_id}</sourceid><fromusr>{user}</fromusr><tousr>{user}</tousr>{source_content}<createtime>{created}</createtime></source>{footer}</favitem>"
    );
    p::message(&[
        base,
        p::bytes(2, client_id.as_bytes()),
        p::uint(3, kind),
        p::uint(4, 6),
        // The add-item builder copies source.sourceid into field 5 and
        // the serialized favorite XML into field 6 (both are strings).
        p::bytes(5, client_id.as_bytes()),
        p::bytes(6, xml.as_bytes()),
    ])
}

/// Admit only a normal external HTTP(S) address. No request is made here.
pub fn favorite_web_address(raw: &str) -> Result<String> {
    let scheme = raw.split_once("://").map(|(scheme, _)| scheme);
    ensure!(
        scheme.is_some_and(|value| value.eq_ignore_ascii_case("https") || value.eq_ignore_ascii_case("http"))
            && !raw.contains('\\')
            && !raw.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
            && safe_xml_text(raw),
        "Invalid favorite web address"
    );
    let authority = raw
        .split_once("://")
        .unwrap()
        .1
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    ensure!(
        !authority.is_empty() && !authority.contains('@'),
        "Invalid favorite web authority"
    );
    crate::media::validate_shared_link_url(raw)?;
    Ok(raw.to_owned())
}

pub(super) fn safe_xml_text(value: &str) -> bool {
    value.chars().all(|c| matches!(c, '\t' | '\n' | '\r' | ' '..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..='\u{10ffff}'))
}

pub(super) fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
