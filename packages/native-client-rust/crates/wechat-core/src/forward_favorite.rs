//! Build a native chat note from a complete, owned Favorites entry. Only
//! presentation fields cross the boundary. Each file gets a fresh chat upload.
use super::*;
use crate::xml_writer::XmlWriter;
use wechat_protocol::favorites::parse_favorite_note;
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

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct NotePart {
    pub(super) data_id: String,
    html_id: String,
    datatype: String,
    fields: Vec<(String, String)>,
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
            note.is_editable() && note.own_username == own,
            codes::UNSUPPORTED_FAVORITE_NOTE
        );
        let doc = parse_xml_bounded(xml, MAX_FORWARD_APP_MSG_XML_BYTES)
            .context(codes::UNSUPPORTED_FAVORITE_NOTE)?;
        let list = xml_child(doc.root_element(), "datalist")
            .context(codes::FAVORITE_DETAILS_INCOMPLETE)?;
        let items = list
            .children()
            .filter(|n| n.has_tag_name("dataitem"))
            .map(NotePart::parse)
            .collect::<Result<Vec<_>>>()?;
        ensure!(
            items
                .first()
                .is_some_and(|p| p.html_id == "WeNoteHtmlFile" && p.datatype == "8"),
            codes::UNSUPPORTED_FAVORITE_NOTE
        );
        // Image-only notes omit the text abstract.
        let preview = items
            .iter()
            .find(|p| p.datatype == "1")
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
            self.items.iter().all(|i| i.datatype == "1"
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

impl NotePart {
    fn parse(item: roxmltree::Node<'_, '_>) -> Result<Self> {
        let attr = |k: &str| {
            item.attribute(k)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
                .context(codes::FAVORITE_DETAILS_INCOMPLETE)
        };
        let datatype = attr("datatype")?;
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
        let part = Self {
            data_id: attr("dataid")?,
            html_id: attr("htmlid")?,
            datatype,
            fields,
        };
        if part.kind()?.is_some() {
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

    pub(super) fn kind(&self) -> Result<Option<MediaKind>> {
        Ok(match self.datatype.as_str() {
            "1" => None,
            "2" => Some(MediaKind::Image),
            "4" => Some(MediaKind::Video),
            "8" => Some(MediaKind::File),
            _ => bail!(codes::UNSUPPORTED_FAVORITE_NOTE),
        })
    }
    pub(super) fn name(&self) -> &str {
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
                ("datatype", &self.datatype),
            ],
            |w| {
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
