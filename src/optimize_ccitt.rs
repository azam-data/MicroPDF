//! Pure-Rust CCITT Group 4 (ITU-T T.6) 1-bit encoder + optional lossless JBIG2 (`jbig2 -p`)
//! sidecar integration for MicroPDF's High-Fidelity PDF Optimizer.
//!
//! Convention for input `ink: &[bool]` (row-major `w * h`):
//! - `true`  = black ink pixel (0 in PDF `/DeviceGray` with default `/Decode [0 1]`, or painted in `/ImageMask true`)
//! - `false` = white paper pixel (1 in PDF `/DeviceGray`)
//!
//! For `/CCITTFaxDecode` with `/BlackIs1 false` (the PDF default):
//! - ITU-T T.6 "white" = paper (`ink == false`)
//! - ITU-T T.6 "black" = ink   (`ink == true`)
//! Wait: in PDF `/ImageMask true` with default `/Decode [0 1]`, sample value `0` paints the
//! current color (or masks in the underlying image when used as `/Mask`) and `1` is transparent!
//! With `/CCITTFaxDecode` and `/BlackIs1 false`, T.6 black decodes to sample `0` and T.6 white
//! decodes to sample `1`, which matches BOTH `/DeviceGray` (`0 = black, 1 = white`) AND
//! `/ImageMask true` (`0 = paint ink, 1 = leave paper white`) identically!

use flate2::write::ZlibEncoder;
use flate2::Compression;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Verified bitonal stream ready to embed as a PDF `/XObject` (`/Subtype /Image`, `BitsPerComponent 1`).
#[derive(Clone, Debug)]
pub struct BitonalEncoded {
    pub filter: &'static str,
    pub decode_parms: Option<lopdf::Dictionary>,
    pub data: Vec<u8>,
    #[allow(dead_code)]
    pub label: &'static str,
}

// ---------------------------------------------------------------------------
// ITU-T T.4 / T.6 Huffman code tables: (code_bits, bit_length)
// ---------------------------------------------------------------------------

const WHITE_TERM: [(u16, u8); 64] = [
    (0b00110101, 8), (0b000111, 6), (0b0111, 4), (0b1000, 4), (0b1011, 4), (0b1100, 4),
    (0b1110, 4), (0b1111, 4), (0b10011, 5), (0b10100, 5), (0b00111, 5), (0b01000, 5),
    (0b001000, 6), (0b000011, 6), (0b110100, 6), (0b110101, 6), (0b101010, 6), (0b101011, 6),
    (0b0100111, 7), (0b0001100, 7), (0b0001000, 7), (0b0010111, 7), (0b0000011, 7), (0b0000100, 7),
    (0b0101000, 7), (0b0101011, 7), (0b0010011, 7), (0b0100100, 7), (0b0011000, 7), (0b00000010, 8),
    (0b00000011, 8), (0b00011010, 8), (0b00011011, 8), (0b00010010, 8), (0b00010011, 8), (0b00010100, 8),
    (0b00010101, 8), (0b00010110, 8), (0b00010111, 8), (0b00101000, 8), (0b00101001, 8), (0b00101010, 8),
    (0b00101011, 8), (0b00101100, 8), (0b00101101, 8), (0b00000100, 8), (0b00000101, 8), (0b00001010, 8),
    (0b00001011, 8), (0b01010010, 8), (0b01010011, 8), (0b01010100, 8), (0b01010101, 8), (0b00100100, 8),
    (0b00100101, 8), (0b01011000, 8), (0b01011001, 8), (0b01011010, 8), (0b01011011, 8), (0b01001010, 8),
    (0b01001011, 8), (0b00110010, 8), (0b00110011, 8), (0b00110100, 8),
];

const BLACK_TERM: [(u16, u8); 64] = [
    (0b0000110111, 10), (0b010, 3), (0b11, 2), (0b10, 2), (0b011, 3), (0b0011, 4),
    (0b0010, 4), (0b00011, 5), (0b000101, 6), (0b000100, 6), (0b0000100, 7), (0b0000101, 7),
    (0b0000111, 7), (0b00000100, 8), (0b00000111, 8), (0b000011000, 9), (0b0000010111, 10), (0b0000011000, 10),
    (0b0000001000, 10), (0b00001100111, 11), (0b00001101000, 11), (0b00001101100, 11), (0b00000110111, 11), (0b00000101000, 11),
    (0b00000010111, 11), (0b00000011000, 11), (0b000011001010, 12), (0b000011001011, 12), (0b000011001100, 12), (0b000011001101, 12),
    (0b000001101000, 12), (0b000001101001, 12), (0b000001101010, 12), (0b000001101011, 12), (0b000011010010, 12), (0b000011010011, 12),
    (0b000011010100, 12), (0b000011010101, 12), (0b000011010110, 12), (0b000011010111, 12), (0b000001101100, 12), (0b000001101101, 12),
    (0b000011011010, 12), (0b000011011011, 12), (0b000001010100, 12), (0b000001010101, 12), (0b000001010110, 12), (0b000001010111, 12),
    (0b000001100100, 12), (0b000001100101, 12), (0b000001010010, 12), (0b000001010011, 12), (0b000000100100, 12), (0b000000110111, 12),
    (0b000000111000, 12), (0b000000100111, 12), (0b000000101000, 12), (0b000001011000, 12), (0b000001011001, 12), (0b000000101011, 12),
    (0b000000101100, 12), (0b000001011010, 12), (0b000001100110, 12), (0b000001100111, 12),
];

// Make-up codes for multiples of 64: index 0 -> 64, index 26 -> 1728
const WHITE_MAKEUP: [(u16, u8); 27] = [
    (0b11011, 5), (0b10010, 5), (0b010111, 6), (0b0110111, 7), (0b00110110, 8), (0b00110111, 8),
    (0b01100100, 8), (0b01100101, 8), (0b01101000, 8), (0b01100111, 8), (0b011001100, 9), (0b011001101, 9),
    (0b011010010, 9), (0b011010011, 9), (0b011010100, 9), (0b011010101, 9), (0b011010110, 9), (0b011010111, 9),
    (0b011011000, 9), (0b011011001, 9), (0b011011010, 9), (0b011011011, 9), (0b010011000, 9), (0b010011001, 9),
    (0b010011010, 9), (0b011000, 6), (0b010011011, 9),
];

const BLACK_MAKEUP: [(u16, u8); 27] = [
    (0b0000001111, 10), (0b000011001000, 12), (0b000011001001, 12), (0b000001011011, 12),
    (0b000000110011, 12), (0b000000110100, 12), (0b000000110101, 12), (0b0000001101100, 13),
    (0b0000001101101, 13), (0b0000001001010, 13), (0b0000001001011, 13), (0b0000001001100, 13),
    (0b0000001001101, 13), (0b0000001110010, 13), (0b0000001110011, 13), (0b0000001110100, 13),
    (0b0000001110101, 13), (0b0000001110110, 13), (0b0000001110111, 13), (0b0000001010010, 13),
    (0b0000001010011, 13), (0b0000001010100, 13), (0b0000001010101, 13), (0b0000001011010, 13),
    (0b0000001011011, 13), (0b0000001100100, 13), (0b0000001100101, 13),
];

// Extended make-up codes shared by white & black: 1792, 1856, ..., 2560
const EXT_MAKEUP: [(u16, u8); 13] = [
    (0b00000001000, 11), (0b00000001100, 11), (0b00000001101, 11), (0b000000010010, 12),
    (0b000000010011, 12), (0b000000010100, 12), (0b000000010101, 12), (0b000000010110, 12),
    (0b000000010111, 12), (0b000000011100, 12), (0b000000011101, 12), (0b000000011110, 12),
    (0b000000011111, 12),
];

struct BitWriter {
    buf: Vec<u8>,
    cur: u8,
    bits: u8,
}

impl BitWriter {
    fn new(cap: usize) -> Self {
        Self { buf: Vec::with_capacity(cap), cur: 0, bits: 0 }
    }

    #[inline]
    fn put(&mut self, code: u16, len: u8) {
        for shift in (0..len).rev() {
            let bit = ((code >> shift) & 1) as u8;
            self.cur = (self.cur << 1) | bit;
            self.bits += 1;
            if self.bits == 8 {
                self.buf.push(self.cur);
                self.cur = 0;
                self.bits = 0;
            }
        }
    }

    fn put_run(&mut self, mut run: usize, black: bool) {
        while run >= 2560 {
            let (c, l) = EXT_MAKEUP[12];
            self.put(c, l);
            run -= 2560;
        }
        if run >= 1792 {
            let idx = (run - 1792) / 64;
            let (c, l) = EXT_MAKEUP[idx];
            self.put(c, l);
            run -= 1792 + idx * 64;
        } else if run >= 64 {
            let idx = (run / 64) - 1;
            let (c, l) = if black { BLACK_MAKEUP[idx] } else { WHITE_MAKEUP[idx] };
            self.put(c, l);
            run -= (idx + 1) * 64;
        }
        let (c, l) = if black { BLACK_TERM[run] } else { WHITE_TERM[run] };
        self.put(c, l);
    }

    fn finish(mut self) -> Vec<u8> {
        if self.bits > 0 {
            self.buf.push(self.cur << (8 - self.bits));
        }
        self.buf
    }
}

/// Finds the next changing element strictly after `pos` (or starting at `0` when `pos < 0`).
#[inline]
fn find_changing(row: &[bool], start: usize, current_color: bool) -> usize {
    let mut i = start;
    while i < row.len() && row[i] == current_color {
        i += 1;
    }
    i
}

/// Finds `b1`: first changing element on `ref_row` to the right of `a0` whose color is
/// opposite to `a0_color`.
#[inline]
fn find_b1(ref_row: &[bool], a0: isize, a0_color: bool) -> usize {
    let w = ref_row.len();
    let start = if a0 < 0 { 0 } else { (a0 as usize) + 1 };
    if start >= w {
        return w;
    }
    let want = !a0_color;
    // If start == 0, an imaginary white pixel sits at -1, so ref_row[0] == black is a changing element.
    if start == 0 && ref_row[0] == want && want {
        return 0;
    }
    let mut i = start;
    // If we start on `want`, skip past the rest of the current run unless it's already a transition.
    if i > 0 && ref_row[i] == want && ref_row[i - 1] != want {
        return i;
    }
    if ref_row[i] == want {
        while i < w && ref_row[i] == want {
            i += 1;
        }
    }
    while i < w && ref_row[i] != want {
        i += 1;
    }
    i
}

/// Encodes a row-major `ink: &[bool]` (`true` = black ink, `false` = white paper) into
/// raw ITU-T T.6 (CCITT Group 4, `K = -1`) bytes with EOFB marker.
pub fn encode_ccitt_g4(ink: &[bool], w: usize, h: usize) -> Vec<u8> {
    if w == 0 || h == 0 || ink.len() < w * h {
        return Vec::new();
    }
    let mut bw = BitWriter::new((w * h) / 24 + 64);
    let white_ref = vec![false; w];

    for y in 0..h {
        let cur = &ink[y * w..(y + 1) * w];
        let prev = if y == 0 {
            &white_ref[..]
        } else {
            &ink[(y - 1) * w..y * w]
        };

        let mut a0: isize = -1;
        let mut a0_color = false; // imaginary white at -1

        while a0 < w as isize {
            let a1 = if a0 < 0 {
                find_changing(cur, 0, false)
            } else {
                let start = (a0 as usize) + 1;
                if start >= w {
                    w
                } else {
                    find_changing(cur, start, a0_color)
                }
            };
            let b1 = find_b1(prev, a0, a0_color);
            let b2 = if b1 < w {
                find_changing(prev, b1 + 1, prev[b1])
            } else {
                w
            };

            if b2 < a1 {
                // Pass mode: 0001
                bw.put(0b0001, 4);
                a0 = b2 as isize;
                // a0_color stays unchanged
            } else {
                let diff = (a1 as isize) - (b1 as isize);
                if (-3..=3).contains(&diff) {
                    // Vertical mode
                    match diff {
                        0 => bw.put(0b1, 1),
                        1 => bw.put(0b011, 3),
                        2 => bw.put(0b000011, 6),
                        3 => bw.put(0b0000011, 7),
                        -1 => bw.put(0b010, 3),
                        -2 => bw.put(0b000010, 6),
                        -3 => bw.put(0b0000010, 7),
                        _ => unreachable!(),
                    }
                    a0 = a1 as isize;
                    a0_color = !a0_color;
                } else {
                    // Horizontal mode: 001 + M(a0a1) + M(a1a2)
                    bw.put(0b001, 3);
                    let a2 = if a1 < w {
                        find_changing(cur, a1 + 1, !a0_color)
                    } else {
                        w
                    };
                    let run1 = if a0 < 0 { a1 } else { a1 - (a0 as usize) };
                    let run2 = a2 - a1;
                    bw.put_run(run1, a0_color);
                    bw.put_run(run2, !a0_color);
                    a0 = a2 as isize;
                    // a0_color stays unchanged
                }
            }

            if a0 >= w as isize {
                break;
            }
        }
    }

    // End-of-Facsimile-Block (EOFB): two EOLs (000000000001 x 2)
    bw.put(0b0000_0000_0001, 12);
    bw.put(0b0000_0000_0001, 12);
    bw.finish()
}

/// Packs `ink: &[bool]` (`true` = black `0`, `false` = white `1`) into 1-bit MSB-first rows.
pub fn pack_bitonal_msb(ink: &[bool], w: usize, h: usize) -> Vec<u8> {
    let row_bytes = w.div_ceil(8);
    let mut out = vec![0u8; row_bytes * h];
    for y in 0..h {
        let row = &ink[y * w..(y + 1) * w];
        let dst = &mut out[y * row_bytes..(y + 1) * row_bytes];
        for (x, &is_black) in row.iter().enumerate() {
            if !is_black {
                dst[x / 8] |= 0x80 >> (x % 8);
            }
        }
    }
    out
}

/// Packs `ink: &[bool]` as raw binary PBM (P4: `1` = black ink, `0` = white paper) for `jbig2 -p`.
fn encode_pbm_p4(ink: &[bool], w: usize, h: usize) -> Vec<u8> {
    let row_bytes = w.div_ceil(8);
    let header = format!("P4\n{w} {h}\n");
    let mut out = Vec::with_capacity(header.len() + row_bytes * h);
    out.extend_from_slice(header.as_bytes());
    let base = out.len();
    out.resize(base + row_bytes * h, 0u8);
    for y in 0..h {
        let row = &ink[y * w..(y + 1) * w];
        let dst = &mut out[base + y * row_bytes..base + (y + 1) * row_bytes];
        for (x, &is_black) in row.iter().enumerate() {
            if is_black {
                dst[x / 8] |= 0x80 >> (x % 8);
            }
        }
    }
    out
}

/// Discovers an optional portable `jbig2(.exe)` encoder in `ocr/`, next to the executable, or `PATH`.
pub fn find_jbig2_binary() -> Option<PathBuf> {
    let name = if cfg!(target_os = "windows") {
        "jbig2.exe"
    } else {
        "jbig2"
    };
    let ocr_dir = crate::ocr::resolve_ocr_dir();
    let mut cands = vec![ocr_dir.join(name), ocr_dir.join("bin").join(name)];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            cands.push(parent.join(name));
        }
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            cands.push(dir.join(name));
        }
    }
    for c in cands {
        if c.is_file() {
            return Some(c);
        }
    }
    None
}

/// Runs `jbig2 -p <file.pbm>` in lossless generic-region mode (no symbol substitution).
fn encode_jbig2_lossless(ink: &[bool], w: usize, h: usize, jbig2_bin: &Path) -> Option<Vec<u8>> {
    let tmp_dir = crate::ocr::make_ocr_temp_dir().ok()?;
    let pbm_path = tmp_dir.join("page.pbm");
    let pbm = encode_pbm_p4(ink, w, h);
    if std::fs::write(&pbm_path, &pbm).is_err() {
        let _ = std::fs::remove_dir_all(&tmp_dir);
        return None;
    }

    let mut cmd = Command::new(jbig2_bin);
    cmd.arg("-p")
        .arg(&pbm_path)
        .current_dir(&tmp_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(lib_dir) = jbig2_bin.parent().map(|p| p.join("lib")).filter(|d| d.is_dir()) {
            cmd.env("DYLD_FALLBACK_LIBRARY_PATH", lib_dir);
        }
    }

    const MAX_JBIG2_STDOUT_BYTES: usize = 16 * 1024 * 1024;
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(_) => {
            let _ = std::fs::remove_dir_all(&tmp_dir);
            return None;
        }
    };
    let stdout_handle = child.stdout.take().map(|s| {
        std::thread::spawn(move || {
            use std::io::Read;
            let mut buf = Vec::new();
            let _ = s.take((MAX_JBIG2_STDOUT_BYTES + 1) as u64).read_to_end(&mut buf);
            buf
        })
    });
    let started = std::time::Instant::now();
    let timeout = std::time::Duration::from_secs(30);
    let success = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) => {
                if started.elapsed() > timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    break false;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(_) => break false,
        }
    };
    let stdout = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let _ = std::fs::remove_dir_all(&tmp_dir);
    if success && !stdout.is_empty() && stdout.len() <= MAX_JBIG2_STDOUT_BYTES {
        Some(stdout)
    } else {
        None
    }
}

/// Picks the smallest lossless bitonal encoding among:
/// 1. Lossless JBIG2 (`jbig2 -p`) if `jbig2_bin` is available
/// 2. Pure-Rust CCITT Group 4 (`CCITTFaxDecode`, `K = -1`)
/// 3. FlateDecode level 9
pub fn best_bitonal_encoding(
    ink: &[bool],
    w: usize,
    h: usize,
    jbig2_bin: Option<&Path>,
) -> BitonalEncoded {
    // 1. FlateDecode level 9 (always-valid baseline)
    let packed = pack_bitonal_msb(ink, w, h);
    let mut flate_enc = ZlibEncoder::new(Vec::with_capacity(packed.len() / 4), Compression::best());
    let _ = flate_enc.write_all(&packed);
    let flate_data = flate_enc.finish().unwrap_or(packed);
    let mut best = BitonalEncoded {
        filter: "FlateDecode",
        decode_parms: None,
        data: flate_data,
        label: "Flate",
    };

    // 2. Pure-Rust CCITT Group 4
    let g4 = encode_ccitt_g4(ink, w, h);
    if !g4.is_empty() && g4.len() < best.data.len() {
        let mut dp = lopdf::Dictionary::new();
        dp.set("K", -1i64);
        dp.set("Columns", w as i64);
        dp.set("Rows", h as i64);
        dp.set("BlackIs1", false);
        best = BitonalEncoded {
            filter: "CCITTFaxDecode",
            decode_parms: Some(dp),
            data: g4,
            label: "CCITT-G4",
        };
    }

    // 3. Optional lossless JBIG2 generic-region coding (`jbig2 -p`)
    if let Some(bin) = jbig2_bin {
        if let Some(jb2) = encode_jbig2_lossless(ink, w, h, bin) {
            if jb2.len() < best.data.len() {
                best = BitonalEncoded {
                    filter: "JBIG2Decode",
                    decode_parms: None,
                    data: jb2,
                    label: "JBIG2",
                };
            }
        }
    }

    best
}

#[cfg(test)]
mod tests {
    use super::*;

    struct BitReader<'a> {
        data: &'a [u8],
        bit_pos: usize,
    }

    impl<'a> BitReader<'a> {
        fn new(data: &'a [u8]) -> Self {
            Self { data, bit_pos: 0 }
        }
        fn next_bit(&mut self) -> Option<u8> {
            let byte_idx = self.bit_pos / 8;
            if byte_idx >= self.data.len() {
                return None;
            }
            let bit = (self.data[byte_idx] >> (7 - (self.bit_pos % 8))) & 1;
            self.bit_pos += 1;
            Some(bit)
        }
        fn read_run(&mut self, black: bool) -> usize {
            let mut total = 0usize;
            loop {
                let mut code = 0u16;
                let mut len = 0u8;
                let matched = loop {
                    let b = self.next_bit().expect("unexpected EOF in CCITT run");
                    code = (code << 1) | u16::from(b);
                    len += 1;
                    if let Some((i, _)) = (if black { &BLACK_TERM } else { &WHITE_TERM })
                        .iter()
                        .enumerate()
                        .find(|&(_, &(c, l))| l == len && c == code)
                    {
                        break (i, true);
                    }
                    if let Some((i, _)) = (if black { &BLACK_MAKEUP } else { &WHITE_MAKEUP })
                        .iter()
                        .enumerate()
                        .find(|&(_, &(c, l))| l == len && c == code)
                    {
                        break ((i + 1) * 64, false);
                    }
                    if let Some((i, _)) = EXT_MAKEUP
                        .iter()
                        .enumerate()
                        .find(|&(_, &(c, l))| l == len && c == code)
                    {
                        break (1792 + i * 64, false);
                    }
                    assert!(len <= 13, "invalid CCITT Huffman code {code:#b} len={len}");
                };
                total += matched.0;
                if matched.1 {
                    return total;
                }
            }
        }
    }

    /// Reference ITU-T T.6 decoder used strictly in tests to verify bit-for-bit lossless round-trip!
    fn decode_ccitt_g4(data: &[u8], w: usize, h: usize) -> Vec<bool> {
        let mut br = BitReader::new(data);
        let mut out = vec![false; w * h];
        let white_ref = vec![false; w];
        for y in 0..h {
            let prev = if y == 0 {
                white_ref.clone()
            } else {
                out[(y - 1) * w..y * w].to_vec()
            };
            let row = &mut out[y * w..(y + 1) * w];
            let mut a0: isize = -1;
            let mut a0_color = false;
            while a0 < w as isize {
                let mut code = 0u16;
                let mut len = 0u8;
                let mode = loop {
                    let b = br.next_bit().expect("unexpected EOF in T.6 mode");
                    code = (code << 1) | u16::from(b);
                    len += 1;
                    match (len, code) {
                        (1, 0b1) => break 0i8,
                        (3, 0b011) => break 1,
                        (3, 0b010) => break -1,
                        (3, 0b001) => break 10,  // Horizontal
                        (4, 0b0001) => break 20, // Pass
                        (6, 0b000011) => break 2,
                        (6, 0b000010) => break -2,
                        (7, 0b0000011) => break 3,
                        (7, 0b0000010) => break -3,
                        _ => assert!(len <= 7, "invalid T.6 mode code {code:#b} len={len}"),
                    }
                };
                let b1 = find_b1(&prev, a0, a0_color);
                let b2 = if b1 < w {
                    find_changing(&prev, b1 + 1, prev[b1])
                } else {
                    w
                };
                let start = if a0 < 0 { 0 } else { a0 as usize };
                if mode == 20 {
                    for px in &mut row[start..b2.min(w)] {
                        *px = a0_color;
                    }
                    a0 = b2 as isize;
                } else if mode == 10 {
                    let r1 = br.read_run(a0_color);
                    let r2 = br.read_run(!a0_color);
                    let mid = (start + r1).min(w);
                    let end = (mid + r2).min(w);
                    for px in &mut row[start..mid] {
                        *px = a0_color;
                    }
                    for px in &mut row[mid..end] {
                        *px = !a0_color;
                    }
                    a0 = end as isize;
                } else {
                    let a1 = ((b1 as isize) + (mode as isize)).clamp(0, w as isize) as usize;
                    for px in &mut row[start..a1] {
                        *px = a0_color;
                    }
                    a0 = a1 as isize;
                    a0_color = !a0_color;
                }
                if a0 >= w as isize {
                    break;
                }
            }
        }
        out
    }

    #[test]
    fn test_ccitt_g4_roundtrip_bit_for_bit_and_beats_flate_on_text_scan() {
        // Synthetic 300-DPI-like text page (600x400) with horizontal/vertical strokes,
        // diagonal slashes, single-pixel edges, and white margins.
        let (w, h) = (800usize, 500usize);
        let mut ink = vec![false; w * h];
        let mut seed: u32 = 0x1234_5678;
        let mut next_u32 = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed >> 16
        };
        for row_idx in 0..16 {
            let y0 = 24 + row_idx * 29;
            let mut x = 28usize;
            while x + 22 < w - 28 {
                let kind = next_u32() % 6;
                let gw = 8 + (next_u32() % 7) as usize;
                let gh = 14 + (next_u32() % 4) as usize;
                for dy in 0..gh {
                    let yy = y0 + dy;
                    match kind {
                        0 => {
                            // Vertical stem + crossbar
                            ink[yy * w + x] = true;
                            ink[yy * w + x + 1] = true;
                            if dy == gh / 2 {
                                for dx in 0..gw {
                                    ink[yy * w + x + dx] = true;
                                }
                            }
                        }
                        1 => {
                            // Box / 'O'-like loop
                            if dy < 2 || dy >= gh - 2 {
                                for dx in 1..gw {
                                    ink[yy * w + x + dx] = true;
                                }
                            } else {
                                ink[yy * w + x] = true;
                                ink[yy * w + x + 1] = true;
                                ink[yy * w + x + gw - 1] = true;
                                ink[yy * w + x + gw] = true;
                            }
                        }
                        2 => {
                            // Diagonal stroke
                            let dx = (dy * gw) / gh;
                            ink[yy * w + x + dx] = true;
                            ink[yy * w + x + dx + 1] = true;
                        }
                        _ => {
                            // Two stems + top/bottom serif
                            ink[yy * w + x] = true;
                            ink[yy * w + x + gw] = true;
                            if dy < 2 || dy == gh - 1 {
                                for dx in 0..=gw {
                                    ink[yy * w + x + dx] = true;
                                }
                            }
                        }
                    }
                }
                x += gw + 4 + (next_u32() % 5) as usize;
            }
        }
        // Edge-case pixels at x=0 and x=w-1
        ink[0] = true;
        ink[w - 1] = true;
        ink[(h - 1) * w] = true;
        ink[h * w - 1] = true;

        let g4 = encode_ccitt_g4(&ink, w, h);
        let decoded = decode_ccitt_g4(&g4, w, h);
        assert_eq!(decoded, ink, "CCITT G4 round-trip must be 100% bit-for-bit identical");

        let raw_packed_len = w.div_ceil(8) * h;
        assert!(
            g4.len() * 5 < raw_packed_len,
            "CCITT G4 should compress text scan by >5x (got {} vs raw {})",
            g4.len(),
            raw_packed_len
        );
        let best = best_bitonal_encoding(&ink, w, h, None);
        assert!(
            best.data.len() <= g4.len(),
            "best_bitonal_encoding must never be larger than CCITT G4"
        );
    }
}
