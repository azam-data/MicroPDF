//! Minimal pure-Rust ZIP reader & writer backed by existing `flate2`.
//!
//! Supports Stored (method 0) and Deflate (method 8) with IEEE 802.3 CRC-32,
//! used by both the Portable EPUB Reader (`src/epub.rs`) and EPUB Exporter (`src/epub_export.rs`).

use anyhow::{Result, bail};
use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use std::cell::Cell;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

const LOCAL_FILE_HEADER_SIG: u32 = 0x0403_4b50;
const CENTRAL_DIR_HEADER_SIG: u32 = 0x0201_4b50;
const EOCD_SIG: u32 = 0x0605_4b50;
const ZIP64_EOCD_RECORD_SIG: u32 = 0x0606_4b50;
const ZIP64_EOCD_LOCATOR_SIG: u32 = 0x0706_4b50;
const ZIP64_EXTRA_HEADER_ID: u16 = 0x0001;
/// Upper bound for any single decompressed ZIP entry (256 MiB).
const MAX_ENTRY_BYTES: u64 = 256 * 1024 * 1024;
/// Never pre-allocate more than 16 MiB from an untrusted header.
const MAX_PREALLOC: usize = 16 * 1024 * 1024;
/// Upper bound for total bytes decompressed across a single archive reader (1 GiB).
const MAX_TOTAL_ARCHIVE_BYTES: u64 = 1024 * 1024 * 1024;
/// Cap on central-directory entry count to avoid unbounded HashMap allocation.
const MAX_CENTRAL_DIR_ENTRIES: usize = 100_000;

pub(crate) fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

#[inline]
fn read_u16_le(data: &[u8], off: usize) -> Result<u16> {
    let slice = data
        .get(off..off + 2)
        .ok_or_else(|| anyhow::anyhow!("Unexpected EOF reading u16"))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

#[inline]
fn read_u32_le(data: &[u8], off: usize) -> Result<u32> {
    let slice = data
        .get(off..off + 4)
        .ok_or_else(|| anyhow::anyhow!("Unexpected EOF reading u32"))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

#[inline]
fn read_u64_le(data: &[u8], off: usize) -> Result<u64> {
    let slice = data
        .get(off..off + 8)
        .ok_or_else(|| anyhow::anyhow!("Unexpected EOF reading u64"))?;
    Ok(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

#[derive(Clone, Debug)]
struct ZipEntryMeta {
    flags: u16,
    method: u16,
    crc32: u32,
    comp_size: u64,
    uncomp_size: u64,
    local_header_offset: u64,
}

fn find_eocd_offset(tail: &[u8]) -> Result<usize> {
    if tail.len() < 22 {
        bail!("File is too small to be a ZIP archive");
    }
    let search_start = tail.len().saturating_sub(65_557);
    for i in (search_start..=tail.len() - 22).rev() {
        if tail[i..i + 4] == EOCD_SIG.to_le_bytes() {
            let comment_len = read_u16_le(tail, i + 20)? as usize;
            if i + 22 + comment_len <= tail.len() {
                return Ok(i);
            }
        }
    }
    bail!("Invalid ZIP archive: EOCD record not found")
}

fn parse_zip64_extra_field(
    extra: &[u8],
    comp_32: u32,
    uncomp_32: u32,
    lho_32: u32,
) -> Result<(u64, u64, u64)> {
    let mut comp = u64::from(comp_32);
    let mut uncomp = u64::from(uncomp_32);
    let mut lho = u64::from(lho_32);
    let need_zip64 = comp_32 == u32::MAX || uncomp_32 == u32::MAX || lho_32 == u32::MAX;
    if !need_zip64 {
        return Ok((comp, uncomp, lho));
    }
    let mut pos = 0usize;
    while pos + 4 <= extra.len() {
        let header_id = read_u16_le(extra, pos)?;
        let data_size = read_u16_le(extra, pos + 2)? as usize;
        pos += 4;
        let Some(field) = extra.get(pos..pos.saturating_add(data_size)) else {
            bail!("Truncated ZIP extra field");
        };
        if header_id == ZIP64_EXTRA_HEADER_ID {
            let mut fpos = 0usize;
            if uncomp_32 == u32::MAX {
                uncomp = read_u64_le(field, fpos)?;
                fpos += 8;
            }
            if comp_32 == u32::MAX {
                comp = read_u64_le(field, fpos)?;
                fpos += 8;
            }
            if lho_32 == u32::MAX {
                lho = read_u64_le(field, fpos)?;
            }
            return Ok((comp, uncomp, lho));
        }
        pos += data_size;
    }
    bail!("ZIP64 sentinel present without matching ZIP64 extra field")
}

fn parse_central_directory(cd_slice: &[u8]) -> Result<(HashMap<String, ZipEntryMeta>, Vec<String>)> {
    let mut entries = HashMap::new();
    let mut order = Vec::new();
    let mut pos = 0usize;
    let cd_end = cd_slice.len();
    while pos + 46 <= cd_end {
        if read_u32_le(cd_slice, pos)? != CENTRAL_DIR_HEADER_SIG {
            break;
        }
        if order.len() >= MAX_CENTRAL_DIR_ENTRIES {
            bail!("ZIP archive exceeds maximum entry count ({MAX_CENTRAL_DIR_ENTRIES})");
        }
        let flags = read_u16_le(cd_slice, pos + 8)?;
        let method = read_u16_le(cd_slice, pos + 10)?;
        let crc32 = read_u32_le(cd_slice, pos + 16)?;
        let comp_32 = read_u32_le(cd_slice, pos + 20)?;
        let uncomp_32 = read_u32_le(cd_slice, pos + 24)?;
        let name_len = read_u16_le(cd_slice, pos + 28)? as usize;
        let extra_len = read_u16_le(cd_slice, pos + 30)? as usize;
        let comment_len = read_u16_le(cd_slice, pos + 32)? as usize;
        let lho_32 = read_u32_le(cd_slice, pos + 42)?;

        let name_start = pos + 46;
        let name_end = name_start + name_len;
        let extra_end = name_end + extra_len;
        if extra_end + comment_len > cd_end {
            bail!("ZIP entry name/extra exceeds central directory");
        }
        let name = String::from_utf8_lossy(&cd_slice[name_start..name_end]).to_string();
        let (comp_size, uncomp_size, local_header_offset) =
            parse_zip64_extra_field(&cd_slice[name_end..extra_end], comp_32, uncomp_32, lho_32)?;
        entries.insert(
            name.clone(),
            ZipEntryMeta {
                flags,
                method,
                crc32,
                comp_size,
                uncomp_size,
                local_header_offset,
            },
        );
        order.push(name);
        pos = extra_end + comment_len;
    }
    Ok((entries, order))
}

fn decode_entry_payload(
    method: u16,
    expected_crc32: u32,
    uncomp_size: u64,
    raw: &[u8],
    norm: &str,
    max_entry_bytes: u64,
    remaining_archive_budget: u64,
) -> Result<Vec<u8>> {
    if uncomp_size > max_entry_bytes {
        bail!("ZIP entry {norm} exceeds size limit ({uncomp_size} > {max_entry_bytes} bytes)");
    }
    if uncomp_size > remaining_archive_budget {
        bail!("ZIP archive exceeds total decompression budget reading {norm}");
    }
    let hard_limit = uncomp_size.min(max_entry_bytes).min(remaining_archive_budget);
    let out = match method {
        0 => {
            let actual = raw.len() as u64;
            if actual > max_entry_bytes || actual > remaining_archive_budget {
                bail!("ZIP stored entry {norm} exceeds size limit");
            }
            if uncomp_size > 0 && actual != uncomp_size {
                bail!("ZIP stored entry {norm} length mismatch ({actual} != {uncomp_size})");
            }
            raw.to_vec()
        }
        8 => {
            let mut dec = DeflateDecoder::new(raw).take(hard_limit.saturating_add(1));
            let cap = usize::try_from(uncomp_size).unwrap_or(MAX_PREALLOC).min(MAX_PREALLOC);
            let mut out = Vec::with_capacity(cap);
            dec.read_to_end(&mut out)?;
            if out.len() as u64 > hard_limit {
                bail!("ZIP entry {norm} expands beyond limit ({hard_limit} bytes; possible zip bomb)");
            }
            out
        }
        other => bail!("Unsupported ZIP compression method {other} for {norm}"),
    };
    let actual_crc = crc32_ieee(&out);
    if actual_crc != expected_crc32 {
        bail!("ZIP entry {norm} CRC-32 mismatch (expected {expected_crc32:#010x}, got {actual_crc:#010x})");
    }
    Ok(out)
}

pub(crate) struct ZipReader<'a> {
    data: &'a [u8],
    entries: HashMap<String, ZipEntryMeta>,
    order: Vec<String>,
    total_decompressed: Cell<u64>,
}

impl<'a> ZipReader<'a> {
    pub(crate) fn from_bytes(data: &'a [u8]) -> Result<Self> {
        let eocd = find_eocd_offset(data)?;
        let cd_size_32 = read_u32_le(data, eocd + 12)?;
        let cd_off_32 = read_u32_le(data, eocd + 16)?;
        let (cd_size, cd_off) = if eocd >= 20
            && read_u32_le(data, eocd - 20)? == ZIP64_EOCD_LOCATOR_SIG
        {
            let zip64_eocd_off = usize::try_from(read_u64_le(data, eocd - 12)?)
                .map_err(|_| anyhow::anyhow!("ZIP64 EOCD offset out of address range"))?;
            let zip64_end = zip64_eocd_off
                .checked_add(56)
                .ok_or_else(|| anyhow::anyhow!("Invalid ZIP64 EOCD offset"))?;
            if zip64_end > data.len()
                || read_u32_le(data, zip64_eocd_off)? != ZIP64_EOCD_RECORD_SIG
            {
                bail!("Invalid ZIP64 EOCD record");
            }
            (
                usize::try_from(read_u64_le(data, zip64_eocd_off + 40)?)
                    .map_err(|_| anyhow::anyhow!("ZIP64 CD size out of address range"))?,
                usize::try_from(read_u64_le(data, zip64_eocd_off + 48)?)
                    .map_err(|_| anyhow::anyhow!("ZIP64 CD offset out of address range"))?,
            )
        } else if cd_size_32 == u32::MAX || cd_off_32 == u32::MAX {
            bail!("ZIP64 sentinel without ZIP64 EOCD locator");
        } else {
            (cd_size_32 as usize, cd_off_32 as usize)
        };
        let cd_end = cd_off
            .checked_add(cd_size)
            .ok_or_else(|| anyhow::anyhow!("Invalid ZIP central directory bounds"))?;
        if cd_end > data.len() {
            bail!("ZIP central directory extends past end of file");
        }

        let (entries, order) = parse_central_directory(&data[cd_off..cd_end])?;
        Ok(Self {
            data,
            entries,
            order,
            total_decompressed: Cell::new(0),
        })
    }

    pub(crate) fn read_file(&self, name: &str) -> Result<Vec<u8>> {
        self.read_file_with_limit(name, MAX_ENTRY_BYTES)
    }

    fn read_file_with_limit(&self, name: &str, max_entry_bytes: u64) -> Result<Vec<u8>> {
        let norm = name.trim_start_matches('/');
        let meta = self
            .entries
            .get(norm)
            .or_else(|| {
                self.order
                    .iter()
                    .find(|k| k.eq_ignore_ascii_case(norm))
                    .and_then(|k| self.entries.get(k))
            })
            .ok_or_else(|| anyhow::anyhow!("ZIP entry not found: {norm}"))?;

        let lh = usize::try_from(meta.local_header_offset)
            .map_err(|_| anyhow::anyhow!("ZIP offset out of address range for {norm}"))?;
        let lh_end = lh
            .checked_add(30)
            .ok_or_else(|| anyhow::anyhow!("ZIP local header offset overflow for {norm}"))?;
        if lh_end > self.data.len() || read_u32_le(self.data, lh)? != LOCAL_FILE_HEADER_SIG {
            bail!("Invalid ZIP local file header for {norm}");
        }
        let local_flags = read_u16_le(self.data, lh + 6)?;
        if (meta.flags & 1) != 0 || (local_flags & 1) != 0 {
            bail!("Encrypted ZIP entry {norm} is not supported");
        }
        let name_len = read_u16_le(self.data, lh + 26)? as usize;
        let extra_len = read_u16_le(self.data, lh + 28)? as usize;
        let data_start = lh_end
            .checked_add(name_len)
            .and_then(|v| v.checked_add(extra_len))
            .ok_or_else(|| anyhow::anyhow!("ZIP header offset overflow for {norm}"))?;
        let comp_sz = usize::try_from(meta.comp_size)
            .map_err(|_| anyhow::anyhow!("ZIP entry compressed size too large for {norm}"))?;
        let data_end = data_start
            .checked_add(comp_sz)
            .ok_or_else(|| anyhow::anyhow!("ZIP entry overflow for {norm}"))?;
        if data_end > self.data.len() {
            bail!("ZIP entry data truncated for {norm}");
        }
        let used = self.total_decompressed.get();
        let remaining = MAX_TOTAL_ARCHIVE_BYTES.saturating_sub(used);
        let out = decode_entry_payload(
            meta.method,
            meta.crc32,
            meta.uncomp_size,
            &self.data[data_start..data_end],
            norm,
            max_entry_bytes,
            remaining,
        )?;
        self.total_decompressed.set(used.saturating_add(out.len() as u64));
        Ok(out)
    }
}

/// Seek-based ZIP file reader that only indexes the Central Directory on open
/// and decompresses individual entries on demand without loading the archive into RAM.
#[allow(dead_code)]
pub(crate) struct ZipFileReader {
    file: File,
    file_len: u64,
    entries: HashMap<String, ZipEntryMeta>,
    order: Vec<String>,
    total_decompressed: u64,
}

#[allow(dead_code)]
impl ZipFileReader {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        let mut file = File::open(path)?;
        let file_len = file.seek(SeekFrom::End(0))?;
        if file_len < 22 {
            bail!("File is too small to be a ZIP archive");
        }
        let tail_len = file_len.min(65_557) as usize;
        let tail_start = file_len - tail_len as u64;
        file.seek(SeekFrom::Start(tail_start))?;
        let mut tail = vec![0u8; tail_len];
        file.read_exact(&mut tail)?;

        let eocd = find_eocd_offset(&tail)?;
        let cd_size_32 = read_u32_le(&tail, eocd + 12)?;
        let cd_off_32 = read_u32_le(&tail, eocd + 16)?;
        let (cd_size, cd_off) = if eocd >= 20
            && read_u32_le(&tail, eocd - 20)? == ZIP64_EOCD_LOCATOR_SIG
        {
            let zip64_eocd_off = read_u64_le(&tail, eocd - 12)?;
            let zip64_end = zip64_eocd_off
                .checked_add(56)
                .ok_or_else(|| anyhow::anyhow!("Invalid ZIP64 EOCD offset"))?;
            if zip64_end > file_len {
                bail!("ZIP64 EOCD record extends past end of file");
            }
            file.seek(SeekFrom::Start(zip64_eocd_off))?;
            let mut z64 = [0u8; 56];
            file.read_exact(&mut z64)?;
            if read_u32_le(&z64, 0)? != ZIP64_EOCD_RECORD_SIG {
                bail!("Invalid ZIP64 EOCD record signature");
            }
            (read_u64_le(&z64, 40)?, read_u64_le(&z64, 48)?)
        } else if cd_size_32 == u32::MAX || cd_off_32 == u32::MAX {
            bail!("ZIP64 sentinel without ZIP64 EOCD locator");
        } else {
            (u64::from(cd_size_32), u64::from(cd_off_32))
        };
        if cd_size > MAX_ENTRY_BYTES {
            bail!("ZIP central directory exceeds size limit");
        }
        let cd_end = cd_off
            .checked_add(cd_size)
            .ok_or_else(|| anyhow::anyhow!("Invalid ZIP central directory bounds"))?;
        if cd_end > file_len {
            bail!("ZIP central directory extends past end of file");
        }

        file.seek(SeekFrom::Start(cd_off))?;
        let mut cd_buf = vec![0u8; cd_size as usize];
        file.read_exact(&mut cd_buf)?;
        let (entries, order) = parse_central_directory(&cd_buf)?;
        Ok(Self {
            file,
            file_len,
            entries,
            order,
            total_decompressed: 0,
        })
    }

    pub(crate) fn entry_names(&self) -> &[String] {
        &self.order
    }

    pub(crate) fn read_entry(&mut self, name: &str) -> Result<Vec<u8>> {
        let norm = name.trim_start_matches('/');
        let meta = self
            .entries
            .get(norm)
            .or_else(|| {
                self.order
                    .iter()
                    .find(|k| k.eq_ignore_ascii_case(norm))
                    .and_then(|k| self.entries.get(k))
            })
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("ZIP entry not found: {norm}"))?;

        let lh = meta.local_header_offset;
        let lh_end = lh
            .checked_add(30)
            .ok_or_else(|| anyhow::anyhow!("ZIP local header offset overflow for {norm}"))?;
        if lh_end > self.file_len {
            bail!("ZIP local file header truncated for {norm}");
        }
        self.file.seek(SeekFrom::Start(lh))?;
        let mut lfh = [0u8; 30];
        self.file.read_exact(&mut lfh)?;
        if read_u32_le(&lfh, 0)? != LOCAL_FILE_HEADER_SIG {
            bail!("Invalid ZIP local file header for {norm}");
        }
        let local_flags = read_u16_le(&lfh, 6)?;
        if (meta.flags & 1) != 0 || (local_flags & 1) != 0 {
            bail!("Encrypted ZIP entry {norm} is not supported");
        }
        let name_len = read_u16_le(&lfh, 26)? as u64;
        let extra_len = read_u16_le(&lfh, 28)? as u64;
        let data_start = lh
            .checked_add(30)
            .and_then(|v| v.checked_add(name_len))
            .and_then(|v| v.checked_add(extra_len))
            .ok_or_else(|| anyhow::anyhow!("ZIP header offset overflow for {norm}"))?;
        let comp_len = meta.comp_size;
        let data_end = data_start
            .checked_add(comp_len)
            .ok_or_else(|| anyhow::anyhow!("ZIP entry overflow for {norm}"))?;
        if data_end > self.file_len {
            bail!("ZIP entry data truncated for {norm}");
        }
        if comp_len > MAX_ENTRY_BYTES {
            bail!("ZIP compressed entry {norm} exceeds size limit");
        }

        self.file.seek(SeekFrom::Start(data_start))?;
        let mut raw = vec![0u8; comp_len as usize];
        self.file.read_exact(&mut raw)?;
        let remaining = MAX_TOTAL_ARCHIVE_BYTES.saturating_sub(self.total_decompressed);
        let out = decode_entry_payload(
            meta.method,
            meta.crc32,
            meta.uncomp_size,
            &raw,
            norm,
            MAX_ENTRY_BYTES,
            remaining,
        )?;
        self.total_decompressed = self.total_decompressed.saturating_add(out.len() as u64);
        Ok(out)
    }
}

struct WrittenEntry {
    name: Vec<u8>,
    method: u16,
    crc: u32,
    comp_size: u32,
    uncomp_size: u32,
    local_offset: u32,
}

pub(crate) struct ZipWriter {
    buf: Vec<u8>,
    entries: Vec<WrittenEntry>,
}

impl ZipWriter {
    pub(crate) fn new() -> Self {
        Self {
            buf: Vec::new(),
            entries: Vec::new(),
        }
    }

    pub(crate) fn add_stored(&mut self, name: &str, data: &[u8]) {
        self.write_entry(name, data, 0, data);
    }

    pub(crate) fn add_deflated(&mut self, name: &str, data: &[u8]) {
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
        let _ = enc.write_all(data);
        let compressed = enc.finish().unwrap_or_else(|_| data.to_vec());
        if compressed.len() < data.len() {
            self.write_entry(name, data, 8, &compressed);
        } else {
            self.write_entry(name, data, 0, data);
        }
    }

    fn write_entry(&mut self, name: &str, uncomp: &[u8], method: u16, payload: &[u8]) {
        let local_offset = self.buf.len() as u32;
        let crc = crc32_ieee(uncomp);
        let name_bytes = name.as_bytes();
        let comp_size = payload.len() as u32;
        let uncomp_size = uncomp.len() as u32;

        // Local file header
        self.buf.extend_from_slice(&LOCAL_FILE_HEADER_SIG.to_le_bytes());
        self.buf.extend_from_slice(&20u16.to_le_bytes()); // version needed
        self.buf.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 flag
        self.buf.extend_from_slice(&method.to_le_bytes());
        self.buf.extend_from_slice(&0u16.to_le_bytes()); // mod time
        self.buf.extend_from_slice(&0x5421u16.to_le_bytes()); // mod date
        self.buf.extend_from_slice(&crc.to_le_bytes());
        self.buf.extend_from_slice(&comp_size.to_le_bytes());
        self.buf.extend_from_slice(&uncomp_size.to_le_bytes());
        self.buf.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        self.buf.extend_from_slice(&0u16.to_le_bytes()); // extra len
        self.buf.extend_from_slice(name_bytes);
        self.buf.extend_from_slice(payload);

        self.entries.push(WrittenEntry {
            name: name_bytes.to_vec(),
            method,
            crc,
            comp_size,
            uncomp_size,
            local_offset,
        });
    }

    pub(crate) fn finish(mut self) -> Vec<u8> {
        let cd_offset = self.buf.len() as u32;
        for e in &self.entries {
            self.buf.extend_from_slice(&CENTRAL_DIR_HEADER_SIG.to_le_bytes());
            self.buf.extend_from_slice(&20u16.to_le_bytes()); // version made by
            self.buf.extend_from_slice(&20u16.to_le_bytes()); // version needed
            self.buf.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 flag
            self.buf.extend_from_slice(&e.method.to_le_bytes());
            self.buf.extend_from_slice(&0u16.to_le_bytes());
            self.buf.extend_from_slice(&0x5421u16.to_le_bytes());
            self.buf.extend_from_slice(&e.crc.to_le_bytes());
            self.buf.extend_from_slice(&e.comp_size.to_le_bytes());
            self.buf.extend_from_slice(&e.uncomp_size.to_le_bytes());
            self.buf.extend_from_slice(&(e.name.len() as u16).to_le_bytes());
            self.buf.extend_from_slice(&0u16.to_le_bytes()); // extra
            self.buf.extend_from_slice(&0u16.to_le_bytes()); // comment
            self.buf.extend_from_slice(&0u16.to_le_bytes()); // disk
            self.buf.extend_from_slice(&0u16.to_le_bytes()); // int attrs
            self.buf.extend_from_slice(&0u32.to_le_bytes()); // ext attrs
            self.buf.extend_from_slice(&e.local_offset.to_le_bytes());
            self.buf.extend_from_slice(&e.name);
        }
        let cd_size = (self.buf.len() as u32) - cd_offset;
        let count = self.entries.len() as u16;

        // End of Central Directory
        self.buf.extend_from_slice(&EOCD_SIG.to_le_bytes());
        self.buf.extend_from_slice(&0u16.to_le_bytes());
        self.buf.extend_from_slice(&0u16.to_le_bytes());
        self.buf.extend_from_slice(&count.to_le_bytes());
        self.buf.extend_from_slice(&count.to_le_bytes());
        self.buf.extend_from_slice(&cd_size.to_le_bytes());
        self.buf.extend_from_slice(&cd_offset.to_le_bytes());
        self.buf.extend_from_slice(&0u16.to_le_bytes());
        self.buf
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_zip_mini_stored_and_deflated_roundtrip() {
        let mut zw = ZipWriter::new();
        zw.add_stored("mimetype", b"application/epub+zip");
        let long_text = "Hello EPUB world! ".repeat(40);
        zw.add_deflated("OEBPS/ch1.xhtml", long_text.as_bytes());
        let bytes = zw.finish();

        let zr = ZipReader::from_bytes(&bytes).expect("parse zip");
        assert_eq!(zr.read_file("mimetype").unwrap(), b"application/epub+zip");
        assert_eq!(zr.read_file("OEBPS/ch1.xhtml").unwrap(), long_text.as_bytes());
    }

    #[test]
    fn test_zip_file_reader_stored_deflated_missing_and_truncated() {
        let mut zw = ZipWriter::new();
        zw.add_stored("001.png", b"PNGDATA");
        let comic_xml = "<ComicInfo><Series>Test</Series></ComicInfo>".repeat(12);
        zw.add_deflated("ComicInfo.xml", comic_xml.as_bytes());
        let bytes = zw.finish();

        let dir = std::env::temp_dir().join(format!(
            "micropdf_zip_file_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let zip_path = dir.join("test.cbz");
        std::fs::write(&zip_path, &bytes).unwrap();

        let mut zfr = ZipFileReader::open(&zip_path).expect("open ZipFileReader");
        assert_eq!(zfr.entry_names(), &["001.png".to_string(), "ComicInfo.xml".to_string()]);
        assert_eq!(zfr.read_entry("001.png").unwrap(), b"PNGDATA");
        assert_eq!(zfr.read_entry("comicinfo.xml").unwrap(), comic_xml.as_bytes());
        assert!(zfr.read_entry("missing.jpg").is_err());

        let trunc_path = dir.join("truncated.cbz");
        std::fs::write(&trunc_path, &bytes[..bytes.len() / 2]).unwrap();
        assert!(ZipFileReader::open(&trunc_path).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_zip_mini_rejects_oversized_header_and_deflate_bomb() {
        // 1. Bogus declared uncompressed size (0xFFFFFFFF) must fail without attempting 4 GB allocation.
        let mut zw = ZipWriter::new();
        zw.add_deflated("payload.txt", "A".repeat(4096).as_bytes());
        let mut bytes = zw.finish();
        // Patch uncomp_size to 300 MiB (> MAX_ENTRY_BYTES 256 MiB)
        if let Some(cd_pos) = bytes.windows(4).position(|w| w == [0x50, 0x4B, 0x01, 0x02]) {
            bytes[cd_pos + 24..cd_pos + 28].copy_from_slice(&(300 * 1024 * 1024u32).to_le_bytes());
        }
        let zr = ZipReader::from_bytes(&bytes).expect("central directory parses");
        let err = zr.read_file("payload.txt").unwrap_err().to_string();
        assert!(
            err.contains("exceeds size limit"),
            "Expected size-limit error, got: {err}"
        );

        // 2. Real high-ratio deflate stream exceeding a tight entry limit is terminated early.
        let mut zw2 = ZipWriter::new();
        let big = vec![b'0'; 512 * 1024];
        zw2.add_deflated("bomb.txt", &big);
        let bytes2 = zw2.finish();
        let zr2 = ZipReader::from_bytes(&bytes2).expect("parse bomb archive");
        let err2 = zr2.read_file_with_limit("bomb.txt", 32 * 1024).unwrap_err().to_string();
        assert!(
            err2.contains("exceeds size limit") || err2.contains("possible zip bomb"),
            "Expected zip-bomb limit error, got: {err2}"
        );
    }

    #[test]
    fn test_zip64_eocd_and_entry_roundtrip() {
        let payload = b"ZIP64 ultra-large archive compatibility check!";
        let comp_data: Vec<u8> = {
            let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
            enc.write_all(payload).unwrap();
            enc.finish().unwrap()
        };
        let crc = crc32_ieee(payload);
        let name = b"OEBPS/zip64.txt";

        let mut buf = Vec::new();
        buf.extend_from_slice(&LOCAL_FILE_HEADER_SIG.to_le_bytes());
        buf.extend_from_slice(&45u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&8u16.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&crc.to_le_bytes());
        buf.extend_from_slice(&(comp_data.len() as u32).to_le_bytes());
        buf.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        buf.extend_from_slice(&(name.len() as u16).to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(name);
        buf.extend_from_slice(&comp_data);

        let cd_off = buf.len() as u64;
        let mut z64_extra = Vec::new();
        z64_extra.extend_from_slice(&ZIP64_EXTRA_HEADER_ID.to_le_bytes());
        z64_extra.extend_from_slice(&24u16.to_le_bytes());
        z64_extra.extend_from_slice(&(payload.len() as u64).to_le_bytes());
        z64_extra.extend_from_slice(&(comp_data.len() as u64).to_le_bytes());
        z64_extra.extend_from_slice(&0u64.to_le_bytes());

        buf.extend_from_slice(&CENTRAL_DIR_HEADER_SIG.to_le_bytes());
        buf.extend_from_slice(&45u16.to_le_bytes());
        buf.extend_from_slice(&45u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&8u16.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&crc.to_le_bytes());
        buf.extend_from_slice(&u32::MAX.to_le_bytes());
        buf.extend_from_slice(&u32::MAX.to_le_bytes());
        buf.extend_from_slice(&(name.len() as u16).to_le_bytes());
        buf.extend_from_slice(&(z64_extra.len() as u16).to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&u32::MAX.to_le_bytes());
        buf.extend_from_slice(name);
        buf.extend_from_slice(&z64_extra);
        let cd_size = (buf.len() as u64) - cd_off;

        let z64_eocd_off = buf.len() as u64;
        buf.extend_from_slice(&ZIP64_EOCD_RECORD_SIG.to_le_bytes());
        buf.extend_from_slice(&44u64.to_le_bytes());
        buf.extend_from_slice(&45u16.to_le_bytes());
        buf.extend_from_slice(&45u16.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&1u64.to_le_bytes());
        buf.extend_from_slice(&1u64.to_le_bytes());
        buf.extend_from_slice(&cd_size.to_le_bytes());
        buf.extend_from_slice(&cd_off.to_le_bytes());

        buf.extend_from_slice(&ZIP64_EOCD_LOCATOR_SIG.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&z64_eocd_off.to_le_bytes());
        buf.extend_from_slice(&1u32.to_le_bytes());

        buf.extend_from_slice(&EOCD_SIG.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&u16::MAX.to_le_bytes());
        buf.extend_from_slice(&u16::MAX.to_le_bytes());
        buf.extend_from_slice(&u32::MAX.to_le_bytes());
        buf.extend_from_slice(&u32::MAX.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());

        let zr = ZipReader::from_bytes(&buf).expect("parse ZIP64 in memory");
        assert_eq!(zr.read_file("OEBPS/zip64.txt").unwrap(), payload);

        let dir = std::env::temp_dir().join(format!("micropdf_zip64_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("z64.cbz");
        std::fs::write(&p, &buf).unwrap();
        let mut zfr = ZipFileReader::open(&p).expect("open ZIP64 via ZipFileReader");
        assert_eq!(zfr.read_entry("OEBPS/zip64.txt").unwrap(), payload);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
