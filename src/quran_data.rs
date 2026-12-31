//! Offline Ampara (Juz 30, Surahs 78–114) Quran dataset.
//!
//! Hybrid loader (N13):
//! - Built-in pack: Tanzil Project Uthmani Arabic (CC-BY 3.0), Rowwad English
//!   translation & Dr. Abu Bakr Zakaria Bangla translation + detailed Tafsir
//!   (+ Al-Mukhtasar fallback) via QuranEnc.com, and Abdullah Yusuf Ali's
//!   1934–1938 original English commentary (Public Domain).
//! - External portable override: if `ampara_juz30.bin.z` or `ampara_juz30.txt` is
//!   placed next to the executable (or in the OS config folder, or imported via the
//!   Quran tab's `Import Pack...` button), MicroPDF loads it instead.
//!
//! Decompressed only when the Quran Landing Page is active (zero idle RAM).

use flate2::read::ZlibDecoder;
use std::io::Read;
use std::path::{Path, PathBuf};

static AMPARA_BIN_Z: &[u8] = include_bytes!("../assets/ampara_juz30.bin.z");

pub const EXTERNAL_PACK_ZLIB: &str = "ampara_juz30.bin.z";
pub const EXTERNAL_PACK_PLAIN: &str = "ampara_juz30.txt";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuranDatasetSource {
    BuiltIn,
    External(PathBuf),
}

#[derive(Clone, Debug)]
pub struct QuranAyah {
    pub num: u16,
    pub ar: String,
    pub en_trans: String,
    pub en_tafsir: String,
    pub bn_trans: String,
    pub bn_tafsir: String,
}

#[derive(Clone, Debug)]
pub struct QuranSurah {
    pub num: u8,
    pub name_ar: String,
    pub name_en: String,
    pub meaning_en: String,
    #[allow(dead_code)]
    pub revelation: String,
    pub ayahs: Vec<QuranAyah>,
}

impl QuranSurah {
    /// Returns true if any ayah in this surah contains Bangla translation text.
    pub fn has_bangla_trans(&self) -> bool {
        self.ayahs.iter().any(|a| !a.bn_trans.trim().is_empty())
    }

    /// Returns `(start_idx, end_idx_inclusive, text)` for each non-empty tafsir group.
    /// Ibn Kathir frequently explains a consecutive range of ayahs under the first ayah of the group.
    pub fn tafsir_groups(&self, is_bn: bool) -> Vec<(usize, usize, &str)> {
        let mut starts: Vec<(usize, &str)> = Vec::new();
        for (i, a) in self.ayahs.iter().enumerate() {
            let txt = if is_bn { a.bn_tafsir.as_str() } else { a.en_tafsir.as_str() };
            if !txt.is_empty() {
                starts.push((i, txt));
            }
        }
        let n = self.ayahs.len();
        let mut groups = Vec::with_capacity(starts.len());
        for (gi, &(start, txt)) in starts.iter().enumerate() {
            let end = if gi + 1 < starts.len() {
                starts[gi + 1].0.saturating_sub(1)
            } else {
                n.saturating_sub(1)
            };
            groups.push((start, end.max(start), txt));
        }
        groups
    }

    /// Returns the lead ayah index of the tafsir group covering `ayah_idx`.
    pub fn tafsir_group_start(&self, ayah_idx: usize, is_bn: bool) -> usize {
        if self.ayahs.is_empty() {
            return 0;
        }
        let idx = ayah_idx.min(self.ayahs.len() - 1);
        for i in (0..=idx).rev() {
            let txt = if is_bn {
                self.ayahs[i].bn_tafsir.as_str()
            } else {
                self.ayahs[i].en_tafsir.as_str()
            };
            if !txt.is_empty() {
                return i;
            }
        }
        0
    }

    /// Returns the tafsir text covering `ayah_idx` (resolving grouped commentaries).
    #[allow(dead_code)]
    pub fn tafsir_for_ayah(&self, ayah_idx: usize, is_bn: bool) -> &str {
        if self.ayahs.is_empty() {
            return "";
        }
        let start = self.tafsir_group_start(ayah_idx, is_bn);
        let txt = if is_bn {
            self.ayahs[start].bn_tafsir.as_str()
        } else {
            self.ayahs[start].en_tafsir.as_str()
        };
        if !txt.is_empty() {
            return txt;
        }
        // Fallback to first non-empty tafsir in the surah if ayah 0 was empty
        self.ayahs
            .iter()
            .map(|a| if is_bn { a.bn_tafsir.as_str() } else { a.en_tafsir.as_str() })
            .find(|t| !t.is_empty())
            .unwrap_or("")
    }
}

fn unesc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('\\') => out.push('\\'),
                Some('p') => out.push('|'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Parses an Ampara dataset from either zlib-compressed bytes (`ampara_juz30.bin.z`)
/// or uncompressed UTF-8 text (`ampara_juz30.txt`). Returns an empty `Vec` on error.
pub fn parse_ampara_bytes(raw: &[u8]) -> Vec<QuranSurah> {
    let mut text = String::new();
    let mut decoder = ZlibDecoder::new(raw);
    if decoder.read_to_string(&mut text).is_err() {
        text.clear();
        match std::str::from_utf8(raw) {
            Ok(s) => text.push_str(s.trim_start_matches('\u{feff}')),
            Err(_) => return Vec::new(),
        }
    }
    parse_ampara_text(&text)
}

/// Strips a leading Basmalah prefix from Ayah 1 of non-Fatihah surahs (Tanzil datasets
/// embed Bismillah at the start of Ayah 1, while MicroPDF renders Bismillah once in the
/// centered surah header).
fn strip_leading_bismillah(surah_num: u8, ayah_num: u16, ar: String) -> String {
    if surah_num == 1 || ayah_num != 1 {
        return ar;
    }
    const PREFIXES: [&str; 4] = [
        "بِسْمِ ٱللَّهِ ٱلرَّحْمَٰنِ ٱلرَّحِيمِ",
        "بِسْمِ اللَّهِ الرَّحْمَٰنِ الرَّحِيمِ",
        "بِسْمِ اللهِ الرَّحْمٰنِ الرَّحِيْمِ",
        "بسم الله الرحمن الرحيم",
    ];
    let trimmed = ar.trim_start();
    for prefix in PREFIXES {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            let cleaned = rest.trim_start();
            if !cleaned.is_empty() {
                return cleaned.to_string();
            }
        }
    }
    ar
}

pub fn parse_ampara_text(text: &str) -> Vec<QuranSurah> {
    let mut surahs: Vec<QuranSurah> = Vec::with_capacity(37);
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("S|") {
            let parts: Vec<&str> = rest.splitn(5, '|').collect();
            if parts.len() == 5 {
                let num = parts[0].parse::<u8>().unwrap_or(0);
                surahs.push(QuranSurah {
                    num,
                    name_ar: unesc(parts[1]),
                    name_en: unesc(parts[2]),
                    meaning_en: unesc(parts[3]),
                    revelation: unesc(parts[4]),
                    ayahs: Vec::new(),
                });
            }
        } else if let Some(rest) = line.strip_prefix("A|") {
            let parts: Vec<&str> = rest.splitn(6, '|').collect();
            if parts.len() == 6 {
                if let Some(last) = surahs.last_mut() {
                    let num = parts[0].parse::<u16>().unwrap_or(1);
                    let ar = strip_leading_bismillah(last.num, num, unesc(parts[1]));
                    last.ayahs.push(QuranAyah {
                        num,
                        ar,
                        en_trans: unesc(parts[2]),
                        en_tafsir: unesc(parts[3]),
                        bn_trans: unesc(parts[4]),
                        bn_tafsir: unesc(parts[5]),
                    });
                }
            }
        }
    }
    surahs
}

/// Loads the built-in open-licensed Ampara dataset (Tanzil Uthmani + Pickthall English).
pub fn load_ampara_surahs() -> Vec<QuranSurah> {
    parse_ampara_bytes(AMPARA_BIN_Z)
}

/// Loads an external Ampara pack from a specific file path (`.bin.z` or `.txt`).
pub fn load_ampara_from_path(path: &Path) -> Result<Vec<QuranSurah>, String> {
    let raw = std::fs::read(path).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    let surahs = parse_ampara_bytes(&raw);
    if surahs.is_empty() || !surahs.iter().any(|s| !s.ayahs.is_empty()) {
        return Err(format!(
            "{} is not a valid MicroPDF Ampara pack (no Surahs/Ayahs found).",
            path.display()
        ));
    }
    Ok(surahs)
}

/// Hybrid loader: checks `search_dirs` in priority order for `ampara_juz30.bin.z` or
/// `ampara_juz30.txt`; falls back to the built-in open-licensed pack if none exists.
pub fn load_ampara_with_override(search_dirs: &[PathBuf]) -> (Vec<QuranSurah>, QuranDatasetSource) {
    for dir in search_dirs {
        for fname in [EXTERNAL_PACK_ZLIB, EXTERNAL_PACK_PLAIN] {
            let candidate = dir.join(fname);
            if candidate.is_file() {
                if let Ok(surahs) = load_ampara_from_path(&candidate) {
                    return (surahs, QuranDatasetSource::External(candidate));
                }
            }
        }
    }
    (load_ampara_surahs(), QuranDatasetSource::BuiltIn)
}

/// Deterministic daily surah number (78..=114) from `(year, month, day)`.
pub fn daily_surah_num(year: i32, month: u8, day: u8, surahs: &[QuranSurah]) -> u8 {
    if surahs.is_empty() {
        return 94;
    }
    let key = format!("{year:04}-{month:02}-{day:02}");
    let mut hash: u32 = 2166136261;
    for b in key.bytes() {
        hash ^= b as u32;
        hash = hash.wrapping_mul(16777619);
    }
    surahs[(hash as usize) % surahs.len()].num
}

pub fn to_arabic_digits(n: usize) -> String {
    const DIGITS: [char; 10] = ['٠', '١', '٢', '٣', '٤', '٥', '٦', '٧', '٨', '٩'];
    n.to_string()
        .chars()
        .map(|c| c.to_digit(10).map(|d| DIGITS[d as usize]).unwrap_or(c))
        .collect()
}

/// Returns `(revelation_order, madinah_mushaf_page)` for Ampara Surahs 78..=114.
pub fn surah_revelation_and_page(surah_num: u8) -> (u8, u16) {
    match surah_num {
        78 => (80, 582),
        79 => (81, 583),
        80 => (24, 585),
        81 => (7, 586),
        82 => (82, 587),
        83 => (86, 587),
        84 => (83, 589),
        85 => (27, 590),
        86 => (36, 591),
        87 => (8, 591),
        88 => (68, 592),
        89 => (10, 593),
        90 => (35, 594),
        91 => (26, 595),
        92 => (9, 595),
        93 => (11, 596),
        94 => (12, 596),
        95 => (28, 597),
        96 => (1, 597),
        97 => (25, 598),
        98 => (100, 598),
        99 => (93, 599),
        100 => (14, 599),
        101 => (30, 600),
        102 => (16, 600),
        103 => (13, 601),
        104 => (32, 601),
        105 => (19, 601),
        106 => (29, 602),
        107 => (17, 602),
        108 => (15, 602),
        109 => (18, 603),
        110 => (114, 603),
        111 => (6, 603),
        112 => (22, 604),
        113 => (20, 604),
        114 => (21, 604),
        _ => (1, 604),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::ZlibEncoder;
    use flate2::Compression;
    use std::io::Write;

    #[test]
    fn ampara_loads_all_37_surahs_and_564_ayahs() {
        let surahs = load_ampara_surahs();
        assert_eq!(surahs.len(), 37);
        assert_eq!(surahs.first().unwrap().num, 78);
        assert_eq!(surahs.last().unwrap().num, 114);
        let total_ayahs: usize = surahs.iter().map(|s| s.ayahs.len()).sum();
        assert_eq!(total_ayahs, 564);
        for s in &surahs {
            assert!(
                s.ayahs.iter().any(|a| !a.en_tafsir.is_empty()),
                "Missing EN commentary for Surah {}",
                s.num
            );
            for a in &s.ayahs {
                assert!(!a.ar.is_empty(), "Missing Arabic for {}:{}", s.num, a.num);
                if s.num != 1 && a.num == 1 {
                    assert!(
                        !a.ar.starts_with("بِسْمِ"),
                        "Duplicate Bismillah still attached to {}:1 -> {}",
                        s.num,
                        a.ar
                    );
                }
                assert!(!a.en_trans.is_empty(), "Missing EN trans for {}:{}", s.num, a.num);
                assert!(!a.bn_trans.is_empty(), "Missing BN trans for {}:{}", s.num, a.num);
                assert!(!a.bn_tafsir.is_empty(), "Missing BN tafsir for {}:{}", s.num, a.num);
            }
        }
        let d = daily_surah_num(2026, 11, 28, &surahs);
        assert!((78..=114).contains(&d));
    }

    #[test]
    fn external_override_loads_zlib_and_plain_packs() {
        let dir = std::env::temp_dir().join(format!("micropdf_quran_override_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Empty search dir falls back to BuiltIn
        let (built_in, src) = load_ampara_with_override(&[dir.clone()]);
        assert_eq!(src, QuranDatasetSource::BuiltIn);
        assert_eq!(built_in.len(), 37);

        let sample = "# comment\nS|108|الكوثر|Al-Kawthar|The Abundance|Makkah\n\
            A|1|إِنَّا أَعْطَيْنَاكَ الْكَوْثَرَ|Indeed, We have granted you Al-Kawthar.|English tafsir text.|নিশ্চয় আমি তোমাকে কাওসার দান করেছি।|বাংলা তাফসীর পাঠ্য।\n";

        // Plain-text override
        let txt_path = dir.join(EXTERNAL_PACK_PLAIN);
        std::fs::write(&txt_path, sample).unwrap();
        let (plain_surahs, src_txt) = load_ampara_with_override(&[dir.clone()]);
        assert_eq!(src_txt, QuranDatasetSource::External(txt_path.clone()));
        assert_eq!(plain_surahs.len(), 1);
        assert!(plain_surahs[0].has_bangla_trans());
        assert_eq!(plain_surahs[0].tafsir_for_ayah(0, false), "English tafsir text.");
        assert_eq!(plain_surahs[0].tafsir_for_ayah(0, true), "বাংলা তাফসীর পাঠ্য।");

        // Zlib override takes precedence over plain-text
        let zlib_path = dir.join(EXTERNAL_PACK_ZLIB);
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(sample.as_bytes()).unwrap();
        std::fs::write(&zlib_path, enc.finish().unwrap()).unwrap();
        let (z_surahs, src_z) = load_ampara_with_override(&[dir.clone()]);
        assert_eq!(src_z, QuranDatasetSource::External(zlib_path));
        assert_eq!(z_surahs.len(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
