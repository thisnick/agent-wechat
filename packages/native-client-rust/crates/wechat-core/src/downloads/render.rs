//! Filename sanitization, archive path assignment, and `messages.txt` / `manifest.json` rendering.
use super::{
    plan::{DownloadPlan, NormalizedMessageView, PlannedMessage},
    types::*,
};
use crate::{chat_history::one_line, MessageSummary};
use serde::Serialize;
use std::collections::BTreeSet;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ManifestDocument<'a> {
    version: u32,
    account_id: &'a str,
    chat: &'a str,
    exported_at: &'a str,
    quality: DownloadQuality,
    packaging: DownloadPackaging,
    summary: &'a MessageDownloadSummary,
    items: Vec<ManifestItem<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ManifestItem<'a> {
    message_id: &'a str,
    kind: DownloadItemKind,
    archive_path: Option<&'a str>,
    requested_variant: DownloadVariant,
    resolved_variant: Option<DownloadVariant>,
    fallback_reason: Option<DownloadFallbackReason>,
    state: DownloadItemState,
    byte_length: Option<u64>,
    sha256: Option<&'a str>,
    reason: Option<DownloadItemReason>,
}

pub(crate) fn render_text_message(view: &NormalizedMessageView) -> String {
    let mut lines = Vec::new();
    if let Some(quote) = &view.quote {
        let who = one_line(quote.sender_name.as_deref().unwrap_or("Quoted"));
        let excerpt = quote.body.as_deref().unwrap_or("").trim();
        if !excerpt.is_empty() {
            lines.push(format!("> {who}: {excerpt}"));
        }
    }
    if let Some(link) = &view.link {
        let title = one_line(link.title.as_deref().unwrap_or("Shared Link").trim());
        lines.push(format!("[Link] {title}"));
        if let Some(url) = link.url.as_deref().filter(|u| !u.trim().is_empty()) {
            lines.push(format!("URL: {}", one_line(url.trim())));
        }
        if let Some(desc) = link.description.as_deref().filter(|d| !d.trim().is_empty()) {
            lines.push(desc.trim().to_owned());
        }
        return lines.join("\n");
    }
    if let Some(loc) = &view.location {
        let name = one_line(loc.name.as_deref().unwrap_or("Location").trim());
        lines.push(format!("[Location] {name}"));
        if let Some(addr) = loc.address.as_deref().filter(|a| !a.trim().is_empty()) {
            lines.push(format!("Address: {}", one_line(addr.trim())));
        }
        lines.push(format!(
            "Coordinates (WGS-84): {}, {}",
            loc.latitude, loc.longitude
        ));
        return lines.join("\n");
    }
    if let Some(MessageSummary::ContactCard {
        nickname,
        alias,
        username,
        organization,
        ..
    }) = &view.summary
    {
        let name = nickname
            .as_deref()
            .filter(|v| !v.trim().is_empty())
            .or(username.as_deref())
            .unwrap_or("Contact")
            .trim();
        lines.push(format!("[Contact Card] {}", one_line(name)));
        if let Some(org) = organization.as_deref().filter(|v| !v.trim().is_empty()) {
            lines.push(format!("Organization: {}", one_line(org.trim())));
        }
        if let Some(a) = alias.as_deref().filter(|v| !v.trim().is_empty()) {
            lines.push(format!("WeChat ID: {}", one_line(a.trim())));
        } else if let Some(u) = username.as_deref().filter(|v| !v.trim().is_empty()) {
            lines.push(format!("Username: {}", one_line(u.trim())));
        }
        return lines.join("\n");
    }
    let body = view.body.as_deref().unwrap_or("").trim();
    if !body.is_empty() {
        lines.push(body.to_owned());
    } else {
        lines.push(format!("[Message type {}]", view.message_type));
    }
    lines.join("\n")
}

/// Renders the combined `messages.txt` (or single-file `.txt` content).
pub(crate) fn render_messages_txt(
    plan: &DownloadPlan,
    items: &[MessageDownloadItem],
    exported_at: &str,
) -> Vec<u8> {
    if plan.packaging == DownloadPackaging::SingleFile {
        if let Some(msg) = plan.messages.first() {
            let text = msg.text_block.as_deref().unwrap_or("");
            let out = format!(
                "[{}] {}:\n{}\n",
                msg.created_at_label,
                one_line(&msg.sender_label),
                text
            );
            return out.into_bytes();
        }
    }
    let mut out = String::new();
    out.push_str(&format!("Chat: {}\n", one_line(&plan.chat_label)));
    out.push_str(&format!(
        "Exported: {} ({} messages)\n\n",
        exported_at,
        plan.messages.len()
    ));
    for (msg, item) in plan.messages.iter().zip(items.iter()) {
        out.push_str(&format!(
            "[{}] {}:\n",
            msg.created_at_label,
            one_line(&msg.sender_label)
        ));
        if let Some(text) = &msg.text_block {
            out.push_str(text);
            out.push('\n');
        } else {
            let label = match msg.kind {
                DownloadItemKind::Image => "Image",
                DownloadItemKind::Video => "Video",
                DownloadItemKind::File => "File",
                DownloadItemKind::Voice => "Voice",
                DownloadItemKind::Sticker => "Sticker",
                DownloadItemKind::Text => "Text",
            };
            match (&item.archive_path, item.resolved_variant) {
                (Some(path), Some(variant)) => {
                    let v = format!("{variant:?}").to_lowercase();
                    if let Some(fb) = item.fallback_reason {
                        out.push_str(&format!(
                            "[{label} -> {path} ({v}; fallback: {})]\n",
                            fb.as_str()
                        ));
                    } else {
                        out.push_str(&format!("[{label} -> {path} ({v})]\n"));
                    }
                }
                _ => {
                    let reason = item.reason.map_or("unavailable", |r| r.as_str());
                    out.push_str(&format!("[{label} -> skipped ({reason})]\n"));
                }
            }
        }
        out.push('\n');
    }
    out.into_bytes()
}

/// Renders `manifest.json` for a ZIP archive.
pub(crate) fn render_manifest_json(
    plan: &DownloadPlan,
    summary: &MessageDownloadSummary,
    items: &[MessageDownloadItem],
    sha256s: &[Option<String>],
    exported_at: &str,
) -> Vec<u8> {
    let manifest = ManifestDocument {
        version: 1,
        account_id: &plan.account_id,
        chat: &plan.chat_label,
        exported_at,
        quality: plan.quality,
        packaging: plan.packaging,
        summary,
        items: items
            .iter()
            .zip(sha256s.iter())
            .map(|(item, sha)| ManifestItem {
                message_id: &item.message_id,
                kind: item.kind,
                archive_path: item.archive_path.as_deref(),
                requested_variant: item.requested_variant,
                resolved_variant: item.resolved_variant,
                fallback_reason: item.fallback_reason,
                state: item.state,
                byte_length: item.actual_bytes,
                sha256: sha.as_deref(),
                reason: item.reason,
            })
            .collect(),
    };
    serde_json::to_vec_pretty(&manifest).unwrap_or_else(|_| b"{}".to_vec())
}

pub(crate) fn kind_fallback_stem(kind: DownloadItemKind) -> &'static str {
    match kind {
        DownloadItemKind::Image => "photo",
        DownloadItemKind::Video => "video",
        DownloadItemKind::File => "file",
        DownloadItemKind::Voice => "voice",
        DownloadItemKind::Sticker => "sticker",
        DownloadItemKind::Text => "message",
    }
}

pub(crate) fn media_sequence_pad(messages: &[PlannedMessage]) -> usize {
    let media_total = messages
        .iter()
        .filter(|m| m.kind != DownloadItemKind::Text)
        .count();
    if media_total >= 100 {
        3
    } else {
        2
    }
}

pub(crate) fn assign_archive_paths(messages: &mut [PlannedMessage], packaging: DownloadPackaging) {
    let mut used = BTreeSet::new();
    used.insert("messages.txt".to_ascii_lowercase());
    used.insert("manifest.json".to_ascii_lowercase());
    let pad = media_sequence_pad(messages);
    let mut seq = 0usize;

    for msg in messages.iter_mut() {
        if msg.kind == DownloadItemKind::Text {
            msg.archive_path = Some(if packaging == DownloadPackaging::SingleFile {
                let date = chrono::DateTime::from_timestamp(msg.create_time, 0)
                    .map(|dt| dt.format("%Y-%m-%d").to_string())
                    .unwrap_or_else(|| "export".into());
                format!("message-{date}.txt")
            } else {
                "messages.txt".into()
            });
            continue;
        }
        if matches!(
            msg.initial_state,
            DownloadItemState::Skipped | DownloadItemState::Failed
        ) {
            msg.archive_path = None;
            continue;
        }
        seq += 1;
        let base = preferred_media_filename(msg);
        if packaging == DownloadPackaging::SingleFile {
            msg.archive_path = Some(base);
            continue;
        }
        let prefixed = format!("{seq:0pad$}_{base}");
        let unique = deduplicate_name(prefixed, &mut used);
        msg.archive_path = Some(unique);
    }
}

pub(crate) fn preferred_media_filename(msg: &PlannedMessage) -> String {
    let active = msg.candidates.first();
    let raw = active.and_then(|c| {
        if c.use_preview {
            c.asset.preview.as_ref().map(|p| p.filename.as_str())
        } else {
            c.asset.filename.as_deref()
        }
    });
    let mime = active.and_then(|c| {
        if c.use_preview {
            c.asset.preview.as_ref().map(|p| p.content_type.as_str())
        } else {
            c.asset.content_type.as_deref()
        }
    });
    let default_ext = extension_for_mime(mime, msg.kind);
    sanitize_filename(raw.unwrap_or(kind_fallback_stem(msg.kind)), default_ext)
}

pub fn extension_for_mime(mime: Option<&str>, kind: DownloadItemKind) -> &'static str {
    match mime.unwrap_or("") {
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/x-wxgf" => "wxgf",
        "video/mp4" => "mp4",
        "video/quicktime" => "mov",
        "video/3gpp" => "3gp",
        "audio/wav" => "wav",
        "audio/mpeg" => "mp3",
        "application/pdf" => "pdf",
        "text/plain" => "txt",
        _ => match kind {
            DownloadItemKind::Image => "jpg",
            DownloadItemKind::Video => "mp4",
            DownloadItemKind::Voice => "wav",
            DownloadItemKind::Sticker => "gif",
            DownloadItemKind::File => "bin",
            DownloadItemKind::Text => "txt",
        },
    }
}

/// Sanitizes an untrusted WeChat attachment filename into a safe single path component.
pub fn sanitize_filename(raw: &str, default_ext: &str) -> String {
    let leaf = raw.rsplit(['/', '\\']).next().unwrap_or("").trim();
    let mut cleaned: String = leaf
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
            {
                '_'
            } else {
                ch
            }
        })
        .collect();
    cleaned = cleaned.trim_matches(['.', ' ']).to_owned();
    if cleaned.is_empty() {
        cleaned = "file".into();
    }
    let (mut stem, mut ext) = match cleaned.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && !e.is_empty() && e.len() <= 12 => {
            (s.to_owned(), e.to_owned())
        }
        _ => (cleaned, String::new()),
    };
    stem = stem.trim_end_matches(['.', ' ']).to_owned();
    if stem.is_empty() {
        stem = "file".into();
    }
    if ext.is_empty() && !default_ext.is_empty() {
        ext = default_ext.to_owned();
    }
    if is_windows_reserved(&stem) {
        stem.insert(0, '_');
    }
    let max_stem = 110usize.saturating_sub(ext.len());
    if stem.len() > max_stem {
        let mut end = max_stem;
        while end > 0 && !stem.is_char_boundary(end) {
            end -= 1;
        }
        stem.truncate(end);
        stem = stem.trim_end_matches(['.', ' ']).to_owned();
    }
    if stem.is_empty() {
        stem = "file".into();
    }
    if is_windows_reserved(&stem) {
        stem.insert(0, '_');
    }
    if ext.is_empty() {
        stem
    } else {
        format!("{stem}.{ext}")
    }
}

fn is_windows_reserved(stem: &str) -> bool {
    let base = stem.split('.').next().unwrap_or(stem).trim();
    matches!(
        base.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

pub fn deduplicate_name(candidate: String, used: &mut BTreeSet<String>) -> String {
    if used.insert(candidate.to_ascii_lowercase()) {
        return candidate;
    }
    let (stem, ext) = match candidate.rsplit_once('.') {
        Some((s, e)) => (s.to_owned(), Some(e.to_owned())),
        None => (candidate, None),
    };
    for n in 2..=1000 {
        let next = match &ext {
            Some(e) => format!("{stem}_{n}.{e}"),
            None => format!("{stem}_{n}"),
        };
        if used.insert(next.to_ascii_lowercase()) {
            return next;
        }
    }
    format!("{stem}_{}", uuid::Uuid::new_v4().simple())
}

pub(crate) fn build_suggested_filename(
    messages: &[PlannedMessage],
    packaging: DownloadPackaging,
    chat_label: &str,
) -> String {
    if packaging == DownloadPackaging::SingleFile {
        if let Some(msg) = messages.first() {
            if let Some(path) = msg.archive_path.clone() {
                return path;
            }
            return preferred_media_filename(msg);
        }
    }
    let date = chrono::Utc::now().format("%Y-%m-%d");
    let slug: String = chat_label
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else if c.is_whitespace() || c == '-' || c == '_' {
                '-'
            } else {
                '\0'
            }
        })
        .filter(|&c| c != '\0')
        .collect();
    let slug = slug
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let slug = if slug.is_empty() {
        "messages".into()
    } else {
        slug.chars().take(40).collect::<String>()
    };
    format!("wechat-{slug}-{date}.zip")
}
