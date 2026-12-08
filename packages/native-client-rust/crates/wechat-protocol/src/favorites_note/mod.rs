//! Favorites note creation, media attachment upload packets, and note revision codecs (`addfavitem` / `modfavitem`).
#![allow(dead_code)]

pub(super) use crate::{protobuf as p, Service, ServiceRejected};
pub(super) use anyhow::{ensure, Result};
pub(super) use std::collections::BTreeSet;

mod crypto;
pub use crypto::{SnsCdnRsaPublicKey, SnsCdnUploadKey};

#[path = "safe_route.rs"]
pub(super) mod safe_route;
pub use safe_route::*;

#[path = "upload_profile.rs"]
pub(super) mod upload_profile;
pub use upload_profile::*;

#[path = "stream_integrity.rs"]
pub(super) mod stream_integrity;
pub use stream_integrity::*;

#[path = "storage_packet.rs"]
pub(super) mod storage_packet;
pub use storage_packet::*;

#[path = "note_doc.rs"]
mod note_doc;
#[path = "note_upload.rs"]
pub(super) mod note_upload;
pub use note_doc::*;
pub use note_upload::*;

#[path = "revision.rs"]
mod revision;
#[path = "revision_ops.rs"]
pub(super) mod revision_ops;
pub use revision::*;
pub use revision_ops::decode_ack;

/// Decoded favorite item detail used by note location and revision helpers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Detail {
    /// Server favorite item ID.
    pub id: u32,
    /// Server update sequence number.
    pub sequence: u32,
    /// Last update Unix timestamp in seconds.
    pub updated: u32,
    /// Whether the item is marked deleted.
    pub deleted: bool,
    /// Raw favorite XML bytes (`fav_object`).
    pub content: Vec<u8>,
}

pub(crate) fn i32_field(fields: &[p::Field], tag: u32) -> Result<i32> {
    match p::optional(fields, tag)? {
        Some(p::Value::Varint(v)) => Ok(i32::try_from(*v as i64)?),
        _ => anyhow::bail!("Missing i32 field {tag}"),
    }
}

pub(crate) fn opt_u32(fields: &[p::Field], tag: u32) -> Result<Option<u32>> {
    match p::optional(fields, tag)? {
        Some(p::Value::Varint(v)) => Ok(Some(u32::try_from(*v)?)),
        None => Ok(None),
        _ => anyhow::bail!("Invalid u32 field {tag}"),
    }
}

pub(crate) fn opt_bytes(fields: &[p::Field], tag: u32) -> Result<Option<&[u8]>> {
    p::optional_data(fields, tag)
}

pub(crate) fn safe_xml_text(value: &str) -> bool {
    value.chars().all(|c| {
        matches!(
            c,
            '\t' | '\n' | '\r' | ' '..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..='\u{10ffff}'
        )
    })
}

pub(crate) fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub(crate) fn add_note_request(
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

pub(crate) fn add_reply(raw: &[u8]) -> Result<u32> {
    let fields = p::decode(raw)?;
    let base = p::decode(p::data(&fields, 1)?)?;
    ServiceRejected::check(Service::Favorites, i32_field(&base, 1)?)?;
    opt_u32(&fields, 2)?
        .filter(|id| *id != 0)
        .ok_or_else(|| anyhow::anyhow!("Missing new favorite id"))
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

pub(super) fn favorite_web_address(raw: &str) -> Result<String> {
    let scheme = raw.split_once("://").map(|(scheme, _)| scheme);
    ensure!(
        scheme.is_some_and(|value| {
            value.eq_ignore_ascii_case("https") || value.eq_ignore_ascii_case("http")
        }) && !raw.contains('\\')
            && !raw.chars().any(|c| {
                c.is_whitespace()
                    || c.is_control()
                    || matches!(
                        c,
                        '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
                    )
            })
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
    crate::media::link_thumbnail::validate_shared_link_url(raw)?;
    Ok(raw.to_owned())
}
