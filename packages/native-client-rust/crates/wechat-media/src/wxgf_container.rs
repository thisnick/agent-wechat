//! Reading the WXGF container the way the official client's decoder does.
//!
//! Layout, from static analysis of the official Linux client 4.1.13.26 and its
//! codec library, checked against real Saved stickers of versions 0 and 2:
//!
//! - Header: `wxgf`; u8 header length H; u16 BE version (0 to 5); u16 BE width and
//!   height; u16 BE frame count minus one; for version 2 and later a u8
//!   progressive flag; u16 BE loop count; then MSB-first bit fields: `has_alpha`
//!   (+7-bit alpha type), `fixed_duration` (+16 bits), `fixed_disposal` (+2 bits),
//!   `has_palette` (+4-bit size exponent). Frame records start at H.
//! - Versions 0 and 1: an optional raw palette, then one record per frame with no
//!   record header.
//! - Versions 2 to 5: a stream of tagged "atoms" ending at a zero byte (palette,
//!   grid tiling, VVC, colour profile and others), then one record per frame,
//!   each starting with a 5-, 9- or 13-byte frame header.
//! - A record holds an optional u16 duration and u8 disposal (when the header has
//!   no fixed ones), an optional i32 BE length-prefixed alpha payload, then an
//!   i32 BE length-prefixed colour payload. An animation's colour payloads form
//!   one HEVC stream, so frame 1 is the still picture.
//!
//! Grid-tiled and VVC images are valid but are not previewed: inspection accepts
//! them from their header, and the still and preview refuse them rather than show
//! them wrong. Alpha payloads (JBIG or HEVC) are located but not decoded.
use crate::MAX_IMAGE_BYTES;
use anyhow::{bail, ensure, Result};
use std::ops::Range;

const MAX_VERSION: u16 = 5;
const MAX_NAL_UNITS: usize = 2048;
const MAX_DECODED_PIXELS: u64 = 16_777_216;
const MAX_DIMENSION: u32 = 4096;

/// Header fields that decide how the frame records are laid out.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Header {
    pub version: u16,
    pub width: u32,
    pub height: u32,
    pub frame_count: usize,
    progressive: bool,
    pub has_alpha: bool,
    fixed_duration: bool,
    fixed_disposal: bool,
    palette_len: usize,
    len: usize,
}

/// Byte ranges of one frame record's payloads.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Frame {
    pub alpha: Option<Range<usize>>,
    pub color: Range<usize>,
}

/// The parsed container: its header, the first frame (the still picture) and where the
/// last record ends.
pub(crate) struct Container {
    pub header: Header,
    pub first: Frame,
    #[cfg(test)]
    pub end: usize,
}

/// A container whose records could be walked, or a valid header whose layout this reader
/// does not show (grid tiles or VVC). The original is still a valid WXGF image.
pub(crate) enum Layout {
    Frames(Container),
    Unsupported(Header),
}

impl Layout {
    pub fn header(self) -> Header {
        match self {
            Self::Frames(container) => container.header,
            Self::Unsupported(header) => header,
        }
    }
}

struct Bits<'a> {
    bytes: &'a [u8],
    bit: usize,
}

impl Bits<'_> {
    fn read(&mut self, count: usize) -> Result<u32> {
        let mut value = 0u32;
        for _ in 0..count {
            let byte = *self
                .bytes
                .get(self.bit / 8)
                .ok_or_else(|| anyhow::anyhow!("wxgf_invalid"))?;
            value = (value << 1) | u32::from((byte >> (7 - self.bit % 8)) & 1);
            self.bit += 1;
        }
        Ok(value)
    }
}

/// Reads the header. The header fields must all lie within the stated header length.
pub(crate) fn header(bytes: &[u8]) -> Result<Header> {
    ensure!(
        !bytes.is_empty() && bytes.len() <= MAX_IMAGE_BYTES,
        "image_size_limit"
    );
    ensure!(
        bytes.len() >= 15 && bytes.starts_with(b"wxgf"),
        "wxgf_invalid"
    );
    let len = usize::from(bytes[4]);
    ensure!(len >= 15 && len < bytes.len(), "wxgf_invalid");
    let mut bits = Bits {
        bytes: &bytes[..len],
        bit: 5 * 8,
    };
    let version = bits.read(16)? as u16;
    ensure!(version <= MAX_VERSION, "wxgf_invalid");
    let width = bits.read(16)?;
    let height = bits.read(16)?;
    ensure!(
        width > 0
            && height > 0
            && width <= MAX_DIMENSION
            && height <= MAX_DIMENSION
            && u64::from(width) * u64::from(height) <= MAX_DECODED_PIXELS,
        "image_decode_limit"
    );
    // At most 65,536 frames, the official limit; each record is bounds-checked as it is walked.
    let frame_count = bits.read(16)? as usize + 1;
    let progressive = match version {
        0 => false,
        1 => true,
        _ => bits.read(8)? >= 1,
    };
    let _loop_count = bits.read(16)?;
    let has_alpha = bits.read(1)? == 1;
    if has_alpha {
        let _alpha_type = bits.read(7)?;
    }
    let fixed_duration = bits.read(1)? == 1;
    if fixed_duration {
        let _duration = bits.read(16)?;
    }
    let fixed_disposal = bits.read(1)? == 1;
    if fixed_disposal {
        let _disposal = bits.read(2)?;
    }
    let palette_len = if bits.read(1)? == 1 {
        3usize << bits.read(4)?
    } else {
        0
    };
    Ok(Header {
        version,
        width,
        height,
        frame_count,
        progressive,
        has_alpha,
        fixed_duration,
        fixed_disposal,
        palette_len,
        len,
    })
}

struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Cursor<'_> {
    fn take(&mut self, count: usize) -> Result<Range<usize>> {
        let end = self
            .at
            .checked_add(count)
            .filter(|end| *end <= self.bytes.len())
            .ok_or_else(|| anyhow::anyhow!("wxgf_invalid"))?;
        let range = self.at..end;
        self.at = end;
        Ok(range)
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.bytes[self.take(1)?.start])
    }

    fn u16(&mut self) -> Result<u16> {
        let range = self.take(2)?;
        Ok(u16::from_be_bytes(self.bytes[range].try_into()?))
    }

    fn i32_len(&mut self) -> Result<usize> {
        let range = self.take(4)?;
        let value = i32::from_be_bytes(self.bytes[range].try_into()?);
        usize::try_from(value).map_err(|_| anyhow::anyhow!("wxgf_invalid"))
    }

    fn payload(&mut self) -> Result<Range<usize>> {
        let len = self.i32_len()?;
        self.take(len)
    }
}

/// Skips the version-2+ atom stream. Returns false for a layout this reader cannot show
/// correctly; the official reader accepts those, so they are not invalid.
fn skip_atoms(cursor: &mut Cursor<'_>) -> Result<bool> {
    let mut supported = true;
    for _ in 0..256 {
        let first = *cursor
            .bytes
            .get(cursor.at)
            .ok_or_else(|| anyhow::anyhow!("wxgf_invalid"))?;
        if first == 0 {
            return Ok(supported);
        }
        cursor.take(1)?;
        let id = if first == 0xff {
            cursor.u16()?
        } else {
            u16::from(first)
        };
        ensure!(cursor.u8()? <= MAX_VERSION as u8, "wxgf_invalid");
        let len = match cursor.u8()? {
            0 => usize::from(cursor.u16()?),
            1 => cursor.i32_len()?,
            tag => usize::from(tag),
        };
        let payload = cursor.take(len)?;
        match id {
            // Grid tiling (2) and the newer grid mode (11) split the picture into tiles.
            2 | 11 => supported = false,
            // A colour VVC stream (9 with a nonzero mode) is not HEVC.
            9 if cursor.bytes[payload].first().is_some_and(|mode| *mode != 0) => {
                supported = false;
            }
            // The official reader rejects atom 7.
            7 => bail!("wxgf_invalid"),
            _ => {}
        }
    }
    bail!("wxgf_partition_limit")
}

fn frame(cursor: &mut Cursor<'_>, header: &Header) -> Result<Frame> {
    if header.version >= 2 {
        ensure!(cursor.u8()? == 0, "wxgf_invalid");
        ensure!(cursor.u8()? <= MAX_VERSION as u8, "wxgf_invalid");
        ensure!(cursor.u8()? <= 3, "wxgf_invalid");
        // A size selector: 0 and 1 are followed by a u32 or u64 size. Larger values are
        // the record's length in the observed files. The official reader skips these and
        // walks the fields instead, and so does this one.
        match cursor.u16()? {
            0 => {
                cursor.take(4)?;
            }
            1 => {
                cursor.take(8)?;
            }
            _ => {}
        }
    }
    if !header.fixed_duration {
        cursor.take(2)?;
    }
    if !header.fixed_disposal {
        cursor.take(1)?;
    }
    let alpha = header.has_alpha.then(|| cursor.payload()).transpose()?;
    if header.version >= 2 && header.progressive {
        cursor.take(1)?;
    }
    Ok(Frame {
        alpha,
        color: cursor.payload()?,
    })
}

/// Reads the header and walks every frame record, so a truncated or malformed
/// record is reported even though only the first frame is used. Trailing bytes
/// after the last record are kept by the caller and ignored here. Grid-tiled and
/// VVC images stop after the header and atoms.
pub(crate) fn read(bytes: &[u8]) -> Result<Layout> {
    let header = header(bytes)?;
    let mut cursor = Cursor {
        bytes,
        at: header.len,
    };
    if header.version >= 2 {
        if !skip_atoms(&mut cursor)? {
            return Ok(Layout::Unsupported(header));
        }
    } else {
        cursor.take(header.palette_len)?;
    }
    let first = frame(&mut cursor, &header)?;
    for _ in 1..header.frame_count {
        frame(&mut cursor, &header)?;
    }
    ensure!(!first.color.is_empty(), "wxgf_partition_missing");
    validate_hevc(&bytes[first.color.clone()])?;
    Ok(Layout::Frames(Container {
        header,
        first,
        #[cfg(test)]
        end: cursor.at,
    }))
}

/// [`read`] for callers that need the first frame: grid-tiled and VVC images fail with
/// `wxgf_unsupported`.
pub(crate) fn read_frames(bytes: &[u8]) -> Result<Container> {
    match read(bytes)? {
        Layout::Frames(container) => Ok(container),
        Layout::Unsupported(_) => bail!("wxgf_unsupported"),
    }
}

/// One independently decodable HEVC picture: the first frame's colour stream split into NAL
/// units, for a hardware decoder that takes parameter sets and slices separately. Each unit
/// borrows the original bytes and has no start code. Transparency is not applied.
#[derive(Debug)]
#[non_exhaustive]
pub struct WxgfHevcStill<'a> {
    /// Canvas width from the container header, in pixels.
    pub width: u32,
    /// Canvas height from the container header, in pixels.
    pub height: u32,
    /// VPS, SPS and PPS units, in stream order and without duplicates.
    pub parameter_sets: Vec<&'a [u8]>,
    /// Every slice of the first random-access picture.
    pub slices: Vec<&'a [u8]>,
}

/// Read a WXGF container (versions 0 to 5, see the module notes) and return its first
/// frame as HEVC parameter sets and slices. Grid-tiled and VVC images are refused with
/// `wxgf_unsupported`.
pub fn wxgf_hevc_still(bytes: &[u8]) -> Result<WxgfHevcStill<'_>> {
    let Container { header, first, .. } = read_frames(bytes)?;
    let mut still = WxgfHevcStill {
        width: header.width,
        height: header.height,
        parameter_sets: Vec::new(),
        slices: Vec::new(),
    };
    let mut types = 0u8;
    let mut picture_kind = None;
    let mut complete = false;
    nal_units(&bytes[first.color], |kind, nal| {
        if complete {
            return Ok(());
        }
        match kind {
            32..=34 if picture_kind.is_none() => {
                types |= 1 << (kind - 32);
                if !still.parameter_sets.contains(&nal) {
                    ensure!(still.parameter_sets.len() < 32, "wxgf_partition_limit");
                    still.parameter_sets.push(nal);
                }
            }
            0..=31 => {
                let first_slice =
                    *nal.get(2).ok_or_else(|| anyhow::anyhow!("wxgf_invalid"))? & 0x80 != 0;
                if let Some(previous) = picture_kind {
                    if first_slice {
                        complete = true;
                    } else {
                        ensure!(kind == previous, "wxgf_invalid");
                        still.slices.push(nal);
                    }
                } else if first_slice && (16..=21).contains(&kind) {
                    ensure!(types == 7, "wxgf_invalid");
                    picture_kind = Some(kind);
                    still.slices.push(nal);
                }
            }
            32..=37 | 39 if picture_kind.is_some() => complete = true,
            _ => {}
        }
        Ok(())
    })?;
    ensure!(!still.slices.is_empty(), "wxgf_key_picture_missing");
    Ok(still)
}

fn start_code_length(bytes: &[u8], position: usize) -> usize {
    if bytes.get(position..position + 4) == Some(b"\0\0\0\x01") {
        4
    } else if bytes.get(position..position + 3) == Some(b"\0\0\x01") {
        3
    } else {
        0
    }
}

fn nal_type(bytes: &[u8]) -> Option<u8> {
    let [first, second, ..] = bytes else {
        return None;
    };
    if first & 0x80 != 0 || second & 7 == 0 {
        return None;
    }
    Some((first >> 1) & 0x3f)
}

/// Visits each NAL unit of an Annex-B stream, without its start code.
pub(crate) fn nal_units<'a>(
    bytes: &'a [u8],
    mut visit: impl FnMut(u8, &'a [u8]) -> Result<()>,
) -> Result<()> {
    let mut position = 0;
    let mut count = 0;
    while position < bytes.len() {
        let code = start_code_length(bytes, position);
        ensure!(code != 0, "wxgf_invalid");
        let payload = position + code;
        let mut end = payload;
        while end < bytes.len() && start_code_length(bytes, end) == 0 {
            end += 1;
        }
        let nal = &bytes[payload..end];
        let kind = nal_type(nal).ok_or_else(|| anyhow::anyhow!("wxgf_invalid"))?;
        ensure!(kind <= 40, "wxgf_invalid");
        count += 1;
        ensure!(count <= MAX_NAL_UNITS, "wxgf_partition_limit");
        visit(kind, nal)?;
        position = end;
    }
    Ok(())
}

/// The first frame must carry VPS, SPS and PPS and at least one picture.
fn validate_hevc(bytes: &[u8]) -> Result<()> {
    let (mut vps, mut sps, mut pps, mut picture) = (false, false, false, false);
    nal_units(bytes, |kind, _| {
        match kind {
            0..=31 => picture = true,
            32 => vps = true,
            33 => sps = true,
            34 => pps = true,
            _ => {}
        }
        Ok(())
    })?;
    ensure!(vps && sps && pps && picture, "wxgf_invalid");
    Ok(())
}

#[cfg(test)]
#[path = "wxgf_container_tests.rs"]
mod tests;
