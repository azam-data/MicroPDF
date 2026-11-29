//! Offline Ampara (Juz 30, Surahs 78–114) Quran dataset.
//!
//! Embedded as a ~67 KB zlib-compressed asset and decompressed only when the
//! Quran Landing Page is active (zero idle RAM when not viewing it).

use flate2::read::ZlibDecoder;
use std::io::Read;

static AMPARA_BIN_Z: &[u8] = include_bytes!("../assets/ampara_juz30.bin.z");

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

pub fn load_ampara_surahs() -> Vec<QuranSurah> {
    let mut decoder = ZlibDecoder::new(AMPARA_BIN_Z);
    let mut text = String::new();
    if decoder.read_to_string(&mut text).is_err() {
        return Vec::new();
    }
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
                    last.ayahs.push(QuranAyah {
                        num,
                        ar: unesc(parts[1]),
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

    #[test]
    fn ampara_loads_all_37_surahs_and_564_ayahs() {
        let surahs = load_ampara_surahs();
        assert_eq!(surahs.len(), 37);
        assert_eq!(surahs.first().unwrap().num, 78);
        assert_eq!(surahs.last().unwrap().num, 114);
        let total_ayahs: usize = surahs.iter().map(|s| s.ayahs.len()).sum();
        assert_eq!(total_ayahs, 564);
        for s in &surahs {
            assert!(!s.tafsir_groups(false).is_empty(), "Missing EN tafsir for surah {}", s.num);
            assert!(!s.tafsir_groups(true).is_empty(), "Missing BN tafsir for surah {}", s.num);
            for (i, a) in s.ayahs.iter().enumerate() {
                assert!(!a.ar.is_empty());
                assert!(!a.en_trans.is_empty());
                assert!(!a.bn_trans.is_empty());
                assert!(!s.tafsir_for_ayah(i, false).is_empty(), "Missing EN tafsir for {}:{}", s.num, a.num);
                assert!(!s.tafsir_for_ayah(i, true).is_empty(), "Missing BN tafsir for {}:{}", s.num, a.num);
            }
        }
        let d = daily_surah_num(2026, 11, 28, &surahs);
        assert!((78..=114).contains(&d));
    }
}
