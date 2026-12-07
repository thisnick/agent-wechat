//! Verified data portion of a small Favorites Storage packet.
//! There is intentionally no transport or route selection here: the caller
//! must use the separately admitted account policy and connection headers.
use super::rsa_key::{SnsCdnRsaPublicKey, SnsCdnUploadKey};
use super::{FavoriteSafeRoute, MixedNoteDocument, NoteDocumentUpload, TextNoteDocument};
use crate::{
    crypto,
    media::{unpack_cdn, CdnFields},
};
use anyhow::{ensure, Result};
use zeroize::Zeroizing;

// Conservative local budget for a single document packet. This is not a
// claim about the CDN's configured packet/block size for any account.
const MAX_PLAINTEXT: usize = 32 * 1024 - 16;
pub(super) const MAX_MIXED_BODY_PLAINTEXT: usize = 128 * 1024 - 16;
const MAX_REPLY: usize = 64 * 1024;

// The safe ordinary-size variant does not put the file key, or an RSA
// wrapping of it, on the packet header. Retain the key for the note XML.
enum FileProtection {
    Ordinary(SnsCdnUploadKey),
    Safe {
        key: Zeroizing<[u8; 16]>,
        version: u32,
    },
}

impl FileProtection {
    fn key_bytes(&self) -> &[u8; 16] {
        match self {
            Self::Ordinary(value) => value.key_bytes(),
            Self::Safe { key, .. } => key,
        }
    }
}

/// Encrypted data for a one-packet Favorites note document.
/// Preparing it never selects a route, uploads data or creates a note.
pub struct FavoriteStorageDocumentPacket {
    data: StoragePacketData,
    protection: FileProtection,
}

struct StoragePacketData {
    sequence: u32,
    length: u32,
    digest: [u8; 16],
    sha256: [u8; 32],
    encrypted: Zeroizing<Vec<u8>>,
}

impl FavoriteStorageDocumentPacket {
    /// Prepare one document with a fresh binary key, wrapped by the ordinary
    /// version-1 upload public key. This is not a fallback for a safe or
    /// extension-configured route.
    pub fn prepare(document: &TextNoteDocument, sequence: u32) -> Result<Self> {
        Self::prepare_bytes(document.html(), sequence, None)
    }

    /// Prepare the separately stored HTML body of a mixed note. This does
    /// not prepare or acknowledge any of its media references.
    pub fn prepare_mixed(document: &MixedNoteDocument, sequence: u32) -> Result<Self> {
        Self::prepare_bytes(document.html(), sequence, None)
    }

    /// Prepare the data portion for the safe packet variant. Does not send
    /// a request or choose between candidate CDN configurations.
    pub fn prepare_safe_document(
        document: &TextNoteDocument,
        sequence: u32,
        route: &FavoriteSafeRoute,
    ) -> Result<Self> {
        ensure!(
            route.filetype() == 10001,
            "Favorite document requires the document storage route"
        );
        Self::prepare_bytes(document.html(), sequence, Some(route.config().version))
    }

    /// Prepare a mixed note's separate body using the safe packet variant.
    /// Media and thumbnail receipts are still required for the cloud item.
    pub fn prepare_safe_mixed(
        document: &MixedNoteDocument,
        sequence: u32,
        route: &FavoriteSafeRoute,
    ) -> Result<Self> {
        ensure!(
            route.filetype() == 10001,
            "Favorite document requires the document storage route"
        );
        Self::prepare_bytes_with_limit(
            document.html(),
            sequence,
            Some(route.config().version),
            MAX_MIXED_BODY_PLAINTEXT,
        )
    }

    /// Prepare bytes produced by a trusted editor that only replaced reviewed
    /// text spans in the authenticated legacy note HTML. This does not admit
    /// public HTML or transmit the file.
    pub fn prepare_safe_revision_html(
        html: &[u8],
        sequence: u32,
        route: &FavoriteSafeRoute,
    ) -> Result<Self> {
        ensure!(
            route.filetype() == 10001 && route.config().version != 0,
            "Favorite revised document requires its authenticated storage route"
        );
        ensure!(
            super::note_revision::valid_bridge_html(html),
            "Invalid legacy favorite note HTML"
        );
        Self::prepare_bytes_with_limit(
            html,
            sequence,
            Some(route.config().version),
            MAX_MIXED_BODY_PLAINTEXT,
        )
    }

    fn prepare_bytes(plaintext: &[u8], sequence: u32, safe_version: Option<u32>) -> Result<Self> {
        Self::prepare_bytes_with_limit(plaintext, sequence, safe_version, MAX_PLAINTEXT)
    }

    fn prepare_bytes_with_limit(
        plaintext: &[u8],
        sequence: u32,
        safe_version: Option<u32>,
        limit: usize,
    ) -> Result<Self> {
        ensure!(sequence != 0, "Invalid favorite storage sequence");
        ensure!(
            (1..=limit).contains(&plaintext.len()),
            "Note exceeds one-packet budget"
        );
        let protection = match safe_version {
            Some(version) => FileProtection::Safe {
                key: Zeroizing::new(crypto::random::<16>()?),
                version,
            },
            None => FileProtection::Ordinary(SnsCdnUploadKey::generate(
                &SnsCdnRsaPublicKey::default_sns_v1()?,
            )?),
        };
        Ok(Self {
            data: StoragePacketData::encrypt(plaintext, sequence, protection.key_bytes())?,
            protection,
        })
    }

    /// Exact payload fields, excluding routing, account authentication and
    /// optional negotiated headers. These fields alone are not a request.
    pub fn payload_fields(&self) -> CdnFields {
        let mut fields = self.data.payload_fields(10001);
        match &self.protection {
            FileProtection::Ordinary(key) => {
                fields.insert("rsaver".into(), b"1".to_vec());
                fields.insert("rsavalue".into(), key.rsa_value().to_vec());
            }
            FileProtection::Safe { .. } => {
                fields.insert("safeproto".into(), b"1".to_vec());
                fields.insert("nocheckaeskey".into(), b"1".to_vec());
            }
        }
        fields
    }

    /// Consume the single pending packet and validate its reply body.
    ///
    /// Call only after receiving the response on the same authenticated
    /// operation and validating its HTTP status and control headers. The
    /// only pending sequence covers the entire ciphertext range.
    pub fn accept_reply(self, version: u32, body: &[u8]) -> Result<NoteDocumentUpload> {
        ensure!(
            body.len() <= MAX_REPLY,
            "Favorite storage response exceeds budget"
        );
        let mut fields = unpack_cdn(body)?;
        if let FileProtection::Safe {
            version: expected, ..
        } = &self.protection
        {
            ensure!(
                version == *expected,
                "Safe note reply is bound to another route version"
            );
            ensure!(
                !fields.contains_key("aeskey"),
                "Unexpected replacement of the safe note file key"
            );
        }
        let value = |name| fields.get(name).map(Vec::as_slice);
        if matches!(&self.protection, FileProtection::Safe { .. }) {
            // The authenticated route version identifies the request; the
            // reply has its own version (including 0) and is correlated by
            // the pending sequence on the same certificate-verified socket.
            ensure!(
                canonical_reply_version(value("ver")),
                "Invalid safe favorite response version"
            );
        } else {
            ensure!(
                value("ver") == Some(version.to_string().as_bytes()),
                "Favorite storage response version mismatch"
            );
        }
        self.data.validate_reply_fields(&fields)?;
        let locator = reply_locator(&mut fields)?;
        match &self.protection {
            FileProtection::Safe { .. } => NoteDocumentUpload::from_verified_storage_reply(
                locator,
                *self.protection.key_bytes(),
                self.data.digest,
                self.data.length,
                self.data.sha256,
            ),
            FileProtection::Ordinary(..) => NoteDocumentUpload::from_completed_transfer(
                locator,
                *self.protection.key_bytes(),
                self.data.digest,
                self.data.length,
            ),
        }
    }
}

fn canonical_reply_version(value: Option<&[u8]>) -> bool {
    value.is_some_and(|raw| {
        std::str::from_utf8(raw)
            .ok()
            .and_then(|s| s.parse::<u32>().ok())
            .is_some_and(|n| raw == n.to_string().as_bytes())
    })
}

fn reply_locator(fields: &mut CdnFields) -> Result<String> {
    let locator = fields
        .remove("fileid")
        .ok_or_else(|| anyhow::anyhow!("Missing favorite storage locator"))?;
    Ok(String::from_utf8(locator)?)
}

impl StoragePacketData {
    fn encrypt(plaintext: &[u8], sequence: u32, key: &[u8; 16]) -> Result<Self> {
        let encrypted = Zeroizing::new(crypto::aes_128_ecb_encrypt(key, plaintext)?);
        ensure!(
            encrypted.len() == (plaintext.len() / 16 + 1) * 16,
            "Invalid favorite ciphertext length"
        );
        Ok(Self {
            sequence,
            length: plaintext.len() as u32,
            digest: crypto::md5_array(plaintext),
            sha256: crypto::sha256_array(plaintext),
            encrypted,
        })
    }

    fn payload_fields(&self, filetype: u32) -> CdnFields {
        let original = hex::encode(self.digest).into_bytes();
        let packet = hex::encode(crypto::md5_array(&self.encrypted)).into_bytes();
        [
            ("seq", self.sequence.to_string().into_bytes()),
            ("filetype", filetype.to_string().into_bytes()),
            ("apptype", b"10".to_vec()),
            ("totalsize", self.encrypted.len().to_string().into_bytes()),
            ("rawtotalsize", self.length.to_string().into_bytes()),
            ("filemd5", original.clone()),
            ("rawfilemd5", original),
            ("rangestart", b"0".to_vec()),
            (
                "rangeend",
                (self.encrypted.len() - 1).to_string().into_bytes(),
            ),
            ("filedatamd5", packet.clone()),
            ("blockmd5", packet),
            ("filedata", self.encrypted.to_vec()),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect()
    }

    fn validate_reply_fields(&self, fields: &CdnFields) -> Result<()> {
        validate_ack(
            fields,
            self.sequence,
            self.length as usize,
            &hex::encode(self.digest),
        )
    }
}

fn validate_ack(fields: &CdnFields, sequence: u32, length: usize, md5: &str) -> Result<()> {
    let value = |name| fields.get(name).map(Vec::as_slice);
    ensure!(
        value("retcode") == Some(b"0"),
        "Favorite storage response was not successful"
    );
    ensure!(
        value("seq") == Some(sequence.to_string().as_bytes()),
        "Favorite storage response sequence mismatch"
    );
    for name in [
        "isretry",
        "retrysec",
        "isoverload",
        "isgetcdn",
        "retrans",
        "droprateflag",
    ] {
        ensure!(
            value(name).is_none_or(|raw| raw == b"0"),
            "Unsupported favorite storage response control"
        );
    }
    if let Some(size) = value("rawtotalsize") {
        ensure!(
            size == length.to_string().as_bytes(),
            "Favorite storage response size mismatch"
        );
    }
    if let Some(digest) = value("filemd5") {
        ensure!(
            digest.eq_ignore_ascii_case(md5.as_bytes()),
            "Favorite storage response checksum mismatch"
        );
    }
    Ok(())
}

pub use mixed_media::{
    prepare_favorite_storage_media, prepare_favorite_storage_pdf, FavoriteStorageOriginalUpload,
    FavoriteStorageThumbnailUpload,
};

mod mixed_media {
    use super::{canonical_reply_version, reply_locator, validate_ack, MAX_REPLY};
    use crate::{
        crypto,
        favorites::{
            favorite_pdf_bytes, FavoriteSafeRoute, MixedNoteMediaFormat, MixedNoteOriginalUpload,
            MixedNoteThumbnailUpload,
        },
        media::{unpack_cdn, CdnFields},
    };
    use anyhow::{anyhow, ensure, Result};
    use std::{
        collections::BTreeSet,
        sync::{Arc, Mutex},
    };
    use zeroize::Zeroizing;

    // Legacy /uploadstorage bitmap size; uploadv4 and the large-file paths
    // use a different block size/profile and must not be selected here.
    pub(super) const BLOCK: usize = 128 * 1024;
    const MAX_IMAGE: usize = 16 * 1024 * 1024;
    const MAX_VIDEO: usize = 24 * 1024 * 1024;
    const MAX_PDF: usize = 24 * 1024 * 1024;
    const MAX_THUMBNAIL: usize = 2 * 1024 * 1024;
    const MAX_MEDIA_EDGE: u32 = 16_384;

    #[derive(Clone, Copy)]
    enum MediaRole {
        Original,
        Thumbnail,
    }

    /// Safe legacy upload state for one reviewed image, video, or PDF original.
    /// A receipt is available only after every ciphertext range was acknowledged.
    pub struct FavoriteStorageOriginalUpload<'a> {
        inner: MediaUpload<'a>,
        format: MixedNoteMediaFormat,
    }

    /// Independent safe legacy upload state for that resource's JPEG thumbnail.
    pub struct FavoriteStorageThumbnailUpload<'a>(MediaUpload<'a>);

    struct MediaUpload<'a> {
        route: &'a FavoriteSafeRoute,
        version: u32,
        sequences: Arc<Mutex<BTreeSet<u32>>>,
        plaintext: &'a [u8],
        dimensions: (u32, u32),
        total: usize,
        digest: String,
        md5: [u8; 16],
        filekey: String,
        key: Zeroizing<[u8; 16]>,
        progress: Progress,
    }

    enum Progress {
        Ready { start: usize },
        Pending(Pending),
        Complete,
        Failed,
    }

    struct Pending {
        sequence: u32,
        start: usize,
        end: usize,
        digest: String,
    }

    /// Prepare an original and its independent JPEG thumbnail for one already
    /// admitted safe route. No route fallback or network request is performed.
    /// Both states borrow the exact reviewed bytes and require their own ACKs.
    pub fn prepare_favorite_storage_media<'a>(
        route: &'a FavoriteSafeRoute,
        data_id: &str,
        original_format: MixedNoteMediaFormat,
        original: &'a [u8],
        thumbnail_jpeg: &'a [u8],
    ) -> Result<(
        FavoriteStorageOriginalUpload<'a>,
        FavoriteStorageThumbnailUpload<'a>,
    )> {
        ensure!(
            data_id.len() == 32
                && data_id
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
            "Invalid favorite media data ID"
        );
        // The favorite datatype, not local role, selects filetype. The video
        // thumbnail is still 10002 although its own content is JPEG.
        let (filetype, max_original) = match original_format {
            MixedNoteMediaFormat::Jpeg | MixedNoteMediaFormat::Png => (10001, MAX_IMAGE),
            MixedNoteMediaFormat::Mp4 => (10002, MAX_VIDEO),
            MixedNoteMediaFormat::Pdf => {
                return Err(anyhow!("Favorite PDF uses original-only storage"));
            }
        };
        ensure!(
            route.filetype() == filetype && route.config().version != 0,
            "Favorite media cannot use this safe upload route"
        );
        ensure!(
            (1..=max_original).contains(&original.len())
                && (1..=MAX_THUMBNAIL).contains(&thumbnail_jpeg.len()),
            "Favorite media exceeds legacy upload budget"
        );
        let original_dimensions = dimensions(original_format, original)?;
        let thumbnail_dimensions = dimensions(MixedNoteMediaFormat::Jpeg, thumbnail_jpeg)?;
        let sequences = Arc::new(Mutex::new(BTreeSet::new()));
        let original = MediaUpload::prepare(
            route,
            data_id,
            original,
            original_dimensions,
            MediaRole::Original,
            Arc::clone(&sequences),
        )?;
        let thumbnail = MediaUpload::prepare(
            route,
            data_id,
            thumbnail_jpeg,
            thumbnail_dimensions,
            MediaRole::Thumbnail,
            sequences,
        )?;
        ensure!(
            original.filekey != thumbnail.filekey && original.key != thumbnail.key,
            "Repeated favorite media role identity"
        );
        Ok((
            FavoriteStorageOriginalUpload {
                inner: original,
                format: original_format,
            },
            FavoriteStorageThumbnailUpload(thumbnail),
        ))
    }

    /// Prepare an independent classic Favorite file original without a
    /// thumbnail. Only an admitted safe 10001 route may carry a reviewed PDF.
    pub fn prepare_favorite_storage_pdf<'a>(
        route: &'a FavoriteSafeRoute,
        data_id: &str,
        original: &'a [u8],
    ) -> Result<FavoriteStorageOriginalUpload<'a>> {
        ensure!(
            data_id.len() == 32
                && data_id
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
            "Invalid favorite PDF data ID"
        );
        ensure!(
            route.filetype() == 10001 && route.config().version != 0,
            "Favorite PDF cannot use this safe upload route"
        );
        ensure!(
            (256..=MAX_PDF).contains(&original.len()) && favorite_pdf_bytes(original),
            "Invalid favorite PDF or outside the legacy upload budget"
        );
        Ok(FavoriteStorageOriginalUpload {
            inner: MediaUpload::prepare(
                route,
                data_id,
                original,
                (0, 0),
                MediaRole::Original,
                Arc::new(Mutex::new(BTreeSet::new())),
            )?,
            format: MixedNoteMediaFormat::Pdf,
        })
    }

    impl FavoriteStorageOriginalUpload<'_> {
        /// Stable per-role content-derived identity for every upload request.
        pub fn filekey(&self) -> &str {
            &self.inner.filekey
        }

        /// Inspected dimensions for visual media, or `(0, 0)` for a PDF.
        pub fn dimensions(&self) -> (u32, u32) {
            self.inner.dimensions
        }

        /// Prepare only the next range. Supply a fresh sequence and use the
        /// same authenticated connection and task identity for the whole file.
        pub fn begin_packet(
            &mut self,
            route: &FavoriteSafeRoute,
            sequence: u32,
        ) -> Result<CdnFields> {
            self.inner.begin_packet(route, sequence)
        }

        /// Pass the positive HTTP response from the same authenticated
        /// connection. Returns a receipt only on terminal locator + full coverage.
        /// Invalid or ambiguous ACKs permanently stop this operation.
        pub fn accept_packet(
            &mut self,
            route: &FavoriteSafeRoute,
            body: &[u8],
        ) -> Result<Option<MixedNoteOriginalUpload>> {
            self.inner
                .accept_packet(route, body)?
                .map(|file_id| {
                    MixedNoteOriginalUpload::from_completed_transfer(
                        self.format,
                        file_id,
                        *self.inner.key,
                        self.inner.md5,
                        self.inner.plaintext.len() as u32,
                        self.inner.plaintext,
                    )
                })
                .transpose()
        }

        #[cfg(test)]
        pub(super) fn reference_ciphertext(&self) -> Vec<u8> {
            crypto::aes_128_ecb_encrypt(&*self.inner.key, self.inner.plaintext).unwrap()
        }
    }

    impl FavoriteStorageThumbnailUpload<'_> {
        /// Stable thumbnail identity, distinct from the original file's key.
        pub fn filekey(&self) -> &str {
            &self.0.filekey
        }

        /// Inspected JPEG dimensions, not an upload header.
        pub fn dimensions(&self) -> (u32, u32) {
            self.0.dimensions
        }

        /// Prepare this independent JPEG's next ciphertext range.
        pub fn begin_packet(
            &mut self,
            route: &FavoriteSafeRoute,
            sequence: u32,
        ) -> Result<CdnFields> {
            self.0.begin_packet(route, sequence)
        }

        /// Pass the same authenticated operation's positive response. A
        /// separate JPEG needs its own full coverage and terminal locator.
        pub fn accept_packet(
            &mut self,
            route: &FavoriteSafeRoute,
            body: &[u8],
        ) -> Result<Option<MixedNoteThumbnailUpload>> {
            self.0
                .accept_packet(route, body)?
                .map(|file_id| {
                    MixedNoteThumbnailUpload::from_completed_transfer(
                        file_id,
                        *self.0.key,
                        self.0.md5,
                        self.0.plaintext.len() as u32,
                        self.0.plaintext,
                    )
                })
                .transpose()
        }
    }

    impl<'a> MediaUpload<'a> {
        fn prepare(
            route: &'a FavoriteSafeRoute,
            data_id: &str,
            plaintext: &'a [u8],
            dimensions: (u32, u32),
            role: MediaRole,
            sequences: Arc<Mutex<BTreeSet<u32>>>,
        ) -> Result<Self> {
            let key = Zeroizing::new(crypto::random::<16>()?);
            ensure!(*key != [0; 16], "Invalid favorite media encryption key");
            let md5 = crypto::md5_array(plaintext);
            let digest = hex::encode(md5);
            let suffix = match role {
                MediaRole::Original => "_data",
                MediaRole::Thumbnail => "_thumb",
            };
            let filekey = hex::encode(crypto::md5_array(
                format!("{data_id}{digest}{suffix}").as_bytes(),
            ));
            Ok(Self {
                route,
                version: route.config().version,
                sequences,
                plaintext,
                dimensions,
                total: (plaintext.len() / 16 + 1) * 16,
                digest,
                md5,
                filekey,
                key,
                progress: Progress::Ready { start: 0 },
            })
        }

        fn validate_route(&self, route: &FavoriteSafeRoute) -> Result<()> {
            ensure!(
                std::ptr::eq(self.route, route) && route.config().version == self.version,
                "Favorite media upload route changed"
            );
            Ok(())
        }

        fn begin_packet(&mut self, route: &FavoriteSafeRoute, sequence: u32) -> Result<CdnFields> {
            self.validate_route(route)?;
            let Progress::Ready { start } = self.progress else {
                return Err(anyhow!("Favorite media is not ready for another range"));
            };
            ensure!(
                sequence != 0
                    && self
                        .sequences
                        .lock()
                        .map_err(|_| anyhow!("Favorite media sequence state unavailable"))?
                        .insert(sequence),
                "Invalid or reused favorite media sequence"
            );
            let plain_end = (start + BLOCK).min(self.plaintext.len());
            let plain = &self.plaintext[start..plain_end];
            let padding_only = plain.is_empty();
            // AES-ECB uses the same file key for each range; apply PKCS#7 only
            // at EOF. If EOF is exactly block-aligned, its standalone final
            // padding block is available only after the last full block's ACK.
            let encrypted = if plain.len() == BLOCK {
                std::mem::take(&mut *crypto::aes_128_ecb_encrypt_no_pad(&*self.key, plain)?)
            } else {
                crypto::aes_128_ecb_encrypt(&*self.key, plain)?
            };
            ensure!(
                (16..=BLOCK).contains(&encrypted.len())
                    && start + encrypted.len() <= self.total
                    && (encrypted.len() == BLOCK || start + encrypted.len() == self.total),
                "Invalid favorite media ciphertext range"
            );
            let end = start + encrypted.len() - 1;
            let digest = hex::encode(crypto::md5_array(&encrypted));
            let mut fields: CdnFields = [
                ("seq", sequence.to_string().into_bytes()),
                ("filetype", route.filetype().to_string().into_bytes()),
                ("apptype", b"10".to_vec()),
                ("totalsize", self.total.to_string().into_bytes()),
                (
                    "rawtotalsize",
                    self.plaintext.len().to_string().into_bytes(),
                ),
                ("filemd5", self.digest.as_bytes().to_vec()),
                ("rawfilemd5", self.digest.as_bytes().to_vec()),
                ("filekey", self.filekey.as_bytes().to_vec()),
                ("rangestart", start.to_string().into_bytes()),
                ("rangeend", end.to_string().into_bytes()),
                ("blockmd5", digest.as_bytes().to_vec()),
                ("filedata", encrypted),
                ("hasthumb", b"0".to_vec()),
                ("thumbtotalsize", b"0".to_vec()),
                ("rawthumbsize", b"0".to_vec()),
                ("rawthumbmd5", Vec::new()),
                ("isstorevideo", b"0".to_vec()),
                ("safeproto", b"1".to_vec()),
                ("nocheckaeskey", b"1".to_vec()),
            ]
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect();
            // The native overflow packet has its own block hash and sequence,
            // but omits filedatamd5.
            if !padding_only {
                fields.insert("filedatamd5".into(), digest.as_bytes().to_vec());
            }
            self.progress = Progress::Pending(Pending {
                sequence,
                start,
                end,
                digest,
            });
            Ok(fields)
        }

        fn accept_packet(
            &mut self,
            route: &FavoriteSafeRoute,
            body: &[u8],
        ) -> Result<Option<String>> {
            self.validate_route(route)?;
            let Progress::Pending(pending) =
                std::mem::replace(&mut self.progress, Progress::Failed)
            else {
                return Err(anyhow!("No outstanding favorite media range"));
            };
            ensure!(
                body.len() <= MAX_REPLY,
                "Favorite media reply exceeds budget"
            );
            let mut fields = unpack_cdn(body)?;
            let value = |name| fields.get(name).map(Vec::as_slice);
            ensure!(
                canonical_reply_version(value("ver")),
                "Invalid favorite media reply version"
            );
            ensure!(
                !fields.contains_key("aeskey")
                    && value("thumbflag").is_none_or(|flag| flag == b"0"),
                "Unsupported favorite media reply state"
            );
            // The optional server bitmap is diagnostic only. It cannot
            // advance coverage or substitute for this pending sequence.
            validate_ack(
                &fields,
                pending.sequence,
                self.plaintext.len(),
                &self.digest,
            )?;
            for (name, expected) in [
                ("filekey", self.filekey.as_bytes()),
                ("totalsize", self.total.to_string().as_bytes()),
                ("rangestart", pending.start.to_string().as_bytes()),
                ("rangeend", pending.end.to_string().as_bytes()),
            ] {
                ensure!(
                    value(name).is_none_or(|echo| echo == expected),
                    "Favorite media reply range or identity mismatch"
                );
            }
            for (name, expected) in [
                ("rawfilemd5", &self.digest),
                ("blockmd5", &pending.digest),
                ("filedatamd5", &pending.digest),
            ] {
                ensure!(
                    value(name).is_none_or(|echo| echo.eq_ignore_ascii_case(expected.as_bytes())),
                    "Favorite media reply digest mismatch"
                );
            }
            let next = pending.end + 1;
            if next < self.total {
                ensure!(
                    value("fileid").is_none_or(<[u8]>::is_empty),
                    "Favorite media locator arrived before full coverage"
                );
                self.progress = Progress::Ready { start: next };
                return Ok(None);
            }
            let locator = reply_locator(&mut fields)?;
            ensure!(
                !locator.is_empty(),
                "Missing terminal favorite media locator"
            );
            self.progress = Progress::Complete;
            Ok(Some(locator))
        }
    }

    fn dimensions(format: MixedNoteMediaFormat, plaintext: &[u8]) -> Result<(u32, u32)> {
        let result = match format {
            MixedNoteMediaFormat::Jpeg | MixedNoteMediaFormat::Png => {
                let content_type = match format {
                    MixedNoteMediaFormat::Jpeg => {
                        ensure!(
                            plaintext.ends_with(b"\xff\xd9"),
                            "Invalid favorite JPEG end"
                        );
                        "image/jpeg"
                    }
                    MixedNoteMediaFormat::Png => "image/png",
                    MixedNoteMediaFormat::Mp4 | MixedNoteMediaFormat::Pdf => unreachable!(),
                };
                let image = wechat_media::inspect_image(plaintext)?;
                ensure!(
                    image.content_type == content_type && image.frames == 1,
                    "Unexpected favorite image format"
                );
                (image.width, image.height)
            }
            MixedNoteMediaFormat::Mp4 => mp4_dimensions(plaintext)?,
            MixedNoteMediaFormat::Pdf => {
                return Err(anyhow!("Favorite PDF does not have media dimensions"));
            }
        };
        ensure!(
            (1..=MAX_MEDIA_EDGE).contains(&result.0) && (1..=MAX_MEDIA_EDGE).contains(&result.1),
            "Favorite media dimensions exceed budget"
        );
        Ok(result)
    }

    // A bounded ISO BMFF metadata walk, not video decoding. `tkhd` stores
    // the untransformed track display dimensions in unsigned 16.16 form.
    fn mp4_dimensions(plaintext: &[u8]) -> Result<(u32, u32)> {
        ensure!(
            wechat_media::inspect_video_container(plaintext)? == "video/mp4",
            "Unexpected favorite video format"
        );
        let mut initial = plaintext;
        let (kind, ftyp) =
            next_atom(&mut initial)?.ok_or_else(|| anyhow!("Missing favorite MP4 format"))?;
        ensure!(
            kind == *b"ftyp"
                && u32::from_be_bytes(plaintext[..4].try_into().unwrap())
                    == (8 + ftyp.len()) as u32
                && (8..=4088).contains(&ftyp.len())
                && ftyp.len().is_multiple_of(4)
                && matches!(
                    &ftyp[..4],
                    b"isom"
                        | b"iso2"
                        | b"iso4"
                        | b"iso5"
                        | b"iso6"
                        | b"mp41"
                        | b"mp42"
                        | b"avc1"
                        | b"hvc1"
                        | b"M4V "
                        | b"MSNV"
                ),
            "Unsupported favorite video brand"
        );
        let movie = only_atom(initial, *b"moov")?;
        let mut tracks = movie;
        let mut dimensions = None;
        while let Some((kind, track)) = next_atom(&mut tracks)? {
            if kind != *b"trak" {
                continue;
            }
            let media = only_atom(track, *b"mdia")?;
            let handler = only_atom(media, *b"hdlr")?;
            ensure!(handler.len() >= 24, "Invalid favorite MP4 handler");
            if &handler[8..12] != b"vide" {
                continue;
            }
            ensure!(dimensions.is_none(), "Multiple favorite MP4 video tracks");
            let header = only_atom(track, *b"tkhd")?;
            let offset = match header.first() {
                Some(0) => 76,
                Some(1) => 88,
                _ => return Err(anyhow!("Unsupported favorite MP4 track header")),
            };
            let pair = header
                .get(offset..offset + 8)
                .ok_or_else(|| anyhow!("Truncated favorite video dimensions"))?;
            let w = u32::from_be_bytes(pair[..4].try_into().unwrap());
            let h = u32::from_be_bytes(pair[4..].try_into().unwrap());
            ensure!(
                (w | h) & 0xffff == 0,
                "Unsupported fractional MP4 dimensions"
            );
            dimensions = Some((w >> 16, h >> 16));
        }
        dimensions.ok_or_else(|| anyhow!("No favorite MP4 video track"))
    }

    fn only_atom(mut content: &[u8], target: [u8; 4]) -> Result<&[u8]> {
        let mut found = None;
        while let Some((kind, data)) = next_atom(&mut content)? {
            if kind == target {
                ensure!(found.is_none(), "Duplicate favorite MP4 atom");
                found = Some(data);
            }
        }
        found.ok_or_else(|| anyhow!("Missing favorite MP4 atom"))
    }

    fn next_atom<'a>(rest: &mut &'a [u8]) -> Result<Option<([u8; 4], &'a [u8])>> {
        if rest.is_empty() {
            return Ok(None);
        }
        ensure!(rest.len() >= 8, "Truncated favorite MP4 atom");
        let kind = rest[4..8].try_into().unwrap();
        let (header, size) = match u32::from_be_bytes(rest[..4].try_into().unwrap()) {
            0 => (8, rest.len()),
            1 => {
                ensure!(rest.len() >= 16, "Truncated extended favorite MP4 atom");
                (
                    16,
                    usize::try_from(u64::from_be_bytes(rest[8..16].try_into().unwrap()))?,
                )
            }
            size => (8, size as usize),
        };
        ensure!(
            (header..=rest.len()).contains(&size),
            "Invalid favorite MP4 atom size"
        );
        let data = &rest[header..size];
        *rest = &rest[size..];
        Ok(Some((kind, data)))
    }
}

#[cfg(test)]
#[path = "favorite_storage_packet_tests.rs"]
mod tests;
