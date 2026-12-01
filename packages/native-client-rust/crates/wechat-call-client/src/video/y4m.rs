//! Reads uncompressed I420 pictures from FFmpeg's `yuv4mpegpipe` output.

const MAX_HEADER_BYTES: usize = 1024;
const MAX_DIMENSION: usize = 2048;

/// Incremental reader that returns each picture with its last byte.
#[derive(Debug, Default)]
pub(crate) struct Y4mReader {
    buf: Vec<u8>,
    size: Option<(usize, usize)>,
}

impl Y4mReader {
    /// Append bytes read from FFmpeg.
    pub(crate) fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// Picture width and height, once the stream header has arrived.
    pub(crate) fn size(&self) -> Option<(usize, usize)> {
        self.size
    }

    /// Return the next I420 picture, or `None` when more bytes are needed.
    pub(crate) fn next_picture(&mut self) -> Result<Option<Vec<u8>>, &'static str> {
        let Some((width, height)) = self.size else {
            let Some(line) = self.line_len()? else {
                return Ok(None);
            };
            self.size = Some(parse_header(&self.buf[..line])?);
            self.buf.drain(..=line);
            return self.next_picture();
        };
        let Some(line) = self.line_len()? else {
            return Ok(None);
        };
        if !self.buf.starts_with(b"FRAME") {
            return Err("missing raw frame header");
        }
        let start = line + 1;
        let end = start + width * height * 3 / 2;
        if self.buf.len() < end {
            return Ok(None);
        }
        let picture = self.buf[start..end].to_vec();
        self.buf.drain(..end);
        Ok(Some(picture))
    }

    fn line_len(&self) -> Result<Option<usize>, &'static str> {
        let window = &self.buf[..self.buf.len().min(MAX_HEADER_BYTES)];
        match window.iter().position(|b| *b == b'\n') {
            Some(at) => Ok(Some(at)),
            None if window.len() == MAX_HEADER_BYTES => Err("raw video header too long"),
            None => Ok(None),
        }
    }
}

fn parse_header(line: &[u8]) -> Result<(usize, usize), &'static str> {
    let line = std::str::from_utf8(line).map_err(|_| "invalid raw video header")?;
    let mut fields = line.split(' ');
    if fields.next() != Some("YUV4MPEG2") {
        return Err("invalid raw video header");
    }
    let (mut width, mut height) = (0, 0);
    for field in fields {
        match field.split_at_checked(1) {
            Some(("W", value)) => width = value.parse().unwrap_or(0),
            Some(("H", value)) => height = value.parse().unwrap_or(0),
            Some(("C", value)) if !value.starts_with("420") => {
                return Err("unexpected raw video format")
            }
            _ => {}
        }
    }
    let valid = |side: usize| (2..=MAX_DIMENSION).contains(&side) && side.is_multiple_of(2);
    if valid(width) && valid(height) {
        Ok((width, height))
    } else {
        Err("invalid raw video size")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_ready_with_their_last_byte() {
        let mut stream = b"YUV4MPEG2 W4 H2 F15:1 Ip A1:1 C420jpeg XYSCSS=420JPEG\nFRAME\n".to_vec();
        stream.extend([1; 12]);
        stream.extend(b"FRAME Ip\n");
        stream.extend([2; 12]);
        let mut reader = Y4mReader::default();
        let mut pictures = Vec::new();
        for (i, byte) in stream.iter().enumerate() {
            reader.push(&[*byte]);
            if let Some(picture) = reader.next_picture().unwrap() {
                pictures.push((i, picture));
            }
        }
        assert_eq!(reader.size(), Some((4, 2)));
        assert_eq!(pictures.len(), 2);
        assert_eq!(pictures[0].1, [1; 12]);
        assert_eq!(pictures[1], (stream.len() - 1, vec![2; 12]));
    }

    #[test]
    fn other_streams_are_an_error() {
        for stream in [
            &b"RIFF\n"[..],
            b"YUV4MPEG2 W4 H2 C444\n",
            b"YUV4MPEG2 W3 H2\n",
            b"YUV4MPEG2 W4\n",
            b"YUV4MPEG2 W4 H2\nnot a frame\n",
            &[b'x'; MAX_HEADER_BYTES],
        ] {
            let mut reader = Y4mReader::default();
            reader.push(stream);
            assert!(reader.next_picture().is_err(), "{stream:?}");
        }
    }
}
