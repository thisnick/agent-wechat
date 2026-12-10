//! Synthetic Favorites CDN object storage, upload stubs and downloads.
//!
//! Each seeded or stored Favorites media blob (picture thumbnail/original,
//! video cover/MP4, file attachment or `WeNoteHtmlFile` HTML body) is encrypted
//! with its AES-128-ECB key in `favorite_media_objects` and decrypted with full
//! key, size and MD5 verification when `FavoritesRpc::Download` is answered.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use wechat_protocol::{
    crypto,
    favorites::{
        favorite_file_key, favorite_note_body_digest, favorite_note_html, favorite_note_parts_html,
        parse_favorite_note, FavoriteCdnFile, FavoriteDownloadDescriptor, FavoriteFastUploadCheck,
        FavoriteFastUploadResult, FavoriteFileDigest, FavoriteFileType, FavoriteNotePart,
        PreparedFavoriteUpload,
    },
};

/// Pixel dimensions for synthetic Favorites image thumbnails (16:10).
pub(super) const THUMB_WIDTH: u32 = 320;
pub(super) const THUMB_HEIGHT: u32 = 200;
/// Pixel dimensions for synthetic Favorites standalone photo originals (16:10).
pub(super) const PHOTO_WIDTH: u32 = 800;
pub(super) const PHOTO_HEIGHT: u32 = 500;
/// Pixel dimensions for synthetic Favorites rich-note inline photo originals (16:10).
pub(super) const NOTE_PHOTO_WIDTH: u32 = 640;
pub(super) const NOTE_PHOTO_HEIGHT: u32 = 400;
/// Pixel dimensions for synthetic Favorites 16:9 video cover thumbnails.
pub(super) const VIDEO_COVER_WIDTH: u32 = 640;
pub(super) const VIDEO_COVER_HEIGHT: u32 = 360;

/// Minimal valid MP4 fixture shared by simulator video messages, Moments and Favorites.
const SAMPLE_VIDEO_MP4: &[u8] = include_bytes!("../fixtures/sample.mp4");

/// Create the synthetic Favorites upload and media object tables.
pub(super) fn create(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS favorite_uploads(
            account TEXT NOT NULL,
            file_key TEXT NOT NULL,
            file_id TEXT NOT NULL,
            aes_key TEXT NOT NULL,
            full_md5 TEXT NOT NULL,
            size INTEGER NOT NULL,
            PRIMARY KEY(account, file_key)
        );
        CREATE TABLE IF NOT EXISTS favorite_media_objects(
            account TEXT NOT NULL,
            file_id TEXT NOT NULL,
            aes_key TEXT NOT NULL,
            full_md5 TEXT NOT NULL,
            size INTEGER NOT NULL,
            encrypted BLOB NOT NULL,
            PRIMARY KEY(account, file_id)
        );",
    )?;
    Ok(())
}

/// Deterministic 16-byte AES key derived from account and object label.
pub(super) fn derive_aes_key(account: &str, label: &str) -> [u8; 16] {
    let digest = Sha256::digest(format!("simfav-aes-v1:{account}:{label}").as_bytes());
    let mut key = [0u8; 16];
    key.copy_from_slice(&digest[..16]);
    key
}

/// Render a deterministic synthetic JPEG illustration for Favorites photos and video covers.
pub(super) fn render_jpeg(art: &str, width: u32, height: u32) -> Result<Vec<u8>> {
    crate::engine::moments::render_jpeg(art, width, height)
}

/// Render a deterministic synthetic PNG illustration for Favorites photos.
pub(super) fn render_png(art: &str, width: u32, height: u32) -> Result<Vec<u8>> {
    crate::engine::moments::render_png(art, width, height)
}

/// Return the bundled minimal valid MP4 bytes for Favorites video fixtures.
pub(super) fn video_fixture_bytes() -> &'static [u8] {
    SAMPLE_VIDEO_MP4
}

/// Build a small synthetic PDF document with distinct title/body text so each
/// seeded file fixture carries realistic PDF bytes and its own MD5 digest.
pub(super) fn pdf_fixture_bytes(title: &str, summary: &str) -> Vec<u8> {
    let safe_title = title.replace(['(', ')', '\\'], "");
    let safe_summary = summary.replace(['(', ')', '\\'], "");
    format!(
        "%PDF-1.4\n\
         1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
         2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
         3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R >> endobj\n\
         4 0 obj << /Length {} >> stream\n\
         BT /F1 12 Tf 72 720 Td ({safe_title} - {safe_summary}) Tj ET\n\
         endstream endobj\n\
         trailer << /Root 1 0 R >>\n\
         %%EOF\n",
        safe_title.len() + safe_summary.len() + 36
    )
    .into_bytes()
}

/// Encrypt and store one synthetic Favorites CDN object for `account`, returning
/// the [`FavoriteCdnFile`] metadata to place inside `<dataitem>`.
pub(super) fn store_object(
    db: &Connection,
    account: &str,
    file_id: &str,
    aes_key: &[u8; 16],
    plaintext: &[u8],
    note_body: bool,
) -> Result<FavoriteCdnFile> {
    ensure!(!plaintext.is_empty(), "empty_simulator_favorite_media");
    let digest = if note_body {
        favorite_note_body_digest(plaintext)?
    } else {
        FavoriteFileDigest::of(plaintext)?
    };
    let file_key = favorite_file_key(file_id, &digest.full_md5, false);
    let prepared =
        PreparedFavoriteUpload::with_key(plaintext, FavoriteFileType::Image, &file_key, aes_key)?;
    let aes_key_hex = prepared.key_hex();
    db.execute(
        "INSERT OR REPLACE INTO favorite_media_objects(\
             account, file_id, aes_key, full_md5, size, encrypted\
         ) VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            account,
            file_id,
            aes_key_hex,
            digest.full_md5,
            i64::from(digest.size),
            prepared.encrypted.as_slice(),
        ],
    )?;
    Ok(FavoriteCdnFile {
        url: file_id.to_owned(),
        key: aes_key_hex,
        digest,
    })
}

/// Answer [`FavoritesRpc::Download`]: verify account ownership, AES key,
/// decryption and digest invariants, then return base64-encoded plaintext bytes.
pub(super) fn download(
    db: &Connection,
    account: &str,
    descriptor: &FavoriteDownloadDescriptor,
) -> Result<Value> {
    descriptor.validate()?;
    let (stored_key, stored_md5, stored_size, encrypted): (String, String, i64, Vec<u8>) = db
        .query_row(
            "SELECT aes_key, full_md5, size, encrypted FROM favorite_media_objects \
             WHERE account=?1 AND file_id=?2",
            params![account, descriptor.file_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .context("simulator_media_not_found")?;
    let requested_key = hex_bytes(&descriptor.aes_key);
    ensure!(
        stored_key.eq_ignore_ascii_case(&requested_key),
        "simulator_media_key_mismatch"
    );
    let plaintext = wechat_protocol::media::decrypt_cdn(&encrypted, &descriptor.aes_key)
        .context("media_integrity_failed")?;
    let actual_md5 = hex_bytes(&crypto::md5(&plaintext));
    ensure!(
        !plaintext.is_empty()
            && plaintext.len() as i64 == stored_size
            && actual_md5.eq_ignore_ascii_case(&stored_md5)
            && descriptor
                .expected_bytes
                .is_none_or(|expected| expected == plaintext.len() as u64)
            && descriptor
                .expected_md5
                .as_deref()
                .is_none_or(|expected| expected.eq_ignore_ascii_case(&actual_md5)),
        "media_integrity_failed"
    );
    Ok(json!(STANDARD.encode(plaintext)))
}

/// Answer [`FavoritesRpc::CheckFastUpload`].
pub(super) fn check_fast_upload(
    db: &Connection,
    account: &str,
    checks: &[FavoriteFastUploadCheck],
) -> Result<Vec<FavoriteFastUploadResult>> {
    let mut results = Vec::with_capacity(checks.len());
    for check in checks {
        let found: Option<(String, String)> = db
            .query_row(
                "SELECT file_id, aes_key FROM favorite_uploads \
                 WHERE account=?1 AND full_md5=?2 AND size=?3 LIMIT 1",
                params![account, check.digest.full_md5, i64::from(check.digest.size)],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (file_id, aes_key) = found.unwrap_or_default();
        results.push(FavoriteFastUploadResult {
            data_id: check.data_id.clone(),
            file_id,
            aes_key,
            status: 0,
        });
    }
    Ok(results)
}

/// Answer [`FavoritesRpc::Upload`].
pub(super) fn upload_file(
    db: &Connection,
    account: &str,
    file_type: FavoriteFileType,
    file_key: &str,
    aes_key_hex: &str,
    digest: FavoriteFileDigest,
) -> Result<FavoriteCdnFile> {
    let file_id = format!("simfav_{}_{file_key}", file_type.code());
    db.execute(
        "INSERT OR REPLACE INTO favorite_uploads(\
             account, file_key, file_id, aes_key, full_md5, size\
         ) VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            account,
            file_key,
            file_id,
            aes_key_hex,
            digest.full_md5,
            i64::from(digest.size),
        ],
    )?;
    Ok(FavoriteCdnFile {
        url: file_id,
        key: aes_key_hex.to_owned(),
        digest,
    })
}

/// Best-effort reconstruction of an edited or newly added note's `WeNoteHtmlFile`
/// body so subsequent UI reads of that note can also download its HTML body.
///
/// Only stores bytes when the reconstructed HTML matches both `<fullmd5>` and
/// `<fullsize>` exactly; never fails the surrounding add/edit transaction.
pub(super) fn maybe_store_note_body_from_xml(db: &Connection, account: &str, xml: &str) {
    let Ok(stored) = parse_favorite_note(xml) else {
        return;
    };
    let Some((file_id, aes_key_hex, full_md5, full_size)) = extract_note_body_ref(xml) else {
        return;
    };
    let exists = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM favorite_media_objects WHERE account=?1 AND file_id=?2)",
            params![account, file_id],
            |r| r.get::<_, bool>(0),
        )
        .unwrap_or(true);
    if exists {
        return;
    }
    let Some(aes_key) = decode_aes_key_hex(&aes_key_hex) else {
        return;
    };
    let text = extract_note_text_abstract(xml).unwrap_or_default();
    let trimmed = text.trim_end_matches('\n');
    let mut candidates = Vec::new();
    if stored.media.is_empty() && !trimmed.is_empty() {
        candidates.push(favorite_note_html(trimmed));
    } else if !stored.media.is_empty() {
        let mut parts = Vec::new();
        if !trimmed.is_empty() {
            parts.push(FavoriteNotePart::Text(trimmed.to_owned()));
        }
        for item in &stored.media {
            parts.push(FavoriteNotePart::Media(Box::new(item.clone())));
        }
        if let Ok(html) = favorite_note_parts_html(&parts) {
            candidates.push(html);
        }
    }
    for html in candidates {
        let bytes = html.as_bytes();
        if bytes.len() as u64 == full_size
            && hex_bytes(&crypto::md5(bytes)).eq_ignore_ascii_case(&full_md5)
        {
            let _ = store_object(db, account, &file_id, &aes_key, bytes, true);
            break;
        }
    }
}

fn extract_xml_tag_value(fragment: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = fragment.find(&open)? + open.len();
    let end = fragment[start..].find(&close)?;
    let value = fragment[start..start + end].trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn extract_note_body_ref(xml: &str) -> Option<(String, String, String, u64)> {
    let body_marker = "htmlid=\"WeNoteHtmlFile\"";
    let marker_pos = xml.find(body_marker)?;
    let start = xml[..marker_pos].rfind("<dataitem")?;
    let end = xml[marker_pos..].find("</dataitem>")? + marker_pos;
    let chunk = &xml[start..end];
    let file_id = extract_xml_tag_value(chunk, "cdn_dataurl")
        .or_else(|| extract_xml_tag_value(chunk, "cdndataurl"))?;
    let key = extract_xml_tag_value(chunk, "cdn_datakey")
        .or_else(|| extract_xml_tag_value(chunk, "cdndatakey"))?;
    let md5 = extract_xml_tag_value(chunk, "fullmd5")?;
    let size = extract_xml_tag_value(chunk, "fullsize")?
        .parse::<u64>()
        .ok()?;
    Some((file_id, key, md5, size))
}

fn extract_note_text_abstract(xml: &str) -> Option<String> {
    let marker = "htmlid=\"-1\"";
    let marker_pos = xml.find(marker)?;
    let start = xml[..marker_pos].rfind("<dataitem")?;
    let end = xml[marker_pos..].find("</dataitem>")? + marker_pos;
    let raw = extract_xml_tag_value(&xml[start..end], "datadesc")?;
    Some(
        raw.replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&amp;", "&"),
    )
}

fn decode_aes_key_hex(raw: &str) -> Option<[u8; 16]> {
    if raw.len() != 32 {
        return None;
    }
    let mut out = [0u8; 16];
    for (idx, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&raw[idx * 2..idx * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn hex_bytes(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
