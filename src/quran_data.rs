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
            for a in &s.ayahs {
                assert!(!a.ar.is_empty());
                assert!(!a.en_trans.is_empty());
                assert!(!a.en_tafsir.is_empty());
                assert!(!a.bn_trans.is_empty());
                assert!(!a.bn_tafsir.is_empty());
            }
        }
        let d = daily_surah_num(2026, 11, 28, &surahs);
        assert!((78..=114).contains(&d));
    }
}
