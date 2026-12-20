//! Pure-Rust TrueType (SFNT / `FontFile2`) hinting & unused-table stripper.
//!
//! Embedded TrueType fonts in PDFs frequently carry 20–50% of their size in
//! TrueType bytecode hinting (`fpgm`, `prep`, `cvt `, per-glyph `glyf`
//! instructions) and desktop layout/signature tables (`DSIG`, `hdmx`, `LTSH`,
//! `VDMX`, `kern`, `GPOS`, `GSUB`, `GDEF`, `JSTF`, `meta`) that PDF renderers
//! do not use when drawing pre-positioned PDF glyphs.
//!
//! This module strips those safe-to-drop tables and per-glyph hinting
//! instructions while preserving every Glyph ID (GID), glyph outline, `cmap`,
//! `hmtx`, and `/Length1` so PDF text rendering stays bit-identical.

use flate2::write::ZlibEncoder;
use flate2::Compression;
use lopdf::{Document, Object, ObjectId};
use std::collections::{BTreeMap, HashSet};
use std::io::Write;

/// Tables that are safe to drop from embedded TrueType (`FontFile2`) fonts in PDFs.
const DROP_TABLES: &[[u8; 4]] = &[
    *b"fpgm",
    *b"prep",
    *b"cvt ",
    *b"DSIG",
    *b"hdmx",
    *b"LTSH",
    *b"VDMX",
    *b"kern",
    *b"GPOS",
    *b"GSUB",
    *b"GDEF",
    *b"JSTF",
    *b"meta",
];

#[derive(Clone, Debug, Default)]
pub struct FontStripReport {
    pub fonts_seen: usize,
    pub fonts_stripped: usize,
    pub bytes_saved: usize,
}

/// Walks all `/FontFile2` streams in `doc`, strips TrueType hinting bytecode and
/// unused tables, and replaces a stream only when the Flate-compressed result is
/// strictly smaller.
pub fn strip_truetype_hinting_in_doc(doc: &mut Document) -> FontStripReport {
    let mut report = FontStripReport::default();

    // Collect unique indirect ObjectIds referenced by `/FontFile2`.
    let mut font_file2_ids: HashSet<ObjectId> = HashSet::new();
    for obj in doc.objects.values() {
        let dict = match obj {
            Object::Dictionary(d) => Some(d),
            Object::Stream(s) => Some(&s.dict),
            _ => None,
        };
        if let Some(d) = dict {
            if let Ok(Object::Reference(id)) = d.get(b"FontFile2") {
                font_file2_ids.insert(*id);
            }
        }
    }

    let mut ids: Vec<ObjectId> = font_file2_ids.into_iter().collect();
    ids.sort_unstable();

    for id in ids {
        let Some(Object::Stream(stream)) = doc.objects.get(&id) else {
            continue;
        };

        // Only touch plain or FlateDecode streams (skip weird/multi-filter streams).
        let filter_ok = match stream.dict.get(b"Filter") {
            Err(_) => true,
            Ok(Object::Name(n)) => n.as_slice() == b"FlateDecode",
            Ok(Object::Array(arr)) => {
                arr.is_empty()
                    || (arr.len() == 1
                        && matches!(&arr[0], Object::Name(n) if n.as_slice() == b"FlateDecode"))
            }
            _ => false,
        };
        if !filter_ok {
            continue;
        }

        let old_compressed_len = stream.content.len();
        let Ok(raw_font) = stream.decompressed_content() else {
            continue;
        };
        if !is_truetype_sfnt(&raw_font) {
            continue;
        }
        report.fonts_seen += 1;

        let Some(stripped) = strip_sfnt_hinting(&raw_font) else {
            continue;
        };
        if stripped.len() >= raw_font.len() {
            continue;
        }

        // Re-compress with Flate level 9 and keep only if strictly smaller.
        let mut enc = ZlibEncoder::new(Vec::with_capacity(stripped.len() / 2), Compression::best());
        if enc.write_all(&stripped).is_err() {
            continue;
        }
        let Ok(new_compressed) = enc.finish() else {
            continue;
        };
        if new_compressed.len() >= old_compressed_len {
            continue;
        }

        let saved = old_compressed_len - new_compressed.len();
        if let Some(Object::Stream(s)) = doc.objects.get_mut(&id) {
            s.set_content(new_compressed);
            s.dict.set("Filter", Object::Name(b"FlateDecode".to_vec()));
            s.dict.set("Length1", Object::Integer(stripped.len() as i64));
            s.dict.remove(b"DecodeParms");
            report.fonts_stripped += 1;
            report.bytes_saved += saved;
        }
    }

    report
}

/// Returns true if `data` starts with a standard TrueType SFNT header
/// (`0x00010000` or `'true'`). CFF OpenType (`'OTTO'`) and collections (`'ttcf'`)
/// return false.
pub fn is_truetype_sfnt(data: &[u8]) -> bool {
    if data.len() < 12 {
        return false;
    }
    let tag = &data[0..4];
    tag == [0x00, 0x01, 0x00, 0x00] || tag == b"true"
}

fn read_u16(b: &[u8], off: usize) -> Option<u16> {
    let s = b.get(off..off + 2)?;
    Some(u16::from_be_bytes([s[0], s[1]]))
}

fn read_i16(b: &[u8], off: usize) -> Option<i16> {
    let s = b.get(off..off + 2)?;
    Some(i16::from_be_bytes([s[0], s[1]]))
}

fn read_u32(b: &[u8], off: usize) -> Option<u32> {
    let s = b.get(off..off + 4)?;
    Some(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

fn sfnt_checksum(data: &[u8]) -> u32 {
    let mut sum: u32 = 0;
    let mut chunks = data.chunks_exact(4);
    for c in &mut chunks {
        sum = sum.wrapping_add(u32::from_be_bytes([c[0], c[1], c[2], c[3]]));
    }
    let rem = chunks.remainder();
    if !rem.is_empty() {
        let mut pad = [0u8; 4];
        pad[..rem.len()].copy_from_slice(rem);
        sum = sum.wrapping_add(u32::from_be_bytes(pad));
    }
    sum
}

/// Strips safe-to-drop tables and per-glyph `glyf` hinting instructions from a
/// TrueType SFNT font binary. Returns `None` if the font is malformed or nothing
/// could be stripped.
pub fn strip_sfnt_hinting(data: &[u8]) -> Option<Vec<u8>> {
    if !is_truetype_sfnt(data) {
        return None;
    }
    let sfnt_version = read_u32(data, 0)?;
    let num_tables = read_u16(data, 4)? as usize;
    if num_tables == 0 || 12 + num_tables * 16 > data.len() {
        return None;
    }

    let mut tables: BTreeMap<[u8; 4], Vec<u8>> = BTreeMap::new();
    let mut dropped_any = false;

    for i in 0..num_tables {
        let rec = 12 + i * 16;
        let tag: [u8; 4] = data[rec..rec + 4].try_into().ok()?;
        let offset = read_u32(data, rec + 8)? as usize;
        let length = read_u32(data, rec + 12)? as usize;
        if offset.checked_add(length)? > data.len() {
            return None;
        }
        if DROP_TABLES.contains(&tag) {
            dropped_any = true;
            continue;
        }
        tables.insert(tag, data[offset..offset + length].to_vec());
    }

    // Strip per-glyph hinting bytecode from `glyf` and rebuild `loca` if present.
    let mut glyf_stripped = false;
    if tables.contains_key(b"head")
        && tables.contains_key(b"maxp")
        && tables.contains_key(b"loca")
        && tables.contains_key(b"glyf")
    {
        let head = tables.get(b"head")?;
        let maxp = tables.get(b"maxp")?;
        let loca = tables.get(b"loca")?;
        let glyf = tables.get(b"glyf")?;

        if let Some((new_glyf, new_loca, new_loc_format, changed)) =
            strip_glyf_instructions(head, maxp, loca, glyf)
        {
            if changed {
                tables.insert(*b"glyf", new_glyf);
                tables.insert(*b"loca", new_loca);
                if let Some(h) = tables.get_mut(b"head") {
                    let fmt_bytes = new_loc_format.to_be_bytes();
                    h[50] = fmt_bytes[0];
                    h[51] = fmt_bytes[1];
                }
                glyf_stripped = true;
            }
        }
    }

    if !dropped_any && !glyf_stripped {
        return None;
    }

    // Zero `head.checkSumAdjustment` before calculating table and whole-font checksums.
    if let Some(h) = tables.get_mut(b"head") {
        if h.len() < 54 {
            return None;
        }
        h[8..12].copy_from_slice(&[0, 0, 0, 0]);
    }

    // Assemble SFNT with sorted table records (BTreeMap guarantees tag order).
    let out_num_tables = tables.len();
    if out_num_tables == 0 || out_num_tables > u16::MAX as usize {
        return None;
    }
    let entry_selector = (usize::BITS - 1 - out_num_tables.leading_zeros()) as u16;
    let search_range = (1u16 << entry_selector).saturating_mul(16);
    let range_shift = (out_num_tables as u16).saturating_mul(16).saturating_sub(search_range);

    let dir_size = 12 + out_num_tables * 16;
    let total_table_bytes: usize = tables.values().map(|t| (t.len() + 3) & !3).sum();
    let mut out = Vec::with_capacity(dir_size + total_table_bytes);

    out.extend_from_slice(&sfnt_version.to_be_bytes());
    out.extend_from_slice(&(out_num_tables as u16).to_be_bytes());
    out.extend_from_slice(&search_range.to_be_bytes());
    out.extend_from_slice(&entry_selector.to_be_bytes());
    out.extend_from_slice(&range_shift.to_be_bytes());

    let mut cur_offset = dir_size;
    let mut head_offset: Option<usize> = None;

    for (tag, bytes) in &tables {
        if tag == b"head" {
            head_offset = Some(cur_offset);
        }
        let csum = sfnt_checksum(bytes);
        out.extend_from_slice(tag);
        out.extend_from_slice(&csum.to_be_bytes());
        out.extend_from_slice(&(cur_offset as u32).to_be_bytes());
        out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
        cur_offset += (bytes.len() + 3) & !3;
    }

    for bytes in tables.values() {
        out.extend_from_slice(bytes);
        let pad = (4 - (bytes.len() & 3)) & 3;
        for _ in 0..pad {
            out.push(0);
        }
    }

    // Write `head.checkSumAdjustment = 0xB1B0AFBA - whole_font_checksum`.
    if let Some(h_off) = head_offset {
        let whole_sum = sfnt_checksum(&out);
        let adj = 0xB1B0_AFBA_u32.wrapping_sub(whole_sum);
        out[h_off + 8..h_off + 12].copy_from_slice(&adj.to_be_bytes());
    }

    Some(out)
}

/// Strips per-glyph hinting bytecode from `glyf` and rebuilds `loca`.
/// Returns `(new_glyf, new_loca, new_index_to_loc_format, changed)`.
fn strip_glyf_instructions(
    head: &[u8],
    maxp: &[u8],
    loca: &[u8],
    glyf: &[u8],
) -> Option<(Vec<u8>, Vec<u8>, i16, bool)> {
    if head.len() < 54 || maxp.len() < 6 {
        return None;
    }
    let index_to_loc_format = read_i16(head, 50)?;
    let num_glyphs = read_u16(maxp, 4)? as usize;

    // Parse original `loca` offsets (`num_glyphs + 1` entries).
    let mut offsets = Vec::with_capacity(num_glyphs + 1);
    match index_to_loc_format {
        0 => {
            if loca.len() < (num_glyphs + 1) * 2 {
                return None;
            }
            for i in 0..=num_glyphs {
                offsets.push((read_u16(loca, i * 2)? as usize) * 2);
            }
        }
        1 => {
            if loca.len() < (num_glyphs + 1) * 4 {
                return None;
            }
            for i in 0..=num_glyphs {
                offsets.push(read_u32(loca, i * 4)? as usize);
            }
        }
        _ => return None,
    }

    // Validate monotonic offsets within `glyf`.
    for w in offsets.windows(2) {
        if w[0] > w[1] || w[1] > glyf.len() {
            return None;
        }
    }

    let mut new_glyf = Vec::with_capacity(glyf.len());
    let mut new_offsets = Vec::with_capacity(num_glyphs + 1);
    let mut any_changed = false;

    for i in 0..num_glyphs {
        new_offsets.push(new_glyf.len());
        let start = offsets[i];
        let end = offsets[i + 1];
        if start == end {
            continue;
        }
        let g = &glyf[start..end];
        if g.len() < 10 {
            return None;
        }
        let num_contours = read_i16(g, 0)?;

        if num_contours >= 0 {
            // Simple glyph: 10-byte header + 2*num_contours endPtsOfContours + 2-byte instructionLength + instructions + flags/coords
            let inst_len_pos = 10 + (num_contours as usize) * 2;
            let inst_len = read_u16(g, inst_len_pos)? as usize;
            let after_inst = inst_len_pos.checked_add(2)?.checked_add(inst_len)?;
            if after_inst > g.len() {
                return None;
            }
            if inst_len > 0 {
                new_glyf.extend_from_slice(&g[..inst_len_pos]);
                new_glyf.extend_from_slice(&[0u8, 0u8]);
                new_glyf.extend_from_slice(&g[after_inst..]);
                any_changed = true;
            } else {
                new_glyf.extend_from_slice(g);
            }
        } else {
            // Composite glyph: walk component records, clear WE_HAVE_INSTRUCTIONS (0x0100),
            // and drop any trailing instruction block.
            const ARG_1_AND_2_ARE_WORDS: u16 = 0x0001;
            const WE_HAVE_A_SCALE: u16 = 0x0008;
            const MORE_COMPONENTS: u16 = 0x0020;
            const WE_HAVE_AN_X_AND_Y_SCALE: u16 = 0x0040;
            const WE_HAVE_A_TWO_BY_TWO: u16 = 0x0080;
            const WE_HAVE_INSTRUCTIONS: u16 = 0x0100;

            let mut pos = 10usize;
            let mut flag_positions: Vec<usize> = Vec::new();
            let mut had_instructions = false;

            loop {
                let flags = read_u16(g, pos)?;
                flag_positions.push(pos);
                if (flags & WE_HAVE_INSTRUCTIONS) != 0 {
                    had_instructions = true;
                }
                pos = pos.checked_add(4)?; // flags + glyphIndex
                pos = pos.checked_add(if (flags & ARG_1_AND_2_ARE_WORDS) != 0 { 4 } else { 2 })?;
                if (flags & WE_HAVE_A_SCALE) != 0 {
                    pos = pos.checked_add(2)?;
                } else if (flags & WE_HAVE_AN_X_AND_Y_SCALE) != 0 {
                    pos = pos.checked_add(4)?;
                } else if (flags & WE_HAVE_A_TWO_BY_TWO) != 0 {
                    pos = pos.checked_add(8)?;
                }
                if pos > g.len() {
                    return None;
                }
                if (flags & MORE_COMPONENTS) == 0 {
                    break;
                }
            }

            if had_instructions {
                let base = new_glyf.len();
                new_glyf.extend_from_slice(&g[..pos]);
                for fp in flag_positions {
                    let old_flags = read_u16(g, fp)?;
                    let cleared = (old_flags & !WE_HAVE_INSTRUCTIONS).to_be_bytes();
                    new_glyf[base + fp] = cleared[0];
                    new_glyf[base + fp + 1] = cleared[1];
                }
                any_changed = true;
            } else {
                new_glyf.extend_from_slice(g);
            }
        }

        // 4-byte align each non-empty glyph so short `loca` (offset / 2) is exact.
        let pad = (4 - (new_glyf.len() & 3)) & 3;
        for _ in 0..pad {
            new_glyf.push(0);
        }
    }
    new_offsets.push(new_glyf.len());

    // Choose short `loca` whenever the table fits (offsets are all 4-byte aligned, so even).
    let (new_loc_format, new_loca) = if new_glyf.len() <= 0x1FFFE {
        let mut buf = Vec::with_capacity(new_offsets.len() * 2);
        for &off in &new_offsets {
            buf.extend_from_slice(&((off / 2) as u16).to_be_bytes());
        }
        (0i16, buf)
    } else {
        let mut buf = Vec::with_capacity(new_offsets.len() * 4);
        for &off in &new_offsets {
            buf.extend_from_slice(&(off as u32).to_be_bytes());
        }
        (1i16, buf)
    };

    let shrunk = new_glyf.len() + new_loca.len() < glyf.len() + loca.len();
    Some((new_glyf, new_loca, new_loc_format, any_changed || shrunk))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a minimal valid TrueType SFNT binary with `head`, `maxp`, `loca`, `glyf`,
    /// plus droppable tables (`fpgm`, `prep`, `DSIG`) and per-glyph hinting bytecode.
    fn build_synthetic_sfnt() -> Vec<u8> {
        let mut head = vec![0u8; 54];
        head[12..16].copy_from_slice(&0x5F0F3CF5u32.to_be_bytes()); // magicNumber
        head[50..52].copy_from_slice(&1i16.to_be_bytes()); // long loca format

        let mut maxp = vec![0u8; 6];
        maxp[0..4].copy_from_slice(&0x00010000u32.to_be_bytes());
        maxp[4..6].copy_from_slice(&2u16.to_be_bytes()); // 2 glyphs

        // Glyph 0: simple glyph with 1 contour and 40 bytes of hinting instructions.
        let mut g0 = Vec::new();
        g0.extend_from_slice(&1i16.to_be_bytes()); // numberOfContours = 1
        g0.extend_from_slice(&[0u8; 8]); // bbox
        g0.extend_from_slice(&2u16.to_be_bytes()); // endPtsOfContours[0] = 2
        g0.extend_from_slice(&40u16.to_be_bytes()); // instructionLength = 40
        g0.extend_from_slice(&[0xB0u8; 40]); // fake TrueType bytecode
        g0.extend_from_slice(&[0x01, 0x02, 0x03, 0x04]); // fake flags/coords
        while g0.len() % 4 != 0 {
            g0.push(0);
        }

        // Glyph 1: composite glyph with WE_HAVE_INSTRUCTIONS + 24 bytes of instructions.
        let mut g1 = Vec::new();
        g1.extend_from_slice(&(-1i16).to_be_bytes()); // composite
        g1.extend_from_slice(&[0u8; 8]); // bbox
        g1.extend_from_slice(&0x0100u16.to_be_bytes()); // WE_HAVE_INSTRUCTIONS
        g1.extend_from_slice(&0u16.to_be_bytes()); // glyphIndex = 0
        g1.extend_from_slice(&[0x00, 0x00]); // 2-byte args
        g1.extend_from_slice(&24u16.to_be_bytes()); // instruction length
        g1.extend_from_slice(&[0x40u8; 24]); // fake instructions
        while g1.len() % 4 != 0 {
            g1.push(0);
        }

        let mut glyf = Vec::new();
        let off0 = 0u32;
        glyf.extend_from_slice(&g0);
        let off1 = glyf.len() as u32;
        glyf.extend_from_slice(&g1);
        let off2 = glyf.len() as u32;

        let mut loca = Vec::new();
        loca.extend_from_slice(&off0.to_be_bytes());
        loca.extend_from_slice(&off1.to_be_bytes());
        loca.extend_from_slice(&off2.to_be_bytes());

        let mut tables: BTreeMap<[u8; 4], Vec<u8>> = BTreeMap::new();
        tables.insert(*b"head", head);
        tables.insert(*b"maxp", maxp);
        tables.insert(*b"loca", loca);
        tables.insert(*b"glyf", glyf);
        tables.insert(*b"fpgm", vec![0xAA; 128]);
        tables.insert(*b"prep", vec![0xBB; 64]);
        tables.insert(*b"DSIG", vec![0xCC; 256]);

        let n = tables.len() as u16;
        let dir_size = 12 + (n as usize) * 16;
        let mut out = Vec::new();
        out.extend_from_slice(&0x00010000u32.to_be_bytes());
        out.extend_from_slice(&n.to_be_bytes());
        out.extend_from_slice(&64u16.to_be_bytes());
        out.extend_from_slice(&2u16.to_be_bytes());
        out.extend_from_slice(&48u16.to_be_bytes());

        let mut cur = dir_size;
        for (tag, bytes) in &tables {
            out.extend_from_slice(tag);
            out.extend_from_slice(&sfnt_checksum(bytes).to_be_bytes());
            out.extend_from_slice(&(cur as u32).to_be_bytes());
            out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
            cur += (bytes.len() + 3) & !3;
        }
        for bytes in tables.values() {
            out.extend_from_slice(bytes);
            while out.len() % 4 != 0 {
                out.push(0);
            }
        }
        out
    }

    #[test]
    fn test_strip_sfnt_hinting_removes_tables_and_glyph_bytecode() {
        let orig = build_synthetic_sfnt();
        let stripped = strip_sfnt_hinting(&orig).expect("should strip synthetic SFNT");
        assert!(stripped.len() < orig.len());
        assert!(is_truetype_sfnt(&stripped));

        // Verify whole-font checksum matches TrueType spec (0xB1B0AFBA).
        assert_eq!(sfnt_checksum(&stripped), 0xB1B0_AFBA);

        // Verify only the 4 essential tables remain (head, maxp, loca, glyf) and
        // `fpgm`, `prep`, `DSIG` were dropped.
        let num_tables = read_u16(&stripped, 4).unwrap() as usize;
        assert_eq!(num_tables, 4);
        let mut tags = Vec::new();
        for i in 0..num_tables {
            let rec = 12 + i * 16;
            tags.push(&stripped[rec..rec + 4]);
        }
        assert!(tags.contains(&&b"head"[..]));
        assert!(tags.contains(&&b"maxp"[..]));
        assert!(tags.contains(&&b"loca"[..]));
        assert!(tags.contains(&&b"glyf"[..]));
        assert!(!tags.contains(&&b"fpgm"[..]));
        assert!(!tags.contains(&&b"DSIG"[..]));

        // Running a second time should return None (idempotent).
        assert!(strip_sfnt_hinting(&stripped).is_none());
    }
}
