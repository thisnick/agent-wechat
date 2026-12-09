//! Transfers that are not a plain whole-object fetch: storage objects
//! (sticker pack archives down, Favorites files up) and the one-request check
//! of a large file's first range.
use super::*;
use crate::favorites::{FavoriteCdnFile, PreparedFavoriteUpload};

/// Every CDN path this crate posts to, besides the large-file paths.
pub(super) const CDN_PATHS: [&str; 5] = [
    "/download",
    "/downloadbig",
    "/downloadstorage",
    "/uploadv3",
    "/uploadstorage",
];
/// Ciphertext bytes in one Favorites storage upload request.
const STORAGE_UPLOAD_CHUNK: usize = 128 * 1024;

/// Fields for one Favorites storage upload request carrying `chunk`, the
/// ciphertext that starts at `start`, as the official client sends them: the
/// shared fields, `apptype` 10, the item's file type, no recipient, no
/// compression, no inline thumbnail, `enablehit` 0 and the file key.
fn storage_upload_fields(
    conf: &CdnConfig,
    prepared: &PreparedFavoriteUpload,
    sequence: u32,
    start: usize,
    chunk: &[u8],
) -> Result<CdnFields> {
    let total = prepared.encrypted.len();
    ensure!(
        sequence > 0 && !chunk.is_empty() && chunk.len() <= STORAGE_UPLOAD_CHUNK,
        "Invalid upload range"
    );
    let end = start + chunk.len() - 1;
    ensure!(end < total, "Invalid upload range");
    let mut fields = shared(conf, sequence, prepared.file_type.code());
    for (key, value) in [
        ("apptype", 10),
        ("isstorevideo", 0),
        ("hasthumb", 0),
        ("nocheckaeskey", 1),
        ("enablehit", 0),
        ("existancecheck", 0),
        ("totalsize", total as u64),
        ("rawtotalsize", u64::from(prepared.digest.size)),
        ("thumbtotalsize", 0),
        ("rawthumbsize", 0),
        ("encthumbcrc", 0),
        ("advideoflag", 0),
        ("rangestart", start as u64),
        ("rangeend", end as u64),
    ] {
        put(&mut fields, key, value);
    }
    let chunk_md5 = hex::encode(md5(chunk));
    for (key, value) in [
        ("filekey", prepared.file_key.as_str()),
        ("filemd5", &prepared.digest.full_md5),
        ("rawfilemd5", &prepared.digest.full_md5),
        ("filedatamd5", &chunk_md5),
        ("blockmd5", &chunk_md5),
    ] {
        fields.insert(key.into(), value.as_bytes().to_vec());
    }
    fields.insert("rawthumbmd5".into(), vec![]);
    Ok(fields)
}

impl CdnClient {
    /// Asynchronously download a storage object, as the official client does
    /// for sticker pack archives: `POST /downloadstorage` with the storage
    /// request fields
    /// (`apptype` 10, `isstorevideo` 0, `nocheckaeskey` 1, `enablehit` 1,
    /// `existancecheck` 0 and `filekey`). `file_key` is the caller's task ID
    /// for the object; it correlates requests and is not a credential. Only
    /// whole-file descriptors are accepted; the downloaded bytes get the same
    /// size and integrity checks as an ordinary file download.
    pub async fn download_storage_with_progress_async(
        &self,
        descriptor: &MediaDescriptor,
        file_key: &str,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
        progress: impl FnMut(u64, Option<u64>) -> Result<()>,
    ) -> Result<DownloadedMedia> {
        let mut session = self.async_session(http, clock);
        let mut bytes = vec![];
        let receipt = self
            .download_on_route_async(
                descriptor,
                DownloadRoute::Storage(file_key),
                clock,
                progress,
                &mut session,
                &mut bytes,
            )
            .await?;
        Ok(DownloadedMedia::from_receipt(receipt, bytes))
    }
    /// Asynchronously upload one file to the Favorites CDN storage, as the
    /// official client uploads a favorite's picture, video or thumbnail:
    /// `POST /uploadstorage` in 128 KiB ciphertext chunks. The reply gives
    /// only the CDN file ID; the item's XML names it with the upload's own
    /// key. Files over [`crate::favorites::FAVORITE_UPLOAD_LIMIT`] are
    /// refused.
    pub async fn upload_favorite_async(
        &self,
        prepared: &PreparedFavoriteUpload,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
    ) -> Result<FavoriteCdnFile> {
        prepared.validate()?;
        let mut session = self.async_session(http, clock);
        let mut file_id = None;
        for (index, chunk) in prepared.encrypted.chunks(STORAGE_UPLOAD_CHUNK).enumerate() {
            let start = index * STORAGE_UPLOAD_CHUNK;
            let sequence = u32::try_from(index + 1)?;
            let mut fields = storage_upload_fields(&self.config, prepared, sequence, start, chunk)?;
            fields.insert("filedata".into(), chunk.to_vec());
            let reply = session.post("/uploadstorage", &fields, || Ok(())).await?;
            let end = start + chunk.len() - 1;
            validate_upload_reply(&reply, sequence, start, end, &mut file_id)?;
        }
        Ok(FavoriteCdnFile {
            url: file_id
                .ok_or_else(|| anyhow::anyhow!("CDN upload returned no file identifier"))?,
            key: prepared.key_hex(),
            digest: prepared.digest.clone(),
        })
    }
    /// Asynchronously fetch only the first range of a large ordinary file
    /// ([`MediaQuality::LargeFile`]) and return its decrypted bytes, so a
    /// caller can confirm an uploaded object without downloading all of it.
    ///
    /// The request is the first request of a whole download. The reply gets
    /// the same checks: its total size and MD5 fields must match
    /// `descriptor`. The returned bytes are the start of the object
    /// (up to 512 KiB, less the final cipher block); the caller compares them
    /// with its own copy. Bytes after the first range are not read, so this
    /// does not replace a whole download where every byte must be checked.
    pub async fn download_first_range_async(
        &self,
        descriptor: &MediaDescriptor,
        http: &dyn HttpTransport,
        clock: &dyn Clock,
        mut progress: impl FnMut(u64, Option<u64>) -> Result<()>,
    ) -> Result<Vec<u8>> {
        ensure!(
            descriptor.quality == MediaQuality::LargeFile,
            "First-range check needs a large-file descriptor"
        );
        let now_unix_secs = if descriptor.expires_at.is_some() {
            Some(u64::from(clock.unix_time_secs()?))
        } else {
            None
        };
        let mut state = DownloadState::new(descriptor, DownloadRoute::Standard, now_unix_secs)?;
        let mut session = self.async_session(http, clock);
        let (position, total) = state.progress_snapshot();
        progress(position, total)?;
        let (path, fields) = state.build_request(&self.config, 1);
        let reply = session
            .post(path, &fields, || progress(position, total))
            .await?;
        let (count, _) = state.accept_reply_plaintext(1, &reply)?;
        let (position, total) = state.progress_snapshot();
        progress(position, total)?;
        Ok(state.plain[..count].to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{client, download_reply, RecordingClock};
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    #[tokio::test]
    async fn favorite_storage_upload_sends_128_kib_chunks_without_a_recipient() {
        #[derive(Default)]
        struct StorageHttp {
            requests: Mutex<Vec<(String, CdnFields)>>,
        }
        impl HttpTransport for StorageHttp {
            fn send<'a>(
                &'a self,
                request: HttpRequest,
            ) -> crate::transport::TransportFuture<'a, Result<crate::transport::HttpResponse>>
            {
                Box::pin(async move {
                    let fields = unpack_cdn(&request.body)?;
                    let mut reply = CdnFields::new();
                    put(&mut reply, "retcode", 0);
                    for key in ["seq", "rangestart", "rangeend"] {
                        reply.insert(key.into(), fields[key].clone());
                    }
                    reply.insert("fileid".into(), b"synthetic-fileid".to_vec());
                    let path = request.url.path().to_owned();
                    self.requests.lock().unwrap().push((path, fields));
                    Ok(crate::transport::HttpResponse {
                        status: 200,
                        headers: vec![],
                        body: pack_cdn(&reply)?,
                    })
                })
            }
        }
        // An exact multiple of the chunk size: the padding block goes alone in
        // a last 16-byte chunk.
        let raw = vec![7u8; 2 * STORAGE_UPLOAD_CHUNK];
        let key = vec![0x42; 16];
        let prepared = PreparedFavoriteUpload::with_key(
            &raw,
            crate::favorites::FavoriteFileType::Video,
            "92fe57a8231d2332214361e206afa6ec",
            &key,
        )
        .unwrap();
        let http = StorageHttp::default();
        let clock = RecordingClock::new(1_700_000_000);
        let uploaded = client()
            .upload_favorite_async(&prepared, &http, &clock)
            .await
            .unwrap();
        assert_eq!(uploaded.url, "synthetic-fileid");
        assert_eq!(uploaded.key, "42".repeat(16));
        assert_eq!(uploaded.digest.size, raw.len() as u32);
        let requests = http.requests.lock().unwrap();
        let ranges: Vec<(i64, i64)> = requests
            .iter()
            .map(|(_, f)| {
                (
                    integer(f, "rangestart").unwrap(),
                    integer(f, "rangeend").unwrap(),
                )
            })
            .collect();
        assert_eq!(
            ranges,
            [(0, 131_071), (131_072, 262_143), (262_144, 262_159)]
        );
        let (path, first) = &requests[0];
        assert_eq!(path, "/uploadstorage");
        for (field, value) in [
            ("apptype", 10),
            ("filetype", 10002),
            ("isstorevideo", 0),
            ("hasthumb", 0),
            ("nocheckaeskey", 1),
            ("enablehit", 0),
            ("existancecheck", 0),
            ("totalsize", 262_160),
            ("rawtotalsize", 262_144),
            ("seq", 1),
        ] {
            assert_eq!(integer(first, field).unwrap(), value, "{field}");
        }
        assert!(!first.contains_key("touser") && !first.contains_key("compresstype"));
        assert_eq!(first["filekey"], b"92fe57a8231d2332214361e206afa6ec");
        let chunk = &prepared.encrypted[..STORAGE_UPLOAD_CHUNK];
        assert_eq!(first["filedata"], chunk);
        assert_eq!(first["blockmd5"], hex::encode(md5(chunk)).into_bytes());
        assert_eq!(first["filedatamd5"], first["blockmd5"]);
        assert_eq!(first["filemd5"], prepared.digest.full_md5.as_bytes());
        assert_eq!(first["rawfilemd5"], first["filemd5"]);
    }

    #[tokio::test]
    async fn first_range_check_sends_one_request_and_checks_the_reply() {
        struct FirstRangeHttp {
            descriptor: MediaDescriptor,
            ciphertext: Vec<u8>,
            requests: AtomicUsize,
            wrong_raw_size: bool,
        }
        impl HttpTransport for FirstRangeHttp {
            fn send<'a>(
                &'a self,
                request: HttpRequest,
            ) -> crate::transport::TransportFuture<'a, Result<crate::transport::HttpResponse>>
            {
                Box::pin(async move {
                    self.requests.fetch_add(1, Ordering::AcqRel);
                    assert_eq!(request.url.path(), "/downloadbig");
                    let fields = unpack_cdn(&request.body)?;
                    assert_eq!(integer(&fields, "seq")?, 1);
                    assert_eq!(integer(&fields, "rangestart")?, 0);
                    assert_eq!(integer(&fields, "rangeend")?, 512 * 1024 - 1);
                    let mut reply = download_reply(&fields, &self.descriptor, &self.ciphertext);
                    if self.wrong_raw_size {
                        put(&mut reply, "rawfilesize", 1);
                    }
                    Ok(crate::transport::HttpResponse {
                        status: 200,
                        headers: vec![],
                        body: pack_cdn(&reply)?,
                    })
                })
            }
        }

        let len = 512 * 1024 * 3 + 200;
        let raw: Vec<u8> = (0..len).map(|i| ((i * 17) ^ (i >> 11)) as u8).collect();
        let key = vec![0x42; 16];
        let ciphertext = ecb_encrypt(&raw, &key).unwrap();
        let descriptor = MediaDescriptor {
            file_id: "synthetic-first-range".into(),
            aes_key: key,
            quality: MediaQuality::LargeFile,
            expected_bytes: Some(raw.len() as u64),
            expected_md5: Some(hex::encode(md5(&raw))),
            strict_size: true,
            expires_at: None,
        };
        let cdn = client();
        let clock = RecordingClock::new(1_700_000_000);
        let http = |wrong_raw_size| FirstRangeHttp {
            descriptor: descriptor.clone(),
            ciphertext: ciphertext.clone(),
            requests: AtomicUsize::new(0),
            wrong_raw_size,
        };

        let good = http(false);
        let prefix = cdn
            .download_first_range_async(&descriptor, &good, &clock, |_, _| Ok(()))
            .await
            .unwrap();
        assert_eq!(good.requests.load(Ordering::Acquire), 1);
        assert_eq!(prefix.len(), 512 * 1024 - 16);
        assert_eq!(prefix, raw[..prefix.len()]);

        // A different key still decrypts without an error, so the caller's
        // comparison with its own bytes is what catches it.
        let mut other_key = descriptor.clone();
        other_key.aes_key = vec![0x43; 16];
        let wrong = cdn
            .download_first_range_async(&other_key, &http(false), &clock, |_, _| Ok(()))
            .await
            .unwrap();
        assert_ne!(wrong, raw[..wrong.len()]);

        // The reply's size fields are checked against the descriptor.
        let mismatched = http(true);
        assert!(cdn
            .download_first_range_async(&descriptor, &mismatched, &clock, |_, _| Ok(()))
            .await
            .is_err());
        assert_eq!(mismatched.requests.load(Ordering::Acquire), 1);

        // Only large-file descriptors are accepted, before any request.
        let mut small = descriptor.clone();
        small.quality = MediaQuality::File;
        let unused = http(false);
        assert!(cdn
            .download_first_range_async(&small, &unused, &clock, |_, _| Ok(()))
            .await
            .is_err());
        assert_eq!(unused.requests.load(Ordering::Acquire), 0);
    }
}
