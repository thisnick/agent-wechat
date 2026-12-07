use super::*;

/// A text-only note declaration, bound to the exact separately uploaded body.
/// This object contains no URL to fetch and no publicly writable raw XML.
pub struct UploadedTextNote {
    source_id: String,
    client_id: String,
    body_id: String,
    created: u32,
    document: NoteDocumentUpload,
    head256: [u8; 16],
    summary: Option<NoteSummary>,
}

struct NoteSummary {
    id: String,
    text: zeroize::Zeroizing<String>,
}

impl UploadedTextNote {
    /// Correlate the CDN receipt with the exact bytes that were approved for
    /// upload. The client ID and resource identifiers are stable for one attempt.
    pub fn bind(
        document: &TextNoteDocument,
        uploaded: NoteDocumentUpload,
        client_id: String,
        source_id: String,
        body_id: String,
        summary_id: String,
        created: u32,
    ) -> Result<Self> {
        validate_note_identity(&client_id, &source_id, &body_id, Some(&summary_id), created)?;
        ensure!(
            uploaded.bytes as usize == document.html.len()
                && uploaded.md5 == crate::crypto::md5_array(document.html()),
            "Favorite note document differs from the uploaded source"
        );
        Ok(Self {
            source_id,
            client_id,
            body_id,
            created,
            document: uploaded,
            head256: head256(document.html()),
            summary: Some(NoteSummary {
                id: summary_id,
                text: zeroize::Zeroizing::new(document.summary.clone()),
            }),
        })
    }

    pub(in crate::favorites) fn encode(&self, base: Vec<u8>, own: &str) -> Result<Vec<u8>> {
        self.encode_with_media(base, own, "")
    }

    fn encode_with_media(&self, base: Vec<u8>, own: &str, attachments: &str) -> Result<Vec<u8>> {
        use super::mutation::escape;
        validate_note_owner(own)?;
        let mut description = zeroize::Zeroizing::new(String::new());
        let mut summary_row = zeroize::Zeroizing::new(String::new());
        if let Some(summary) = &self.summary {
            let text = zeroize::Zeroizing::new(escape(&summary.text));
            write!(description, "<desc>{}</desc>", text.as_str())?;
            write!(summary_row, "<dataitem datatype=\"1\" dataid=\"{}\" htmlid=\"-1\"><datadesc>{}</datadesc></dataitem>", summary.id, text.as_str())?;
        }
        let xml = zeroize::Zeroizing::new(format!(
            concat!(
                "<favitem type=\"18\"><ctrlflag>127</ctrlflag><version>1</version>{description}",
                "<source sourcetype=\"6\" sourceid=\"{source}\"><fromusr>{owner}</fromusr><createtime>{created}</createtime></source>",
                "<datalist><dataitem datatype=\"8\" dataid=\"{body_id}\" htmlid=\"{role}\">",
                "<datafmt>htm</datafmt><cdn_dataurl>{file_id}</cdn_dataurl><cdn_datakey>{key}</cdn_datakey>",
                "<fullmd5>{md5}</fullmd5><head256md5>{head256}</head256md5><fullsize>{len}</fullsize></dataitem>",
                "{summary_row}{attachments}</datalist></favitem>"
            ),
            description = description.as_str(),
            source = self.source_id,
            owner = escape(own),
            created = self.created,
            body_id = self.body_id,
            role = DOCUMENT_ROLE,
            file_id = escape(&self.document.file_id),
            key = zeroize::Zeroizing::new(hex::encode(self.document.aes_key)).as_str(),
            md5 = digest(self.document.md5),
            head256 = digest(self.head256),
            len = self.document.bytes,
            summary_row = summary_row.as_str(),
            attachments = attachments,
        ));
        ensure!(
            xml.len() <= MAX_DOCUMENT,
            "Favorite note declaration exceeds limit"
        );
        super::mutation::add_note_request(base, &self.client_id, &self.source_id, xml.as_bytes())
    }

    /// Correlate a fresh account-scoped detail with this specific note after a
    /// server acknowledgement. This checks metadata, not rendition or playback.
    pub fn matches_readback(&self, detail: &Detail, expected_id: u32, own: &str) -> bool {
        if detail.deleted
            || expected_id == 0
            || detail.id != expected_id
            || detail.content.len() > MAX_DOCUMENT
        {
            return false;
        }
        self.valid_readback(&detail.content, own).is_some()
    }

    fn valid_readback(&self, raw: &[u8], own: &str) -> Option<()> {
        let doc = parse_readback(raw, 256)?;
        self.valid_readback_root(doc.root_element(), own)
    }

    fn valid_readback_root(&self, root: roxmltree::Node<'_, '_>, own: &str) -> Option<()> {
        let source = unique_child(root, "source")?;
        if !root.has_tag_name("favitem")
            || root.attribute("type") != Some("18")
            || source.attribute("sourcetype") != Some("6")
            || source.attribute("sourceid") != Some(self.source_id.as_str())
            || unique_child(source, "fromusr")?.text()? != own
        {
            return None;
        }
        let mut resources = unique_child(root, "datalist")?
            .children()
            .filter(|n| n.has_tag_name("dataitem") && n.attribute("htmlid") == Some(DOCUMENT_ROLE));
        let body = resources.next()?;
        if resources.next().is_some()
            || body.attribute("datatype") != Some("8")
            || body.attribute("dataid") != Some(self.body_id.as_str())
        {
            return None;
        }
        match unique_child(body, "datafmt")?.text()? {
            "htm" | ".htm" => {}
            _ => return None,
        }
        let md5 = unique_child(body, "fullmd5")?.text()?;
        let bytes = unique_child(body, "fullsize")?
            .text()?
            .parse::<u32>()
            .ok()?;
        let locator = unique_child(body, "cdn_dataurl")?.text()?;
        let mut key = zeroize::Zeroizing::new([0u8; 16]);
        hex::decode_to_slice(
            unique_child(body, "cdn_datakey")?.text()?,
            key.as_mut_slice(),
        )
        .ok()?;
        (md5.eq_ignore_ascii_case(&digest(self.document.md5))
            && bytes == self.document.bytes
            && locator == self.document.file_id
            && crate::crypto::constant_time_eq(key.as_slice(), &self.document.aes_key))
        .then_some(())
    }
}

/// An offline mixed-note declaration. Every resource is bound to a completed
/// receipt, but constructing this model never prepares or sends a transfer
/// or favorite write.
pub struct UploadedMixedNote {
    note: UploadedTextNote,
    objects: Vec<BoundMixedNoteObject>,
}

enum BoundMixedNoteObject {
    Transfer(UploadedMixedNoteAttachment),
    Location {
        html_id: String,
        data_id: String,
        location: FavoriteNoteLocation,
    },
}

fn note_location_data_id(source_id: &str, html_id: &str) -> String {
    let scope = format!("wechat-favorite-note-location-v1\0{source_id}\0{html_id}");
    hex::encode(&crate::crypto::sha256_array(scope.as_bytes())[..16])
}

/// Identifiers and creation time for one mixed-note registration. Binding the
/// completed uploads validates these together against the note's content.
pub struct MixedNoteIdentity {
    /// Decimal id of the add-item request.
    pub client_id: String,
    /// Identity of the favorite source.
    pub source_id: String,
    /// Identity of the uploaded HTML body.
    pub body_id: String,
    /// Identity of the summary, or empty when the document has none.
    pub summary_id: String,
    /// Creation timestamp for the source.
    pub created: u32,
}

impl UploadedMixedNote {
    /// Validate the uploaded body and the complete, ordered reference list.
    /// Only a typed structured note can omit attachment receipts entirely.
    /// With no authored text both summary fields are omitted. The caller may
    /// pass an empty summary ID in that case; no placeholder is synthesized.
    pub fn bind(
        document: &MixedNoteDocument,
        uploaded: NoteDocumentUpload,
        attachments: Vec<UploadedMixedNoteAttachment>,
        identity: MixedNoteIdentity,
    ) -> Result<Self> {
        let MixedNoteIdentity {
            client_id,
            source_id,
            body_id,
            summary_id,
            created,
        } = identity;
        let reserved_summary_id =
            (document.summary.is_some() || !summary_id.is_empty()).then_some(summary_id.as_str());
        validate_note_identity(
            &client_id,
            &source_id,
            &body_id,
            reserved_summary_id,
            created,
        )?;
        ensure!(
            uploaded.bytes as usize == document.html.len()
                && uploaded.md5 == crate::crypto::md5_array(document.html())
                && !uploaded.file_id.starts_with('/')
                && uploaded.aes_key != [0; 16],
            "Mixed favorite note body differs from the uploaded source"
        );
        ensure!(
            attachments.len() == document.media.len()
                && (!attachments.is_empty() || document.has_structured_blocks()),
            "Incomplete mixed favorite note media"
        );
        let mut data_ids = BTreeSet::from([source_id.clone(), body_id.clone()]);
        data_ids.extend(reserved_summary_id.map(str::to_owned));
        let mut locators = BTreeSet::from([uploaded.file_id.as_str()]);
        for (reference, attachment) in document.media.iter().zip(&attachments) {
            ensure!(
                reference == &attachment.reference
                    && data_ids.insert(attachment.data_id.clone())
                    && locators.insert(&attachment.original.receipt.file_id),
                "Mismatched or repeated mixed favorite note attachment"
            );
            if let MixedNoteAttachmentMetadata::Visual(thumbnail) = &attachment.metadata {
                ensure!(
                    locators.insert(&thumbnail.0.file_id),
                    "Repeated mixed favorite note thumbnail"
                );
            }
        }
        let mut objects = Vec::with_capacity(document.objects.len());
        let mut attachments = attachments.into_iter();
        for object in &document.objects {
            let bound = match object {
                MixedNoteObject::Transfer => BoundMixedNoteObject::Transfer(
                    attachments
                        .next()
                        .ok_or_else(|| anyhow::anyhow!("Missing matched favorite attachment"))?,
                ),
                MixedNoteObject::Location { html_id, location } => {
                    let data_id = note_location_data_id(&source_id, html_id);
                    ensure!(
                        data_ids.insert(data_id.clone()),
                        "Repeated favorite location datum identity"
                    );
                    BoundMixedNoteObject::Location {
                        html_id: html_id.clone(),
                        data_id,
                        location: location.clone(),
                    }
                }
            };
            objects.push(bound);
        }
        ensure!(
            attachments.next().is_none(),
            "Unmatched favorite attachment"
        );
        Ok(Self {
            note: UploadedTextNote {
                source_id,
                client_id,
                body_id,
                created,
                document: uploaded,
                head256: head256(document.html()),
                summary: document.summary.as_ref().map(|text| NoteSummary {
                    id: summary_id,
                    text: text.clone(),
                }),
            },
            objects,
        })
    }

    // Only the guarded registration path can encode an already-reconciled
    // mixed declaration; generic favorite changes do not accept raw notes.
    pub(crate) fn encode_registration(&self, base: Vec<u8>, own: &str) -> Result<Vec<u8>> {
        let mut attachments = zeroize::Zeroizing::new(String::new());
        for object in &self.objects {
            match object {
                BoundMixedNoteObject::Transfer(attachment) => {
                    attachment.append_xml(&mut attachments)?
                }
                BoundMixedNoteObject::Location {
                    html_id,
                    data_id,
                    location,
                } => {
                    location.append_xml(&mut attachments, html_id, data_id)?;
                }
            }
        }
        self.note.encode_with_media(base, own, &attachments)
    }

    /// Compare an authorized readback with the exact body, summary and
    /// ordered receipts. A metadata match does not confirm rendition.
    pub fn matches_readback(&self, detail: &Detail, expected_id: u32, own: &str) -> bool {
        if detail.deleted
            || expected_id == 0
            || detail.id != expected_id
            || detail.content.len() > MAX_DOCUMENT
        {
            return false;
        }
        self.valid_readback(&detail.content, own).is_some()
    }

    fn valid_readback(&self, raw: &[u8], own: &str) -> Option<()> {
        let doc = parse_readback(raw, 1024)?;
        let root = doc.root_element();
        self.note.valid_readback_root(root, own)?;
        if xml_value(unique_child(root, "source")?, "createtime")?
            .parse::<u32>()
            .ok()?
            != self.note.created
        {
            return None;
        }
        let datalist = unique_child(root, "datalist")?;
        let locations = self
            .objects
            .iter()
            .filter(|object| matches!(object, BoundMixedNoteObject::Location { .. }))
            .count();
        if locations != 0
            && (!note_location_scope(root, datalist, locations)
                || datalist.attribute("count").is_some_and(|count| {
                    count
                        != (1 + usize::from(self.note.summary.is_some()) + self.objects.len())
                            .to_string()
                }))
        {
            return None;
        }
        let mut rows = datalist.children().filter(roxmltree::Node::is_element);
        let body = rows.next()?;
        if !body.has_tag_name("dataitem")
            || body.attribute("htmlid") != Some(DOCUMENT_ROLE)
            || !xml_value(body, "head256md5")?.eq_ignore_ascii_case(&digest(self.note.head256))
        {
            return None;
        }
        if let Some(expected) = &self.note.summary {
            let summary = rows.next()?;
            if !summary.has_tag_name("dataitem")
                || summary.attribute("htmlid") != Some("-1")
                || summary.attribute("datatype") != Some("1")
                || summary.attribute("dataid") != Some(expected.id.as_str())
                || xml_value(summary, "datadesc")? != expected.text.as_str()
                || xml_value(root, "desc")? != expected.text.as_str()
            {
                return None;
            }
        } else if root.children().any(|node| node.has_tag_name("desc")) {
            return None;
        }
        for object in &self.objects {
            let row = rows.next()?;
            let attachment = match object {
                BoundMixedNoteObject::Transfer(attachment) => attachment,
                BoundMixedNoteObject::Location {
                    html_id,
                    data_id,
                    location,
                } => {
                    location.matches_row(row, html_id, data_id)?;
                    continue;
                }
            };
            let fmt = xml_value(row, "datafmt")?;
            if !row.has_tag_name("dataitem")
                || row.attribute("htmlid") != Some(attachment.reference.html_id.as_str())
                || row.attribute("datatype") != Some(attachment.reference.kind.datatype())
                || row.attribute("dataid") != Some(attachment.data_id.as_str())
                || fmt.strip_prefix('.').unwrap_or(fmt) != attachment.original.format.datafmt()
            {
                return None;
            }
            check_resource(
                row,
                &attachment.original.receipt,
                [
                    "cdn_dataurl",
                    "cdn_datakey",
                    "fullsize",
                    "fullmd5",
                    "head256md5",
                ],
            )?;
            match &attachment.metadata {
                MixedNoteAttachmentMetadata::Visual(thumbnail) => check_resource(
                    row,
                    &thumbnail.0,
                    [
                        "cdn_thumburl",
                        "cdn_thumbkey",
                        "thumbfullsize",
                        "thumbfullmd5",
                        "thumbhead256md5",
                    ],
                )?,
                MixedNoteAttachmentMetadata::File { title } => {
                    let name = unique_child(row, "datatitle")?;
                    let mut name_text = name.children();
                    if !name_text
                        .next()
                        .is_some_and(|node| node.is_text() && node.text() == Some(title.as_str()))
                        || name_text.next().is_some()
                        || name.attributes().len() != 0
                        || name.tag_name().namespace().is_some()
                        || row
                            .children()
                            .filter(roxmltree::Node::is_element)
                            .any(|node| {
                                let tag = node.tag_name().name();
                                tag.starts_with("thumb") || tag.starts_with("cdn_thumb")
                            })
                    {
                        return None;
                    }
                }
            }
        }
        rows.next().is_none().then_some(())
    }
}

pub(super) fn check_resource(
    row: roxmltree::Node<'_, '_>,
    receipt: &MixedNoteFileReceipt,
    [locator, key, size, full_hash, head_hash]: [&str; 5],
) -> Option<()> {
    let mut decoded = zeroize::Zeroizing::new([0u8; 16]);
    hex::decode_to_slice(xml_value(row, key)?, decoded.as_mut_slice()).ok()?;
    (xml_value(row, locator)? == receipt.file_id
        && crate::crypto::constant_time_eq(decoded.as_slice(), &receipt.aes_key)
        && xml_value(row, size)?.parse::<u32>().ok()? == receipt.bytes
        && xml_value(row, full_hash)?.eq_ignore_ascii_case(&digest(receipt.md5))
        && xml_value(row, head_hash)?.eq_ignore_ascii_case(&digest(receipt.head256)))
    .then_some(())
}

pub(super) fn parse_readback(raw: &[u8], nodes_limit: u32) -> Option<roxmltree::Document<'_>> {
    roxmltree::Document::parse_with_options(
        std::str::from_utf8(raw).ok()?,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit,
            ..Default::default()
        },
    )
    .ok()
}

pub(super) fn xml_value<'a, 'input: 'a>(
    parent: roxmltree::Node<'a, 'input>,
    name: &str,
) -> Option<&'a str> {
    let child = unique_child(parent, name)?;
    if child.children().any(|node| node.is_element()) {
        return None;
    }
    child.text()
}

/// The outcome after the service has acknowledged a favorite save or replacement.
/// Errors during the write, including an unknown outcome, are returned
/// separately and must be handled by the caller's persistent write fence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoteRegistration {
    /// The same signed-in account returned the expected favorite declaration.
    Confirmed {
        /// Confirmed favorite item identifier.
        id: u32,
    },
    /// The server acknowledged the write, but readback did not corroborate it.
    /// Do not repeat the write; read only this ID on the same account.
    AwaitingReadback {
        /// Acknowledged favorite item identifier awaiting readback.
        id: u32,
    },
}

pub(super) fn unique_child<'a, 'input: 'a>(
    parent: roxmltree::Node<'a, 'input>,
    name: &str,
) -> Option<roxmltree::Node<'a, 'input>> {
    let mut rows = parent.children().filter(|node| node.has_tag_name(name));
    let node = rows.next()?;
    rows.next().is_none().then_some(node)
}
