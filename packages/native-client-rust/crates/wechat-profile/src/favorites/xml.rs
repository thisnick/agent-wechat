//! The few `<favitem>` fields the official client copies into `fav_db_item`
//! columns and tag links. Everything else stays in the stored XML.
use crate::{ProfileError, Result};
use quick_xml::{events::Event, Reader};

const MAX_ELEMENTS: usize = 100_000;
const MAX_DEPTH: usize = 64;
const MAX_TAGS: usize = 1_000;

/// Fields read from one `<favitem>` document.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct FavoriteFields {
    /// `<source><sourceid>`, or empty.
    pub source_id: String,
    /// `<source><fromusr>`, or empty.
    pub from_user: String,
    /// `<source><realchatname>`, or empty.
    pub real_chat_name: String,
    /// `<tagidlist><tagid>` values in document order.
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
                    "favitem/source/sourceid" => out.source_id = leaf,
                    "favitem/source/fromusr" => out.from_user = leaf,
                    "favitem/source/realchatname" => out.real_chat_name = leaf,
                    "favitem/tagidlist/tagid" => {
                        if out.tag_ids.len() >= MAX_TAGS {
                            return Err(ProfileError::ResourceLimit);
                        }
                        out.tag_ids.push(
                            leaf.trim()
                                .parse()
                                .map_err(|_| ProfileError::InvalidMetadata)?,
                        );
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
                source_id: "1234".into(),
                from_user: "wxid_synthetic".into(),
                real_chat_name: String::new(),
                tag_ids: vec![7, u32::MAX],
            }
        );
    }

    #[test]
    fn refuses_other_roots_bad_tag_ids_and_doctypes() {
        assert!(parse("<msg/>").is_err());
        assert!(parse("<favitem/><favitem/>").is_err());
        assert!(parse("<favitem><tagidlist><tagid>x</tagid></tagidlist></favitem>").is_err());
        assert!(parse("<!DOCTYPE favitem><favitem/>").is_err());
        assert!(parse("<favitem><source>").is_err());
        assert_eq!(parse("<favitem/>").unwrap(), FavoriteFields::default());
    }
}
