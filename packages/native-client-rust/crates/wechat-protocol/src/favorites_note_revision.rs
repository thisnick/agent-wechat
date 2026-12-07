//! A narrowly scoped legacy note replacement, based on a fresh owned detail
//! and verified body receipt. Layout edits only change reviewed attachment rows.
use super::{
    mutation::{escape, safe_xml_text},
    note::{
        favorite_pdf_size, head256, is_hex_id, note_location_scope, opaque_locator,
        valid_favorite_pdf_name, validate_note_owner,
    },
    storage_packet::MAX_MIXED_BODY_PLAINTEXT,
    Detail, FavoriteNoteLocation, MixedNoteMediaKind, MixedNoteMediaRef, NoteDocumentUpload,
    UploadedMixedNoteAttachment,
};
use crate::{crypto, protobuf as p, Service, ServiceRejected};
use anyhow::{anyhow, ensure, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use roxmltree::{Document, Node, ParsingOptions};
use std::{collections::BTreeSet, ops::Range};
use zeroize::Zeroizing;

pub(crate) const CGI: u16 = 426;
pub(crate) const PATH: &str = "/cgi-bin/micromsg-bin/modfavitem";
const MAX_XML: usize = 256 * 1024;
const MAX_SUMMARY: usize = 1024;
const MAX_ASSETS: usize = 16;
const MAX_LAYOUT_BLOCKS: usize = 64;
const MAX_RETAINED_VOICE: u32 = 2 * 1024 * 1024;
const ORIGINAL: [&str; 3] = ["cdn_dataurl", "cdn_datakey", "fullsize"];
const CLASSIC_ORIGINAL: [&str; 3] = ["cdndataurl", "cdndatakey", "datasize"];
const THUMB: [&str; 2] = ["cdn_thumburl", "cdn_thumbkey"];
const CLASSIC_THUMB: [&str; 2] = ["cdnthumburl", "cdnthumbkey"];
const BODY_FIELDS: [&str; 5] = [
    "cdn_dataurl",
    "cdn_datakey",
    "fullsize",
    "fullmd5",
    "head256md5",
];

/// A note revision checked against one owned cloud detail before uploading its
/// edited HTML. Build only from a trusted editor that altered reviewed text in
/// the original authenticated HTML, not from public/raw user markup.
pub struct FavoriteNoteRevision {
    id: u32,
    sequence: u32,
    updated: u32,
    owner: String,
    original_xml: Zeroizing<String>,
    shape: Shape,
    summary: Option<Zeroizing<String>>,
    layout: Option<Layout>,
    todo_prior_locators: Option<Vec<Zeroizing<String>>>,
    link_structure_prior_locators: Option<Vec<Zeroizing<String>>>,
    voice_prior_resources: Option<Vec<PriorResource>>,
    body_id: String,
    summary_id: Option<String>,
    size: u32,
    md5: [u8; 16],
    head: [u8; 16],
    sha256: [u8; 32],
}

struct Shape {
    version: u32,
    version_value: Range<usize>,
    device_value: Option<Range<usize>>,
    device_insert_at: usize,
    description_insert_at: usize,
    summary_row_insert_at: usize,
    summary: Option<SummaryShape>,
    canonical_link_summary_order: bool,
    body_id: Range<usize>,
    body_fields: [Range<usize>; 5],
    prior_ids: BTreeSet<String>,
    media: Vec<OldMedia>,
    datalist_count: Option<Range<usize>>,
    datalist_end: usize,
    old_locator: Zeroizing<String>,
    old_size: u32,
    old_md5: [u8; 16],
}

struct SummaryShape {
    description: Range<usize>,
    row_text: Range<usize>,
    row_id: Range<usize>,
    description_node: Range<usize>,
    row_node: Range<usize>,
}

struct OldMedia {
    html_id: String,
    kind: OldAssetKind,
    range: Range<usize>,
    // Only populated when the entire original-only PDF row was scoped during
    // admission. The source row is still copied verbatim on preservation.
    pdf_locator: Option<Zeroizing<String>>,
}

#[derive(Clone, Copy)]
enum OldAssetKind {
    Transfer(MixedNoteMediaKind),
    Location,
    RetainedVoice,
}

struct PriorResource {
    locator: Zeroizing<String>,
    key: Zeroizing<[u8; 16]>,
}

impl PriorResource {
    fn aliases(&self, locator: &str, key: &[u8; 16]) -> bool {
        self.locator.as_str() == locator || &*self.key == key
    }
}

/// One reviewed attachment in the intended body order. Prior rows can only
/// be reused by exact HTML identity. Transfer additions require independent receipts.
pub enum FavoriteNoteLayoutAsset {
    /// An existing resource on this same note, unchanged apart from position.
    Existing {
        /// Exact authenticated HTML reference, not a public media URL.
        html_id: String,
    },
    /// A newly created resource, not an alias for another old or new asset.
    New {
        /// Typed position and fresh HTML identity from the trusted editor.
        reference: MixedNoteMediaRef,
        /// Fresh legacy datum identity stable for this edit intent.
        data_id: String,
    },
    /// A new location copied from an authenticated standalone Favorite.
    NewLocation {
        /// Zero-based block position in the reviewed HTML.
        block_index: usize,
        /// Fresh native HTML reference, not a map URL.
        html_id: String,
        /// Fresh datum identity stable for this edit intent.
        data_id: String,
        /// Validated native, locator-free location descriptor.
        location: FavoriteNoteLocation,
    },
}

struct Layout {
    rows: Vec<LayoutRow>,
    prior_locators: Vec<Zeroizing<String>>,
}

enum LayoutRow {
    Existing(Range<usize>),
    New(MixedNoteMediaRef, String),
    NewLocation {
        html_id: String,
        data_id: String,
        location: FavoriteNoteLocation,
    },
}

/// A confirmed upload of the exact new body, ready for one guarded in-place
/// write. This is not a generic raw-XML operation and is not retryable.
pub struct FavoriteNoteReplacement {
    revision: FavoriteNoteRevision,
    upload: NoteDocumentUpload,
    additions: Vec<UploadedMixedNoteAttachment>,
}

impl FavoriteNoteRevision {
    /// Check the current favorite is an owned legacy note in the subset that
    /// preserves its existing resources and tags. This makes no request.
    pub fn can_edit(prior: &Detail, owner: &str) -> bool {
        supported(prior, owner).is_ok_and(|(_, shape)| shape.summary.is_some())
    }

    /// Separately admit an owned note with an existing classical SILK row to
    /// a text-only edit. This grants no authority to edit or move a voice row
    /// or to use any of the other note editors.
    pub fn can_replace_text_preserving_voice(prior: &Detail, owner: &str) -> bool {
        voice_text_source(prior, owner).is_ok()
    }

    /// The trusted editor must change only admitted ordinary text spans in
    /// the exact old HTML. Re-register its acknowledged new body, not any of
    /// the old audio bytes. All existing attachment rows are copied verbatim.
    pub fn prepare_text_preserving_voice(
        prior: &Detail,
        owner: &str,
        revised_html: &[u8],
        revised_summary: &str,
        new_body_id: &str,
        new_summary_id: &str,
    ) -> Result<Self> {
        validate_replacement_summary(revised_summary)?;
        let (xml, shape, resources) = voice_text_source(prior, owner)?;
        let mut revision = Self::prepare_checked(
            prior,
            owner,
            revised_html,
            Some(Zeroizing::new(revised_summary.into())),
            new_body_id,
            Some(new_summary_id),
            (xml, shape),
            None,
        )?;
        revision.voice_prior_resources = Some(resources);
        Ok(revision)
    }

    /// Check every existing row is an eligible image, video, original-only PDF
    /// or locator-free location in the supported layout profile.
    pub fn can_edit_layout(prior: &Detail, owner: &str) -> bool {
        supported(prior, owner)
            .and_then(|(xml, shape)| layout_locators(xml, &shape))
            .is_ok()
    }

    /// Admit an owned legacy declaration for a prospective checkbox-only
    /// edit. The trusted editor must separately verify the original HTML and
    /// discover a supported checklist before enabling the action.
    pub fn can_toggle_todos(prior: &Detail, owner: &str) -> bool {
        todo_source(prior, owner).is_ok()
    }

    /// Prepare a checkbox-only edit produced by the trusted editor, which
    /// has verified exact in-place changes to canonical checked bytes in the
    /// authenticated old HTML. Retain both summary fields and the existing
    /// summary datum ID, whether the prior note has a summary or not.
    pub fn prepare_todo_state(
        prior: &Detail,
        owner: &str,
        revised_html: &[u8],
        new_body_id: &str,
    ) -> Result<Self> {
        let (xml, shape, locators) = todo_source(prior, owner)?;
        ensure!(
            revised_html.len() == shape.old_size as usize,
            "Favorite checkbox edit changed the authenticated body length"
        );
        let mut revision = Self::prepare_checked(
            prior,
            owner,
            revised_html,
            None,
            new_body_id,
            None,
            (xml, shape),
            None,
        )?;
        revision.todo_prior_locators = Some(locators);
        Ok(revision)
    }

    /// Prepare a verified in-place checklist label edit, optionally with
    /// reviewed checked-state changes. Rewrite the paired summary, but keep
    /// the checkbox path's attachment alias and newer-sequence protections.
    pub fn prepare_todo_text(
        prior: &Detail,
        owner: &str,
        revised_html: &[u8],
        revised_summary: &str,
        new_body_id: &str,
        new_summary_id: &str,
    ) -> Result<Self> {
        let (_, _, locators) = todo_source(prior, owner)?;
        let mut revision = Self::prepare(
            prior,
            owner,
            revised_html,
            revised_summary,
            new_body_id,
            new_summary_id,
        )?;
        revision.todo_prior_locators = Some(locators);
        Ok(revision)
    }

    /// Check a reviewed, trusted legacy HTML text or inline-link edit before
    /// sending bytes. A link contributes its visible label, not its address,
    /// to the caller-projected summary.
    /// The body and summary IDs must be fresh and stable for this edit intent.
    /// The editor, not the XML codec, verifies the exact preserved HTML spans.
    pub fn prepare(
        prior: &Detail,
        owner: &str,
        revised_html: &[u8],
        revised_summary: &str,
        new_body_id: &str,
        new_summary_id: &str,
    ) -> Result<Self> {
        validate_replacement_summary(revised_summary)?;
        let checked = supported(prior, owner)?;
        ensure!(
            checked.1.summary.is_some(),
            "Favorite note has no authored text to replace"
        );
        Self::prepare_checked(
            prior,
            owner,
            revised_html,
            Some(Zeroizing::new(revised_summary.into())),
            new_body_id,
            Some(new_summary_id),
            checked,
            None,
        )
    }

    /// Prepare a reviewed legacy link address change. The trusted editor
    /// verifies that only approved href spans changed in authenticated HTML.
    /// The existing visible summary texts are kept byte-for-byte; both the
    /// body and summary receive fresh datum IDs as on an ordinary save.
    pub fn prepare_link_address(
        prior: &Detail,
        owner: &str,
        revised_html: &[u8],
        new_body_id: &str,
        new_summary_id: &str,
    ) -> Result<Self> {
        let checked = supported(prior, owner)?;
        ensure!(
            checked.1.summary.is_some(),
            "Favorite note has no authored link summary"
        );
        Self::prepare_checked(
            prior,
            owner,
            revised_html,
            None,
            new_body_id,
            Some(new_summary_id),
            checked,
            None,
        )
    }

    /// Admit the known, owned classic shape for typed link insertion or
    /// removal. The bridge separately validates eligible authenticated HTML.
    pub fn can_structure_links(prior: &Detail, owner: &str) -> bool {
        link_structure_source(prior, owner).is_ok()
    }

    /// Admit paragraph structure edits under the same exact owned-note and
    /// paired-summary requirements as other body edits.
    pub fn can_structure_paragraphs(prior: &Detail, owner: &str) -> bool {
        link_structure_source(prior, owner).is_ok()
    }

    /// Recover a legacy declaration for reviewed plain body blocks, including
    /// summaryless notes that have only a transferred HTML body.
    pub fn can_structure_blocks(prior: &Detail, owner: &str) -> bool {
        body_structure_source(prior, owner, true).is_ok()
    }

    /// Prepare an approved insertion/removal of inline links in an owned
    /// note, without changing its attachment set. An empty projected summary
    /// removes both summary fields only when a real media/location row stays.
    /// The bridge must verify the exact HTML change and visible projection.
    pub fn prepare_link_structure(
        prior: &Detail,
        owner: &str,
        revised_html: &[u8],
        revised_summary: &str,
        new_body_id: &str,
        new_summary_id: &str,
    ) -> Result<Self> {
        Self::prepare_body_structure(
            prior,
            owner,
            revised_html,
            revised_summary,
            new_body_id,
            new_summary_id,
        )
    }

    /// Prepare a lossless paragraph edit on a fresh owned note. The bridge
    /// authenticates the prior body and rewrites only the reviewed plain
    /// paragraph ranges. Independently stored titles and all attachment rows
    /// stay untouched.
    pub fn prepare_paragraph_structure(
        prior: &Detail,
        owner: &str,
        revised_html: &[u8],
        revised_summary: &str,
        new_body_id: &str,
        new_summary_id: &str,
    ) -> Result<Self> {
        Self::prepare_body_structure(
            prior,
            owner,
            revised_html,
            revised_summary,
            new_body_id,
            new_summary_id,
        )
    }

    /// Compile an exact checked block edit. An absent summary means the
    /// visible text did not change and its old declaration must be retained.
    /// An empty summary explicitly removes the paired fields, but only with
    /// retained media or a canonical legacy divider-only body.
    pub fn prepare_block_structure(
        prior: &Detail,
        owner: &str,
        revised_html: &[u8],
        revised_summary: Option<&str>,
        new_body_id: &str,
        new_summary_id: &str,
    ) -> Result<Self> {
        let (xml, shape, locators) = body_structure_source(prior, owner, true)?;
        let update = match revised_summary {
            Some("") => {
                ensure!(
                    !shape.media.is_empty() || canonical_divider_body(revised_html),
                    "Favorite block edit would have no supported content"
                );
                None
            }
            Some(summary) => {
                ensure!(
                    !summary.trim().is_empty()
                        && summary.len() <= MAX_SUMMARY
                        && safe_xml_text(summary)
                        && !summary.contains('\r')
                        && is_hex_id(new_summary_id),
                    "Invalid favorite body block summary"
                );
                Some(summary)
            }
            None => None,
        };
        let mut revision = Self::prepare_checked(
            prior,
            owner,
            revised_html,
            update.map(|summary| Zeroizing::new(summary.into())),
            new_body_id,
            update.map(|_| new_summary_id),
            (xml, shape),
            None,
        )?;
        if revised_summary.is_some() {
            revision.summary_id = update.map(|_| new_summary_id.into());
            revision.link_structure_prior_locators = Some(locators);
        } else {
            // Same preservation as a checked-state-only edit: keep the
            // old summary and its ID verbatim, with collision checks.
            revision.todo_prior_locators = Some(locators);
        }
        Ok(revision)
    }

    fn prepare_body_structure(
        prior: &Detail,
        owner: &str,
        revised_html: &[u8],
        revised_summary: &str,
        new_body_id: &str,
        new_summary_id: &str,
    ) -> Result<Self> {
        let (xml, shape, locators) = link_structure_source(prior, owner)?;
        let wants_summary = !revised_summary.is_empty();
        ensure!(
            if wants_summary {
                !revised_summary.trim().is_empty()
                    && revised_summary.len() <= MAX_SUMMARY
                    && safe_xml_text(revised_summary)
                    && !revised_summary.contains('\r')
                    && is_hex_id(new_summary_id)
            } else {
                shape.summary.is_some() && !shape.media.is_empty()
            },
            "Favorite body structure requires supported retained content and summary"
        );
        let mut revision = Self::prepare_checked(
            prior,
            owner,
            revised_html,
            wants_summary.then(|| Zeroizing::new(revised_summary.into())),
            new_body_id,
            (!new_summary_id.is_empty()).then_some(new_summary_id),
            (xml, shape),
            None,
        )?;
        revision.summary_id = wants_summary.then(|| new_summary_id.into());
        revision.link_structure_prior_locators = Some(locators);
        Ok(revision)
    }

    /// Prepare the ordered media layout produced by a trusted editor for the
    /// same authenticated legacy HTML. Text is not changed in this operation:
    /// both original summary texts are retained verbatim. The projected
    /// summary is accepted only as bounded editor context, not sent. An
    /// originally summaryless note keeps both summary fields absent, requires
    /// at least one media/location row after editing, and accepts an empty summary ID.
    pub fn prepare_layout(
        prior: &Detail,
        owner: &str,
        revised_html: &[u8],
        summary: &str,
        new_body_id: &str,
        new_summary_id: &str,
        manifest: &[FavoriteNoteLayoutAsset],
    ) -> Result<Self> {
        ensure!(
            summary.len() <= MAX_SUMMARY && safe_xml_text(summary),
            "Invalid favorite layout editor summary"
        );
        ensure!(
            manifest.len() <= MAX_ASSETS,
            "Too many favorite layout attachments"
        );
        let checked = supported(prior, owner)?;
        if checked.1.summary.is_none() {
            ensure!(
                summary.trim().is_empty() && !manifest.is_empty(),
                "Summaryless favorite layout must retain media or a location"
            );
        }
        let reserved_summary =
            (checked.1.summary.is_some() || !new_summary_id.is_empty()).then_some(new_summary_id);
        let layout = Layout::prepare(
            checked.0,
            &checked.1,
            manifest,
            new_body_id,
            reserved_summary,
        )?;
        Self::prepare_checked(
            prior,
            owner,
            revised_html,
            None,
            new_body_id,
            Some(new_summary_id),
            checked,
            Some(layout),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_checked(
        prior: &Detail,
        owner: &str,
        revised_html: &[u8],
        summary: Option<Zeroizing<String>>,
        new_body_id: &str,
        new_summary_id: Option<&str>,
        (xml, shape): (&str, Shape),
        layout: Option<Layout>,
    ) -> Result<Self> {
        ensure!(
            valid_bridge_html(revised_html),
            "Invalid legacy favorite note HTML"
        );
        let has_summary = shape.summary.is_some();
        let reserved_summary = new_summary_id.filter(|id| has_summary || !id.is_empty());
        ensure!(
            is_hex_id(new_body_id)
                && !shape.prior_ids.contains(new_body_id)
                && reserved_summary.is_none_or(|id| is_hex_id(id)
                    && id != new_body_id
                    && !shape.prior_ids.contains(id)),
            "Favorite note replacement requires fresh datum identities"
        );
        let md5 = crypto::md5_array(revised_html);
        ensure!(md5 != shape.old_md5, "Favorite note body is unchanged");
        Ok(Self {
            id: prior.id,
            sequence: prior.sequence,
            updated: prior.updated,
            owner: owner.into(),
            original_xml: Zeroizing::new(xml.into()),
            shape,
            summary,
            layout,
            todo_prior_locators: None,
            link_structure_prior_locators: None,
            voice_prior_resources: None,
            body_id: new_body_id.into(),
            summary_id: new_summary_id.filter(|_| has_summary).map(str::to_owned),
            size: revised_html.len() as u32,
            md5,
            head: head256(revised_html),
            sha256: crypto::sha256_array(revised_html),
        })
    }

    /// Bind the exact replacement HTML to a positive safe-storage ACK. A
    /// legacy or caller-created locator/digest tuple is insufficient here.
    pub fn bind(self, upload: NoteDocumentUpload) -> Result<FavoriteNoteReplacement> {
        ensure!(
            self.layout.is_none(),
            "Favorite layout requires attachment reconciliation"
        );
        self.bind_checked(upload, Vec::new())
    }

    /// Reconcile new uploads in manifest order, excluding already-authenticated
    /// prior rows. A removed row does not cause a separate storage deletion.
    pub fn bind_layout(
        self,
        upload: NoteDocumentUpload,
        additions: Vec<UploadedMixedNoteAttachment>,
    ) -> Result<FavoriteNoteReplacement> {
        ensure!(
            self.layout.is_some(),
            "Favorite note was not planned as a layout revision"
        );
        self.bind_checked(upload, additions)
    }

    fn bind_checked(
        self,
        upload: NoteDocumentUpload,
        additions: Vec<UploadedMixedNoteAttachment>,
    ) -> Result<FavoriteNoteReplacement> {
        let receipt = upload
            .revision_fields()
            .ok_or_else(|| anyhow!("Missing verified favorite storage reply"))?;
        ensure!(
            scoped_locator(receipt.file_id)
                && receipt.file_id != self.shape.old_locator.as_str()
                && !self.shape.media.iter().any(|row| {
                    row.pdf_locator
                        .as_ref()
                        .is_some_and(|locator| receipt.file_id == locator.as_str())
                })
                && *receipt.aes_key != [0; 16]
                && receipt.bytes == self.size
                && receipt.md5 == self.md5
                && receipt.sha256 == self.sha256,
            "Favorite note edit receipt does not match the reviewed replacement"
        );
        if let Some(layout) = &self.layout {
            layout.validate_receipts(receipt.file_id, &additions)?;
        }
        if let Some(locators) = &self.todo_prior_locators {
            ensure!(
                locators
                    .iter()
                    .all(|locator| locator.as_str() != receipt.file_id),
                "Favorite checkbox edit reused a prior attachment locator"
            );
        }
        if let Some(locators) = &self.link_structure_prior_locators {
            ensure!(
                locators
                    .iter()
                    .all(|locator| locator.as_str() != receipt.file_id),
                "Favorite link edit reused a prior resource locator"
            );
        }
        if let Some(resources) = &self.voice_prior_resources {
            ensure!(
                resources
                    .iter()
                    .all(|resource| !resource.aliases(receipt.file_id, receipt.aes_key)),
                "Favorite text edit reused a retained attachment identity"
            );
        }
        Ok(FavoriteNoteReplacement {
            revision: self,
            upload,
            additions,
        })
    }
}

impl Layout {
    fn prepare(
        xml: &str,
        shape: &Shape,
        manifest: &[FavoriteNoteLayoutAsset],
        body_id: &str,
        summary_id: Option<&str>,
    ) -> Result<Self> {
        let prior_locators = layout_locators(xml, shape)?;
        let mut seen = BTreeSet::new();
        let mut data_ids = BTreeSet::from([body_id]);
        data_ids.extend(summary_id);
        let mut rows = Vec::with_capacity(manifest.len());
        for (index, asset) in manifest.iter().enumerate() {
            let (html_id, data_id, addition) = match asset {
                FavoriteNoteLayoutAsset::Existing { html_id } => {
                    ensure!(
                        seen.insert(html_id.as_str()),
                        "Repeated favorite layout asset"
                    );
                    let prior = shape
                        .media
                        .iter()
                        .find(|row| row.html_id == *html_id)
                        .ok_or_else(|| {
                            anyhow!("Favorite layout asset is not on the approved prior note")
                        })?;
                    rows.push(LayoutRow::Existing(prior.range.clone()));
                    continue;
                }
                FavoriteNoteLayoutAsset::New { reference, data_id } => (
                    reference.html_id.as_str(),
                    data_id.as_str(),
                    LayoutRow::New(reference.clone(), data_id.clone()),
                ),
                FavoriteNoteLayoutAsset::NewLocation {
                    block_index,
                    html_id,
                    data_id,
                    location,
                } => {
                    ensure!(
                        (index..MAX_LAYOUT_BLOCKS).contains(block_index)
                            && manifest[..index]
                                .iter()
                                .all(|asset| new_layout_block_index(asset)
                                    .is_none_or(|at| at < *block_index))
                            && manifest[index + 1..]
                                .iter()
                                .all(|asset| new_layout_block_index(asset)
                                    .is_none_or(|at| at > *block_index)),
                        "Favorite location layout block position is out of order"
                    );
                    (
                        html_id.as_str(),
                        data_id.as_str(),
                        LayoutRow::NewLocation {
                            html_id: html_id.clone(),
                            data_id: data_id.clone(),
                            location: location.clone(),
                        },
                    )
                }
            };
            validate_html_id(html_id)?;
            ensure!(
                !shape.media.iter().any(|row| row.html_id == html_id)
                    && seen.insert(html_id)
                    && is_hex_id(data_id)
                    && !shape.prior_ids.contains(data_id)
                    && data_ids.insert(data_id),
                "Favorite layout addition requires fresh HTML and datum identities"
            );
            rows.push(addition);
        }
        Ok(Self {
            rows,
            prior_locators,
        })
    }

    fn validate_receipts(
        &self,
        body_locator: &str,
        additions: &[UploadedMixedNoteAttachment],
    ) -> Result<()> {
        let mut locators: BTreeSet<&str> = self
            .prior_locators
            .iter()
            .map(|locator| locator.as_str())
            .collect();
        ensure!(
            locators.insert(body_locator),
            "Favorite layout reused a prior locator for its new body"
        );
        let mut additions = additions.iter();
        for row in &self.rows {
            let LayoutRow::New(reference, data_id) = row else {
                continue;
            };
            let uploaded = additions
                .next()
                .ok_or_else(|| anyhow!("Missing favorite layout attachment upload"))?;
            let (received_reference, received_id, original, thumbnail) =
                uploaded.revision_identity();
            ensure!(
                received_reference == reference
                    && received_id == data_id
                    && (reference.kind == MixedNoteMediaKind::File) == thumbnail.is_none()
                    && locators.insert(original)
                    && thumbnail.is_none_or(|locator| locators.insert(locator)),
                "Favorite layout attachment receipt is out of scope or out of order"
            );
        }
        ensure!(
            additions.next().is_none(),
            "Unexpected favorite layout attachment upload"
        );
        Ok(())
    }

    fn append_edits(
        &self,
        original: &str,
        shape: &Shape,
        additions: &[UploadedMixedNoteAttachment],
        edits: &mut Vec<(Range<usize>, Zeroizing<String>)>,
    ) -> Result<()> {
        let mut additions = additions.iter();
        let mut serialized = Vec::with_capacity(self.rows.len());
        for row in &self.rows {
            let xml = match row {
                LayoutRow::Existing(range) => Zeroizing::new(original[range.clone()].into()),
                LayoutRow::New(..) => {
                    let mut xml = Zeroizing::new(String::new());
                    additions
                        .next()
                        .ok_or_else(|| anyhow!("Missing reconciled favorite attachment"))?
                        .append_xml(&mut xml)?;
                    xml
                }
                LayoutRow::NewLocation {
                    html_id,
                    data_id,
                    location,
                } => {
                    let mut xml = Zeroizing::new(String::new());
                    location.append_xml(&mut xml, html_id, data_id)?;
                    xml
                }
            };
            serialized.push(xml);
        }
        let mut rows = serialized.into_iter();
        // Keep every unaffected byte at its original position. Replace only
        // existing media slots, then append any excess immediately after the
        // final old media slot (or at the end of the datalist if it was empty).
        for slot in &shape.media {
            edits.push((slot.range.clone(), rows.next().unwrap_or_default()));
        }
        let mut extra = Zeroizing::new(String::new());
        for row in rows {
            extra.push_str(&row);
        }
        if !extra.is_empty() {
            let at = shape
                .media
                .last()
                .map_or(shape.datalist_end, |row| row.range.end);
            edits.push((at..at, extra));
        }
        if let Some(count) = &shape.datalist_count {
            if self.rows.len() != shape.media.len() {
                edits.push((
                    count.clone(),
                    Zeroizing::new(
                        (self.rows.len() + 1 + usize::from(shape.summary.is_some())).to_string(),
                    ),
                ));
            }
        }
        Ok(())
    }
}

fn new_layout_block_index(asset: &FavoriteNoteLayoutAsset) -> Option<usize> {
    match asset {
        FavoriteNoteLayoutAsset::Existing { .. } => None,
        FavoriteNoteLayoutAsset::New { reference, .. } => Some(reference.block_index),
        FavoriteNoteLayoutAsset::NewLocation { block_index, .. } => Some(*block_index),
    }
}

impl FavoriteNoteReplacement {
    pub(crate) fn id(&self) -> u32 {
        self.revision.id
    }

    pub(crate) fn matches_prior(&self, detail: &Detail) -> bool {
        let revision = &self.revision;
        !detail.deleted
            && detail.id == revision.id
            && detail.sequence == revision.sequence
            && detail.updated == revision.updated
            && detail.content == revision.original_xml.as_bytes()
    }

    fn revised_xml(&self, owner: &str, device: &[u8]) -> Result<Zeroizing<String>> {
        let revision = &self.revision;
        ensure!(
            owner == revision.owner && device.len() == 16,
            "Favorite note account or device changed"
        );
        let receipt = self
            .upload
            .revision_fields()
            .ok_or_else(|| anyhow!("Missing verified storage receipt"))?;
        let shape = &revision.shape;
        let mut edits: Vec<(Range<usize>, Zeroizing<String>)> = vec![
            (
                shape.version_value.clone(),
                Zeroizing::new((shape.version + 1).to_string()),
            ),
            (
                shape.body_id.clone(),
                Zeroizing::new(revision.body_id.clone()),
            ),
        ];
        let link_structure = revision.link_structure_prior_locators.is_some();
        if let Some(fields) = &shape.summary {
            if link_structure && revision.summary.is_none() {
                edits.extend([
                    (
                        fields.description_node.clone(),
                        Zeroizing::new(String::new()),
                    ),
                    (fields.row_node.clone(), Zeroizing::new(String::new())),
                ]);
            } else if let Some(id) = &revision.summary_id {
                edits.push((fields.row_id.clone(), Zeroizing::new(id.clone())));
                if let Some(summary) = &revision.summary {
                    let escaped = Zeroizing::new(escape(summary));
                    edits.extend([
                        (fields.description.clone(), escaped.clone()),
                        (fields.row_text.clone(), escaped),
                    ]);
                }
            } else {
                ensure!(
                    revision.todo_prior_locators.is_some() && revision.summary.is_none(),
                    "Missing revised favorite summary identity"
                );
            }
        } else if let (true, Some(summary)) = (link_structure, &revision.summary) {
            let id = revision
                .summary_id
                .as_ref()
                .ok_or_else(|| anyhow!("Missing favorite link summary ID"))?;
            let escaped = Zeroizing::new(escape(summary));
            let at = shape.description_insert_at;
            let row_at = shape.summary_row_insert_at;
            edits.extend([
                (at..at, Zeroizing::new(format!("<desc>{}</desc>", escaped.as_str()))),
                (row_at..row_at, Zeroizing::new(format!("<dataitem datatype=\"1\" dataid=\"{id}\" htmlid=\"-1\"><datadesc>{}</datadesc></dataitem>", escaped.as_str()))),
            ]);
        }
        if link_structure && shape.summary.is_some() != revision.summary.is_some() {
            if let Some(count) = &shape.datalist_count {
                edits.push((
                    count.clone(),
                    Zeroizing::new(
                        (1 + shape.media.len() + usize::from(revision.summary.is_some()))
                            .to_string(),
                    ),
                ));
            }
        }
        let device = STANDARD.encode(device);
        edits.push(match &shape.device_value {
            Some(range) => (range.clone(), Zeroizing::new(device)),
            None => (
                shape.device_insert_at..shape.device_insert_at,
                Zeroizing::new(format!("<deviceid>{device}</deviceid>")),
            ),
        });
        edits.extend(shape.body_fields.iter().cloned().zip([
            Zeroizing::new(escape(receipt.file_id)),
            Zeroizing::new(hex::encode(receipt.aes_key)),
            Zeroizing::new(revision.size.to_string()),
            Zeroizing::new(hex::encode(revision.md5)),
            Zeroizing::new(hex::encode(revision.head)),
        ]));
        if let Some(layout) = &revision.layout {
            layout.append_edits(&revision.original_xml, shape, &self.additions, &mut edits)?;
        }
        edits.sort_by_key(|(range, _)| range.start);
        let mut output = Zeroizing::new(String::with_capacity(revision.original_xml.len()));
        let mut cursor = 0;
        for (range, value) in edits {
            ensure!(range.start >= cursor, "Overlapping favorite edit fields");
            output.push_str(&revision.original_xml[cursor..range.start]);
            output.push_str(&value);
            cursor = range.end;
        }
        output.push_str(&revision.original_xml[cursor..]);
        ensure!(
            output.len() <= MAX_XML,
            "Revised favorite XML exceeds budget"
        );
        Ok(output)
    }

    pub(crate) fn encode(&self, base: &[u8], owner: &str, device: &[u8]) -> Result<Vec<u8>> {
        let xml = self.revised_xml(owner, device)?;
        let index = p::message(&[p::uint(1, 1), p::uint(2, 0)])?;
        p::message(&[
            p::bytes(1, base),
            p::uint(2, self.id().into()),
            p::uint(3, 1),
            p::bytes(4, &index),
            p::uint(5, 0),
            p::bytes(7, xml.as_bytes()),
        ])
    }

    pub(crate) fn matches_readback(&self, detail: &Detail, owner: &str, device: &[u8]) -> bool {
        if detail.deleted
            || detail.id != self.id()
            || detail.content.len() > MAX_XML
            || ((self.revision.todo_prior_locators.is_some()
                || self.revision.link_structure_prior_locators.is_some()
                || self.revision.voice_prior_resources.is_some())
                && detail.sequence <= self.revision.sequence)
        {
            return false;
        }
        let Some(actual) = std::str::from_utf8(&detail.content)
            .ok()
            .and_then(|xml| parse(xml).ok())
        else {
            return false;
        };
        let Ok(expected) = self.revised_xml(owner, device) else {
            return false;
        };
        parse(&expected).is_ok_and(|expected| {
            same_xml(
                expected.root_element(),
                actual.root_element(),
                self.revision.voice_prior_resources.is_some(),
            )
        })
    }
}

pub(crate) fn decode_ack(raw: &[u8]) -> Result<()> {
    let output = p::decode(raw)?;
    let base = p::decode(p::data(&output, 1)?)?;
    ServiceRejected::check(Service::Favorites, super::i32_field(&base, 1)?)
}

pub(super) fn valid_bridge_html(bytes: &[u8]) -> bool {
    (1..=MAX_MIXED_BODY_PLAINTEXT).contains(&bytes.len())
        && std::str::from_utf8(bytes).is_ok_and(safe_xml_text)
}

fn scoped_locator(value: &str) -> bool {
    opaque_locator(value) && !value.starts_with('/')
}

fn validate_replacement_summary(value: &str) -> Result<()> {
    ensure!(
        !value.trim().is_empty()
            && value.len() <= MAX_SUMMARY
            && safe_xml_text(value)
            && !value.contains('\r'),
        "Invalid revised favorite note summary"
    );
    Ok(())
}

fn parse(xml: &str) -> Result<Document<'_>> {
    Ok(Document::parse_with_options(
        xml,
        ParsingOptions {
            allow_dtd: false,
            nodes_limit: 4096,
            ..Default::default()
        },
    )?)
}

fn single<'a, 'input>(parent: Node<'a, 'input>, name: &str) -> Result<Option<Node<'a, 'input>>> {
    let mut values = parent.children().filter(|node| node.has_tag_name(name));
    let value = values.next();
    ensure!(
        values.next().is_none(),
        "Duplicate legacy favorite XML field"
    );
    Ok(value)
}

fn required<'a, 'input>(parent: Node<'a, 'input>, name: &str) -> Result<Node<'a, 'input>> {
    single(parent, name)?.ok_or_else(|| anyhow!("Missing legacy favorite XML field"))
}

fn scalar<'a>(node: Node<'a, '_>) -> Result<&'a str> {
    ensure!(
        node.attributes().len() == 0 && node.children().all(|child| child.is_text()),
        "Unsupported legacy favorite XML field"
    );
    node.text()
        .ok_or_else(|| anyhow!("Empty legacy favorite XML field"))
}

fn content_range(source: &str, node: Node<'_, '_>) -> Result<Range<usize>> {
    scalar(node)?;
    let range = node.range();
    let raw = &source[range.clone()];
    let open = raw
        .find('>')
        .ok_or_else(|| anyhow!("Invalid favorite XML boundary"))?
        + 1;
    let end = raw
        .rfind("</")
        .ok_or_else(|| anyhow!("Invalid favorite XML boundary"))?;
    ensure!(open <= end, "Invalid favorite XML boundary");
    Ok((range.start + open)..(range.start + end))
}

fn canonical_positive(value: &str) -> Result<u32> {
    let n: u32 = value.parse()?;
    ensure!(
        n > 0 && value == n.to_string(),
        "Invalid favorite revision scalar"
    );
    Ok(n)
}

fn decoded_md5(value: &str) -> Result<[u8; 16]> {
    let mut bytes = [0; 16];
    hex::decode_to_slice(value, &mut bytes)?;
    Ok(bytes)
}

fn validate_html_id(role: &str) -> Result<()> {
    let index = role
        .strip_prefix("WeNote_")
        .ok_or_else(|| anyhow!("Unsupported favorite media reference"))?;
    canonical_positive(index)?;
    Ok(())
}

fn has_any(row: Node<'_, '_>, names: &[&str]) -> bool {
    row.children()
        .any(|node| node.is_element() && names.contains(&node.tag_name().name()))
}

fn original_profile(row: Node<'_, '_>) -> Result<[&'static str; 3]> {
    match (has_any(row, &ORIGINAL), has_any(row, &CLASSIC_ORIGINAL)) {
        (true, false) => Ok(ORIGINAL),
        (false, true) => Ok(CLASSIC_ORIGINAL),
        _ => Err(anyhow!("Ambiguous favorite original declaration")),
    }
}

fn prior_resource(row: Node<'_, '_>, locator: &str, key: &str) -> Result<PriorResource> {
    let locator = scalar(required(row, locator)?)?;
    let key = Zeroizing::new(decoded_md5(scalar(required(row, key)?)?)?);
    ensure!(
        scoped_locator(locator) && *key != [0; 16],
        "Unscoped retained favorite resource"
    );
    Ok(PriorResource {
        locator: Zeroizing::new(locator.into()),
        key,
    })
}

fn scoped_authored_voice(row: Node<'_, '_>) -> Result<PriorResource> {
    let profile @ [locator, key, size] = original_profile(row)?;
    let mut fields = BTreeSet::new();
    ensure!(
        row.attributes().len() == 3
            && row.children().all(|node| {
                if node.is_element() {
                    let name = node.tag_name().name();
                    fields.insert(name)
                        && (profile.contains(&name)
                            || matches!(
                                name,
                                "datafmt"
                                    | "fullmd5"
                                    | "head256md5"
                                    | "datatitle"
                                    | "duration"
                                    | "cdn_encryver"
                            ))
                } else {
                    node.is_text()
                        && node.text().is_some_and(|text| {
                            text.bytes()
                                .all(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r'))
                        })
                }
            }),
        "Unsupported retained favorite recording metadata"
    );
    let format = scalar(required(row, "datafmt")?)?;
    let suffix = format.strip_prefix('.').unwrap_or(format);
    ensure!(
        suffix.eq_ignore_ascii_case("silk"),
        "Unsupported favorite recording format"
    );
    ensure!(
        (11..=MAX_RETAINED_VOICE).contains(&canonical_positive(scalar(required(row, size)?)?)?),
        "Favorite recording is outside the retainable size range"
    );
    decoded_md5(scalar(required(row, "fullmd5")?)?)?;
    if let Some(head) = single(row, "head256md5")? {
        decoded_md5(scalar(head)?)?;
    }
    if let Some(title) = single(row, "datatitle")? {
        let title = scalar(title)?;
        ensure!(
            title.len() <= 256 && safe_xml_text(title),
            "Invalid retained favorite recording title"
        );
    }
    if let Some(duration) = single(row, "duration")? {
        canonical_positive(scalar(duration)?)?;
    }
    if let Some(version) = single(row, "cdn_encryver")? {
        ensure!(
            scalar(version)? == "0",
            "Unsupported favorite recording encryption version"
        );
    }
    prior_resource(row, locator, key)
}

type VoiceTextSource<'a> = (&'a str, Shape, Vec<PriorResource>);

#[path = "favorites_note_revision_parse.rs"]
mod parse;
pub(super) use parse::same_update_xml;
use parse::*;

#[cfg(test)]
#[path = "favorites_note_revision_tests.rs"]
pub(crate) mod tests;
