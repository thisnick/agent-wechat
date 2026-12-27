//! The check of an uploaded file before the message that points at it is
//! submitted, and the retry that reuses a completed upload.
use super::*;
use wechat_error::codes;

/// How much of an uploaded file was read back before its message is sent.
pub(super) enum Readback {
    /// Every byte was downloaded; this is its SHA-256.
    Whole(String),
    /// Only the first range of a large file was fetched.
    FirstRange,
}

/// Check an uploaded ordinary file against its source before the message that
/// points at it is submitted.
///
/// A file below the large-file size is downloaded whole and its SHA-256
/// compared. A large file (over 25 MiB) is checked from one request instead:
/// the reply's total size and MD5 fields must match the upload, and the
/// decrypted first range must equal the start of `source`, which shows the
/// object exists under the returned ID and decrypts with the key the message
/// will carry. Bytes after the first range are not read. The official client
/// sends the message after `complete` without reading the object back at all;
/// each block was sent with its MD5 and acknowledged by the server during
/// upload, and downloading everything again cost a second full transfer
/// (#894).
pub(super) fn read_back_uploaded_file(
    cdn: &dyn crate::upstream::media::MediaTransport,
    uploaded: &UploadedMedia,
    source: &PlainFile,
    progress: crate::upstream::media::Progress<'_>,
) -> Result<Readback> {
    if uploaded.descriptor.quality != MediaQuality::LargeFile {
        // Readback only needs the digest, so nothing is kept.
        let downloaded = cdn.download_to(&uploaded.descriptor, progress, &mut std::io::sink())?;
        ensure!(
            downloaded.sha256 == uploaded.sha256,
            codes::MEDIA_INTEGRITY_FAILED
        );
        return Ok(Readback::Whole(downloaded.sha256));
    }
    let start = cdn.download_first_range(&uploaded.descriptor, progress)?;
    ensure!(
        !start.is_empty() && start.len() as u64 <= source.byte_length,
        codes::MEDIA_INTEGRITY_FAILED
    );
    let mut expected = vec![0; start.len()];
    std::io::Read::read_exact(&mut source.open()?, &mut expected)?;
    ensure!(start == expected, codes::MEDIA_INTEGRITY_FAILED);
    // The check is finished, so the job should not sit at one range of many.
    let total = (source.byte_length / 16 + 1) * 16;
    progress(total, Some(total))?;
    Ok(Readback::FirstRange)
}

impl Core {
    /// A completed upload can only pass through readback and its first final
    /// submission. This path has no reservation or upload transport callbacks.
    pub(super) fn perform_reused_file_send(
        &self,
        account: &str,
        id: &str,
        plan: &SendPlan,
        source: (&OwnedMediaSource, &str),
        readback: impl FnOnce(&UploadedMedia, &mut wechat_protocol::AccountState) -> Result<Readback>,
        submit: impl FnOnce(
            &SendPlan,
            &mut wechat_protocol::AccountState,
        ) -> Result<wechat_protocol::media_send::MediaSendResult>,
    ) -> Result<()> {
        let row = self.active_media_job(account, id)?;
        ensure!(
            row.kind == "send"
                && row.state == "running"
                && row.phase == "readback"
                && row.attempts <= 3
                && no_final_media_submission(&row),
            codes::COMPLETED_UPLOAD_RETRY_NOT_ADMITTED
        );
        validate_completed_upload_plan(plan, source.0, Some(source.1))?;
        let mode = plan
            .reuse_completed_upload
            .as_ref()
            .context(codes::COMPLETED_UPLOAD_RETRY_NOT_ADMITTED)?;
        let mut state = self.resume_media_state(account, id, &mode.authorization)?;
        let uploaded = plan.uploaded_file.as_ref().unwrap();
        let verified = readback(uploaded, &mut state)?;
        if let Readback::Whole(sha256) = &verified {
            ensure!(*sha256 == uploaded.sha256, codes::MEDIA_INTEGRITY_FAILED);
        }
        // Re-read current accepted cookies and check cancellation/logout before
        // crossing the journalled first business-submission boundary.
        state = self.resume_media_state(account, id, &mode.authorization)?;
        let mut row = self.store.media_job(account, id)?;
        row.data["result"]["uploadReadbackVerified"] = true.into();
        match verified {
            Readback::Whole(sha256) => row.data["result"]["verifiedSha256"] = json!([sha256]),
            Readback::FirstRange => {
                row.data["result"]["verifiedSha256"] = json!([]);
                row.data["result"]["uploadReadbackScope"] = "first_range".into();
            }
        }
        self.store.save_media_job(account, &row)?;
        self.phase_media(account, id, "submitting")?;
        match submit(plan, &mut state) {
            Ok(receipt) => {
                self.finish_media_send(account, id, receipt)?;
                let _ = self.save_state(account, &state);
                Ok(())
            }
            Err(error) => {
                let _ = self.save_state(account, &state);
                Err(error)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::completed_test_upload;
    use super::*;

    #[test]
    fn large_file_readback_checks_the_first_range_and_smaller_files_whole() {
        use crate::upstream::media::{MediaTransport, Progress};
        use std::cell::Cell;
        struct Cdn {
            stored: Vec<u8>,
            whole: Cell<u32>,
            ranges: Cell<u32>,
        }
        impl MediaTransport for Cdn {
            fn download(
                &self,
                descriptor: &MediaDescriptor,
                _: Progress<'_>,
            ) -> Result<wechat_protocol::media::DownloadedMedia> {
                self.whole.set(self.whole.get() + 1);
                Ok(wechat_protocol::media::DownloadedMedia {
                    md5: "0".repeat(32),
                    sha256: digest(&self.stored),
                    bytes: self.stored.clone(),
                    requested_quality: descriptor.quality,
                    substituted_filetype: None,
                    picture_format: None,
                    advertised_size_matches: Some(true),
                })
            }
            fn download_first_range(
                &self,
                _: &MediaDescriptor,
                _: Progress<'_>,
            ) -> Result<Vec<u8>> {
                self.ranges.set(self.ranges.get() + 1);
                Ok(self.stored[..self.stored.len().min(512 * 1024 - 16)].to_vec())
            }
            fn upload(
                &self,
                _: &wechat_protocol::media::PreparedUpload,
                _: Progress<'_>,
            ) -> Result<UploadedMedia> {
                bail!("unused")
            }
            fn upload_image(
                &self,
                _: &PreparedImageUpload,
                _: Progress<'_>,
            ) -> Result<wechat_protocol::media::UploadedImage> {
                bail!("unused")
            }
            fn upload_standard_image(
                &self,
                _: &wechat_protocol::media::PreparedStandardImageUpload,
                _: Progress<'_>,
            ) -> Result<wechat_protocol::media::UploadedImage> {
                bail!("unused")
            }
            fn upload_video(
                &self,
                _: &PreparedVideoUpload,
                _: Progress<'_>,
            ) -> Result<wechat_protocol::media::UploadedVideo> {
                bail!("unused")
            }
        }
        let bytes: Vec<u8> = (0..600 * 1024).map(|i| (i % 251) as u8).collect();
        let source = PlainFile::write_with("wechat-readback-test-", |out| {
            out.write_all(&bytes)?;
            Ok(())
        })
        .unwrap();
        let cdn = |stored: &[u8]| Cdn {
            stored: stored.to_vec(),
            whole: Cell::new(0),
            ranges: Cell::new(0),
        };
        let mut large = completed_test_upload();
        large.descriptor.quality = MediaQuality::LargeFile;
        large.sha256 = digest(&bytes);

        // A large file takes one ranged request and no whole download.
        let stored = cdn(&bytes);
        assert!(matches!(
            read_back_uploaded_file(&stored, &large, &source, &|_, _| Ok(())).unwrap(),
            Readback::FirstRange
        ));
        assert_eq!((stored.whole.get(), stored.ranges.get()), (0, 1));

        // An object whose start differs from the source is refused, as is an
        // empty reply.
        let mut changed = bytes.clone();
        changed[1000] ^= 1;
        for wrong in [changed.as_slice(), &[]] {
            let error = read_back_uploaded_file(&cdn(wrong), &large, &source, &|_, _| Ok(()))
                .err()
                .unwrap();
            assert_eq!(error.to_string(), "media_integrity_failed");
        }

        // A file below the large-file size is still downloaded whole.
        let mut small = large.clone();
        small.descriptor.quality = MediaQuality::File;
        let stored = cdn(&bytes);
        assert!(matches!(
            read_back_uploaded_file(&stored, &small, &source, &|_, _| Ok(())).unwrap(),
            Readback::Whole(sha256) if sha256 == digest(&bytes)
        ));
        assert_eq!((stored.whole.get(), stored.ranges.get()), (1, 0));
        let stored = cdn(&changed);
        assert!(read_back_uploaded_file(&stored, &small, &source, &|_, _| Ok(())).is_err());
    }
}
