//! The zip container of a `.fig`, read piece by piece.
//!
//! [`Document::from_bytes`](crate::Document::from_bytes) needs the whole file in memory. These
//! functions instead work on the few byte ranges that matter (the end of the file, the central
//! directory, one entry), so a caller can open a file far larger than memory allows and fetch
//! images only when they are drawn. The browser app reads ranges from a `File`; the desktop
//! app from disk ([`open_lazy`](crate::Document::open_lazy)).
//!
//! Supported: stored and deflated entries, zip64. Not supported: encryption, split archives.

use std::collections::HashMap;
use std::io::{self, Read, Seek, SeekFrom};

use crate::doc::FigError;

pub(crate) const DEFLATE_SCRATCH_BYTES: usize = 32 * 1024;

const EOCD: u32 = 0x0605_4b50;
const ZIP64_LOCATOR: u32 = 0x0706_4b50;
const ZIP64_EOCD: u32 = 0x0606_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const LOCAL: u32 = 0x0403_4b50;

/// Bytes at the end of a file that always contain the end-of-central-directory record (and
/// the zip64 records that precede it): the record, the longest comment and the zip64 parts.
pub const TAIL_LEN: u64 = 22 + 65_535 + 20 + 56;

/// Entries [`Document::from_lazy`](crate::Document::from_lazy) needs read up front.
pub const EAGER_ENTRIES: [&str; 3] = ["canvas.fig", "meta.json", "thumbnail.png"];

/// Size of the fixed part of an entry's local header; see [`Entry::data_start`].
pub const LOCAL_HEADER_LEN: u64 = 30;

/// Compact identity of a ZIP container's central directory and tail, computed without reading
/// or decompressing untouched entry payloads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ContainerFingerprint {
    pub file_len: u64,
    pub cd_offset: u64,
    pub cd_len: u64,
    pub cd_sha1: [u8; 20],
    pub tail_sha1: [u8; 20],
}

impl ContainerFingerprint {
    pub(crate) fn from_parts(file_len: u64, tail: &[u8], cd_offset: u64, cd: &[u8]) -> Self {
        Self {
            file_len,
            cd_offset,
            cd_len: cd.len() as u64,
            cd_sha1: crate::sha1::sha1_bytes(cd),
            tail_sha1: crate::sha1::sha1_bytes(tail),
        }
    }
}

/// Deterministic SHA-1 over parsed central-directory entry metadata in archive order.
pub(crate) fn entries_sha1(entries: &[Entry]) -> [u8; 20] {
    use sha1::{Digest, Sha1};
    let mut h = Sha1::new();
    h.update((entries.len() as u64).to_le_bytes());
    for e in entries {
        h.update((e.name.len() as u64).to_le_bytes());
        h.update(e.name.as_bytes());
        h.update(e.method.to_le_bytes());
        h.update(e.crc32.to_le_bytes());
        h.update(e.compressed_size.to_le_bytes());
        h.update(e.size.to_le_bytes());
        h.update(e.header_offset.to_le_bytes());
    }
    h.finalize().into()
}

/// One file inside the archive, as listed by the central directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    /// 0 stored, 8 deflate.
    pub method: u16,
    pub crc32: u32,
    pub compressed_size: u64,
    pub size: u64,
    /// Where the entry's local header starts.
    pub header_offset: u64,
}

fn err<T>(msg: impl Into<String>) -> Result<T, FigError> {
    Err(FigError::malformed(msg))
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    let end = at.checked_add(2)?;
    Some(u16::from_le_bytes(b.get(at..end)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    let end = at.checked_add(4)?;
    Some(u32::from_le_bytes(b.get(at..end)?.try_into().ok()?))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    let end = at.checked_add(8)?;
    Some(u64::from_le_bytes(b.get(at..end)?.try_into().ok()?))
}

/// Parsed End of Central Directory metadata needed to locate and validate the central directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CentralDirInfo {
    pub offset: u64,
    pub size: u64,
    pub total_entries: u64,
}

/// Finds and validates the central directory location and declared entry count from the last bytes
/// of the file (`tail`, at most [`TAIL_LEN`] of them, ending at `file_len`).
pub(crate) fn central_directory_info(
    tail: &[u8],
    file_len: u64,
) -> Result<CentralDirInfo, FigError> {
    let tail_start = file_len
        .checked_sub(tail.len() as u64)
        .ok_or_else(|| FigError::malformed("tail longer than the file"))?;
    let bad = || FigError::malformed("not a readable .fig archive: no end of central directory");
    // The record is 22 bytes plus a comment; search backwards for a signature whose comment
    // length reaches exactly to the end.
    let at = (0..=tail.len().saturating_sub(22))
        .rev()
        .find(|&i| {
            u32_at(tail, i) == Some(EOCD)
                && i.checked_add(20)
                    .and_then(|off| u16_at(tail, off))
                    .and_then(|c| i.checked_add(22)?.checked_add(usize::from(c)))
                    == Some(tail.len())
        })
        .ok_or_else(bad)?;
    let disk = u16_at(tail, at + 4).ok_or_else(bad)?;
    let cd_disk = u16_at(tail, at + 6).ok_or_else(bad)?;
    let disk_entries = u16_at(tail, at + 8).ok_or_else(bad)?;
    let total_entries_16 = u16_at(tail, at + 10).ok_or_else(bad)?;
    let size_32 = u32_at(tail, at + 12).ok_or_else(bad)?;
    let offset_32 = u32_at(tail, at + 16).ok_or_else(bad)?;
    if disk != 0 && disk != u16::MAX || cd_disk != 0 && cd_disk != u16::MAX {
        return err("split .fig archives are not supported");
    }
    let mut total_entries = u64::from(total_entries_16);
    let mut size = u64::from(size_32);
    let mut offset = u64::from(offset_32);
    let needs_zip64 = disk == u16::MAX
        || cd_disk == u16::MAX
        || disk_entries == u16::MAX
        || total_entries_16 == u16::MAX
        || size_32 == u32::MAX
        || offset_32 == u32::MAX;
    let has_zip64_locator = at >= 20 && u32_at(tail, at - 20) == Some(ZIP64_LOCATOR);
    let mut used_zip64 = false;
    if has_zip64_locator {
        let loc = at - 20;
        let rec = u64_at(tail, loc + 8).ok_or_else(bad)?;
        let rel = rec
            .checked_sub(tail_start)
            .and_then(|r| usize::try_from(r).ok())
            .filter(|&r| r.checked_add(56).is_some_and(|end| end <= loc));
        match rel {
            Some(rel) if u32_at(tail, rel) == Some(ZIP64_EOCD) => {
                let z64_disk = u32_at(tail, rel + 16).ok_or_else(bad)?;
                let z64_cd_disk = u32_at(tail, rel + 20).ok_or_else(bad)?;
                if z64_disk != 0 || z64_cd_disk != 0 {
                    return err("split .fig archives are not supported");
                }
                let z64_disk_entries = u64_at(tail, rel + 24).ok_or_else(bad)?;
                let z64_total_entries = u64_at(tail, rel + 32).ok_or_else(bad)?;
                if z64_disk_entries != z64_total_entries {
                    return err("split .fig archives are not supported");
                }
                let z64_size = u64_at(tail, rel + 40).ok_or_else(bad)?;
                let z64_offset = u64_at(tail, rel + 48).ok_or_else(bad)?;
                if (total_entries_16 != u16::MAX
                    && u64::from(total_entries_16) != z64_total_entries)
                    || (disk_entries != u16::MAX && u64::from(disk_entries) != z64_disk_entries)
                    || (size_32 != u32::MAX && u64::from(size_32) != z64_size)
                    || (offset_32 != u32::MAX && u64::from(offset_32) != z64_offset)
                {
                    return err("bad central directory: EOCD disagrees with ZIP64 record");
                }
                total_entries = z64_total_entries;
                size = z64_size;
                offset = z64_offset;
                used_zip64 = true;
            }
            _ if needs_zip64 => {
                return err("zip64 record outside the end of the file");
            }
            _ => {}
        }
    }
    if !used_zip64 {
        if disk == u16::MAX || cd_disk == u16::MAX || disk_entries != total_entries_16 {
            return err("split .fig archives are not supported");
        }
        if size_32 == u32::MAX || offset_32 == u32::MAX {
            return err("zip64 record outside the end of the file");
        }
    }
    if offset.checked_add(size).is_none_or(|end| end > file_len) {
        return err("central directory outside the file");
    }
    Ok(CentralDirInfo {
        offset,
        size,
        total_entries,
    })
}

/// Finds the central directory from the last bytes of the file (`tail`, at most [`TAIL_LEN`]
/// of them, ending at `file_len`). Returns its offset and length.
pub fn central_directory(tail: &[u8], file_len: u64) -> Result<(u64, u64), FigError> {
    let info = central_directory_info(tail, file_len)?;
    Ok((info.offset, info.size))
}

/// Lists the entries of a central directory (the bytes [`central_directory`] located).
pub fn entries(cd: &[u8]) -> Result<Vec<Entry>, FigError> {
    let bad = |what: &str| FigError::malformed(format!("bad central directory: {what}"));
    let mut out = Vec::new();
    let mut at = 0;
    while at < cd.len() {
        let Some(name_at) = at.checked_add(46).filter(|&end| end <= cd.len()) else {
            return Err(bad("truncated record"));
        };
        if u32_at(cd, at) != Some(CENTRAL) {
            return Err(bad("unexpected signature"));
        }
        let flags = u16_at(cd, at + 8).ok_or_else(|| bad("flags"))?;
        let method = u16_at(cd, at + 10).ok_or_else(|| bad("method"))?;
        let crc32 = u32_at(cd, at + 16).ok_or_else(|| bad("crc32"))?;
        let mut compressed_size = u64::from(u32_at(cd, at + 20).ok_or_else(|| bad("size"))?);
        let mut size = u64::from(u32_at(cd, at + 24).ok_or_else(|| bad("size"))?);
        let name_len = usize::from(u16_at(cd, at + 28).ok_or_else(|| bad("name"))?);
        let extra_len = usize::from(u16_at(cd, at + 30).ok_or_else(|| bad("extra"))?);
        let comment_len = usize::from(u16_at(cd, at + 32).ok_or_else(|| bad("comment"))?);
        let mut header_offset = u64::from(u32_at(cd, at + 42).ok_or_else(|| bad("offset"))?);
        let name_end = name_at
            .checked_add(name_len)
            .ok_or_else(|| bad("truncated name"))?;
        let extra_end = name_end
            .checked_add(extra_len)
            .ok_or_else(|| bad("truncated extra field"))?;
        let next_at = extra_end
            .checked_add(comment_len)
            .ok_or_else(|| bad("truncated comment"))?;
        let name = cd
            .get(name_at..name_end)
            .ok_or_else(|| bad("truncated name"))?;
        let extra = cd
            .get(name_end..extra_end)
            .ok_or_else(|| bad("truncated extra field"))?;
        if next_at > cd.len() {
            return Err(bad("truncated comment"));
        }
        if flags & 1 != 0 {
            return err("encrypted .fig archives are not supported");
        }
        // zip64 extra field: 64-bit values for the fields set to 0xFFFFFFFF, in this order.
        let mut e: usize = 0;
        while let Some(field_start) = e.checked_add(4).filter(|&end| end <= extra.len()) {
            let id = u16_at(extra, e).unwrap_or(0);
            let len = usize::from(u16_at(extra, e + 2).unwrap_or(0));
            let field_end = field_start
                .checked_add(len)
                .ok_or_else(|| bad("truncated extra field"))?;
            let field = extra
                .get(field_start..field_end)
                .ok_or_else(|| bad("truncated extra field"))?;
            if id == 1 {
                let mut f = 0;
                for v in [&mut size, &mut compressed_size, &mut header_offset] {
                    if *v == u64::from(u32::MAX) {
                        *v = u64_at(field, f).ok_or_else(|| bad("short zip64 field"))?;
                        f += 8;
                    }
                }
            }
            e = field_end;
        }
        out.push(Entry {
            // Figma writes ASCII names; anything else is decoded leniently.
            name: String::from_utf8_lossy(name).into_owned(),
            method,
            crc32,
            compressed_size,
            size,
            header_offset,
        });
        at = next_at;
    }
    Ok(out)
}

fn decompress_step(
    decompress: &mut flate2::Decompress,
    input: &[u8],
    scratch: &mut [u8],
    flush: flate2::FlushDecompress,
) -> io::Result<(flate2::Status, usize, usize)> {
    let before_in = decompress.total_in();
    let before_out = decompress.total_out();
    let status = decompress
        .decompress(input, scratch, flush)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let consumed = decompress
        .total_in()
        .checked_sub(before_in)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n <= input.len())
        .ok_or_else(|| io::Error::other("deflate input counter out of bounds"))?;
    let produced = decompress
        .total_out()
        .checked_sub(before_out)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n <= scratch.len())
        .ok_or_else(|| io::Error::other("deflate output counter out of bounds"))?;
    Ok((status, consumed, produced))
}

/// Strict raw-deflate decoder shared by [`Entry::decode`] and
/// [`crate::lazy_save::EntryVerifier`].
///
/// Requires `flate2::Status::StreamEnd` before completion, rejects any trailing bytes after the
/// deflate end-of-stream marker (same chunk or later chunks), and verifies that the deflate
/// stream consumed every declared compressed byte.
pub(crate) struct StrictDeflate {
    decompress: flate2::Decompress,
    scratch: Box<[u8]>,
    stream_end: bool,
    failed: bool,
}

impl StrictDeflate {
    pub(crate) fn new() -> Self {
        Self {
            decompress: flate2::Decompress::new(false),
            scratch: vec![0u8; DEFLATE_SCRATCH_BYTES].into_boxed_slice(),
            stream_end: false,
            failed: false,
        }
    }

    pub(crate) fn update(
        &mut self,
        buf: &[u8],
        mut on_output: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        let res = self.update_inner(buf, &mut on_output);
        if res.is_err() {
            self.failed = true;
        }
        res
    }

    fn update_inner(
        &mut self,
        buf: &[u8],
        on_output: &mut impl FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        if buf.is_empty() {
            return Ok(());
        }
        if self.failed {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "deflate stream already failed",
            ));
        }
        if self.stream_end {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "trailing bytes after deflate stream end",
            ));
        }
        let mut off = 0;
        while off < buf.len() {
            let (status, consumed, produced) = decompress_step(
                &mut self.decompress,
                &buf[off..],
                &mut self.scratch,
                flate2::FlushDecompress::None,
            )?;
            if produced > 0 {
                on_output(&self.scratch[..produced])?;
            }
            off += consumed;
            match status {
                flate2::Status::StreamEnd => {
                    self.stream_end = true;
                    if off < buf.len() {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "trailing bytes after deflate stream end",
                        ));
                    }
                    break;
                }
                flate2::Status::Ok | flate2::Status::BufError => {
                    if consumed == 0 && produced == 0 {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "deflate decoder made no progress before end of stream",
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    pub(crate) fn finish(
        mut self,
        expected_compressed: u64,
        mut on_output: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        if self.failed {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "deflate stream failed during decoding",
            ));
        }
        while !self.stream_end {
            let (status, _, produced) = decompress_step(
                &mut self.decompress,
                &[],
                &mut self.scratch,
                flate2::FlushDecompress::Finish,
            )?;
            if produced > 0 {
                on_output(&self.scratch[..produced])?;
            }
            match status {
                flate2::Status::StreamEnd => {
                    self.stream_end = true;
                }
                flate2::Status::Ok | flate2::Status::BufError if produced > 0 => {}
                flate2::Status::Ok | flate2::Status::BufError => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "incomplete deflate stream",
                    ));
                }
            }
        }
        let consumed = self.decompress.total_in();
        if consumed != expected_compressed {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "deflate stream consumed {consumed} of {expected_compressed} compressed bytes"
                ),
            ));
        }
        Ok(())
    }
}

impl Entry {
    /// Where the entry's data starts, given its local header (at least the first
    /// [`LOCAL_HEADER_LEN`] bytes at `header_offset`).
    pub fn data_start(&self, local_header: &[u8]) -> Result<u64, FigError> {
        if u32_at(local_header, 0) != Some(LOCAL) {
            return err(format!("bad local header for {}", self.name));
        }
        let name = u64::from(u16_at(local_header, 26).unwrap_or(0));
        let extra = u64::from(u16_at(local_header, 28).unwrap_or(0));
        self.header_offset
            .checked_add(LOCAL_HEADER_LEN + name + extra)
            .ok_or_else(|| {
                FigError::malformed(format!("bad local header offset for {}", self.name))
            })
    }

    /// Verifies that decoded `bytes` match this entry's declared uncompressed size and CRC32.
    pub fn verify_decoded(&self, bytes: &[u8]) -> Result<(), FigError> {
        if bytes.len() as u64 != self.size {
            return err(format!(
                "corrupt archive entry {}: decoded {} of {} bytes",
                self.name,
                bytes.len(),
                self.size
            ));
        }
        let mut crc = flate2::Crc::new();
        crc.update(bytes);
        if crc.sum() != self.crc32 {
            return err(format!("corrupt archive entry {}: CRC mismatch", self.name));
        }
        Ok(())
    }

    /// Decompresses the entry's data (`compressed_size` bytes from [`Entry::data_start`]),
    /// verifying compressed size, strict RFC 1951 deflate framing, uncompressed size, and CRC32
    /// against the central directory.
    ///
    /// Unlike eager [`crate::Document::open`] (`zip::ZipArchive`), lazy decoding requires deflated
    /// streams to terminate at `Status::StreamEnd` with no trailing bytes within the declared
    /// `compressed_size` (paired with [`read_entries`]'s EOCD-to-central-directory entry-count
    /// parity check) to guarantee round-trip parity with lazy saving
    /// ([`crate::Document::write_lazy_archive`] and [`crate::lazy_save::EntryVerifier`]).
    pub fn decode(&self, data: Vec<u8>) -> Result<Vec<u8>, FigError> {
        if data.len() as u64 != self.compressed_size {
            return err(format!(
                "corrupt archive entry {}: read {} of {} compressed bytes",
                self.name,
                data.len(),
                self.compressed_size
            ));
        }
        let Ok(limit) = usize::try_from(self.size) else {
            return Err(FigError::limit(format!(
                "{} inflates past the {}-byte limit",
                self.name,
                crate::doc::MAX_CHUNK_BYTES
            )));
        };
        if limit > crate::doc::MAX_CHUNK_BYTES {
            return Err(FigError::limit(format!(
                "{} inflates past the {}-byte limit",
                self.name,
                crate::doc::MAX_CHUNK_BYTES
            )));
        }
        let out = match self.method {
            0 => data,
            8 => {
                // Cap initial allocation so a hostile declared `size` cannot force a huge alloc.
                let init_cap = data.len().saturating_mul(2).min(limit).min(64 * 1024);
                let mut out = Vec::with_capacity(init_cap);
                let mut deflate = StrictDeflate::new();
                let mut append = |chunk: &[u8]| -> io::Result<()> {
                    let next = out
                        .len()
                        .checked_add(chunk.len())
                        .ok_or_else(|| io::Error::other("archive entry size overflow"))?;
                    if next > limit {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "inflates past its declared size",
                        ));
                    }
                    out.extend_from_slice(chunk);
                    Ok(())
                };
                let map_err = |e: io::Error| {
                    FigError::malformed(format!(
                        "corrupt deflated archive entry {}: {e}",
                        self.name
                    ))
                };
                deflate.update(&data, &mut append).map_err(map_err)?;
                deflate
                    .finish(self.compressed_size, &mut append)
                    .map_err(map_err)?;
                out
            }
            m => return err(format!("{} uses unsupported compression {m}", self.name)),
        };
        self.verify_decoded(&out)?;
        Ok(out)
    }
}

/// Checks a byte range before reading it: at most `max` bytes, and `at + len` does not
/// overflow. Returns `(at, end)`. Every range reader (desktop and browser) goes through this.
pub fn checked_range(at: u64, len: u64, max: usize) -> Result<(u64, u64), FigError> {
    if !usize::try_from(len).is_ok_and(|l| l <= max) {
        return Err(FigError::limit("archive entry too large"));
    }
    let end = at
        .checked_add(len)
        .ok_or_else(|| FigError::malformed("archive range out of bounds"))?;
    Ok((at, end))
}

fn read_range(r: &mut (impl Read + Seek), at: u64, len: u64) -> Result<Vec<u8>, FigError> {
    let io = |e: std::io::Error| FigError::io("cannot read the file", e);
    let (at, end) = checked_range(at, len, crate::doc::MAX_CHUNK_BYTES)?;
    r.seek(SeekFrom::Start(at)).map_err(io)?;
    let mut buf = vec![0; (end - at) as usize];
    r.read_exact(&mut buf).map_err(io)?;
    Ok(buf)
}

/// Reads the central directory and container fingerprint of a seekable archive of `len` bytes.
pub(crate) fn read_entries_with_fingerprint(
    r: &mut (impl Read + Seek),
    len: u64,
) -> Result<(Vec<Entry>, ContainerFingerprint), FigError> {
    let tail_len = TAIL_LEN.min(len);
    let tail = read_range(r, len - tail_len, tail_len)?;
    let info = central_directory_info(&tail, len)?;
    let cd = read_range(r, info.offset, info.size)?;
    let fp = ContainerFingerprint::from_parts(len, &tail, info.offset, &cd);
    let parsed = entries(&cd)?;
    if parsed.len() as u64 != info.total_entries {
        return err(format!(
            "bad central directory: EOCD declares {} entries, central directory has {}",
            info.total_entries,
            parsed.len()
        ));
    }
    Ok((parsed, fp))
}

/// Reads the central directory of a seekable archive of `len` bytes.
pub fn read_entries(r: &mut (impl Read + Seek), len: u64) -> Result<Vec<Entry>, FigError> {
    Ok(read_entries_with_fingerprint(r, len)?.0)
}

/// Reads one entry of a seekable archive as stored (still compressed).
pub fn read_raw(r: &mut (impl Read + Seek), entry: &Entry) -> Result<Vec<u8>, FigError> {
    let header = read_range(r, entry.header_offset, LOCAL_HEADER_LEN)?;
    let start = entry.data_start(&header)?;
    read_range(r, start, entry.compressed_size)
}

/// Reads and decompresses one entry of a seekable archive.
pub fn read_entry(r: &mut (impl Read + Seek), entry: &Entry) -> Result<Vec<u8>, FigError> {
    entry.decode(read_raw(r, entry)?)
}

/// Decompresses entries read raw ([`read_raw`]), by name; names not in `entries` are
/// dropped. The browser reads raw bytes on its main thread and inflates them on a worker.
pub fn decode_raw(
    entries: &[Entry],
    raw: HashMap<String, Vec<u8>>,
) -> Result<HashMap<String, Vec<u8>>, FigError> {
    let mut out = HashMap::new();
    for (name, bytes) in raw {
        if let Some(entry) = entries.iter().find(|e| e.name == name) {
            out.insert(name, entry.decode(bytes)?);
        }
    }
    Ok(out)
}
