//! Build a native chat note from a complete, owned Favorites entry. Only
//! presentation fields cross the boundary. Each file gets a fresh chat upload.
use super::*;
use crate::runtime::favorite_data_type as data_type;
use crate::xml_writer::XmlWriter;
use wechat_protocol::favorites::{parse_favorite_note, NOTE_BODY_HTML_ID, NOTE_MEDIA_LIMIT};
use wechat_protocol::media::{UploadedMedia, MAX_NATIVE_UPLOAD_BYTES};

const FAVORITE_NOTE_TYPE: i32 = 18;
const NOTE_CARD_SUBTYPE: u32 = 24;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct NoteCard {
    pub(super) id: u32,
    pub(super) version_hash: String,
    preview: String,
    edited: u32,
    pub(super) items: Vec<NotePart>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
#[repr(i32)]
enum PartKind {
    Text = data_type::TEXT,
    Image = data_type::IMAGE,
    Recording = data_type::VOICE,
    Video = data_type::VIDEO,
    Location = data_type::LOCATION,
    File = data_type::FILE,
}

impl TryFrom<String> for PartKind {
    type Error = anyhow::Error;

    fn try_from(value: String) -> Result<Self> {
        let code = value
            .parse::<i32>()
            .context(codes::UNSUPPORTED_FAVORITE_NOTE)?;
        ensure!(code.to_string() == value, codes::UNSUPPORTED_FAVORITE_NOTE);
        match code {
            data_type::TEXT => Ok(Self::Text),
            data_type::IMAGE => Ok(Self::Image),
            data_type::VOICE => Ok(Self::Recording),
            data_type::VIDEO => Ok(Self::Video),
            data_type::LOCATION => Ok(Self::Location),
            data_type::FILE => Ok(Self::File),
            _ => bail!(codes::UNSUPPORTED_FAVORITE_NOTE),
        }
    }
}

impl From<PartKind> for String {
    fn from(kind: PartKind) -> Self {
        (kind as i32).to_string()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct NotePart {
    pub(super) data_id: String,
    html_id: String,
    datatype: PartKind,
    fields: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    location: Vec<(String, String)>,
}

pub(super) fn plan(
    id: u32,
    reader: &wechat_profile::ProfileReader,
    own: &str,
    op: &str,
    created_at: u32,
) -> Result<ForwardStepPlan> {
    let item = reader
        .favorite_item(id)?
        .context(codes::FAVORITE_NOT_FOUND)?;
    ensure!(
        item.item_type == FAVORITE_NOTE_TYPE,
        codes::FAVORITE_NOT_A_NOTE
    );
    ensure!(
        item.sync_status == Some(wechat_profile::FavoriteSyncStatus::Complete),
        codes::FAVORITE_DETAILS_INCOMPLETE
    );
    let note = NoteCard::parse(id, &item.content, own)?;
    Ok(ForwardStepPlan {
        index: 0,
        kind: "message".into(),
        source_message_ids: vec![],
        client_id: format!("fwd_{}_0", op.replace('-', "")),
        payload: ForwardStepPayload::AppMsg {
            subtype: NOTE_CARD_SUBTYPE,
            wire_xml: String::new(),
            summary: "[Note]".into(),
            created_at,
            pending: None,
            favorite: Some(note),
        },
    })
}

impl NoteCard {
    fn parse(id: u32, xml: &str, own: &str) -> Result<Self> {
        let note = parse_favorite_note(xml)
            .map_err(|_| anyhow::anyhow!(codes::UNSUPPORTED_FAVORITE_NOTE))?;
        ensure!(
            !own.is_empty()
                && note.own_username == own
                && note.body_items == 1
                && (note.body_format.is_empty() || note.body_format.eq_ignore_ascii_case(".htm"))
                && note.title.is_empty()
                && note.other_fields.is_empty()
                && note.control_flags == "127"
                && note.source_type == "6"
                && !note.source_id.is_empty()
                && note.media_items <= NOTE_MEDIA_LIMIT,
            codes::UNSUPPORTED_FAVORITE_NOTE
        );
        let doc = parse_xml_bounded(xml, MAX_FORWARD_APP_MSG_XML_BYTES)
            .context(codes::UNSUPPORTED_FAVORITE_NOTE)?;
        let mut lists = doc
            .root_element()
            .children()
            .filter(|n| n.has_tag_name("datalist"));
        let list = lists.next().context(codes::FAVORITE_DETAILS_INCOMPLETE)?;
        ensure!(lists.next().is_none(), codes::UNSUPPORTED_FAVORITE_NOTE);
        let items = list
            .children()
            .filter(|n| n.is_element())
            .map(NotePart::parse)
            .collect::<Result<Vec<_>>>()?;
        ensure!(
            items
                .first()
                .is_some_and(|p| p.html_id == NOTE_BODY_HTML_ID && p.datatype == PartKind::File),
            codes::UNSUPPORTED_FAVORITE_NOTE
        );
        let mut ids = std::collections::HashSet::new();
        let mut anchors = std::collections::HashSet::new();
        for (index, part) in items.iter().enumerate() {
            ensure!(ids.insert(&part.data_id), codes::UNSUPPORTED_FAVORITE_NOTE);
            if part.datatype == PartKind::Text {
                ensure!(part.html_id == "-1", codes::UNSUPPORTED_FAVORITE_NOTE);
            } else if index != 0 {
                ensure!(
                    part.html_id
                        .strip_prefix("WeNote_")
                        .is_some_and(|suffix| suffix.parse::<u32>().is_ok())
                        && anchors.insert(&part.html_id),
                    codes::UNSUPPORTED_FAVORITE_NOTE
                );
            }
        }
        // Image-only notes omit the text abstract.
        let preview = items
            .iter()
            .find(|p| p.datatype == PartKind::Text)
            .and_then(|p| p.field("datadesc"))
            .unwrap_or_default()
            .chars()
            .take(200)
            .collect();
        Ok(Self {
            id,
            version_hash: digest(xml.as_bytes()),
            preview,
            edited: note.created_at,
            items,
        })
    }

    pub(super) fn wire(&self, own: &str) -> Result<String> {
        ensure!(
            self.items.iter().all(|i| i.kind().is_none()
                || i.field("cdndataurl").is_some() && i.field("cdndatakey").is_some()),
            codes::FORWARD_MEDIA_UNAVAILABLE
        );
        let mut record = XmlWriter::new();
        record.element("recordinfo", &[], |w| {
            w.text_element("info", &self.preview);
            w.element(
                "datalist",
                &[("count", &self.items.len().to_string())],
                |w| {
                    for item in &self.items {
                        item.write(w);
                    }
                },
            );
            w.text_element("edittime", &self.edited.to_string());
            w.text_element("desc", &self.preview);
            w.text_element("fromscene", "2");
        });
        let mut app = XmlWriter::new();
        app.element("appmsg", &[("appid", ""), ("sdkver", "0")], |w| {
            w.text_element("title", "");
            w.text_element("des", &self.preview);
            w.text_element("type", &NOTE_CARD_SUBTYPE.to_string());
            w.text_element("url", "https://support.weixin.qq.com/update/");
            w.empty_element("appattach", &[]);
            w.text_element("recorditem", &record.into_string());
        });
        let (_, wire) = forward_app_msg_xml(own, &app.into_string())?;
        Ok(wire)
    }
}

fn location_fields(item: roxmltree::Node<'_, '_>) -> Result<Vec<(String, String)>> {
    let loc = xml_child(item, "locitem").context(codes::FAVORITE_DETAILS_INCOMPLETE)?;
    let mut fields = Vec::new();
    for (key, limit) in [("lng", 180.0), ("lat", 90.0)] {
        let value = xml_field(loc, key).context(codes::FAVORITE_DETAILS_INCOMPLETE)?;
        ensure!(
            value.parse::<f64>().is_ok_and(|x| x.abs() <= limit),
            codes::UNSUPPORTED_FAVORITE_NOTE
        );
        fields.push((key.to_owned(), value));
    }
    for key in ["scale", "label", "poiname", "poiid", "isfrompoilist"] {
        if let Some(value) = xml_field(loc, key) {
            fields.push((key.to_owned(), value));
        }
    }
    Ok(fields)
}

impl NotePart {
    fn parse(item: roxmltree::Node<'_, '_>) -> Result<Self> {
        ensure!(
            item.has_tag_name("dataitem"),
            codes::UNSUPPORTED_FAVORITE_NOTE
        );
        let attr = |k: &str| {
            item.attribute(k)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
                .context(codes::FAVORITE_DETAILS_INCOMPLETE)
        };
        let datatype = PartKind::try_from(attr("datatype")?)?;
        let fields = [
            "datafmt",
            "fullmd5",
            "head256md5",
            "datadesc",
            "datatitle",
            "duration",
        ]
        .into_iter()
        .filter_map(|k| xml_field(item, k).map(|v| (k.to_string(), v)))
        .collect();
        let location = if datatype == PartKind::Location {
            location_fields(item)?
        } else {
            Vec::new()
        };
        let part = Self {
            location,
            data_id: attr("dataid")?,
            html_id: attr("htmlid")?,
            datatype,
            fields,
        };
        if part.datatype == PartKind::Recording {
            ensure!(
                part.field("datafmt") == Some("speex")
                    && part
                        .field("duration")
                        .and_then(|s| s.parse::<u32>().ok())
                        .is_some_and(|d| d > 0),
                codes::UNSUPPORTED_FAVORITE_NOTE
            );
        }
        if part.kind().is_some() {
            let size = xml_field(item, "fullsize")
                .and_then(|s| s.parse::<usize>().ok())
                .context(codes::FAVORITE_DETAILS_INCOMPLETE)?;
            ensure!(
                size > 0 && size <= MAX_NATIVE_UPLOAD_BYTES && part.field("fullmd5").is_some(),
                codes::UNSUPPORTED_FAVORITE_NOTE
            );
        }
        Ok(part)
    }

    fn field(&self, key: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    pub(super) fn kind(&self) -> Option<MediaKind> {
        match self.datatype {
            PartKind::Text | PartKind::Location => None,
            PartKind::Image => Some(MediaKind::Image),
            PartKind::Video => Some(MediaKind::Video),
            PartKind::Recording | PartKind::File => Some(MediaKind::File),
        }
    }
    pub(super) fn name(&self) -> &str {
        if self.datatype == PartKind::Recording {
            return "recording.speex";
        }
        self.field("datatitle").unwrap_or("attachment")
    }
    pub(super) fn verify_digest(&self, md5: &str) -> Result<()> {
        ensure!(
            self.field("fullmd5")
                .is_some_and(|m| m.eq_ignore_ascii_case(md5)),
            codes::MEDIA_INTEGRITY_FAILED
        );
        Ok(())
    }

    pub(super) fn attach(
        &mut self,
        data: &UploadedMedia,
        thumb: Option<&UploadedMedia>,
    ) -> Result<()> {
        self.verify_digest(&data.md5)?;
        for (copy, url, key, size) in [
            (Some(data), "cdndataurl", "cdndatakey", "datasize"),
            (thumb, "cdnthumburl", "cdnthumbkey", "thumbsize"),
        ] {
            if let Some(copy) = copy {
                self.fields
                    .push((url.into(), copy.descriptor.file_id.clone()));
                self.fields.push((
                    key.into(),
                    crate::media::hex_string(&copy.descriptor.aes_key),
                ));
                self.fields
                    .push((size.into(), copy.plaintext_bytes.to_string()));
            }
        }
        Ok(())
    }
    fn write(&self, w: &mut XmlWriter) {
        w.element(
            "dataitem",
            &[
                ("htmlid", &self.html_id),
                ("dataid", &self.data_id),
                ("datatype", &String::from(self.datatype)),
            ],
            |w| {
                if self.datatype == PartKind::Recording {
                    w.text_element("filetype", "5");
                }
                if !self.location.is_empty() {
                    w.element("locitem", &[], |w| {
                        for (k, v) in &self.location {
                            w.text_element(k, v);
                        }
                    });
                }
                for (k, v) in &self.fields {
                    w.text_element(k, v);
                }
            },
        );
    }
}

#[cfg(test)]
#[path = "forward_favorite_tests.rs"]
mod tests;
