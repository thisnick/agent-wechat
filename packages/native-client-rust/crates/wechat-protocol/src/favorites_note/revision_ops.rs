use super::revision::*;
use super::*;
use crate::protobuf as p;
use anyhow::{anyhow, ensure, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use roxmltree::{Document, Node, ParsingOptions};
use std::collections::BTreeSet;
use std::ops::Range;
use zeroize::Zeroizing;

/// Verify a `modfavitem` response (`BaseResponse` ret == 0).
pub fn decode_ack(raw: &[u8]) -> Result<()> {
    let output = p::decode(raw)?;
    let base = p::decode(p::data(&output, 1)?)?;
    crate::ServiceRejected::check(crate::Service::Favorites, super::i32_field(&base, 1)?)
}

pub(super) fn valid_bridge_html(bytes: &[u8]) -> bool {
    (1..=MAX_MIXED_BODY_PLAINTEXT).contains(&bytes.len())
        && std::str::from_utf8(bytes).is_ok_and(safe_xml_text)
}

pub(super) fn scoped_locator(value: &str) -> bool {
    opaque_locator(value) && !value.starts_with('/')
}

pub(super) fn validate_replacement_summary(value: &str) -> Result<()> {
    ensure!(
        !value.trim().is_empty()
            && value.len() <= MAX_SUMMARY
            && safe_xml_text(value)
            && !value.contains('\r'),
        "Invalid revised favorite note summary"
    );
    Ok(())
}

pub(super) fn parse(xml: &str) -> Result<Document<'_>> {
    Ok(Document::parse_with_options(
        xml,
        ParsingOptions {
            allow_dtd: false,
            nodes_limit: 4096,
            ..Default::default()
        },
    )?)
}

pub(super) fn single<'a, 'input>(
    parent: Node<'a, 'input>,
    name: &str,
) -> Result<Option<Node<'a, 'input>>> {
    let mut values = parent.children().filter(|node| node.has_tag_name(name));
    let value = values.next();
    ensure!(
        values.next().is_none(),
        "Duplicate legacy favorite XML field"
    );
    Ok(value)
}

pub(super) fn required<'a, 'input>(
    parent: Node<'a, 'input>,
    name: &str,
) -> Result<Node<'a, 'input>> {
    single(parent, name)?.ok_or_else(|| anyhow!("Missing legacy favorite XML field"))
}

pub(super) fn scalar<'a>(node: Node<'a, '_>) -> Result<&'a str> {
    ensure!(
        node.attributes().len() == 0 && node.children().all(|child| child.is_text()),
        "Unsupported legacy favorite XML field"
    );
    node.text()
        .ok_or_else(|| anyhow!("Empty legacy favorite XML field"))
}

pub(super) fn content_range(source: &str, node: Node<'_, '_>) -> Result<Range<usize>> {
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

pub(super) fn canonical_positive(value: &str) -> Result<u32> {
    let n: u32 = value.parse()?;
    ensure!(
        n > 0 && value == n.to_string(),
        "Invalid favorite revision scalar"
    );
    Ok(n)
}

pub(super) fn decoded_md5(value: &str) -> Result<[u8; 16]> {
    let mut bytes = [0; 16];
    hex::decode_to_slice(value, &mut bytes)?;
    Ok(bytes)
}

pub(super) fn validate_html_id(role: &str) -> Result<()> {
    let index = role
        .strip_prefix("WeNote_")
        .ok_or_else(|| anyhow!("Unsupported favorite media reference"))?;
    canonical_positive(index)?;
    Ok(())
}

pub(super) fn has_any(row: Node<'_, '_>, names: &[&str]) -> bool {
    row.children()
        .any(|node| node.is_element() && names.contains(&node.tag_name().name()))
}

pub(super) fn original_profile(row: Node<'_, '_>) -> Result<[&'static str; 3]> {
    match (has_any(row, &ORIGINAL), has_any(row, &CLASSIC_ORIGINAL)) {
        (true, false) => Ok(ORIGINAL),
        (false, true) => Ok(CLASSIC_ORIGINAL),
        _ => Err(anyhow!("Ambiguous favorite original declaration")),
    }
}

pub(super) fn prior_resource(row: Node<'_, '_>, locator: &str, key: &str) -> Result<PriorResource> {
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

pub(super) fn scoped_authored_voice(row: Node<'_, '_>) -> Result<PriorResource> {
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

pub(super) fn voice_text_source<'a>(prior: &'a Detail, owner: &str) -> Result<VoiceTextSource<'a>> {
    ensure!(
        (1..u32::MAX).contains(&prior.sequence),
        "Missing or exhausted favorite recording note sequence"
    );
    let (xml, shape) = parse_owned_shape(prior, owner, false, true)?;
    ensure!(
        shape.summary.is_some() && shape.old_size as usize <= MAX_MIXED_BODY_PLAINTEXT,
        "Unsupported retained favorite recording note body or summary"
    );
    let doc = parse(xml)?;
    let root = doc.root_element();
    let rows = required(root, "datalist")?;
    ensure!(
        root.descendants()
            .all(|node| (!node.has_tag_name("datalist") || node == rows)
                && (!node.has_tag_name("dataitem") || node.parent() == Some(rows))),
        "Ambiguous favorite recording row scope"
    );
    let mut known = Vec::<PriorResource>::new();
    let mut voices = Vec::<PriorResource>::new();
    for row in rows.children().filter(Node::is_element) {
        match row.attribute("datatype") {
            Some("3") => voices.push(scoped_authored_voice(row)?),
            Some("2" | "4" | "8") => {
                let [locator, key, _] = original_profile(row)?;
                known.push(prior_resource(row, locator, key)?);
                match (has_any(row, &THUMB), has_any(row, &CLASSIC_THUMB)) {
                    (true, false) => known.push(prior_resource(row, THUMB[0], THUMB[1])?),
                    (false, true) => {
                        known.push(prior_resource(row, CLASSIC_THUMB[0], CLASSIC_THUMB[1])?)
                    }
                    (false, false) => {}
                    _ => return Err(anyhow!("Ambiguous favorite thumbnail declaration")),
                }
            }
            _ => {}
        }
    }
    ensure!(
        !voices.is_empty(),
        "Favorite note has no supported recording to retain"
    );
    for voice in voices {
        ensure!(
            known
                .iter()
                .all(|other| !other.aliases(&voice.locator, &voice.key)),
            "Favorite recording aliases another body or attachment resource"
        );
        known.push(voice);
    }
    Ok((xml, shape, known))
}

pub(super) fn scoped_pdf<'a>(row: Node<'a, '_>) -> Result<Zeroizing<String>> {
    ensure!(
        row.attributes().len() == 3
            && row.children().all(|node| {
                if node.is_element() {
                    let name = node.tag_name().name();
                    BODY_FIELDS.contains(&name)
                        || matches!(name, "datafmt" | "datatitle" | "cdn_encryver")
                } else {
                    node.is_text() && node.text().is_some_and(|text| text.trim().is_empty())
                }
            }),
        "Unsupported favorite PDF metadata"
    );
    ensure!(
        matches!(scalar(required(row, "datafmt")?)?, "pdf" | ".pdf")
            && valid_favorite_pdf_name(scalar(required(row, "datatitle")?)?),
        "Unsupported favorite PDF format or filename"
    );
    if let Some(version) = single(row, "cdn_encryver")? {
        ensure!(
            scalar(version)? == "0",
            "Unsupported favorite PDF encryption version"
        );
    }
    let locator = scalar(required(row, "cdn_dataurl")?)?;
    let key = Zeroizing::new(decoded_md5(scalar(required(row, "cdn_datakey")?)?)?);
    ensure!(
        scoped_locator(locator)
            && *key != [0; 16]
            && favorite_pdf_size(canonical_positive(scalar(required(row, "fullsize")?)?)? as usize),
        "Unscoped favorite PDF original"
    );
    decoded_md5(scalar(required(row, "fullmd5")?)?)?;
    decoded_md5(scalar(required(row, "head256md5")?)?)?;
    Ok(Zeroizing::new(locator.into()))
}

pub(super) fn layout_locators(xml: &str, shape: &Shape) -> Result<Vec<Zeroizing<String>>> {
    let doc = parse(xml)?;
    let rows = required(doc.root_element(), "datalist")?;
    let mut result = vec![shape.old_locator.clone()];
    for asset in &shape.media {
        let OldAssetKind::Transfer(kind) = asset.kind else {
            continue;
        };
        if let Some(locator) = &asset.pdf_locator {
            result.push(locator.clone());
            continue;
        }
        let row = rows
            .children()
            .find(|node| node.is_element() && node.range() == asset.range)
            .ok_or_else(|| anyhow!("Missing favorite layout source asset"))?;
        let format = scalar(required(row, "datafmt")?)?;
        let format = format.strip_prefix('.').unwrap_or(format);
        ensure!(
            match kind {
                MixedNoteMediaKind::Image => matches!(format, "jpg" | "jpeg" | "png"),
                MixedNoteMediaKind::Video => format == "mp4",
                MixedNoteMediaKind::File => false,
            },
            "Unsupported favorite layout source format"
        );
        let locator = scalar(required(row, "cdn_dataurl")?)?;
        ensure!(
            scoped_locator(locator),
            "Unscoped original favorite attachment locator"
        );
        result.push(Zeroizing::new(locator.into()));
        if let Some(node) = single(row, "cdn_thumburl")? {
            let thumbnail = scalar(node)?;
            ensure!(
                scoped_locator(thumbnail),
                "Unscoped favorite preview locator"
            );
            result.push(Zeroizing::new(thumbnail.into()));
        }
    }
    Ok(result)
}

pub(super) fn supported<'a>(prior: &'a Detail, owner: &str) -> Result<(&'a str, Shape)> {
    parse_owned_shape(prior, owner, false, false)
}

type TodoSource<'a> = (&'a str, Shape, Vec<Zeroizing<String>>);

pub(super) fn todo_source<'a>(prior: &'a Detail, owner: &str) -> Result<TodoSource<'a>> {
    ensure!(
        (1..u32::MAX).contains(&prior.sequence),
        "Missing or exhausted favorite checkbox revision sequence"
    );
    let (xml, shape) = parse_owned_shape(prior, owner, true, false)?;
    ensure!(
        shape.old_size as usize <= MAX_MIXED_BODY_PLAINTEXT,
        "Favorite checkbox body exceeds replacement budget"
    );
    let locators = layout_locators(xml, &shape)?;
    Ok((xml, shape, locators))
}

pub(super) fn link_structure_source<'a>(
    prior: &'a Detail,
    owner: &str,
) -> Result<(&'a str, Shape, Vec<Zeroizing<String>>)> {
    body_structure_source(prior, owner, false)
}

pub(super) fn body_structure_source<'a>(
    prior: &'a Detail,
    owner: &str,
    allow_summaryless_body_only: bool,
) -> Result<(&'a str, Shape, Vec<Zeroizing<String>>)> {
    ensure!(
        (1..u32::MAX).contains(&prior.sequence),
        "Missing or exhausted favorite link revision sequence"
    );
    let (xml, shape) = parse_owned_shape(prior, owner, allow_summaryless_body_only, false)?;
    ensure!(
        shape.canonical_link_summary_order,
        "Unsupported favorite link summary layout"
    );
    let locators = layout_locators(xml, &shape)?;
    ensure!(
        locators
            .iter()
            .map(|locator| locator.as_str())
            .collect::<BTreeSet<_>>()
            .len()
            == locators.len(),
        "Favorite link source roles share a locator"
    );
    Ok((xml, shape, locators))
}

/// A summaryless body itself is sufficient only for the known divider
/// representation. This check is independent of the UI's claim.
pub(super) fn canonical_divider_body(html: &[u8]) -> bool {
    if !valid_bridge_html(html) {
        return false;
    }
    let Ok(html) = std::str::from_utf8(html) else {
        return false;
    };
    let html = html.trim().trim_start_matches('\u{feff}').trim_start();
    const DOCTYPE: &str = "<!doctype html>";
    let html = if html
        .get(..DOCTYPE.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(DOCTYPE))
    {
        html[DOCTYPE.len()..].trim_start()
    } else {
        html
    };
    // Normalize known HTML void nodes for inspection only. An old bare
    // divider can be kept alongside a canonical one, but cannot alone
    // confer authority to remove the last supported content.
    let normalized = Zeroizing::new(
        html.replace("<meta charset=\"utf-8\">", "<meta charset=\"utf-8\"/>")
            .replace("<hr>", "<hr />"),
    );
    let is_dividers = |body: Node<'_, '_>, source: &str| {
        let mut dividers = 0;
        let mut canonical = 0;
        body.tag_name().namespace().is_none()
            && body.attributes().len() == 0
            && body.children().all(|child| {
                if child.is_text() {
                    return child.text().is_some_and(|v| v.trim().is_empty());
                }
                if child.has_tag_name("p")
                    && matches!(
                        source.get(child.range()),
                        Some("<p></p>" | "<p/>" | "<p><br/></p>")
                    )
                {
                    return true;
                }
                let raw = source.get(child.range());
                dividers += 1;
                canonical += usize::from(raw == Some("<hr/>"));
                child.is_element()
                    && child.has_tag_name("hr")
                    && child.tag_name().namespace().is_none()
                    && child.attributes().len() == 0
                    && !child.has_children()
                    && matches!(raw, Some("<hr/>" | "<hr />"))
            })
            && canonical > 0
            && (1..=MAX_LAYOUT_BLOCKS).contains(&dividers)
    };
    if let Ok(document) = parse(&normalized) {
        let root = document.root_element();
        if root.has_tag_name("body") {
            return is_dividers(root, &normalized);
        }
        if root.has_tag_name("html") {
            return root.tag_name().namespace().is_none()
                && root.children().all(|node| {
                    node.has_tag_name("head")
                        || node.has_tag_name("body")
                        || node.is_text() && node.text().is_some_and(|text| text.trim().is_empty())
                })
                && single(root, "head").is_ok()
                && required(root, "body").is_ok_and(|body| is_dividers(body, &normalized));
        }
    }
    let wrapped = Zeroizing::new(format!("<body>{}</body>", normalized.as_str()));
    parse(&wrapped).is_ok_and(|document| is_dividers(document.root_element(), &wrapped))
}

pub(super) struct OwnedNoteRows<'a, 'input> {
    ids: BTreeSet<String>,
    body: Node<'a, 'input>,
    body_id: Range<usize>,
    summary: Option<(Node<'a, 'input>, Range<usize>)>,
    media: Vec<OldMedia>,
    datalist_count: Option<Range<usize>>,
    datalist_end: usize,
    canonical_link_summary_order: bool,
}

pub(super) fn parse_owned_rows<'a, 'input>(
    xml: &str,
    root: Node<'a, 'input>,
    source_id: &str,
    mut canonical_link_summary_order: bool,
    retain_authored_voice: bool,
) -> Result<OwnedNoteRows<'a, 'input>> {
    let mut ids = BTreeSet::from([source_id.to_owned()]);
    let mut roles = BTreeSet::new();
    let mut body = None;
    let mut summary = None;
    let mut media = Vec::new();
    let datalist = required(root, "datalist")?;
    let mut row_count = 0;
    let mut location_count = 0;
    for row in datalist.children().filter(Node::is_element) {
        row_count += 1;
        ensure!(
            row_count <= MAX_ASSETS + 2 && row.has_tag_name("dataitem"),
            "Unsupported favorite attachment list"
        );
        let id = row
            .attribute_node("dataid")
            .filter(|attr| is_hex_id(attr.value()))
            .ok_or_else(|| anyhow!("Invalid legacy favorite datum ID"))?;
        let role = row
            .attribute("htmlid")
            .ok_or_else(|| anyhow!("Missing favorite HTML resource reference"))?;
        ensure!(
            ids.insert(id.value().to_owned()) && roles.insert(role),
            "Repeated favorite resource identity"
        );
        match (role, row.attribute("datatype")) {
            ("WeNoteHtmlFile", Some("8")) => {
                body = Some((row, id.range_value()));
                canonical_link_summary_order &= row_count == 1;
            }
            ("-1", Some("1")) => {
                summary = Some((row, id.range_value()));
                canonical_link_summary_order &= row_count == 2
                    && row.attributes().len() == 3
                    && row.children().all(|node| {
                        node.has_tag_name("datadesc")
                            || (node.is_text()
                                && node.text().is_some_and(|text| {
                                    text.bytes()
                                        .all(|byte| matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
                                }))
                    });
            }
            (_, Some("6")) => {
                validate_html_id(role)?;
                ensure!(
                    FavoriteNoteLocation::from_note_row(row, role, id.value()).is_some(),
                    "Unsupported legacy favorite location"
                );
                media.push(OldMedia {
                    html_id: role.to_owned(),
                    kind: OldAssetKind::Location,
                    range: row.range(),
                    pdf_locator: None,
                });
                location_count += 1;
            }
            (_, Some("3")) if retain_authored_voice => {
                validate_html_id(role)?;
                media.push(OldMedia {
                    html_id: role.to_owned(),
                    kind: OldAssetKind::RetainedVoice,
                    range: row.range(),
                    pdf_locator: None,
                });
            }
            (_, Some(kind @ ("2" | "4" | "8"))) => {
                validate_html_id(role)?;
                media.push(OldMedia {
                    html_id: role.to_owned(),
                    kind: OldAssetKind::Transfer(match kind {
                        "2" => MixedNoteMediaKind::Image,
                        "4" => MixedNoteMediaKind::Video,
                        "8" => MixedNoteMediaKind::File,
                        _ => unreachable!(),
                    }),
                    range: row.range(),
                    pdf_locator: (kind == "8").then(|| scoped_pdf(row)).transpose()?,
                });
            }
            _ => return Err(anyhow!("Unsupported favorite note attachment type")),
        }
    }
    ensure!(
        note_location_scope(root, datalist, location_count),
        "Ambiguous favorite note location scope"
    );
    canonical_link_summary_order &= root
        .descendants()
        .all(|node| !node.has_tag_name("dataitem") || node.parent() == Some(datalist));
    let datalist_count = if let Some(count) = datalist.attribute_node("count") {
        ensure!(
            count.value() == row_count.to_string(),
            "Favorite note attachment count mismatch"
        );
        Some(count.range_value())
    } else {
        None
    };
    let datalist_range = datalist.range();
    let datalist_end = datalist_range.start
        + xml[datalist_range]
            .rfind("</")
            .ok_or_else(|| anyhow!("Invalid favorite datalist boundary"))?;
    let (body, body_id) = body.ok_or_else(|| anyhow!("Missing favorite HTML resource"))?;
    ensure!(
        media.len() <= MAX_ASSETS,
        "Too many prior favorite attachments"
    );
    Ok(OwnedNoteRows {
        ids,
        body,
        body_id,
        summary,
        media,
        datalist_count,
        datalist_end,
        canonical_link_summary_order,
    })
}

pub(super) fn parse_owned_shape<'a>(
    prior: &'a Detail,
    owner: &str,
    allow_summaryless_body_only: bool,
    retain_authored_voice: bool,
) -> Result<(&'a str, Shape)> {
    validate_note_owner(owner)?;
    ensure!(
        prior.id != 0 && !prior.deleted && (1..=MAX_XML).contains(&prior.content.len()),
        "Unsupported favorite note revision"
    );
    let xml = std::str::from_utf8(&prior.content)?;
    let doc = parse(xml)?;
    let root = doc.root_element();
    ensure!(
        root.has_tag_name("favitem")
            && root.attribute("type") == Some("18")
            && root.attribute("version").is_none()
            && root.descendants().filter(Node::is_element).all(|node| {
                node.tag_name().namespace().is_none()
                    && node.attributes().all(|attr| attr.namespace().is_none())
            }),
        "Unsupported legacy favorite note XML"
    );
    let version_node = required(root, "version")?;
    let version = canonical_positive(scalar(version_node)?)?;
    ensure!(version < u32::MAX, "Favorite edit version exhausted");
    let source = required(root, "source")?;
    let source_id = source
        .attribute("sourceid")
        .filter(|id| is_hex_id(id))
        .ok_or_else(|| anyhow!("Missing owned favorite source ID"))?;
    ensure!(
        source.attribute("sourcetype") == Some("6")
            && scalar(required(source, "fromusr")?)? == owner,
        "Favorite note is not owned by this account"
    );
    if let Some(to) = single(source, "tousr")? {
        ensure!(
            scalar(to)? == owner,
            "Favorite note has another source recipient"
        );
    }
    canonical_positive(scalar(required(source, "createtime")?)?)?;
    let device_node = single(root, "deviceid")?;
    let description_insert_at = device_node.map_or(source.range().start, |device| {
        device.range().start.min(source.range().start)
    });
    let device_value = device_node
        .map(|node| {
            let encoded = scalar(node)?;
            let raw = STANDARD.decode(encoded)?;
            ensure!(
                raw.len() == 16 && STANDARD.encode(&raw) == encoded,
                "Unsupported favorite device encoding"
            );
            content_range(xml, node)
        })
        .transpose()?;

    let OwnedNoteRows {
        ids,
        body,
        body_id,
        summary,
        media,
        datalist_count,
        datalist_end,
        mut canonical_link_summary_order,
    } = parse_owned_rows(
        xml,
        root,
        source_id,
        version_node.range().end <= description_insert_at,
        retain_authored_voice,
    )?;
    ensure!(
        body.children().filter(Node::is_element).all(|node| {
            let name = node.tag_name().name();
            BODY_FIELDS.contains(&name) || matches!(name, "datafmt" | "cdn_encryver")
        }),
        "Unsupported favorite note body metadata"
    );
    ensure!(
        matches!(scalar(required(body, "datafmt")?)?, "htm" | ".htm"),
        "Favorite note body is not legacy HTML"
    );
    if let Some(version) = single(body, "cdn_encryver")? {
        ensure!(
            scalar(version)? == "0",
            "Unsupported favorite note body encryption version"
        );
    }
    let old_locator = scalar(required(body, BODY_FIELDS[0])?)?;
    ensure!(
        scoped_locator(old_locator),
        "Favorite note body locator is not scoped storage"
    );
    let key = Zeroizing::new(decoded_md5(scalar(required(body, BODY_FIELDS[1])?)?)?);
    ensure!(*key != [0; 16], "Invalid favorite note body key");
    let old_size = canonical_positive(scalar(required(body, BODY_FIELDS[2])?)?)?;
    ensure!(
        old_size as usize <= 512 * 1024,
        "Favorite prior note body exceeds budget"
    );
    let old_md5 = decoded_md5(scalar(required(body, BODY_FIELDS[3])?)?)?;
    decoded_md5(scalar(required(body, BODY_FIELDS[4])?)?)?;
    let fields = BODY_FIELDS.map(|name| content_range(xml, required(body, name)?));
    let [a, b, c, d, e] = fields;
    let summary = match (single(root, "desc")?, summary) {
        (Some(description), Some((row, row_id))) => {
            let row_text = required(row, "datadesc")?;
            let text = scalar(description)?;
            ensure!(
                !text.trim().is_empty() && text == scalar(row_text)?,
                "Favorite note summary is ambiguous"
            );
            canonical_link_summary_order &= description.range().end <= description_insert_at;
            Some(SummaryShape {
                description: content_range(xml, description)?,
                row_text: content_range(xml, row_text)?,
                row_id,
                description_node: description.range(),
                row_node: row.range(),
            })
        }
        (None, None) if allow_summaryless_body_only || !media.is_empty() => None,
        _ => {
            return Err(anyhow!(
                "Favorite note has incomplete or missing content summary"
            ))
        }
    };
    Ok((
        xml,
        Shape {
            version,
            version_value: content_range(xml, version_node)?,
            device_value,
            device_insert_at: source.range().start,
            description_insert_at,
            summary_row_insert_at: body.range().end,
            summary,
            canonical_link_summary_order,
            body_id,
            body_fields: [a?, b?, c?, d?, e?],
            prior_ids: ids,
            media,
            datalist_count,
            datalist_end,
            old_locator: Zeroizing::new(old_locator.into()),
            old_size,
            old_md5,
        },
    ))
}

pub(super) fn same_update_xml(expected: &str, actual: &[u8]) -> bool {
    if !(1..=MAX_XML).contains(&expected.len()) || !(1..=MAX_XML).contains(&actual.len()) {
        return false;
    }
    let Some(actual) = std::str::from_utf8(actual)
        .ok()
        .and_then(|xml| parse(xml).ok())
    else {
        return false;
    };
    parse(expected).is_ok_and(|expected| same_xml(expected.root(), actual.root(), true))
}

// Exact semantic compare of the entire declaration. XML serialization may
// reformat structural whitespace or quote attributes without changing content.
pub(super) fn same_xml<'a, 'b, 'c, 'd>(
    expected: Node<'a, 'b>,
    actual: Node<'c, 'd>,
    strict_space: bool,
) -> bool {
    let mut todo = vec![(expected, actual)];
    while let Some((left, right)) = todo.pop() {
        if left.node_type() != right.node_type() || left.tag_name() != right.tag_name() {
            return false;
        }
        if left.is_element() {
            if left.attributes().len() != right.attributes().len()
                || left.attributes().any(|a| {
                    !right.attributes().any(|b| {
                        b.namespace() == a.namespace()
                            && b.name() == a.name()
                            && b.value() == a.value()
                    })
                })
            {
                return false;
            }
            if strict_space
                && (left.namespaces().len() != right.namespaces().len()
                    || left
                        .namespaces()
                        .any(|a| !right.namespaces().any(|b| a == b)))
            {
                return false;
            }
        } else if left.text() != right.text() || left.pi() != right.pi() {
            return false;
        }
        let xml_space = |value: &str| {
            value
                .bytes()
                .all(|byte| matches!(byte, b' ' | b'\t' | b'\n' | b'\r'))
        };
        let structural = left.children().any(|node| node.is_element())
            && (!strict_space
                || (!left.ancestors().any(|ancestor| {
                    ancestor
                        .attribute(("http://www.w3.org/XML/1998/namespace", "space"))
                        .is_some_and(|value| value != "default")
                }) && [left, right].into_iter().all(|element| {
                    element
                        .children()
                        .all(|child| !child.is_text() || child.text().is_some_and(xml_space))
                })));
        let keep = |node: &Node<'_, '_>| {
            !structural
                || !node.is_text()
                || !node.text().is_some_and(|value| {
                    if strict_space {
                        xml_space(value)
                    } else {
                        value.trim().is_empty()
                    }
                })
        };
        let mut l = left.children().filter(keep);
        let mut r = right.children().filter(keep);
        loop {
            match (l.next(), r.next()) {
                (Some(l), Some(r)) => todo.push((l, r)),
                (None, None) => break,
                _ => return false,
            }
        }
    }
    true
}
