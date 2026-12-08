use super::note_doc::*;
use super::*;
use std::fmt::Write as _;

/// One standalone image or video declaration tied to separately confirmed
/// original and JPEG thumbnail transfers, never a note or raw XML payload.
pub struct UploadedFavoriteChatMedia {
    source: FavoriteDirectChatMediaSource,
    client_id: String,
    data_id: String,
    original: MixedNoteOriginalUpload,
    thumbnail: MixedNoteThumbnailUpload,
}

impl UploadedFavoriteChatMedia {
    /// Bind separately confirmed original and JPEG thumbnail CDN receipts to a direct-chat media declaration.
    pub fn bind(
        source: FavoriteDirectChatMediaSource,
        client_id: String,
        data_id: String,
        original: MixedNoteOriginalUpload,
        thumbnail: MixedNoteThumbnailUpload,
    ) -> Result<Self> {
        let created = source.created.to_string();
        ensure!(
            is_hex_id(&data_id)
                && client_id.len() <= 32
                && client_id
                    .strip_suffix(created.as_str())
                    .is_some_and(|nonce| {
                        !nonce.starts_with('0')
                            && nonce.bytes().all(|byte| byte.is_ascii_digit())
                            && nonce.parse::<u64>().is_ok_and(|value| value > 0)
                    })
                && matches!(
                    original.format,
                    MixedNoteMediaFormat::Jpeg
                        | MixedNoteMediaFormat::Png
                        | MixedNoteMediaFormat::Mp4
                )
                && original.receipt.file_id != thumbnail.0.file_id,
            "Invalid favorite chat-media contract or resource roles"
        );
        Ok(Self {
            source,
            client_id,
            data_id,
            original,
            thumbnail,
        })
    }

    pub(crate) fn encode_registration(&self, base: &[u8], own: &str) -> Result<Vec<u8>> {
        use super::escape;
        let (from, to, real, identity) = self.source.native_source(own).ok_or_else(|| {
            anyhow::anyhow!("Favorite chat source does not match signed-in account")
        })?;
        let kind = self.original.format.kind().datatype();
        let original = &self.original.receipt;
        let thumb = &self.thumbnail.0;
        let key = zeroize::Zeroizing::new(hex::encode(original.aes_key));
        let thumb_key = zeroize::Zeroizing::new(hex::encode(thumb.aes_key));
        let xml = zeroize::Zeroizing::new(format!(
            concat!(
                "<favitem type=\"{kind}\"><ctrlflag>0</ctrlflag><version>0</version>",
                "<source sourcetype=\"21\" sourceid=\"{source_id}\"><fromusr>{from}</fromusr>",
                "<tousr>{to}</tousr><realchatname>{real}</realchatname><msgid>{message}</msgid>",
                "<createtime>{created}</createtime></source>",
                "<datalist><dataitem datatype=\"{kind}\" dataid=\"{data_id}\" datasourceid=\"{source_id}\">",
                "<datafmt>{datafmt}</datafmt><thumbfullsize>{thumb_len}</thumbfullsize>",
                "<cdn_dataurl>{file_id}</cdn_dataurl><cdn_datakey>{key}</cdn_datakey>",
                "<cdn_thumburl>{thumb_id}</cdn_thumburl><cdn_thumbkey>{thumb_key}</cdn_thumbkey>",
                "<head256md5>{head}</head256md5><fullmd5>{md5}</fullmd5>",
                "<thumbhead256md5>{thumb_head}</thumbhead256md5><thumbfullmd5>{thumb_md5}</thumbfullmd5>",
                "<fullsize>{len}</fullsize></dataitem></datalist></favitem>"
            ),
            kind = kind,
            source_id = escape(&identity),
            from = from,
            to = to,
            real = real,
            message = self.source.server_id,
            created = self.source.created,
            data_id = self.data_id,
            datafmt = self.original.format.datafmt(),
            thumb_len = thumb.bytes,
            file_id = escape(&original.file_id),
            key = key.as_str(),
            thumb_id = escape(&thumb.file_id),
            thumb_key = thumb_key.as_str(),
            head = digest(original.head256),
            md5 = digest(original.md5),
            thumb_head = digest(thumb.head256),
            thumb_md5 = digest(thumb.md5),
            len = original.bytes,
        ));
        super::p::message(&[
            super::p::bytes(1, base),
            super::p::bytes(2, self.client_id.as_bytes()),
            super::p::uint(3, if kind == "2" { 2 } else { 4 }),
            super::p::uint(4, 21),
            super::p::bytes(5, identity.as_bytes()),
            super::p::bytes(6, xml.as_bytes()),
        ])
    }

    /// Compare the exact acknowledged direct-chat original and thumbnail
    /// with a fresh detail from the same account. No transfer occurs.
    pub fn matches_readback(&self, detail: &Detail, id: u32, own: &str) -> bool {
        id > 0
            && detail.id == id
            && !detail.deleted
            && detail.sequence > 0
            && (1..=64 * 1024).contains(&detail.content.len())
            && self.valid_readback(&detail.content, own).is_some()
    }

    fn valid_readback(&self, raw: &[u8], own: &str) -> Option<()> {
        use super::{inline_child, inline_scalar, inline_source_id, scope_attribute};
        const ORIGINAL: [&str; 5] = [
            "cdn_dataurl",
            "cdn_datakey",
            "fullsize",
            "fullmd5",
            "head256md5",
        ];
        const THUMBNAIL: [&str; 5] = [
            "cdn_thumburl",
            "cdn_thumbkey",
            "thumbfullsize",
            "thumbfullmd5",
            "thumbhead256md5",
        ];
        let (from, to, real, identity) = self.source.native_source(own)?;
        let doc = parse_readback(raw, 1024)?;
        let root = doc.root_element();
        let kind = self.original.format.kind().datatype();
        if !root.has_tag_name("favitem")
            || root.tag_name().namespace().is_some()
            || scope_attribute(root, "type")? != kind
        {
            return None;
        }
        let source = inline_child(root, "source")?;
        if scope_attribute(source, "sourcetype")? != "21"
            || inline_source_id(source)? != identity.as_str()
            || inline_scalar(source, "fromusr")? != from
            || inline_scalar(source, "tousr")? != to
            || inline_scalar(source, "realchatname")? != real
            || inline_scalar(source, "msgid")? != self.source.server_id.to_string()
            || inline_scalar(source, "createtime")? != self.source.created.to_string()
        {
            return None;
        }
        let list = inline_child(root, "datalist")?;
        if !list
            .attributes()
            .all(|attr| attr.namespace().is_none() && attr.name() == "count" && attr.value() == "1")
        {
            return None;
        }
        let row = inline_child(list, "dataitem")?;
        if scope_attribute(row, "datatype")? != kind
            || scope_attribute(row, "dataid")? != self.data_id.as_str()
            || scope_attribute(row, "datasourceid")? != identity.as_str()
            || row.attributes().any(|attr| {
                attr.namespace().is_some() || (attr.name() == "htmlid" && !attr.value().is_empty())
            })
            || !list.children().all(|node| {
                node == row || (node.is_text() && node.text().is_some_and(|s| s.trim().is_empty()))
            })
        {
            return None;
        }
        let fmt = inline_scalar(row, "datafmt")?;
        if fmt.strip_prefix('.').unwrap_or(fmt) != self.original.format.datafmt()
            || root.descendants().any(|node| {
                let name = node.tag_name().name();
                node.is_element()
                    && (((name == "datalist" && node != list)
                        || (name == "dataitem" && node != row))
                        || matches!(
                            name,
                            "cdndataurl"
                                | "cdndatakey"
                                | "datasize"
                                | "cdnthumburl"
                                | "cdnthumbkey"
                        )
                        || ((ORIGINAL.contains(&name) || THUMBNAIL.contains(&name))
                            && (node.parent() != Some(row)
                                || node.tag_name().namespace().is_some()
                                || node.attributes().len() != 0)))
            })
            || (row.children().any(|n| n.has_tag_name("cdn_encryver"))
                && inline_scalar(row, "cdn_encryver")? != "0")
        {
            return None;
        }
        for field in ORIGINAL.into_iter().chain(THUMBNAIL) {
            inline_scalar(row, field)?;
        }
        if inline_scalar(row, "fullsize")? != self.original.receipt.bytes.to_string()
            || inline_scalar(row, "thumbfullsize")? != self.thumbnail.0.bytes.to_string()
        {
            return None;
        }
        check_resource(row, &self.original.receipt, ORIGINAL)?;
        check_resource(row, &self.thumbnail.0, THUMBNAIL)
    }
}

/// One attachment with its exact independently acknowledged resource roles.
pub struct UploadedMixedNoteAttachment {
    reference: MixedNoteMediaRef,
    data_id: String,
    original: MixedNoteOriginalUpload,
    metadata: MixedNoteAttachmentMetadata,
}

enum MixedNoteAttachmentMetadata {
    Visual(MixedNoteThumbnailUpload),
    File { title: String },
}

impl UploadedMixedNoteAttachment {
    /// Associate the exact HTML reference with its two transfer receipts.
    /// The final note binding also rejects reordered or missing references.
    pub fn bind(
        reference: &MixedNoteMediaRef,
        data_id: String,
        original: MixedNoteOriginalUpload,
        thumbnail: MixedNoteThumbnailUpload,
    ) -> Result<Self> {
        ensure!(
            is_hex_id(&data_id)
                && reference.kind == original.format.kind()
                && reference.kind != MixedNoteMediaKind::File
                && original.receipt.file_id != thumbnail.0.file_id,
            "Invalid mixed favorite note reference or receipt roles"
        );
        Ok(Self {
            reference: reference.clone(),
            data_id,
            original,
            metadata: MixedNoteAttachmentMetadata::Visual(thumbnail),
        })
    }

    /// Associate the approved filename and PDF original with a file object.
    /// This role has no thumbnail transfer or public URL.
    pub fn bind_file(
        reference: &MixedNoteMediaRef,
        data_id: String,
        title: String,
        original: MixedNoteOriginalUpload,
    ) -> Result<Self> {
        ensure!(
            is_hex_id(&data_id)
                && reference.kind == MixedNoteMediaKind::File
                && original.format == MixedNoteMediaFormat::Pdf
                && valid_favorite_pdf_name(&title),
            "Invalid mixed favorite note PDF reference or filename"
        );
        Ok(Self {
            reference: reference.clone(),
            data_id,
            original,
            metadata: MixedNoteAttachmentMetadata::File { title },
        })
    }

    pub(super) fn revision_identity(&self) -> (&MixedNoteMediaRef, &str, &str, Option<&str>) {
        let thumbnail = match &self.metadata {
            MixedNoteAttachmentMetadata::Visual(thumbnail) => Some(thumbnail.0.file_id.as_str()),
            MixedNoteAttachmentMetadata::File { .. } => None,
        };
        (
            &self.reference,
            &self.data_id,
            &self.original.receipt.file_id,
            thumbnail,
        )
    }

    pub(super) fn append_xml(&self, output: &mut String) -> Result<()> {
        use super::escape;
        let original = &self.original.receipt;
        let key = zeroize::Zeroizing::new(hex::encode(original.aes_key));
        let thumbnail = match &self.metadata {
            MixedNoteAttachmentMetadata::Visual(thumbnail) => &thumbnail.0,
            MixedNoteAttachmentMetadata::File { title } => {
                write!(
                    output,
                    concat!(
                        "<dataitem datatype=\"8\" dataid=\"{data_id}\" htmlid=\"{html_id}\">",
                        "<datatitle>{title}</datatitle><datafmt>pdf</datafmt>",
                        "<cdn_dataurl>{file_id}</cdn_dataurl><cdn_datakey>{key}</cdn_datakey>",
                        "<head256md5>{head256}</head256md5><fullmd5>{md5}</fullmd5>",
                        "<fullsize>{len}</fullsize></dataitem>"
                    ),
                    data_id = self.data_id,
                    html_id = escape(&self.reference.html_id),
                    title = escape(title),
                    file_id = escape(&original.file_id),
                    key = key.as_str(),
                    head256 = digest(original.head256),
                    md5 = digest(original.md5),
                    len = original.bytes,
                )?;
                return Ok(());
            }
        };
        let thumb_key = zeroize::Zeroizing::new(hex::encode(thumbnail.aes_key));
        write!(
            output,
            concat!(
                "<dataitem datatype=\"{datatype}\" dataid=\"{data_id}\" htmlid=\"{html_id}\">",
                "<datafmt>{datafmt}</datafmt><thumbfullsize>{thumb_len}</thumbfullsize>",
                "<cdn_dataurl>{file_id}</cdn_dataurl><cdn_datakey>{key}</cdn_datakey>",
                "<cdn_thumburl>{thumb_id}</cdn_thumburl><cdn_thumbkey>{thumb_key}</cdn_thumbkey>",
                "<head256md5>{head256}</head256md5><fullmd5>{md5}</fullmd5>",
                "<thumbhead256md5>{thumb_head}</thumbhead256md5><thumbfullmd5>{thumb_md5}</thumbfullmd5>",
                "<fullsize>{len}</fullsize></dataitem>"
            ),
            datatype = self.reference.kind.datatype(),
            data_id = self.data_id,
            html_id = escape(&self.reference.html_id),
            datafmt = self.original.format.datafmt(),
            thumb_len = thumbnail.bytes,
            file_id = escape(&original.file_id),
            key = key.as_str(),
            thumb_id = escape(&thumbnail.file_id),
            thumb_key = thumb_key.as_str(),
            head256 = digest(original.head256),
            md5 = digest(original.md5),
            thumb_head = digest(thumbnail.head256),
            thumb_md5 = digest(thumbnail.md5),
            len = original.bytes,
        )?;
        Ok(())
    }
}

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

pub(super) struct NoteSummary {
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
                && uploaded.md5 == crate::favorites_note::crypto::md5_array(document.html()),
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

    pub(super) fn encode(&self, base: Vec<u8>, own: &str) -> Result<Vec<u8>> {
        self.encode_with_media(base, own, "")
    }

    fn encode_with_media(&self, base: Vec<u8>, own: &str, attachments: &str) -> Result<Vec<u8>> {
        use super::escape;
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
        super::add_note_request(base, &self.client_id, &self.source_id, xml.as_bytes())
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
            && crate::favorites_note::crypto::constant_time_eq(
                key.as_slice(),
                &self.document.aes_key,
            ))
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

pub(super) fn note_location_data_id(source_id: &str, html_id: &str) -> String {
    let scope = format!("wechat-favorite-note-location-v1\0{source_id}\0{html_id}");
    hex::encode(&crate::favorites_note::crypto::sha256_array(scope.as_bytes())[..16])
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
                && uploaded.md5 == crate::favorites_note::crypto::md5_array(document.html())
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
        && crate::favorites_note::crypto::constant_time_eq(decoded.as_slice(), &receipt.aes_key)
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
        /// Confirmed server favorite ID.
        id: u32,
    },
    /// The server acknowledged the write, but readback did not corroborate it.
    /// Do not repeat the write; read only this ID on the same account.
    AwaitingReadback {
        /// Server-acknowledged favorite ID awaiting readback.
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

#[cfg(test)]
#[path = "note_tests.rs"]
mod tests;
