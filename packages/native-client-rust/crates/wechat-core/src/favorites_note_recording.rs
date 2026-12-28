//! Audio for Favorites recording objects, independent of chat voice messages.
use super::PreparedNoteMedia;
use crate::media::{plain::PlainFile, run_ffmpeg_file};
use anyhow::{ensure, Context, Result};
use std::io::{BufReader, Read};
use std::sync::Arc;
use wechat_error::codes;
use wechat_protocol::favorites::FavoriteNoteMediaKind;

pub(super) const FRAME_MS: u32 = 20;
const FRAME_BYTES: usize = 60;

pub(super) fn prepare(file: PlainFile, name: &str) -> Result<PreparedNoteMedia> {
    let (stem, extension) = name
        .rsplit_once('.')
        .context(codes::INVALID_FAVORITE_NOTE)?;
    ensure!(!stem.is_empty(), codes::INVALID_FAVORITE_NOTE);
    let (file, title) = if extension.eq_ignore_ascii_case("speex") {
        (file, name.to_owned())
    } else {
        ensure!(
            extension.eq_ignore_ascii_case("wav") && file.byte_length >= 44,
            codes::INVALID_FAVORITE_NOTE
        );
        let mut header = [0; 12];
        file.open()?.read_exact(&mut header)?;
        let declared = u32::from_le_bytes(header[4..8].try_into()?);
        ensure!(
            &header[..4] == b"RIFF"
                && &header[8..] == b"WAVE"
                && u64::from(declared) + 8 <= file.byte_length,
            codes::INVALID_FAVORITE_NOTE
        );
        let title = format!("{stem}.speex");
        ensure!(title.len() <= 255, codes::INVALID_FAVORITE_NOTE);
        let encoded = run_ffmpeg_file(
            &file.path,
            "recording.speex",
            "wav",
            &[
                "-map",
                "0:a:0",
                "-ar",
                "16000",
                "-ac",
                "1",
                "-c:a",
                "libspeex",
                "-cbr_quality",
                "7",
                "-frames_per_packet",
                "1",
                "-f",
                "data",
            ],
            || Ok(()),
        )?;
        let encoded_file = PlainFile::write_with("wechat-note-recording-", |out| {
            out.write_all(&encoded)?;
            Ok(())
        })?;
        (encoded_file, title)
    };
    let duration = duration_ms(&file)?;
    Ok(PreparedNoteMedia {
        kind: FavoriteNoteMediaKind::Recording,
        format: "speex".into(),
        title,
        duration,
        digest: file.favorite_digest()?,
        data: Arc::new(file),
        thumb: None,
        source_message: None,
    })
}

fn duration_ms(file: &PlainFile) -> Result<u32> {
    // TRSpeexDecode consumes 60 bytes at a time, irrespective of the encoded mode.
    // https://wximg.gtimg.com/shake_tv/mpwiki/declib.zip (declib/TRSpeex.c)
    ensure!(
        file.byte_length > 0 && file.byte_length.is_multiple_of(FRAME_BYTES as u64),
        codes::INVALID_FAVORITE_NOTE
    );
    let frames = file.byte_length / FRAME_BYTES as u64;
    let mut reader = BufReader::new(file.open()?);
    let mut frame = [0u8; FRAME_BYTES];
    for _ in 0..frames {
        reader.read_exact(&mut frame)?;
        // WB quality 7 packs 364 low-band bits (mode 6), then 112 high-band
        // bits (extension flag + mode 2) and four terminator bits. Quality 8
        // starts identically but uses mode 3 and spills into the next frame.
        // https://www.speex.org/docs/manual/speex-manual/node11.html
        ensure!(
            frame[0] >> 3 == 6 && frame[45] & 0x0f == 0x0a && frame[59] & 0x0f == 7,
            codes::INVALID_FAVORITE_NOTE
        );
    }
    Ok(u32::try_from(frames * u64::from(FRAME_MS))?)
}

#[cfg(test)]
pub(in crate::runtime::favorites) fn silence() -> Vec<u8> {
    // One silent 320-sample frame encoded independently with libspeex WB CBR Q7.
    let hex = concat!(
        "369d1b9a20000168e8e8e8e8e8e8e88400b47474747474747442005a3a3a",
        "3a3a3a3a3a21002d1d1d1d1d1d1d1d1a3b60b5ad60b5ad60b5ad60b5ad67"
    );
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(bytes: &[u8]) -> PlainFile {
        PlainFile::write_with("wechat-note-audio-test-", |out| {
            out.write_all(bytes)?;
            Ok(())
        })
        .unwrap()
    }

    #[test]
    #[ignore = "requires FFmpeg with the libspeex encoder"]
    fn recording_transcodes_wav_and_hashes_the_uploaded_bytes() {
        let wav = crate::media::voice::pcm_to_wav(&[0; 1600], 16000, 1).unwrap();
        let audio = prepare(raw(&wav), "sample.WAV").unwrap();
        assert_eq!(audio.duration, 100);
        assert_eq!(audio.format, "speex");
        assert_eq!(audio.title, "sample.speex");
        assert_eq!(audio.data.byte_length, 300);
        assert_eq!(
            audio.digest.full_md5,
            audio.data.favorite_digest().unwrap().full_md5
        );
    }

    #[test]
    fn recording_checks_each_frame_and_derives_duration() {
        let frame = silence();
        assert!(prepare(raw(&frame), "renamed.wav").is_err());
        assert_eq!(
            prepare(raw(&frame), "sample.speex").unwrap().title,
            "sample.speex"
        );
        assert_eq!(duration_ms(&raw(&frame.repeat(7))).unwrap(), 140);
        for offset in [0, 45, 59] {
            let mut invalid = frame.repeat(2);
            invalid[FRAME_BYTES + offset] ^= if offset == 0 { 8 } else { 1 };
            assert!(duration_ms(&raw(&invalid)).is_err());
        }
        let mut q8 = frame.clone();
        q8[45] |= 1;
        q8.extend_from_slice(&[0; 10]);
        for invalid in [vec![], frame[..59].to_vec(), q8.repeat(6), vec![0xaa; 120]] {
            assert!(duration_ms(&raw(&invalid)).is_err());
        }
    }
}
