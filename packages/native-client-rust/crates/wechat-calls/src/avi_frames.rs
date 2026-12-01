//! Splits FFmpeg's AVI output into encoded frames.
//!
//! A raw H.264/H.265 stream has no frame lengths: a reader only knows that a frame is
//! complete once a later frame starts, which delays every frame. FFmpeg's AVI muxer stores
//! the length before each frame's unchanged Annex-B bytes, so a frame can be handed on as
//! soon as its last byte arrives.

/// FFmpeg writes a header of a few KiB before the first frame.
const MAX_HEADER_BYTES: usize = 256 * 1024;

/// One frame read from the stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AviFrame {
    /// A complete encoded frame.
    Frame(Vec<u8>),
    /// A frame above the size limit; its bytes are skipped.
    TooLarge,
}

/// Incremental reader for a single-video-stream AVI written to a pipe.
#[derive(Debug)]
pub struct AviFrameReader {
    buf: Vec<u8>,
    in_frames: bool,
    skip: usize,
    max_frame_bytes: usize,
}

impl AviFrameReader {
    /// Create a reader that reports frames above `max_frame_bytes` as [`AviFrame::TooLarge`].
    pub fn new(max_frame_bytes: usize) -> Self {
        Self {
            buf: Vec::with_capacity(64 * 1024),
            in_frames: false,
            skip: 0,
            max_frame_bytes,
        }
    }

    /// Append bytes read from FFmpeg.
    pub fn push(&mut self, mut bytes: &[u8]) {
        let skipped = self.skip.min(bytes.len());
        self.skip -= skipped;
        bytes = &bytes[skipped..];
        self.buf.extend_from_slice(bytes);
    }

    /// Return the next complete frame, or `None` when more bytes are needed.
    pub fn next_frame(&mut self) -> Result<Option<AviFrame>, &'static str> {
        if !self.in_frames {
            // The muxer cannot seek back in a pipe, so the list sizes before `movi` are not
            // reliable. Find the list itself.
            let Some(at) = self
                .buf
                .windows(12)
                .position(|w| &w[..4] == b"LIST" && &w[8..] == b"movi")
            else {
                return if self.buf.len() > MAX_HEADER_BYTES {
                    Err("no frames in AVI header")
                } else {
                    Ok(None)
                };
            };
            self.buf.drain(..at + 12);
            self.in_frames = true;
        }
        loop {
            if self.buf.len() < 8 {
                return Ok(None);
            }
            let id = [self.buf[0], self.buf[1], self.buf[2], self.buf[3]];
            // Long recordings start further RIFF/LIST groups; step into them.
            if matches!(&id, b"RIFF" | b"LIST") {
                if self.buf.len() < 12 {
                    return Ok(None);
                }
                self.buf.drain(..12);
                continue;
            }
            if !id.iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
                return Err("invalid AVI chunk");
            }
            let size =
                u32::from_le_bytes([self.buf[4], self.buf[5], self.buf[6], self.buf[7]]) as usize;
            if size > self.max_frame_bytes.saturating_mul(16) {
                return Err("invalid AVI chunk size");
            }
            let is_video = matches!(&id[2..], b"dc" | b"db");
            if !is_video || size == 0 || size > self.max_frame_bytes {
                self.consume(8 + size + (size & 1));
                // FFmpeg writes empty chunks for repeated frames.
                if is_video && size > 0 {
                    return Ok(Some(AviFrame::TooLarge));
                }
                continue;
            }
            if self.buf.len() < 8 + size {
                return Ok(None);
            }
            let frame = self.buf[8..8 + size].to_vec();
            self.consume(8 + size + (size & 1));
            return Ok(Some(AviFrame::Frame(frame)));
        }
    }

    fn consume(&mut self, count: usize) {
        let now = count.min(self.buf.len());
        self.buf.drain(..now);
        self.skip = count - now;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(id: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = id.to_vec();
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(data);
        if data.len() % 2 == 1 {
            out.push(0);
        }
        out
    }

    fn header() -> Vec<u8> {
        // Sizes before the frame list are zero on a pipe.
        let mut out = b"RIFF\0\0\0\0AVI LIST\0\0\0\0hdrl".to_vec();
        out.extend(chunk(b"strf", b"has movi inside"));
        out.extend(b"LIST\0\0\0\0movi");
        out
    }

    #[test]
    fn a_frame_is_ready_with_its_last_byte() {
        let mut reader = AviFrameReader::new(64);
        reader.push(&header());
        let first = chunk(b"00dc", b"odd");
        // All of the frame but not yet its padding byte.
        reader.push(&first[..first.len() - 2]);
        assert_eq!(reader.next_frame().unwrap(), None);
        reader.push(&first[first.len() - 2..first.len() - 1]);
        assert_eq!(
            reader.next_frame().unwrap(),
            Some(AviFrame::Frame(b"odd".to_vec()))
        );
        reader.push(&first[first.len() - 1..]);
        assert_eq!(reader.next_frame().unwrap(), None);
        reader.push(&chunk(b"00dc", b"even"));
        assert_eq!(
            reader.next_frame().unwrap(),
            Some(AviFrame::Frame(b"even".to_vec()))
        );
    }

    #[test]
    fn other_chunks_empty_frames_and_new_lists_are_skipped_byte_by_byte() {
        let mut stream = header();
        stream.extend(chunk(b"JUNK", b"xyz"));
        stream.extend(chunk(b"00dc", b""));
        stream.extend(chunk(b"00dc", &[7; 100]));
        stream.extend(b"RIFF\0\0\0\0AVIXLIST\0\0\0\0movi");
        stream.extend(chunk(b"ix00", b"index"));
        stream.extend(chunk(b"00db", b"last"));
        let mut reader = AviFrameReader::new(64);
        let mut frames = Vec::new();
        for byte in stream {
            reader.push(&[byte]);
            while let Some(frame) = reader.next_frame().unwrap() {
                frames.push(frame);
            }
        }
        assert_eq!(
            frames,
            vec![AviFrame::TooLarge, AviFrame::Frame(b"last".to_vec())]
        );
    }

    #[test]
    fn unexpected_bytes_are_an_error() {
        let mut reader = AviFrameReader::new(64);
        reader.push(&header());
        reader.push(&[0, 0, 0, 1, 0x40, 1, 2, 3]);
        assert!(reader.next_frame().is_err());

        let mut reader = AviFrameReader::new(64);
        reader.push(&header());
        reader.push(b"00dc\xff\xff\xff\x7f");
        assert!(reader.next_frame().is_err());
    }
}
