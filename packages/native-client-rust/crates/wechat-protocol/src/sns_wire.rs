//! The bytes of a Moments upload, as the official Linux 4.1.13.26 client puts
//! them on the wire.
//!
//! Every request and reply body is a list of fields, each a big-endian 32-bit
//! key length, the key, a big-endian 32-bit value length and the value.
//!
//! - A photo is one binary stream frame (Mars `0xAB` framing): a 25-byte
//!   header, the fields in the packers' order (a key may be set empty), and
//!   last `filedata`'s key and length, which the file's bytes follow. Its
//!   replies are frames with a field body.
//! - A video's multiphase steps are HTTP/1.1 `POST`s with a field body and no
//!   frame header, in which empty fields are left out. Their replies are HTTP
//!   responses with a field body.
use super::*;

/// Length of a stream frame header.
pub(super) const FRAME_HEADER_BYTES: usize = 25;
const FRAME_MAGIC: u8 = 0xab;
/// Stream command of a Moments upload (business type 3, app type 101 to
/// 199, file type 20201).
pub(super) const SNS_UPLOAD_CMD: u16 = 10002;
/// Largest reply frame or HTTP response this crate reads.
pub(super) const MAX_REPLY_BYTES: usize = 64 * 1024;
const MAX_KEY_BYTES: usize = 128;
const MAX_HTTP_HEAD_BYTES: usize = 16 * 1024;

/// One request's fields in send order. A key may appear twice, as the
/// official multiphase requests repeat `filekey` and `weixinnum`.
pub(super) type Fields = Vec<(String, Vec<u8>)>;

/// Append one field.
pub(super) fn put_field(out: &mut Vec<u8>, key: &str, value: &[u8]) {
    out.extend((key.len() as u32).to_be_bytes());
    out.extend(key.as_bytes());
    out.extend((value.len() as u32).to_be_bytes());
    out.extend(value);
}

/// The 25-byte header of a request frame whose body (everything after the
/// header) is `body_len` bytes: magic, the total length (big-endian), the
/// command (big-endian), the UIN (little-endian, as the official client
/// writes it), ten zero bytes and the body length (big-endian).
pub(super) fn frame_header(body_len: u32, uin: u32) -> Result<[u8; FRAME_HEADER_BYTES]> {
    frame_header_for(SNS_UPLOAD_CMD, body_len, uin)
}

/// [`frame_header`] for another stream command, such as a download's.
pub(super) fn frame_header_for(
    command: u16,
    body_len: u32,
    uin: u32,
) -> Result<[u8; FRAME_HEADER_BYTES]> {
    let total = body_len
        .checked_add(FRAME_HEADER_BYTES as u32)
        .context("Moments upload frame too large")?;
    let mut header = [0u8; FRAME_HEADER_BYTES];
    header[0] = FRAME_MAGIC;
    header[1..5].copy_from_slice(&total.to_be_bytes());
    header[5..7].copy_from_slice(&command.to_be_bytes());
    header[7..11].copy_from_slice(&uin.to_le_bytes());
    header[21..25].copy_from_slice(&body_len.to_be_bytes());
    Ok(header)
}

/// A photo request up to the file's bytes: the frame header, `fields` in
/// order (empty values kept) and `filedata`'s key and length. The frame's
/// lengths count the `file_len` bytes that follow.
pub(super) fn photo_frame_head(fields: &Fields, file_len: u32, uin: u32) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    for (key, value) in fields {
        put_field(&mut body, key, value);
    }
    body.extend(8u32.to_be_bytes());
    body.extend(b"filedata");
    body.extend(file_len.to_be_bytes());
    let body_len = u32::try_from(body.len())?
        .checked_add(file_len)
        .context("Moments upload frame too large")?;
    let mut out = frame_header(body_len, uin)?.to_vec();
    out.extend(body);
    Ok(out)
}

/// A multiphase request body: the non-empty fields in order.
pub(super) fn multiphase_body(fields: &Fields) -> Vec<u8> {
    let mut out = Vec::new();
    for (key, value) in fields.iter().filter(|(_, v)| !v.is_empty()) {
        put_field(&mut out, key, value);
    }
    out
}

/// A multiphase step's HTTP request, with the official client's headers in
/// its order. `Host` is the CDN address connected to.
pub(super) fn http_request(path: &str, host: Ipv4Addr, sequence: u32, body: &[u8]) -> Vec<u8> {
    let mut out = format!(
        "POST {path} HTTP/1.1\r\nAccept: */*\r\nContent-Type: application/octet-stream\r\n\
         Host: {host}\r\nUser-Agent: MicroMessenger Client\r\nContent-Length: {}\r\n\
         C-Seq: {sequence}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    out.extend(body);
    out
}

/// The fields of a reply body, keyed in lower case (the official client
/// looks keys up without regard to case).
pub(super) fn reply_fields(body: &[u8]) -> Result<CdnFields> {
    let mut cursor = crate::mmtls::Cursor::new(body);
    let mut out = CdnFields::new();
    let mut consumed = 0;
    while consumed < body.len() {
        ensure!(out.len() < 256, "Too many Moments upload reply fields");
        let key = cursor.sized(4)?;
        let value = cursor.sized(4)?;
        consumed += 8 + key.len() + value.len();
        ensure!(
            !key.is_empty()
                && key.len() <= MAX_KEY_BYTES
                && key
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')),
            "Invalid Moments upload reply key"
        );
        let key = std::str::from_utf8(key)?.to_ascii_lowercase();
        ensure!(
            out.insert(key, value.to_vec()).is_none(),
            "Duplicate Moments upload reply key"
        );
    }
    cursor.end()?;
    Ok(out)
}

/// One reply frame at the start of `buffer`: `None` until it is complete,
/// then its length and fields.
pub(super) fn reply_frame(buffer: &[u8]) -> Result<Option<(usize, CdnFields)>> {
    if buffer.len() < FRAME_HEADER_BYTES {
        return Ok(None);
    }
    ensure!(
        buffer[0] == FRAME_MAGIC,
        "Invalid Moments upload reply frame"
    );
    let total = u32::from_be_bytes(buffer[1..5].try_into()?) as usize;
    let body_len = u32::from_be_bytes(buffer[21..25].try_into()?) as usize;
    ensure!(
        (FRAME_HEADER_BYTES..=MAX_REPLY_BYTES).contains(&total)
            && body_len == total - FRAME_HEADER_BYTES,
        "Invalid Moments upload reply frame length"
    );
    if buffer.len() < total {
        return Ok(None);
    }
    Ok(Some((
        total,
        reply_fields(&buffer[FRAME_HEADER_BYTES..total])?,
    )))
}

/// One HTTP/1.1 response at the start of `buffer`: `None` until it is
/// complete (with `closed`, the peer closed the connection), then its status
/// and body. The body is delimited by `Content-Length`, chunked encoding or
/// the end of the connection.
pub(super) fn http_response(buffer: &[u8], closed: bool) -> Result<Option<(u16, Vec<u8>)>> {
    let Some(end) = buffer.windows(4).position(|w| w == b"\r\n\r\n") else {
        ensure!(
            buffer.len() <= MAX_HTTP_HEAD_BYTES,
            "Moments upload HTTP head too large"
        );
        ensure!(!closed, "Moments upload HTTP reply cut short");
        return Ok(None);
    };
    let head = std::str::from_utf8(&buffer[..end]).context("Invalid Moments upload HTTP head")?;
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or_default();
    let mut parts = status_line.splitn(3, ' ');
    let version = parts.next().unwrap_or_default();
    ensure!(
        version.starts_with("HTTP/1."),
        "Invalid Moments upload HTTP status line"
    );
    let status: u16 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .context("Invalid Moments upload HTTP status")?;
    let mut length = None;
    let mut chunked = false;
    for line in lines {
        let (name, value) = line
            .split_once(':')
            .context("Invalid Moments upload HTTP header")?;
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            let parsed: usize = value.parse().context("Invalid Moments upload length")?;
            length = Some(parsed);
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            chunked = value.eq_ignore_ascii_case("chunked");
        }
    }
    let rest = &buffer[end + 4..];
    let body = if chunked {
        match dechunk(rest)? {
            Some(body) => body,
            None if closed => bail!("Moments upload HTTP reply cut short"),
            None => return Ok(None),
        }
    } else if let Some(length) = length {
        ensure!(length <= MAX_REPLY_BYTES, "Moments upload reply too large");
        if rest.len() < length {
            ensure!(!closed, "Moments upload HTTP reply cut short");
            return Ok(None);
        }
        rest[..length].to_vec()
    } else if closed {
        rest.to_vec()
    } else {
        return Ok(None);
    };
    ensure!(
        body.len() <= MAX_REPLY_BYTES,
        "Moments upload reply too large"
    );
    Ok(Some((status, body)))
}

/// A chunked body, or `None` until its last chunk has arrived.
fn dechunk(mut rest: &[u8]) -> Result<Option<Vec<u8>>> {
    let mut body = Vec::new();
    loop {
        let Some(line) = rest.windows(2).position(|w| w == b"\r\n") else {
            return Ok(None);
        };
        let size_text = std::str::from_utf8(&rest[..line])?;
        let size_text = size_text.split(';').next().unwrap_or_default().trim();
        let size = usize::from_str_radix(size_text, 16).context("Invalid chunk size")?;
        // A size near the integer limit is refused, never added up.
        ensure!(
            body.len()
                .checked_add(size)
                .is_some_and(|total| total <= MAX_REPLY_BYTES),
            "Moments upload reply too large"
        );
        rest = &rest[line + 2..];
        if size == 0 {
            return Ok(Some(body));
        }
        // The size is at most the reply limit here, so this cannot overflow.
        let end = size + 2;
        if rest.len() < end {
            return Ok(None);
        }
        ensure!(&rest[size..end] == b"\r\n", "Invalid chunk end");
        body.extend(&rest[..size]);
        rest = &rest[end..];
    }
}
