//! Streaming ZIP archive writer and safe extractor built on `crc32fast` and `flate2`.
//!
//! Produces standard UTF-8 ZIP archives (with automatic ZIP64 extensions when any
//! entry or archive offset reaches 4 GiB) while holding only a small fixed buffer
//! in memory and exposing the exact `Content-Length` before streaming byte 0.
use anyhow::{bail, ensure, Context, Result};
use flate2::{read::DeflateDecoder, write::DeflateEncoder, Compression};
use std::{
    fs,
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Component, Path, PathBuf},
};
use wechat_error::codes;

const SIG_LOCAL_HEADER: u32 = 0x0403_4b50;
const SIG_CENTRAL_HEADER: u32 = 0x0201_4b50;
const SIG_EOCD: u32 = 0x0605_4b50;
const SIG_ZIP64_EOCD: u32 = 0x0606_4b50;
const SIG_ZIP64_LOCATOR: u32 = 0x0706_4b50;
const ZIP64_EXTRA_ID: u16 = 0x0001;
const FLAG_UTF8: u16 = 0x0800;
const METHOD_STORED: u16 = 0;
const METHOD_DEFLATED: u16 = 8;
const U32_MAX_U64: u64 = u32::MAX as u64;
const STREAM_BUF_BYTES: usize = 64 * 1024;

/// Opener that yields a verified byte stream for one archived entry on demand.
pub type EntryOpener = Box<dyn FnOnce() -> Result<Box<dyn Read + Send>> + Send>;

/// Source payload for one ZIP entry.
pub enum ZipEntryData {
    /// Small in-memory buffer (e.g. `messages.txt`, `manifest.json`, or decoded preview).
    Memory(Vec<u8>),
    /// Streaming file/vault payload whose exact length and CRC32 were already verified.
    Stream {
        byte_length: u64,
        crc32: u32,
        opener: EntryOpener,
    },
}

/// One file to include inside a streamed ZIP archive.
pub struct ZipEntrySpec {
    pub name: String,
    pub mtime: (u16, u16),
    pub data: ZipEntryData,
}

/// Computes the CRC32 of `reader` in bounded 64 KiB chunks while verifying `expected_len`.
pub fn compute_stream_crc32(mut reader: impl Read, expected_len: u64) -> Result<u32> {
    let mut hasher = crc32fast::Hasher::new();
    let mut buf = vec![0u8; STREAM_BUF_BYTES];
    let mut total = 0u64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total = total
            .checked_add(n as u64)
            .context(codes::MEDIA_INTEGRITY_FAILED)?;
        ensure!(total <= expected_len, codes::MEDIA_INTEGRITY_FAILED);
        hasher.update(&buf[..n]);
    }
    ensure!(total == expected_len, codes::MEDIA_INTEGRITY_FAILED);
    Ok(hasher.finalize())
}

/// Converts a UTC timestamp into DOS `(time, date)` fields for ZIP headers.
pub fn dos_datetime(timestamp: i64) -> (u16, u16) {
    use chrono::{Datelike, Timelike};
    let dt = chrono::DateTime::from_timestamp(timestamp, 0).unwrap_or_default();
    let year = dt.year().clamp(1980, 2107) as u16;
    let date = ((year - 1980) << 9) | ((dt.month() as u16) << 5) | (dt.day() as u16);
    let time =
        ((dt.hour() as u16) << 11) | ((dt.minute() as u16) << 5) | ((dt.second() as u16) / 2);
    (time, date)
}

enum PreparedData {
    Memory(Vec<u8>),
    Stream(Option<EntryOpener>),
}

struct PreparedEntry {
    name: Vec<u8>,
    mtime: (u16, u16),
    method: u16,
    crc32: u32,
    compressed_size: u64,
    uncompressed_size: u64,
    local_header_offset: u64,
    local_header: Vec<u8>,
    data: PreparedData,
}

fn build_local_header(
    name: &[u8],
    mtime: (u16, u16),
    method: u16,
    crc32: u32,
    comp: u64,
    uncomp: u64,
) -> Vec<u8> {
    let zip64 = comp >= U32_MAX_U64 || uncomp >= U32_MAX_U64;
    let version_needed: u16 = if zip64 { 45 } else { 20 };
    let extra_len: u16 = if zip64 { 20 } else { 0 };
    let mut out = Vec::with_capacity(30 + name.len() + extra_len as usize);
    out.extend_from_slice(&SIG_LOCAL_HEADER.to_le_bytes());
    out.extend_from_slice(&version_needed.to_le_bytes());
    out.extend_from_slice(&FLAG_UTF8.to_le_bytes());
    out.extend_from_slice(&method.to_le_bytes());
    out.extend_from_slice(&mtime.0.to_le_bytes());
    out.extend_from_slice(&mtime.1.to_le_bytes());
    out.extend_from_slice(&crc32.to_le_bytes());
    out.extend_from_slice(&if zip64 { u32::MAX } else { comp as u32 }.to_le_bytes());
    out.extend_from_slice(&if zip64 { u32::MAX } else { uncomp as u32 }.to_le_bytes());
    out.extend_from_slice(&(name.len() as u16).to_le_bytes());
    out.extend_from_slice(&extra_len.to_le_bytes());
    out.extend_from_slice(name);
    if zip64 {
        out.extend_from_slice(&ZIP64_EXTRA_ID.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(&uncomp.to_le_bytes());
        out.extend_from_slice(&comp.to_le_bytes());
    }
    out
}

fn build_central_directory_and_eocd(entries: &[PreparedEntry], cd_offset: u64) -> Vec<u8> {
    let mut out = Vec::new();
    for entry in entries {
        let need_size64 =
            entry.compressed_size >= U32_MAX_U64 || entry.uncompressed_size >= U32_MAX_U64;
        let need_off64 = entry.local_header_offset >= U32_MAX_U64;
        let mut extra = Vec::new();
        if need_size64 || need_off64 {
            let mut body = Vec::new();
            if need_size64 {
                body.extend_from_slice(&entry.uncompressed_size.to_le_bytes());
                body.extend_from_slice(&entry.compressed_size.to_le_bytes());
            }
            if need_off64 {
                body.extend_from_slice(&entry.local_header_offset.to_le_bytes());
            }
            extra.extend_from_slice(&ZIP64_EXTRA_ID.to_le_bytes());
            extra.extend_from_slice(&(body.len() as u16).to_le_bytes());
            extra.extend_from_slice(&body);
        }
        let ver_needed: u16 = if extra.is_empty() { 20 } else { 45 };
        let ver_made: u16 = (3u16 << 8) | ver_needed;
        out.extend_from_slice(&SIG_CENTRAL_HEADER.to_le_bytes());
        out.extend_from_slice(&ver_made.to_le_bytes());
        out.extend_from_slice(&ver_needed.to_le_bytes());
        out.extend_from_slice(&FLAG_UTF8.to_le_bytes());
        out.extend_from_slice(&entry.method.to_le_bytes());
        out.extend_from_slice(&entry.mtime.0.to_le_bytes());
        out.extend_from_slice(&entry.mtime.1.to_le_bytes());
        out.extend_from_slice(&entry.crc32.to_le_bytes());
        out.extend_from_slice(
            &if need_size64 {
                u32::MAX
            } else {
                entry.compressed_size as u32
            }
            .to_le_bytes(),
        );
        out.extend_from_slice(
            &if need_size64 {
                u32::MAX
            } else {
                entry.uncompressed_size as u32
            }
            .to_le_bytes(),
        );
        out.extend_from_slice(&(entry.name.len() as u16).to_le_bytes());
        out.extend_from_slice(&(extra.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // comment len
        out.extend_from_slice(&0u16.to_le_bytes()); // disk number
        out.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        out.extend_from_slice(&(0o100644u32 << 16).to_le_bytes()); // unix file mode
        out.extend_from_slice(
            &if need_off64 {
                u32::MAX
            } else {
                entry.local_header_offset as u32
            }
            .to_le_bytes(),
        );
        out.extend_from_slice(&entry.name);
        out.extend_from_slice(&extra);
    }

    let cd_size = out.len() as u64;
    let count = entries.len() as u64;
    let need_zip64_eocd =
        count >= u16::MAX as u64 || cd_size >= U32_MAX_U64 || cd_offset >= U32_MAX_U64;
    if need_zip64_eocd {
        let zip64_eocd_offset = cd_offset + cd_size;
        out.extend_from_slice(&SIG_ZIP64_EOCD.to_le_bytes());
        out.extend_from_slice(&44u64.to_le_bytes());
        out.extend_from_slice(&((3u16 << 8) | 45u16).to_le_bytes());
        out.extend_from_slice(&45u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());

        out.extend_from_slice(&SIG_ZIP64_LOCATOR.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&zip64_eocd_offset.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
    }

    out.extend_from_slice(&SIG_EOCD.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(count.min(u16::MAX as u64) as u16).to_le_bytes());
    out.extend_from_slice(&(count.min(u16::MAX as u64) as u16).to_le_bytes());
    out.extend_from_slice(&(cd_size.min(U32_MAX_U64) as u32).to_le_bytes());
    out.extend_from_slice(&(cd_offset.min(U32_MAX_U64) as u32).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

enum StreamPhase {
    LocalHeader {
        index: usize,
        offset: usize,
    },
    MemoryBody {
        index: usize,
        offset: usize,
    },
    StreamBody {
        index: usize,
        reader: Box<dyn Read + Send>,
        read_so_far: u64,
        hasher: crc32fast::Hasher,
    },
    Trailer {
        offset: usize,
    },
    Done,
}

/// Pure-Rust streaming ZIP reader that produces an archive incrementally without
/// staging temporary files on disk.
pub struct ZipArchiveStream {
    entries: Vec<PreparedEntry>,
    trailer: Vec<u8>,
    total_bytes: u64,
    phase: StreamPhase,
}

impl ZipArchiveStream {
    /// Prepares entry headers and computes the exact archive byte length.
    pub fn new(specs: Vec<ZipEntrySpec>) -> Result<Self> {
        let mut entries = Vec::with_capacity(specs.len());
        let mut offset = 0u64;
        for spec in specs {
            let name = spec.name.into_bytes();
            ensure!(
                !name.is_empty() && name.len() <= u16::MAX as usize,
                codes::INVALID_ZIP_ENTRY_NAME
            );
            let (method, crc32, comp_size, uncomp_size, data) = match spec.data {
                ZipEntryData::Memory(raw) => {
                    let crc = crc32fast::hash(&raw);
                    let uncomp = raw.len() as u64;
                    let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
                    enc.write_all(&raw)?;
                    let deflated = enc.finish()?;
                    if deflated.len() < raw.len() {
                        let comp = deflated.len() as u64;
                        (
                            METHOD_DEFLATED,
                            crc,
                            comp,
                            uncomp,
                            PreparedData::Memory(deflated),
                        )
                    } else {
                        (
                            METHOD_STORED,
                            crc,
                            uncomp,
                            uncomp,
                            PreparedData::Memory(raw),
                        )
                    }
                }
                ZipEntryData::Stream {
                    byte_length,
                    crc32,
                    opener,
                } => (
                    METHOD_STORED,
                    crc32,
                    byte_length,
                    byte_length,
                    PreparedData::Stream(Some(opener)),
                ),
            };
            let local_header =
                build_local_header(&name, spec.mtime, method, crc32, comp_size, uncomp_size);
            let entry_len = local_header.len() as u64 + comp_size;
            entries.push(PreparedEntry {
                name,
                mtime: spec.mtime,
                method,
                crc32,
                compressed_size: comp_size,
                uncompressed_size: uncomp_size,
                local_header_offset: offset,
                local_header,
                data,
            });
            offset = offset
                .checked_add(entry_len)
                .context(codes::ZIP_ARCHIVE_TOO_LARGE)?;
        }
        let trailer = build_central_directory_and_eocd(&entries, offset);
        let total_bytes = offset
            .checked_add(trailer.len() as u64)
            .context(codes::ZIP_ARCHIVE_TOO_LARGE)?;
        let phase = if entries.is_empty() {
            StreamPhase::Trailer { offset: 0 }
        } else {
            StreamPhase::LocalHeader {
                index: 0,
                offset: 0,
            }
        };
        Ok(Self {
            entries,
            trailer,
            total_bytes,
            phase,
        })
    }

    /// Exact serialized length of the ZIP archive in bytes.
    pub fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    fn advance_after_entry(&mut self, index: usize) {
        if index + 1 < self.entries.len() {
            self.phase = StreamPhase::LocalHeader {
                index: index + 1,
                offset: 0,
            };
        } else {
            self.phase = StreamPhase::Trailer { offset: 0 };
        }
    }
}

impl Read for ZipArchiveStream {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        loop {
            match &mut self.phase {
                StreamPhase::LocalHeader { index, offset } => {
                    let idx = *index;
                    let hdr = &self.entries[idx].local_header;
                    if *offset < hdr.len() {
                        let n = (hdr.len() - *offset).min(out.len());
                        out[..n].copy_from_slice(&hdr[*offset..*offset + n]);
                        *offset += n;
                        return Ok(n);
                    }
                    match &mut self.entries[idx].data {
                        PreparedData::Memory(_) => {
                            self.phase = StreamPhase::MemoryBody {
                                index: idx,
                                offset: 0,
                            };
                        }
                        PreparedData::Stream(opener) => {
                            let open = opener.take().ok_or_else(|| {
                                io::Error::other("zip entry stream already opened")
                            })?;
                            let reader = open().map_err(|e| {
                                io::Error::new(io::ErrorKind::InvalidData, e.to_string())
                            })?;
                            self.phase = StreamPhase::StreamBody {
                                index: idx,
                                reader,
                                read_so_far: 0,
                                hasher: crc32fast::Hasher::new(),
                            };
                        }
                    }
                }
                StreamPhase::MemoryBody { index, offset } => {
                    let idx = *index;
                    let PreparedData::Memory(bytes) = &self.entries[idx].data else {
                        unreachable!("memory phase matches memory data");
                    };
                    if *offset < bytes.len() {
                        let n = (bytes.len() - *offset).min(out.len());
                        out[..n].copy_from_slice(&bytes[*offset..*offset + n]);
                        *offset += n;
                        return Ok(n);
                    }
                    self.advance_after_entry(idx);
                }
                StreamPhase::StreamBody {
                    index,
                    reader,
                    read_so_far,
                    hasher,
                } => {
                    let idx = *index;
                    let expected_len = self.entries[idx].uncompressed_size;
                    let expected_crc = self.entries[idx].crc32;
                    let n = reader.read(out)?;
                    if n > 0 {
                        *read_so_far += n as u64;
                        if *read_so_far > expected_len {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "media_integrity_failed",
                            ));
                        }
                        hasher.update(&out[..n]);
                        return Ok(n);
                    }
                    if *read_so_far != expected_len
                        || std::mem::take(hasher).finalize() != expected_crc
                    {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "media_integrity_failed",
                        ));
                    }
                    self.advance_after_entry(idx);
                }
                StreamPhase::Trailer { offset } => {
                    if *offset < self.trailer.len() {
                        let n = (self.trailer.len() - *offset).min(out.len());
                        out[..n].copy_from_slice(&self.trailer[*offset..*offset + n]);
                        *offset += n;
                        return Ok(n);
                    }
                    self.phase = StreamPhase::Done;
                    return Ok(0);
                }
                StreamPhase::Done => return Ok(0),
            }
        }
    }
}

/// Reads and extracts a local ZIP file (supporting STORED, DEFLATED, and ZIP64) into
/// a brand-new directory `dest_dir`, rejecting path traversal and CRC mismatches.
pub fn extract_zip_file_to_new_dir(zip_path: &Path, dest_dir: &Path) -> Result<Vec<PathBuf>> {
    ensure!(!dest_dir.exists(), "output path already exists");
    let mut file = fs::File::open(zip_path).context("cannot open downloaded archive")?;
    let file_len = file.metadata()?.len();
    let entries = parse_central_directory(&mut file, file_len)?;
    fs::create_dir(dest_dir).context("cannot create output directory")?;
    let mut written = Vec::with_capacity(entries.len());
    let result = (|| -> Result<()> {
        for entry in entries {
            let rel = validate_archive_relpath(&entry.name)?;
            let target = dest_dir.join(&rel);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            extract_one_entry(&mut file, &entry, &target)?;
            written.push(target);
        }
        Ok(())
    })();
    if let Err(err) = result {
        let _ = fs::remove_dir_all(dest_dir);
        return Err(err);
    }
    Ok(written)
}

struct CentralEntry {
    name: String,
    method: u16,
    crc32: u32,
    compressed_size: u64,
    uncompressed_size: u64,
    local_header_offset: u64,
}

fn read_u16(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}
fn read_u32(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}
fn read_u64(b: &[u8], off: usize) -> u64 {
    u64::from_le_bytes([
        b[off],
        b[off + 1],
        b[off + 2],
        b[off + 3],
        b[off + 4],
        b[off + 5],
        b[off + 6],
        b[off + 7],
    ])
}

fn parse_central_directory(file: &mut fs::File, file_len: u64) -> Result<Vec<CentralEntry>> {
    ensure!(file_len >= 22, codes::INVALID_ZIP_ARCHIVE);
    let search_len = file_len.min(65_557) as usize;
    let search_start = file_len - search_len as u64;
    file.seek(SeekFrom::Start(search_start))?;
    let mut tail = vec![0u8; search_len];
    file.read_exact(&mut tail)?;
    let eocd_rel = (0..=tail.len() - 22)
        .rev()
        .find(|&i| read_u32(&tail, i) == SIG_EOCD)
        .context(codes::INVALID_ZIP_ARCHIVE)?;
    let eocd_abs = search_start + eocd_rel as u64;
    let mut count = read_u16(&tail, eocd_rel + 10) as u64;
    let mut cd_size = read_u32(&tail, eocd_rel + 12) as u64;
    let mut cd_offset = read_u32(&tail, eocd_rel + 16) as u64;
    if count == u16::MAX as u64 || cd_size == U32_MAX_U64 || cd_offset == U32_MAX_U64 {
        ensure!(eocd_abs >= 20, codes::INVALID_ZIP_ARCHIVE);
        file.seek(SeekFrom::Start(eocd_abs - 20))?;
        let mut loc = [0u8; 20];
        file.read_exact(&mut loc)?;
        ensure!(
            read_u32(&loc, 0) == SIG_ZIP64_LOCATOR,
            codes::INVALID_ZIP_ARCHIVE
        );
        let z64_off = read_u64(&loc, 8);
        file.seek(SeekFrom::Start(z64_off))?;
        let mut z64 = [0u8; 56];
        file.read_exact(&mut z64)?;
        ensure!(
            read_u32(&z64, 0) == SIG_ZIP64_EOCD,
            codes::INVALID_ZIP_ARCHIVE
        );
        count = read_u64(&z64, 32);
        cd_size = read_u64(&z64, 40);
        cd_offset = read_u64(&z64, 48);
    }
    ensure!(
        count <= 1024 && cd_size <= 8 * 1024 * 1024,
        codes::INVALID_ZIP_ARCHIVE
    );
    ensure!(
        cd_offset
            .checked_add(cd_size)
            .is_some_and(|end| end <= file_len),
        codes::INVALID_ZIP_ARCHIVE
    );
    file.seek(SeekFrom::Start(cd_offset))?;
    let mut cd = vec![0u8; cd_size as usize];
    file.read_exact(&mut cd)?;
    let mut pos = 0usize;
    let mut entries = Vec::with_capacity(count as usize);
    for _ in 0..count {
        ensure!(pos + 46 <= cd.len(), codes::INVALID_ZIP_ARCHIVE);
        ensure!(
            read_u32(&cd, pos) == SIG_CENTRAL_HEADER,
            codes::INVALID_ZIP_ARCHIVE
        );
        let method = read_u16(&cd, pos + 10);
        let crc32 = read_u32(&cd, pos + 16);
        let mut comp = read_u32(&cd, pos + 20) as u64;
        let mut uncomp = read_u32(&cd, pos + 24) as u64;
        let name_len = read_u16(&cd, pos + 28) as usize;
        let extra_len = read_u16(&cd, pos + 30) as usize;
        let comment_len = read_u16(&cd, pos + 32) as usize;
        let mut local_off = read_u32(&cd, pos + 42) as u64;
        let end = pos + 46 + name_len + extra_len + comment_len;
        ensure!(end <= cd.len(), codes::INVALID_ZIP_ARCHIVE);
        let name = String::from_utf8(cd[pos + 46..pos + 46 + name_len].to_vec())
            .context(codes::INVALID_ZIP_ENTRY_NAME)?;
        let extra = &cd[pos + 46 + name_len..pos + 46 + name_len + extra_len];
        apply_zip64_extra(extra, &mut uncomp, &mut comp, &mut local_off)?;
        entries.push(CentralEntry {
            name,
            method,
            crc32,
            compressed_size: comp,
            uncompressed_size: uncomp,
            local_header_offset: local_off,
        });
        pos = end;
    }
    Ok(entries)
}

fn apply_zip64_extra(
    extra: &[u8],
    uncomp: &mut u64,
    comp: &mut u64,
    local_off: &mut u64,
) -> Result<()> {
    let mut pos = 0usize;
    while pos + 4 <= extra.len() {
        let id = read_u16(extra, pos);
        let len = read_u16(extra, pos + 2) as usize;
        ensure!(pos + 4 + len <= extra.len(), codes::INVALID_ZIP_ARCHIVE);
        if id == ZIP64_EXTRA_ID {
            let field = &extra[pos + 4..pos + 4 + len];
            let mut fpos = 0usize;
            if *uncomp == U32_MAX_U64 {
                ensure!(fpos + 8 <= field.len(), codes::INVALID_ZIP_ARCHIVE);
                *uncomp = read_u64(field, fpos);
                fpos += 8;
            }
            if *comp == U32_MAX_U64 {
                ensure!(fpos + 8 <= field.len(), codes::INVALID_ZIP_ARCHIVE);
                *comp = read_u64(field, fpos);
                fpos += 8;
            }
            if *local_off == U32_MAX_U64 {
                ensure!(fpos + 8 <= field.len(), codes::INVALID_ZIP_ARCHIVE);
                *local_off = read_u64(field, fpos);
            }
            break;
        }
        pos += 4 + len;
    }
    Ok(())
}

fn validate_archive_relpath(name: &str) -> Result<PathBuf> {
    ensure!(
        !name.is_empty() && !name.ends_with('/') && !name.contains('\\') && !name.contains('\0'),
        codes::INVALID_ZIP_ENTRY_NAME
    );
    let mut out = PathBuf::new();
    for comp in Path::new(name).components() {
        match comp {
            Component::Normal(part) => out.push(part),
            _ => bail!(codes::INVALID_ZIP_ENTRY_NAME),
        }
    }
    ensure!(!out.as_os_str().is_empty(), codes::INVALID_ZIP_ENTRY_NAME);
    Ok(out)
}

fn extract_one_entry(file: &mut fs::File, entry: &CentralEntry, target: &Path) -> Result<()> {
    file.seek(SeekFrom::Start(entry.local_header_offset))?;
    let mut lfh = [0u8; 30];
    file.read_exact(&mut lfh)?;
    ensure!(
        read_u32(&lfh, 0) == SIG_LOCAL_HEADER,
        codes::INVALID_ZIP_ARCHIVE
    );
    let skip = read_u16(&lfh, 26) as i64 + read_u16(&lfh, 28) as i64;
    file.seek(SeekFrom::Current(skip))?;
    let mut out = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)?;
    let limited = file.take(entry.compressed_size);
    let mut reader: Box<dyn Read> = match entry.method {
        METHOD_STORED => Box::new(limited),
        METHOD_DEFLATED => Box::new(DeflateDecoder::new(limited)),
        _ => bail!(codes::UNSUPPORTED_ZIP_COMPRESSION_METHOD),
    };
    let mut hasher = crc32fast::Hasher::new();
    let mut buf = vec![0u8; STREAM_BUF_BYTES];
    let mut written = 0u64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        written = written
            .checked_add(n as u64)
            .context(codes::INVALID_ZIP_ARCHIVE)?;
        ensure!(
            written <= entry.uncompressed_size,
            codes::INVALID_ZIP_ARCHIVE
        );
        hasher.update(&buf[..n]);
        out.write_all(&buf[..n])?;
    }
    ensure!(
        written == entry.uncompressed_size && hasher.finalize() == entry.crc32,
        codes::ZIP_CRC_MISMATCH
    );
    out.flush()?;
    Ok(())
}
