//! Streaming and zero-copy lazy `.fig` archive rewriting.
//!
//! Large `.fig` ZIP archives opened via [`Document::open_lazy`] / [`Document::from_lazy`] keep
//! untouched images unread in the source file. Rewriting them reuses `zip::ZipArchive` and
//! `zip::ZipWriter::raw_copy_file` so untouched entries are neither decompressed nor buffered
//! in full:
//! - Desktop streams directly from the source `File` to the destination temp `File`
//!   ([`Document::write_lazy_archive`]).
//! - Browser reads only the tail, central directory, and 30-byte local headers asynchronously
//!   via `File.slice()`, builds a list of [`ArchivePart`]s via [`LazyArchiveMeta::plan`], and
//!   emits untouched entries as zero-copy `File.slice()` `Blob` parts.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::rc::Rc;

use zip::read::{ArchiveOffset, Config};

use crate::archive::LOCAL_HEADER_LEN;
use crate::doc::{Document, FigError};

/// One piece of a rebuilt `.fig` archive produced without reading or decompressing untouched
/// source entries into memory.
///
/// Write every [`ArchivePart::Bytes`] verbatim and copy or slice every
/// [`ArchivePart::SourceRange`] directly from the original `.fig` archive to produce a
/// complete `.fig` file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArchivePart {
    /// Newly generated archive bytes (local headers, `canvas.fig`, `thumbnail.png`, newly
    /// imported images, central directory, and end-of-central-directory records).
    Bytes(Vec<u8>),
    /// Byte range `[offset .. offset + len)` of the original `.fig` file, copied verbatim,
    /// together with the central-directory entry metadata needed to verify it via
    /// [`EntryVerifier`].
    SourceRange {
        offset: u64,
        len: u64,
        entry: crate::archive::Entry,
    },
}

/// Central-directory metadata of a source `.fig` ZIP archive, parsed without reading any
/// entry payloads.
#[derive(Clone)]
pub struct LazyArchiveMeta {
    file_len: u64,
    tail: Vec<u8>,
    cd_offset: u64,
    cd: Vec<u8>,
}

/// Counts and offsets only; never prints entry names or hashes.
impl fmt::Debug for LazyArchiveMeta {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LazyArchiveMeta")
            .field("file_len", &self.file_len)
            .field("tail_len", &self.tail.len())
            .field("cd_offset", &self.cd_offset)
            .field("cd_len", &self.cd.len())
            .finish()
    }
}

fn zip_err(e: zip::result::ZipError) -> FigError {
    FigError::archive("cannot write archive", e)
}

fn zip_read_err(e: zip::result::ZipError) -> FigError {
    FigError::archive("cannot read source archive", e)
}

fn io_err(e: io::Error) -> FigError {
    FigError::io("cannot write archive", e)
}

fn io_read_err(e: io::Error) -> FigError {
    FigError::io("cannot read source archive", e)
}

fn stored_opts(len: usize) -> zip::write::SimpleFileOptions {
    zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .large_file(len > u32::MAX as usize / 2)
}

/// Whether an entry from the original archive should be raw-copied into the saved copy.
///
/// `canvas.fig` and `thumbnail.png` are rewritten from `doc`, `"images/"` is emitted once
/// explicitly, and any `images/<hash>` overridden in `doc.images` is replaced by `doc.images`.
/// Every other entry (`meta.json`, untouched images including 0-byte ones, custom files and
/// directories) is preserved verbatim.
fn should_copy_source_entry(doc: &Document, name: &str) -> bool {
    if name == "canvas.fig" || name == "thumbnail.png" || name == "images/" {
        return false;
    }
    if let Some(hash) = name.strip_prefix("images/")
        && !hash.is_empty()
        && doc.images.contains_key(&hash.to_ascii_lowercase())
    {
        return false;
    }
    true
}

fn check_chunk_limit(name: &str, size: u64) -> Result<(), FigError> {
    if !usize::try_from(size).is_ok_and(|s| s <= crate::doc::MAX_CHUNK_BYTES) {
        return Err(FigError::limit(format!(
            "{name} inflates past the {}-byte limit",
            crate::doc::MAX_CHUNK_BYTES
        )));
    }
    Ok(())
}

fn record_entry_name(seen: &mut HashSet<String>, name: String) -> Result<(), FigError> {
    if !seen.insert(name) {
        return Err(FigError::malformed(
            "archive contains duplicate entry names",
        ));
    }
    Ok(())
}

fn write_canvas_thumb_and_images_dir<W: Write + Seek>(
    doc: &Document,
    dst: &mut zip::ZipWriter<W>,
    seen: &mut HashSet<String>,
) -> Result<(), FigError> {
    let canvas = doc.encode_canvas()?;
    check_chunk_limit("canvas.fig", canvas.len() as u64)?;
    record_entry_name(seen, "canvas.fig".into())?;
    dst.start_file("canvas.fig", stored_opts(canvas.len()))
        .map_err(zip_err)?;
    dst.write_all(&canvas).map_err(io_err)?;
    if let Some(thumb) = &doc.thumbnail {
        check_chunk_limit("thumbnail.png", thumb.len() as u64)?;
        record_entry_name(seen, "thumbnail.png".into())?;
        dst.start_file("thumbnail.png", stored_opts(thumb.len()))
            .map_err(zip_err)?;
        dst.write_all(thumb).map_err(io_err)?;
    }
    record_entry_name(seen, "images/".into())?;
    dst.add_directory("images/", stored_opts(0))
        .map_err(zip_err)?;
    Ok(())
}

fn write_new_images<W: Write + Seek>(
    doc: &Document,
    dst: &mut zip::ZipWriter<W>,
    seen: &mut HashSet<String>,
) -> Result<(), FigError> {
    let mut new_hashes: Vec<&String> = doc.images.keys().collect();
    new_hashes.sort();
    for hash in new_hashes {
        let data = &doc.images[hash];
        let name = format!("images/{hash}");
        check_chunk_limit(&name, data.len() as u64)?;
        record_entry_name(seen, name.clone())?;
        dst.start_file(name, stored_opts(data.len()))
            .map_err(zip_err)?;
        dst.write_all(data).map_err(io_err)?;
    }
    Ok(())
}

/// Bounded CRC32 sink verifying that an entry does not inflate beyond its limit, while
/// capturing the first 4 decoded bytes for header validation in constant memory.
struct BoundedCrcWriter {
    crc: flate2::Crc,
    written: u64,
    limit: u64,
    head: [u8; 4],
    head_len: usize,
}

impl BoundedCrcWriter {
    fn new(limit: u64) -> Self {
        Self {
            crc: flate2::Crc::new(),
            written: 0,
            limit,
            head: [0u8; 4],
            head_len: 0,
        }
    }
}

impl Write for BoundedCrcWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let next = self
            .written
            .checked_add(buf.len() as u64)
            .ok_or_else(|| io::Error::other("archive entry size overflow"))?;
        if next > self.limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "archive entry inflates past its declared size",
            ));
        }
        if self.head_len < self.head.len() {
            let take = (self.head.len() - self.head_len).min(buf.len());
            self.head[self.head_len..self.head_len + take].copy_from_slice(&buf[..take]);
            self.head_len += take;
        }
        self.crc.update(buf);
        self.written = next;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Summary returned by [`EntryVerifier::finish_summary`] for staged-archive checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct VerifiedEntry {
    pub size: u64,
    pub head: [u8; 4],
    pub head_len: usize,
}

enum EntryCodecCheck {
    Stored(BoundedCrcWriter),
    Deflated {
        deflate: crate::archive::StrictDeflate,
        crc: BoundedCrcWriter,
    },
}

/// Bounded streaming verifier for a single raw ZIP entry payload.
///
/// Checks exact compressed range consumption, uncompressed size limit, deflate stream integrity
/// (when deflated), and uncompressed CRC32 in constant memory.
pub struct EntryVerifier {
    name: String,
    codec: EntryCodecCheck,
    expected_crc: u32,
    expected_size: u64,
    expected_compressed: u64,
    compressed_read: u64,
    failed: bool,
}

/// Counts and expected checksums only; never prints entry names or hashes.
impl fmt::Debug for EntryVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EntryVerifier")
            .field("expected_crc", &self.expected_crc)
            .field("expected_size", &self.expected_size)
            .field("expected_compressed", &self.expected_compressed)
            .field("compressed_read", &self.compressed_read)
            .finish()
    }
}

impl EntryVerifier {
    /// Creates a streaming verifier from a parsed archive [`crate::archive::Entry`].
    pub fn from_entry(entry: &crate::archive::Entry) -> Result<Self, FigError> {
        let method = match entry.method {
            0 => zip::CompressionMethod::Stored,
            8 => zip::CompressionMethod::Deflated,
            m => {
                return Err(FigError::malformed(format!(
                    "{} uses unsupported compression {m}",
                    entry.name
                )));
            }
        };
        Self::new(
            entry.name.clone(),
            method,
            entry.crc32,
            entry.size,
            entry.compressed_size,
        )
    }

    pub(crate) fn new(
        name: String,
        method: zip::CompressionMethod,
        expected_crc: u32,
        expected_size: u64,
        expected_compressed: u64,
    ) -> Result<Self, FigError> {
        check_chunk_limit(&name, expected_size)?;
        if method == zip::CompressionMethod::Stored && expected_size != expected_compressed {
            return Err(FigError::malformed(format!(
                "corrupt archive entry {name}: stored size {expected_size} differs from compressed size {expected_compressed}"
            )));
        }
        let codec = match method {
            zip::CompressionMethod::Stored => {
                EntryCodecCheck::Stored(BoundedCrcWriter::new(expected_size))
            }
            zip::CompressionMethod::Deflated => EntryCodecCheck::Deflated {
                deflate: crate::archive::StrictDeflate::new(),
                crc: BoundedCrcWriter::new(expected_size),
            },
            m => {
                return Err(FigError::malformed(format!(
                    "{name} uses unsupported compression {m:?}"
                )));
            }
        };
        Ok(Self {
            name,
            codec,
            expected_crc,
            expected_size,
            expected_compressed,
            compressed_read: 0,
            failed: false,
        })
    }

    /// Feeds the next raw (still compressed) payload chunk into the verifier.
    pub fn update(&mut self, buf: &[u8]) -> Result<(), FigError> {
        self.update_io(buf)
            .map_err(|e| FigError::malformed(format!("corrupt archive entry {}: {e}", self.name)))
    }

    pub(crate) fn update_io(&mut self, buf: &[u8]) -> io::Result<()> {
        let res = self.update_io_inner(buf);
        if res.is_err() {
            self.failed = true;
        }
        res
    }

    fn update_io_inner(&mut self, buf: &[u8]) -> io::Result<()> {
        if self.failed {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "archive entry verification already failed",
            ));
        }
        self.compressed_read = self
            .compressed_read
            .checked_add(buf.len() as u64)
            .ok_or_else(|| io::Error::other("archive compressed size overflow"))?;
        if self.compressed_read > self.expected_compressed {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "archive entry read exceeded declared compressed size",
            ));
        }
        match &mut self.codec {
            EntryCodecCheck::Stored(crc) => crc.write_all(buf),
            EntryCodecCheck::Deflated { deflate, crc } => {
                deflate.update(buf, |chunk| crc.write_all(chunk))
            }
        }
    }

    /// Finalizes decoding and checks compressed length, uncompressed length, and CRC32.
    pub fn finish(self) -> Result<(), FigError> {
        self.finish_summary().map(|_| ())
    }

    pub(crate) fn finish_summary(self) -> Result<VerifiedEntry, FigError> {
        if self.failed {
            return Err(FigError::malformed(format!(
                "corrupt archive entry {}: verification failed during streaming",
                self.name
            )));
        }
        if self.compressed_read != self.expected_compressed {
            return Err(FigError::malformed(format!(
                "corrupt archive entry {}: read {} of {} compressed bytes",
                self.name, self.compressed_read, self.expected_compressed
            )));
        }
        let writer = match self.codec {
            EntryCodecCheck::Stored(w) => w,
            EntryCodecCheck::Deflated { deflate, mut crc } => {
                deflate
                    .finish(self.expected_compressed, |chunk| crc.write_all(chunk))
                    .map_err(|e| {
                        FigError::malformed(format!(
                            "corrupt deflated archive entry {}: {e}",
                            self.name
                        ))
                    })?;
                crc
            }
        };
        if writer.written != self.expected_size {
            return Err(FigError::malformed(format!(
                "corrupt archive entry {}: decoded {} of {} bytes",
                self.name, writer.written, self.expected_size
            )));
        }
        if writer.crc.sum() != self.expected_crc {
            return Err(FigError::malformed(format!(
                "corrupt archive entry {}: CRC mismatch",
                self.name
            )));
        }
        Ok(VerifiedEntry {
            size: writer.written,
            head: writer.head,
            head_len: writer.head_len,
        })
    }
}

/// Wraps the lazy source reader and verifies the exact raw payload bytes streamed during each
/// `raw_copy_file` pass in constant memory without a second read of the payload.
struct PayloadVerifyReader<R> {
    inner: R,
    active: Rc<RefCell<Option<EntryVerifier>>>,
}

impl<R> PayloadVerifyReader<R> {
    fn new(inner: R, active: Rc<RefCell<Option<EntryVerifier>>>) -> Self {
        Self { inner, active }
    }

    fn into_inner(self) -> R {
        self.inner
    }
}

impl<R: Read> Read for PayloadVerifyReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n > 0
            && let Some(check) = self.active.borrow_mut().as_mut()
        {
            check.update_io(&buf[..n])?;
        }
        Ok(n)
    }
}

impl<R: Seek> Seek for PayloadVerifyReader<R> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        if self.active.borrow().is_some() {
            return Err(io::Error::other(
                "unexpected seek while verifying raw archive entry payload",
            ));
        }
        self.inner.seek(pos)
    }
}

impl Document {
    /// Verifies that `src` still matches the archive identity captured when `self` was lazily
    /// opened, reading only tail/central-directory metadata (never entry payloads).
    pub(crate) fn verify_lazy_source<R: Read + Seek>(
        &self,
        src: &mut R,
    ) -> Result<usize, FigError> {
        if !self.source.lazy {
            return Err(FigError::malformed(
                "write_lazy_archive requires a document opened lazily",
            ));
        }
        let Some(expected) = self.source.lazy_identity else {
            return Err(FigError::malformed(
                "lazy document has no source archive identity",
            ));
        };
        let len = src.seek(SeekFrom::End(0)).map_err(io_read_err)?;
        let (entries, fp) = crate::archive::read_entries_with_fingerprint(src, len)?;
        if entries.len() != expected.entry_count
            || crate::archive::entries_sha1(&entries) != expected.entries_sha1
        {
            return Err(FigError::malformed(
                "source .fig archive entries do not match the opened document",
            ));
        }
        if let Some(expected_fp) = expected.container
            && fp != expected_fp
        {
            return Err(FigError::malformed(
                "source .fig archive changed since it was opened",
            ));
        }
        src.seek(SeekFrom::Start(0)).map_err(io_read_err)?;
        Ok(expected.entry_count)
    }

    /// Writes a `.fig` archive to `dst`, replacing `canvas.fig` (and `thumbnail.png` when
    /// present), raw-copying untouched entries from `src` without decompressing or buffering
    /// them in full, and writing newly added or overridden `self.images`.
    ///
    /// Verifies `src` against the opened document's archive identity both before and after
    /// streaming so path replacement or in-place modification around streaming cannot mix an old
    /// canvas with a changed archive.
    pub fn write_lazy_archive<R: Read + Seek, W: Write + Seek>(
        &self,
        mut src: R,
        dst: W,
    ) -> Result<W, FigError> {
        let expected_count = self.verify_lazy_source(&mut src)?;
        let active_check: Rc<RefCell<Option<EntryVerifier>>> = Rc::new(RefCell::new(None));
        let reader = PayloadVerifyReader::new(src, Rc::clone(&active_check));
        let mut src_zip = zip::ZipArchive::new(reader).map_err(zip_read_err)?;
        if src_zip.offset() != 0 || src_zip.len() != expected_count {
            return Err(FigError::malformed(
                "source .fig archive layout does not match the opened document",
            ));
        }
        if src_zip.has_duplicate_names() {
            return Err(FigError::malformed(
                "source .fig archive contains duplicate entry names",
            ));
        }
        let mut dst_zip = zip::ZipWriter::new(dst);
        let mut seen_names = HashSet::new();
        write_canvas_thumb_and_images_dir(self, &mut dst_zip, &mut seen_names)?;

        for i in 0..src_zip.len() {
            let entry_name = {
                let meta = src_zip.by_index_data(i).map_err(zip_read_err)?;
                if meta.encrypted() {
                    return Err(FigError::malformed(
                        "encrypted .fig archives are not supported",
                    ));
                }
                let name = meta.name().map_err(zip_read_err)?;
                if !should_copy_source_entry(self, &name) {
                    continue;
                }
                name.into_owned()
            };
            record_entry_name(&mut seen_names, entry_name.clone())?;
            let entry = src_zip.by_index_raw(i).map_err(zip_read_err)?;
            let check = EntryVerifier::new(
                entry_name,
                entry.compression(),
                entry.crc32(),
                entry.size(),
                entry.compressed_size(),
            )?;
            *active_check.borrow_mut() = Some(check);
            let copy_res = dst_zip.raw_copy_file(entry).map_err(zip_err);
            let finished = active_check.borrow_mut().take();
            copy_res?;
            if let Some(check) = finished {
                check.finish()?;
            }
        }

        write_new_images(self, &mut dst_zip, &mut seen_names)?;
        let dst = dst_zip.finish().map_err(zip_err)?;
        let mut src = src_zip.into_inner().into_inner();
        self.verify_lazy_source(&mut src)?;
        Ok(dst)
    }
}

impl LazyArchiveMeta {
    pub(crate) fn fingerprint(&self) -> crate::archive::ContainerFingerprint {
        crate::archive::ContainerFingerprint::from_parts(
            self.file_len,
            &self.tail,
            self.cd_offset,
            &self.cd,
        )
    }

    /// Returns whether `self` and `other` describe the exact same container file length,
    /// central directory, and archive tail.
    pub fn same_container(&self, other: &Self) -> bool {
        self.fingerprint() == other.fingerprint()
    }

    /// Parses the central-directory entries stored in `self`.
    pub fn entries(&self) -> Result<Vec<crate::archive::Entry>, FigError> {
        crate::archive::entries(&self.cd)
    }

    pub(crate) fn verify_entries(&self, entries: &[crate::archive::Entry]) -> Result<(), FigError> {
        let parsed = crate::archive::entries(&self.cd)?;
        if parsed.len() != entries.len()
            || crate::archive::entries_sha1(&parsed) != crate::archive::entries_sha1(entries)
        {
            return Err(FigError::malformed(
                "source .fig archive entries do not match container metadata",
            ));
        }
        Ok(())
    }

    fn verify_doc(&self, doc: &Document) -> Result<usize, FigError> {
        if !doc.source.lazy {
            return Err(FigError::malformed(
                "lazy archive plan requires a document opened lazily",
            ));
        }
        let Some(expected) = doc.source.lazy_identity else {
            return Err(FigError::malformed(
                "lazy document has no source archive identity",
            ));
        };
        let entries = crate::archive::entries(&self.cd)?;
        if entries.len() != expected.entry_count
            || crate::archive::entries_sha1(&entries) != expected.entries_sha1
        {
            return Err(FigError::malformed(
                "source .fig archive entries do not match the opened document",
            ));
        }
        if let Some(expected_fp) = expected.container
            && self.fingerprint() != expected_fp
        {
            return Err(FigError::malformed(
                "source .fig archive changed since it was opened",
            ));
        }
        Ok(expected.entry_count)
    }

    /// Validates and stores the central-directory metadata of a source `.fig` archive from
    /// its `tail` (ending at `file_len`) and central directory `cd` (starting at `cd_offset`).
    pub fn from_directory(
        file_len: u64,
        tail: Vec<u8>,
        cd_offset: u64,
        cd: Vec<u8>,
    ) -> Result<Self, FigError> {
        let tail_start = file_len
            .checked_sub(tail.len() as u64)
            .ok_or_else(|| FigError::malformed("archive tail is longer than file"))?;
        let cd_end = cd_offset
            .checked_add(cd.len() as u64)
            .filter(|&end| end <= file_len)
            .ok_or_else(|| FigError::malformed("central directory outside the file"))?;
        let cd_info = crate::archive::central_directory_info(&tail, file_len)?;
        if cd_info.offset != cd_offset || cd_info.size != cd.len() as u64 {
            return Err(FigError::malformed(
                "central directory range does not match archive tail",
            ));
        }
        // When `tail` overlaps `cd` (small archives), both slices must agree byte-for-byte so
        // `MetadataOnlyReader` and `archive::entries(&self.cd)` see identical central-directory data.
        let overlap_start = tail_start.max(cd_offset);
        let overlap_end = file_len.min(cd_end);
        if overlap_start < overlap_end {
            let tail_rel = usize::try_from(overlap_start - tail_start)
                .map_err(|_| FigError::malformed("archive tail overlap out of range"))?;
            let cd_rel = usize::try_from(overlap_start - cd_offset)
                .map_err(|_| FigError::malformed("central directory overlap out of range"))?;
            let overlap_len = usize::try_from(overlap_end - overlap_start)
                .map_err(|_| FigError::malformed("central directory overlap out of range"))?;
            if tail.get(tail_rel..tail_rel + overlap_len) != cd.get(cd_rel..cd_rel + overlap_len) {
                return Err(FigError::malformed(
                    "central directory bytes disagree with archive tail",
                ));
            }
        }
        let parsed = crate::archive::entries(&cd)?;
        let meta = Self {
            file_len,
            tail,
            cd_offset,
            cd,
        };
        // Validate the central directory immediately so malformed archives (including EOCD
        // `total_entries` differing from central-directory record count) fail early.
        let archive = meta.open_archive(
            HashMap::new(),
            Rc::new(RefCell::new(PayloadBridge::default())),
        )?;
        if archive.offset() != 0
            || archive.len() != parsed.len()
            || archive.len() as u64 != cd_info.total_entries
        {
            return Err(FigError::malformed(
                "source .fig archive entry count does not match central directory",
            ));
        }
        Ok(meta)
    }

    /// Unique local-header byte offsets (each [`LOCAL_HEADER_LEN`] bytes) needed from the
    /// source file to plan a lazy save of `doc`.
    pub fn needed_local_headers(&self, doc: &Document) -> Result<Vec<u64>, FigError> {
        let expected_count = self.verify_doc(doc)?;
        let archive = self.open_archive(
            HashMap::new(),
            Rc::new(RefCell::new(PayloadBridge::default())),
        )?;
        if archive.offset() != 0 || archive.len() != expected_count {
            return Err(FigError::malformed(
                "source .fig archive layout does not match the opened document",
            ));
        }
        if archive.has_duplicate_names() {
            return Err(FigError::malformed(
                "source .fig archive contains duplicate entry names",
            ));
        }
        let mut seen = HashSet::new();
        let mut offsets = Vec::new();
        for i in 0..archive.len() {
            let meta = archive.by_index_data(i).map_err(zip_read_err)?;
            if meta.encrypted() {
                return Err(FigError::malformed(
                    "encrypted .fig archives are not supported",
                ));
            }
            let name = meta.name().map_err(zip_read_err)?;
            if !should_copy_source_entry(doc, &name) {
                continue;
            }
            let start = meta.header_start();
            if start
                .checked_add(LOCAL_HEADER_LEN)
                .is_none_or(|end| end > self.file_len)
            {
                return Err(FigError::malformed(
                    "archive entry local header lies outside the file",
                ));
            }
            if seen.insert(start) {
                offsets.push(start);
            }
        }
        Ok(offsets)
    }

    /// Rebuilds the archive structure for `doc` using `zip::ZipWriter`, emitting untouched
    /// entries as [`ArchivePart::SourceRange`] references without reading or decompressing
    /// their payloads.
    pub fn plan(
        &self,
        doc: &Document,
        local_headers: &[(u64, [u8; 30])],
    ) -> Result<Vec<ArchivePart>, FigError> {
        let expected_count = self.verify_doc(doc)?;
        let mut headers = HashMap::with_capacity(local_headers.len());
        for &(offset, bytes) in local_headers {
            headers.insert(offset, bytes);
        }
        let bridge = Rc::new(RefCell::new(PayloadBridge::default()));
        let mut src_zip = self.open_archive(headers, Rc::clone(&bridge))?;
        if src_zip.offset() != 0 || src_zip.len() != expected_count {
            return Err(FigError::malformed(
                "source .fig archive layout does not match the opened document",
            ));
        }
        if src_zip.has_duplicate_names() {
            return Err(FigError::malformed(
                "source .fig archive contains duplicate entry names",
            ));
        }
        bridge.borrow_mut().cd_parsed = true;
        let mut dst_zip = zip::ZipWriter::new(PartWriter::new(Rc::clone(&bridge)));
        let mut seen_names = HashSet::new();

        write_canvas_thumb_and_images_dir(doc, &mut dst_zip, &mut seen_names)?;

        for i in 0..src_zip.len() {
            let (entry_name, header_offset) = {
                let meta = src_zip.by_index_data(i).map_err(zip_read_err)?;
                if meta.encrypted() {
                    return Err(FigError::malformed(
                        "encrypted .fig archives are not supported",
                    ));
                }
                let name = meta.name().map_err(zip_read_err)?;
                if !should_copy_source_entry(doc, &name) {
                    continue;
                }
                (name.into_owned(), meta.header_start())
            };
            record_entry_name(&mut seen_names, entry_name.clone())?;
            let entry = src_zip.by_index_raw(i).map_err(zip_read_err)?;
            check_chunk_limit(&entry_name, entry.size())?;
            let method = match entry.compression() {
                zip::CompressionMethod::Stored => 0,
                zip::CompressionMethod::Deflated => 8,
                m => {
                    return Err(FigError::malformed(format!(
                        "{entry_name} uses unsupported compression {m:?}"
                    )));
                }
            };
            let data_start = entry.data_start().ok_or_else(|| {
                FigError::malformed("could not determine archive entry data offset")
            })?;
            let compressed_size = entry.compressed_size();
            if data_start
                .checked_add(compressed_size)
                .is_none_or(|end| end > self.file_len)
            {
                return Err(FigError::malformed(
                    "archive entry payload lies outside the source file",
                ));
            }
            let planned_entry = crate::archive::Entry {
                name: entry_name,
                method,
                crc32: entry.crc32(),
                compressed_size,
                size: entry.size(),
                header_offset,
            };
            if compressed_size == 0 {
                // Verify 0-byte compressed entries up front since they emit no SourceRange.
                EntryVerifier::from_entry(&planned_entry)?.finish()?;
            }
            bridge.borrow_mut().arm(data_start, planned_entry);
            let copied = dst_zip.raw_copy_file(entry).map_err(zip_err);
            let verified = bridge.borrow_mut().disarm_and_verify(compressed_size);
            copied?;
            verified?;
        }

        write_new_images(doc, &mut dst_zip, &mut seen_names)?;
        let writer = dst_zip.finish().map_err(zip_err)?;
        Ok(writer.into_parts())
    }

    fn open_archive(
        &self,
        local_headers: HashMap<u64, [u8; 30]>,
        bridge: Rc<RefCell<PayloadBridge>>,
    ) -> Result<zip::ZipArchive<MetadataOnlyReader<'_>>, FigError> {
        let reader = MetadataOnlyReader {
            file_len: self.file_len,
            tail_start: self.file_len - self.tail.len() as u64,
            tail: &self.tail,
            cd_offset: self.cd_offset,
            cd: &self.cd,
            local_headers,
            pos: 0,
            bridge,
        };
        let config = Config {
            archive_offset: ArchiveOffset::Known(0),
        };
        zip::ZipArchive::with_config(config, reader).map_err(zip_read_err)
    }
}

/// Coordinates [`MetadataOnlyReader`] and [`PartWriter`] during a single `raw_copy_file` call
/// so local headers go into [`ArchivePart::Bytes`] and raw payloads become a zero-copy
/// [`ArchivePart::SourceRange`].
#[derive(Default)]
struct PayloadBridge {
    /// Set once `ZipArchive` finishes parsing the central directory; afterwards only fetched
    /// `local_headers` and armed payload ranges are readable (never `tail`/`cd`).
    cd_parsed: bool,
    armed: Option<(u64, crate::archive::Entry)>,
    in_payload: bool,
    emitted: bool,
    skipped: u64,
}

impl PayloadBridge {
    fn arm(&mut self, data_start: u64, entry: crate::archive::Entry) {
        self.armed = Some((data_start, entry));
        self.in_payload = false;
        self.emitted = false;
        self.skipped = 0;
    }

    fn disarm_and_verify(&mut self, expected: u64) -> Result<(), FigError> {
        let skipped = self.skipped;
        self.armed = None;
        self.in_payload = false;
        self.emitted = false;
        self.skipped = 0;
        if skipped != expected {
            return Err(FigError::malformed(format!(
                "archive entry copy length mismatch: expected {expected} bytes, planned {skipped}"
            )));
        }
        Ok(())
    }
}

/// Seekable reader that serves only ZIP metadata (tail, central directory, and 30-byte local
/// headers) and synthetic zeroes for the currently armed raw-copy payload range, refusing any
/// read outside metadata so payload bytes are never needed or materialized.
struct MetadataOnlyReader<'a> {
    file_len: u64,
    tail_start: u64,
    tail: &'a [u8],
    cd_offset: u64,
    cd: &'a [u8],
    local_headers: HashMap<u64, [u8; 30]>,
    pos: u64,
    bridge: Rc<RefCell<PayloadBridge>>,
}

impl Read for MetadataOnlyReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let (cd_parsed, armed) = {
            let b = self.bridge.borrow();
            (
                b.cd_parsed,
                b.armed.as_ref().map(|(s, e)| (*s, e.compressed_size)),
            )
        };
        if let Some((start, len)) = armed {
            let end = start
                .checked_add(len)
                .ok_or_else(|| io::Error::other("archive payload range overflow"))?;
            if self.pos >= start && self.pos < end {
                self.bridge.borrow_mut().in_payload = true;
                let n =
                    usize::try_from((end - self.pos).min(buf.len() as u64)).unwrap_or(buf.len());
                buf[..n].fill(0);
                self.pos += n as u64;
                return Ok(n);
            }
        }
        if !cd_parsed {
            if let Some(n) = copy_from_slice(self.pos, self.tail_start, self.tail, buf) {
                self.pos += n as u64;
                return Ok(n);
            }
            if let Some(n) = copy_from_slice(self.pos, self.cd_offset, self.cd, buf) {
                self.pos += n as u64;
                return Ok(n);
            }
        }
        if let Some(bytes) = self.local_headers.get(&self.pos) {
            let n = buf.len().min(bytes.len());
            buf[..n].copy_from_slice(&bytes[..n]);
            self.pos += n as u64;
            return Ok(n);
        }
        for (&offset, bytes) in &self.local_headers {
            if let Some(n) = copy_from_slice(self.pos, offset, bytes, buf) {
                self.pos += n as u64;
                return Ok(n);
            }
        }
        Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "missing source archive metadata range",
        ))
    }
}

fn copy_from_slice(pos: u64, slice_start: u64, slice: &[u8], out: &mut [u8]) -> Option<usize> {
    let rel = pos.checked_sub(slice_start)?;
    let rel = usize::try_from(rel).ok()?;
    if rel >= slice.len() {
        return None;
    }
    let n = out.len().min(slice.len() - rel);
    out[..n].copy_from_slice(&slice[rel..rel + n]);
    Some(n)
}

impl Seek for MetadataOnlyReader<'_> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let next = match pos {
            SeekFrom::Start(x) => x,
            SeekFrom::End(off) => seek_offset(self.file_len, off)?,
            SeekFrom::Current(off) => seek_offset(self.pos, off)?,
        };
        if next > self.file_len {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek past end of archive",
            ));
        }
        self.pos = next;
        Ok(self.pos)
    }
}

/// Writer backing `zip::ZipWriter` that buffers headers and rewritten entries in memory and
/// records untouched `raw_copy_file` payloads as zero-copy [`ArchivePart::SourceRange`] entries
/// while keeping the virtual byte position exact for ZIP32 and ZIP64 offsets.
struct PartWriter {
    pos: u64,
    buf_start: u64,
    buf: Vec<u8>,
    parts: Vec<ArchivePart>,
    bridge: Rc<RefCell<PayloadBridge>>,
}

impl PartWriter {
    fn new(bridge: Rc<RefCell<PayloadBridge>>) -> Self {
        Self {
            pos: 0,
            buf_start: 0,
            buf: Vec::new(),
            parts: Vec::new(),
            bridge,
        }
    }

    fn end_pos(&self) -> u64 {
        self.buf_start + self.buf.len() as u64
    }

    fn into_parts(mut self) -> Vec<ArchivePart> {
        if !self.buf.is_empty() {
            self.parts.push(ArchivePart::Bytes(self.buf));
        }
        self.parts
    }
}

impl Write for PartWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.is_empty() {
            return Ok(0);
        }
        let in_payload = self.bridge.borrow().in_payload;
        if in_payload {
            if self.pos != self.end_pos() {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "cannot emit source range while positioned inside buffered bytes",
                ));
            }
            let mut bridge = self.bridge.borrow_mut();
            let (src_offset, expected_len) = match bridge.armed.as_ref() {
                Some((off, entry)) => (*off, entry.compressed_size),
                None => return Err(io::Error::other("payload write without armed source range")),
            };
            if !bridge.emitted {
                if !self.buf.is_empty() {
                    self.parts
                        .push(ArchivePart::Bytes(std::mem::take(&mut self.buf)));
                }
                if expected_len > 0 {
                    let entry = bridge
                        .armed
                        .as_ref()
                        .map(|(_, e)| e.clone())
                        .ok_or_else(|| io::Error::other("payload write without armed entry"))?;
                    self.parts.push(ArchivePart::SourceRange {
                        offset: src_offset,
                        len: expected_len,
                        entry,
                    });
                }
                bridge.emitted = true;
            }
            let n = data.len() as u64;
            let next_skipped = bridge
                .skipped
                .checked_add(n)
                .ok_or_else(|| io::Error::other("archive payload length overflow"))?;
            if next_skipped > expected_len {
                return Err(io::Error::other(
                    "archive payload write exceeded declared compressed size",
                ));
            }
            bridge.skipped = next_skipped;
            self.pos = self
                .pos
                .checked_add(n)
                .ok_or_else(|| io::Error::other("archive output size overflow"))?;
            self.buf_start = self.pos;
            return Ok(data.len());
        }

        let rel = self
            .pos
            .checked_sub(self.buf_start)
            .and_then(|d| usize::try_from(d).ok())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "cannot write before already-flushed archive part",
                )
            })?;
        if rel == self.buf.len() {
            self.buf.extend_from_slice(data);
        } else {
            let end = rel
                .checked_add(data.len())
                .ok_or_else(|| io::Error::other("archive buffer overflow"))?;
            if end > self.buf.len() {
                self.buf.resize(end, 0);
            }
            self.buf[rel..end].copy_from_slice(data);
        }
        self.pos = self
            .pos
            .checked_add(data.len() as u64)
            .ok_or_else(|| io::Error::other("archive output size overflow"))?;
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for PartWriter {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let end = self.end_pos();
        let next = match pos {
            SeekFrom::Start(x) => x,
            SeekFrom::End(off) => seek_offset(end, off)?,
            SeekFrom::Current(off) => seek_offset(self.pos, off)?,
        };
        if next < self.buf_start || next > end {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "cannot seek outside current archive buffer",
            ));
        }
        self.pos = next;
        Ok(self.pos)
    }
}

fn seek_offset(base: u64, delta: i64) -> io::Result<u64> {
    let target = i128::from(base) + i128::from(delta);
    u64::try_from(target)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "seek offset out of range"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::path::PathBuf;

    #[test]
    fn needed_local_headers_and_plan_reject_eocd_entry_count_below_central_directory() {
        let fixture =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/structure.fig");
        let base = Document::open(&fixture).unwrap();
        let canvas = base.encode_canvas().unwrap();
        let img = vec![0x55u8; 2048];
        let img_hash = crate::sha1::sha1_hex(&img);

        let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        z.start_file("canvas.fig", stored).unwrap();
        z.write_all(&canvas).unwrap();
        z.start_file(format!("images/{img_hash}"), stored).unwrap();
        z.write_all(&img).unwrap();
        let mut bytes = z.finish().unwrap().into_inner();

        // Decrement EOCD disk_entries and total_entries from 2 to 1 while keeping both CD records.
        let eocd_at = bytes.len() - 22;
        assert_eq!(&bytes[eocd_at..eocd_at + 4], &0x0605_4b50u32.to_le_bytes());
        bytes[eocd_at + 8..eocd_at + 10].copy_from_slice(&1u16.to_le_bytes());
        bytes[eocd_at + 10..eocd_at + 12].copy_from_slice(&1u16.to_le_bytes());

        let file_len = bytes.len() as u64;
        let tail_len = crate::archive::TAIL_LEN.min(file_len) as usize;
        let tail = bytes[bytes.len() - tail_len..].to_vec();
        let (cd_offset, cd_size) = crate::archive::central_directory(&tail, file_len).unwrap();
        let cd = bytes[cd_offset as usize..(cd_offset + cd_size) as usize].to_vec();
        let cd_entries = crate::archive::entries(&cd).unwrap();
        assert_eq!(cd_entries.len(), 2);

        let mut eager = HashMap::new();
        eager.insert("canvas.fig".to_owned(), canvas);
        let doc = Document::from_lazy(cd_entries.clone(), eager).unwrap();

        // Construct LazyArchiveMeta directly to verify needed_local_headers and plan enforce
        // `src_zip.len() == expected_count` independently of from_directory.
        let meta = LazyArchiveMeta {
            file_len,
            tail,
            cd_offset,
            cd,
        };
        assert!(
            meta.needed_local_headers(&doc).is_err(),
            "needed_local_headers must reject EOCD total_entries < expected entry count"
        );
        let headers: Vec<(u64, [u8; 30])> = cd_entries
            .iter()
            .map(|e| {
                let off = usize::try_from(e.header_offset).unwrap();
                (e.header_offset, bytes[off..off + 30].try_into().unwrap())
            })
            .collect();
        assert!(
            meta.plan(&doc, &headers).is_err(),
            "plan must reject EOCD total_entries < expected entry count rather than dropping entries"
        );
    }
}
