//! The few `<favitem>` fields the official client copies into `fav_db_item`
//! columns and tag links. Everything else stays in the stored XML.
use crate::{ProfileError, Result};
use quick_xml::{events::Event, Reader};

const MAX_ELEMENTS: usize = 100_000;
const MAX_DEPTH: usize = 64;

/// The `<version>` element of a `<favitem>` document.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum XmlVersion {
    /// No `<version>` element was present.
    #[default]
    Absent,
    /// A `<version>` element with this unsigned 32-bit value.
    Valid(u32),
    /// A `<version>` element whose text is not a `u32`.
    Invalid,
}

/// Fields read from one `<favitem>` document.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct FavoriteFields {
    /// `<favitem><version>`, as parsed for edit gating.
    pub version: XmlVersion,
    /// The `sourceid` attribute of `<source>`, as the official client writes
    /// it, else a `<source><sourceid>` element, else empty.
    pub source_id: String,
    /// `<source><fromusr>`, or empty.
    pub from_user: String,
    /// `<source><realchatname>`, or empty.
    pub real_chat_name: String,
    /// `<tagidlist><tagid>` values in document order. Values that are not a
    /// tag ID (empty, not a number, negative or 0) are left out; the element
    /// bound above caps how many there can be.
    pub tag_ids: Vec<u32>,
}

fn bad<E>(_: E) -> ProfileError {
    ProfileError::InvalidMetadata
}

pub(super) fn parse(xml: &str) -> Result<FavoriteFields> {
    let mut reader = Reader::from_str(xml);
    let mut stack: Vec<String> = Vec::new();
    let mut text = String::new();
    let mut out = FavoriteFields::default();
    let mut elements = 0;
    let mut roots = 0;
    let mut source_id_attribute = None;
    loop {
        match reader.read_event().map_err(bad)? {
            Event::DocType(_) => return Err(ProfileError::InvalidMetadata),
            event @ (Event::Start(_) | Event::Empty(_)) => {
                let (Event::Start(element) | Event::Empty(element)) = &event else {
                    continue;
                };
                elements += 1;
                if elements > MAX_ELEMENTS || stack.len() >= MAX_DEPTH {
                    return Err(ProfileError::ResourceLimit);
                }
                let name = std::str::from_utf8(element.name().as_ref())
                    .map_err(|_| ProfileError::InvalidMetadata)?
                    .to_string();
                if stack.is_empty() {
                    roots += 1;
                    if roots != 1 || name != "favitem" {
                        return Err(ProfileError::InvalidMetadata);
                    }
                }
                if name == "source" && stack.len() == 1 {
                    // The official client writes the source ID as an
                    // attribute of `<source>`.
                    for attribute in element.attributes() {
                        let attribute = attribute.map_err(bad)?;
                        if attribute.key.as_ref() == b"sourceid" {
                            let raw = std::str::from_utf8(&attribute.value).map_err(bad)?;
                            let value = quick_xml::escape::unescape(raw).map_err(bad)?;
                            source_id_attribute = Some(value.into_owned());
                        }
                    }
                }
                text.clear();
                // An empty element has no End event and no text.
                if matches!(event, Event::Start(_)) {
                    stack.push(name);
                }
            }
            Event::Text(e) => {
                let raw = e.xml_content().map_err(bad)?;
                text.push_str(&quick_xml::escape::unescape(&raw).map_err(bad)?);
            }
            Event::CData(e) => text.push_str(&e.decode().map_err(bad)?),
            Event::GeneralRef(e) => {
                let name = e.decode().map_err(bad)?;
                text.push_str(&quick_xml::escape::unescape(&format!("&{name};")).map_err(bad)?);
            }
            Event::End(_) => {
                let leaf = std::mem::take(&mut text);
                match stack.join("/").as_str() {
                    "favitem/version" => {
                        out.version = match leaf.trim().parse::<u32>() {
                            Ok(version) => XmlVersion::Valid(version),
                            Err(_) => XmlVersion::Invalid,
                        };
                    }
                    "favitem/source/sourceid" => out.source_id = leaf,
                    "favitem/source/fromusr" => out.from_user = leaf,
                    "favitem/source/realchatname" => out.real_chat_name = leaf,
                    "favitem/tagidlist/tagid" => {
                        // A tag ID that can't be read is skipped: a side field
                        // never rejects the item's details.
                        if let Some(id) = leaf.trim().parse::<u32>().ok().filter(|id| *id != 0) {
                            out.tag_ids.push(id);
                        }
                    }
                    _ => {}
                }
                stack.pop().ok_or(ProfileError::InvalidMetadata)?;
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if roots != 1 || !stack.is_empty() {
        return Err(ProfileError::InvalidMetadata);
    }
    if let Some(source_id) = source_id_attribute {
        out.source_id = source_id;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_source_fields_and_tag_ids() {
        // Synthetic document in the shape of an official text favorite.
        let xml = "<favitem type=\"1\"><desc>a &amp; b</desc><source sourcetype=\"1\">\
                   <fromusr>wxid_synthetic</fromusr><realchatname></realchatname>\
                   <sourceid>123&#52;</sourceid></source>\
                   <tagidlist><tagid>7</tagid><tagid> 4294967295 </tagid></tagidlist></favitem>";
        let fields = parse(xml).unwrap();
        assert_eq!(
            fields,
            FavoriteFields {
                version: XmlVersion::Absent,
                source_id: "1234".into(),
                from_user: "wxid_synthetic".into(),
                real_chat_name: String::new(),
                tag_ids: vec![7, u32::MAX],
            }
        );
    }

    #[test]
    fn reads_xml_version_values() {
        assert_eq!(
            parse("<favitem type=\"18\"><version>3</version></favitem>")
                .unwrap()
                .version,
            XmlVersion::Valid(3)
        );
        assert_eq!(
            parse("<favitem type=\"18\"><version> 0 </version></favitem>")
                .unwrap()
                .version,
            XmlVersion::Valid(0)
        );
        assert_eq!(
            parse("<favitem type=\"18\"/>").unwrap().version,
            XmlVersion::Absent
        );
        assert_eq!(
            parse("<favitem type=\"18\"><version>bad</version></favitem>")
                .unwrap()
                .version,
            XmlVersion::Invalid
        );
    }

    #[test]
    fn reads_the_source_id_attribute() {
        // Synthetic document in the shape of the official client's text
        // favorite, whose `<source>` carries the source ID as an attribute.
        let xml = "<favitem type=\"1\"><ctrlflag>0</ctrlflag><version>0</version><desc>x</desc>\
                   <source sourcetype=\"21\" sourceid=\"wxid_peer#4000000000000000001\">\
                   <fromusr>wxid_peer</fromusr><tousr>wxid_peer</tousr>\
                   <realchatname>wxid_self</realchatname><msgid>4000000000000000001</msgid>\
                   <createtime>1800000000</createtime></source><taglist></taglist>\
                   <tagidlist></tagidlist><startype>0</startype><starbizkey></starbizkey></favitem>";
        let fields = parse(xml).unwrap();
        assert_eq!(fields.source_id, "wxid_peer#4000000000000000001");
        assert_eq!(fields.from_user, "wxid_peer");
        assert_eq!(fields.real_chat_name, "wxid_self");
        let escaped = parse(
            "<favitem><source sourceid=\"a&amp;b\"><sourceid>c</sourceid></source></favitem>",
        );
        assert_eq!(escaped.unwrap().source_id, "a&b");
    }

    #[test]
    fn skips_tag_ids_that_are_not_tag_ids() {
        let xml = "<favitem><source><sourceid>s</sourceid></source><tagidlist>\
                   <tagid>x</tagid><tagid></tagid><tagid/><tagid>-3</tagid><tagid>0</tagid>\
                   <tagid>4294967296</tagid><tagid>12</tagid></tagidlist></favitem>";
        let fields = parse(xml).unwrap();
        assert_eq!((fields.source_id.as_str(), fields.tag_ids), ("s", vec![12]));
    }

    #[test]
    fn refuses_other_roots_and_doctypes() {
        assert!(parse("<msg/>").is_err());
        assert!(parse("<favitem/><favitem/>").is_err());
        assert!(parse("<!DOCTYPE favitem><favitem/>").is_err());
        assert!(parse("<favitem><source>").is_err());
        assert_eq!(parse("<favitem/>").unwrap(), FavoriteFields::default());
    }
}
