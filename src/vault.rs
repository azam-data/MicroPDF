//! Portable, password-encrypted personal vault (`micropdf_vault.enc`).
//!
//! Uses Argon2id (32 MiB, 2 passes, 1 lane) to derive a 64-byte master secret
//! split into a 32-byte ChaCha20 encryption key and a 32-byte HMAC-SHA256 key.
//! All parameters (`m_cost`, `t_cost`, `p_cost`, `salt`, `nonce`) are stored in
//! the self-contained file header, so copying `micropdf_vault.enc` to any other
//! PC opens seamlessly with the user's password.

use crate::config_crypto::{
    chacha20_xor_in_place, constant_time_eq, fill_os_random, generate_nonce, hmac_sha256,
    zeroize_bytes,
};
use anyhow::{Context, Result, bail};
use argon2::{Algorithm, Argon2, Params, Version};
use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::path::Path;

const VAULT_MAGIC: &[u8; 8] = b"MPDFVLT1";
const VAULT_VERSION: u8 = 1;
const DEFAULT_M_COST_KIB: u32 = 32_768; // 32 MiB temporary during KDF, freed immediately
const DEFAULT_T_COST: u32 = 2;
const DEFAULT_P_COST: u32 = 1;
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 32;
const HEADER_LEN: usize = 8 + 1 + 4 + 4 + 4 + SALT_LEN; // 37 bytes
const MAX_VAULT_PLAIN_BYTES: u64 = 32 * 1024 * 1024; // 32 MiB decompressed cap

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CalcMethod {
    Mwl,
    Isna,
    Karachi,
    UmmAlQura,
    Egyptian,
}

impl CalcMethod {
    pub const ALL: [Self; 5] = [
        Self::Mwl,
        Self::Isna,
        Self::Karachi,
        Self::UmmAlQura,
        Self::Egyptian,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Mwl => "MWL (18° / 17°)",
            Self::Isna => "ISNA (15° / 15°)",
            Self::Karachi => "Karachi (18° / 18°)",
            Self::UmmAlQura => "Umm al-Qura (18.5° / 90m)",
            Self::Egyptian => "Egyptian (19.5° / 17.5°)",
        }
    }

    pub fn to_code(self) -> &'static str {
        match self {
            Self::Mwl => "mwl",
            Self::Isna => "isna",
            Self::Karachi => "karachi",
            Self::UmmAlQura => "umm",
            Self::Egyptian => "egypt",
        }
    }

    pub fn from_code(s: &str) -> Self {
        match s.trim() {
            "isna" => Self::Isna,
            "karachi" => Self::Karachi,
            "umm" => Self::UmmAlQura,
            "egypt" => Self::Egyptian,
            _ => Self::Mwl,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Mazhab {
    Shafi,
    Hanafi,
}

impl Mazhab {
    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            Self::Shafi => "Shafi / Maliki / Hanbali",
            Self::Hanafi => "Hanafi",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Shafi => "Shafi",
            Self::Hanafi => "Hanafi",
        }
    }

    pub fn to_code(self) -> &'static str {
        match self {
            Self::Shafi => "shafi",
            Self::Hanafi => "hanafi",
        }
    }

    pub fn from_code(s: &str) -> Self {
        match s.trim() {
            "hanafi" => Self::Hanafi,
            _ => Self::Shafi,
        }
    }
}

/// Daylight Saving Time handling for offline prayer-time calculation (R3).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DstMode {
    /// Automatically follow the OS timezone offset when it matches `city.tz_offset_min + 60`.
    Auto,
    /// Always apply +1 hour DST.
    On,
    /// Never apply DST.
    Off,
}

impl DstMode {
    pub fn next(self) -> Self {
        match self {
            Self::Auto => Self::On,
            Self::On => Self::Off,
            Self::Off => Self::Auto,
        }
    }

    pub fn to_code(self) -> &'static str {
        match self {
            Self::Off => "0",
            Self::On => "1",
            Self::Auto => "auto",
        }
    }

    pub fn from_code(s: &str) -> Self {
        match s.trim() {
            "1" | "on" => Self::On,
            "0" | "off" => Self::Off,
            _ => Self::Auto,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PrayerConfig {
    pub country: String,
    pub city: String,
    pub lat: f64,
    pub lon: f64,
    pub tz_offset_min: i32,
    pub dst_mode: DstMode,
    pub method: CalcMethod,
    pub mazhab: Mazhab,
}

impl Default for PrayerConfig {
    fn default() -> Self {
        Self {
            country: "Bangladesh".to_string(),
            city: "Dhaka".to_string(),
            lat: 23.8103,
            lon: 90.4125,
            tz_offset_min: 360,
            dst_mode: DstMode::Auto,
            method: CalcMethod::Karachi,
            mazhab: Mazhab::Hanafi,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum TodoPriority {
    Emergency,
    High,
    Medium,
    Low,
}

impl TodoPriority {
    pub const ALL: [Self; 4] = [Self::Emergency, Self::High, Self::Medium, Self::Low];

    pub fn label(self) -> &'static str {
        match self {
            Self::Emergency => "Emergency",
            Self::High => "High",
            Self::Medium => "Medium",
            Self::Low => "Low",
        }
    }

    pub fn short_letter(self) -> &'static str {
        match self {
            Self::Emergency => "E",
            Self::High => "H",
            Self::Medium => "M",
            Self::Low => "L",
        }
    }

    pub fn to_code(self) -> &'static str {
        match self {
            Self::Emergency => "emerg",
            Self::High => "high",
            Self::Medium => "med",
            Self::Low => "low",
        }
    }

    pub fn from_code(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "emerg" | "emergency" => Self::Emergency,
            "high" => Self::High,
            "low" => Self::Low,
            _ => Self::Medium,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TodoRecurrence {
    None,
    Daily,
    Weekly,
    Biweekly,
    Monthly,
    Quarterly,
    HalfYearly,
    Yearly,
    EveryNDays(u16),
}

impl TodoRecurrence {
    pub fn is_recurring(self) -> bool {
        !matches!(self, Self::None)
    }

    pub fn label(self) -> String {
        match self {
            Self::None => "Not recurring".to_string(),
            Self::Daily => "Daily".to_string(),
            Self::Weekly => "Weekly".to_string(),
            Self::Biweekly => "Biweekly".to_string(),
            Self::Monthly => "Monthly".to_string(),
            Self::Quarterly => "Quarterly".to_string(),
            Self::HalfYearly => "Half-Yearly".to_string(),
            Self::Yearly => "Yearly".to_string(),
            Self::EveryNDays(n) => format!("Every {} days", n.max(1)),
        }
    }

    pub fn to_code(self) -> String {
        match self {
            Self::None => "none".to_string(),
            Self::Daily => "daily".to_string(),
            Self::Weekly => "weekly".to_string(),
            Self::Biweekly => "biweekly".to_string(),
            Self::Monthly => "monthly".to_string(),
            Self::Quarterly => "quarterly".to_string(),
            Self::HalfYearly => "halfyearly".to_string(),
            Self::Yearly => "yearly".to_string(),
            Self::EveryNDays(n) => format!("days:{}", n.clamp(1, 3650)),
        }
    }

    pub fn from_code(s: &str) -> Self {
        let low = s.trim().to_ascii_lowercase();
        match low.as_str() {
            "daily" => Self::Daily,
            "weekly" => Self::Weekly,
            "biweekly" => Self::Biweekly,
            "monthly" => Self::Monthly,
            "quarterly" => Self::Quarterly,
            "halfyearly" | "half_yearly" | "half-yearly" => Self::HalfYearly,
            "yearly" => Self::Yearly,
            _ => {
                if let Some(rest) = low.strip_prefix("days:") {
                    if let Ok(n) = rest.parse::<u16>() {
                        return Self::EveryNDays(n.clamp(1, 3650));
                    }
                }
                Self::None
            }
        }
    }

    /// Computes the next deadline `YYYY-MM-DD` from `base_ymd` (falling back to `fallback_ymd` if empty/invalid).
    pub fn next_deadline(self, base_ymd: &str, fallback_ymd: &str) -> String {
        let src = if parse_ymd_strict(base_ymd).is_some() {
            base_ymd
        } else {
            fallback_ymd
        };
        let Some((y, m, d)) = parse_ymd_strict(src) else {
            return fallback_ymd.to_string();
        };
        match self {
            Self::None => src.to_string(),
            Self::Daily => add_days_ymd(src, 1).unwrap_or_else(|| src.to_string()),
            Self::Weekly => add_days_ymd(src, 7).unwrap_or_else(|| src.to_string()),
            Self::Biweekly => add_days_ymd(src, 14).unwrap_or_else(|| src.to_string()),
            Self::Monthly => format_ymd_tuple(add_months_civil(y, m, d, 1)),
            Self::Quarterly => format_ymd_tuple(add_months_civil(y, m, d, 3)),
            Self::HalfYearly => format_ymd_tuple(add_months_civil(y, m, d, 6)),
            Self::Yearly => format_ymd_tuple(add_months_civil(y, m, d, 12)),
            Self::EveryNDays(n) => {
                add_days_ymd(src, i64::from(n.clamp(1, 3650))).unwrap_or_else(|| src.to_string())
            }
        }
    }
}

/// Parses `"YYYY-MM-DD"` strictly, validating year, month (1..=12), and day (1..=days_in_month).
pub fn parse_ymd_strict(s: &str) -> Option<(i32, u32, u32)> {
    let t = s.trim();
    let mut it = t.split('-');
    let y: i32 = it.next()?.parse().ok()?;
    let m: u32 = it.next()?.parse().ok()?;
    let d: u32 = it.next()?.parse().ok()?;
    if it.next().is_some() || !(1900..=2999).contains(&y) || !(1..=12).contains(&m) {
        return None;
    }
    let dim = days_in_month_civil(y, m);
    if d < 1 || d > dim {
        return None;
    }
    Some((y, m, d))
}

pub fn days_in_month_civil(y: i32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

/// Howard Hinnant's civil-to-days algorithm (days since 1970-01-01).
pub fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = i64::from(y) - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m64 = u64::from(m);
    let d64 = u64::from(d);
    let doy = (153 * (if m64 > 2 { m64 - 3 } else { m64 + 9 }) + 2) / 5 + d64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

/// Inverse of `days_from_civil`: days since 1970-01-01 -> `(year, month, day)`.
pub fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = y + if m <= 2 { 1 } else { 0 };
    (y as i32, m as u32, d as u32)
}

pub fn format_ymd_tuple((y, m, d): (i32, u32, u32)) -> String {
    format!("{y:04}-{m:02}-{d:02}")
}

pub fn add_days_ymd(ymd: &str, delta_days: i64) -> Option<String> {
    let (y, m, d) = parse_ymd_strict(ymd)?;
    let next = civil_from_days(days_from_civil(y, m, d) + delta_days);
    Some(format_ymd_tuple(next))
}

pub fn add_months_civil(y: i32, m: u32, d: u32, add_m: i32) -> (i32, u32, u32) {
    let total = y * 12 + (m as i32 - 1) + add_m;
    let ny = total.div_euclid(12);
    let nm = (total.rem_euclid(12) + 1) as u32;
    let nd = d.min(days_in_month_civil(ny, nm));
    (ny, nm, nd)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TodoSubtask {
    pub text: String,
    pub done: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TodoItem {
    pub id: u64,
    pub text: String,
    pub done: bool,
    pub date: String,
    pub tag: String,
    pub priority: TodoPriority,
    pub deadline: String,
    pub recurrence: TodoRecurrence,
    pub task_note: String,
    pub ending_note: String,
    pub subtasks: Vec<TodoSubtask>,
    pub archived: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScratchNote {
    pub date: String,
    pub time: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiaryEntry {
    pub date: String,
    pub time: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FinishedEpub {
    pub title: String,
    pub author: String,
    pub genre: String,
    pub finish_date: String,
    pub finish_time: String,
    pub pages: u32,
    pub rating: u8,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VaultData {
    pub revision: u64,
    pub todos: Vec<TodoItem>,
    pub scratchpad: String,
    pub scratchpad_history: BTreeMap<String, String>,
    pub scratchpad_notes: Vec<ScratchNote>,
    pub diary: Vec<DiaryEntry>,
    pub water_cups: BTreeMap<String, u8>,
    pub water_goal: u8,
    pub prayer: PrayerConfig,
    pub epub_daily_pages: BTreeMap<String, u32>,
    /// Tracks unique `"YYYY-MM-DD|book_key|page_idx"` keys so revisiting a page doesn't double-count.
    pub epub_visited_pages: BTreeSet<String>,
    pub finished_epubs: Vec<FinishedEpub>,
    pub yearly_book_target: u32,
    pub quran_bookmarks: Vec<(u8, u16)>,
    pub pomodoro_day: String,
    pub pomodoro_mins: u32,
    pub pomodoro_muted: bool,
    pub card_heights: [f32; 4],
    /// Adjustable horizontal column ratios for Today View: `[left_area_ratio, col1_ratio]`.
    pub col_widths: [f32; 2],
    /// Optional per-card pastel tint `(hue_deg 0..360, sat_pct 0..=100)` for the 9 Today cards:
    /// 0=Greeting, 1=Prayer, 2=Hydration, 3=Focus Timer, 4=Today's Focus,
    /// 5=Scratchpad, 6=Work Diary, 7=Reading Momentum, 8=Finished Books.
    pub card_tints: [Option<(u16, u8)>; 9],
}

impl Default for VaultData {
    fn default() -> Self {
        Self {
            revision: 0,
            todos: Vec::new(),
            scratchpad: String::new(),
            scratchpad_history: BTreeMap::new(),
            scratchpad_notes: Vec::new(),
            diary: Vec::new(),
            water_cups: BTreeMap::new(),
            water_goal: 8,
            prayer: PrayerConfig::default(),
            epub_daily_pages: BTreeMap::new(),
            epub_visited_pages: BTreeSet::new(),
            finished_epubs: Vec::new(),
            yearly_book_target: 12,
            quran_bookmarks: Vec::new(),
            pomodoro_day: String::new(),
            pomodoro_mins: 0,
            pomodoro_muted: false,
            card_heights: [310.0, 310.0, 240.0, 355.0],
            col_widths: [0.6667, 0.50],
            card_tints: [None; 9],
        }
    }
}

/// Holds derived encryption/authentication keys in memory while unlocked.
/// Zeroed out on Drop.
#[derive(Clone)]
pub struct VaultKey {
    enc_key: [u8; 32],
    mac_key: [u8; 32],
    salt: [u8; SALT_LEN],
    m_cost_kib: u32,
    t_cost: u32,
    p_cost: u32,
}

impl VaultKey {
    /// Re-derives the Argon2id key with the stored salt/parameters and compares
    /// in constant time against this active key.
    pub fn verify_password(&self, candidate: &str) -> bool {
        let Ok(derived) = derive_vault_key_with_params(
            candidate,
            &self.salt,
            self.m_cost_kib,
            self.t_cost,
            self.p_cost,
        ) else {
            return false;
        };
        constant_time_eq(&self.enc_key, &derived.enc_key)
            && constant_time_eq(&self.mac_key, &derived.mac_key)
    }
}

impl Drop for VaultKey {
    fn drop(&mut self) {
        zeroize_bytes(&mut self.enc_key);
        zeroize_bytes(&mut self.mac_key);
        zeroize_bytes(&mut self.salt);
    }
}

pub fn generate_salt() -> Result<[u8; SALT_LEN]> {
    let mut salt = [0u8; SALT_LEN];
    fill_os_random(&mut salt)?;
    Ok(salt)
}

pub fn derive_vault_key_new(password: &str) -> Result<VaultKey> {
    let salt = generate_salt()?;
    derive_vault_key_with_params(password, &salt, DEFAULT_M_COST_KIB, DEFAULT_T_COST, DEFAULT_P_COST)
}

pub fn derive_vault_key_with_params(
    password: &str,
    salt: &[u8; SALT_LEN],
    m_cost_kib: u32,
    t_cost: u32,
    p_cost: u32,
) -> Result<VaultKey> {
    let params = Params::new(m_cost_kib, t_cost, p_cost, Some(64))
        .map_err(|e| anyhow::anyhow!("Invalid Argon2id parameters: {e}"))?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut out = [0u8; 64];
    argon2
        .hash_password_into(password.as_bytes(), salt, &mut out)
        .map_err(|e| anyhow::anyhow!("Argon2id key derivation failed: {e}"))?;
    let mut enc_key = [0u8; 32];
    let mut mac_key = [0u8; 32];
    enc_key.copy_from_slice(&out[..32]);
    mac_key.copy_from_slice(&out[32..64]);
    zeroize_bytes(&mut out);
    Ok(VaultKey {
        enc_key,
        mac_key,
        salt: *salt,
        m_cost_kib,
        t_cost,
        p_cost,
    })
}

pub fn encrypt_vault(data: &VaultData, key: &VaultKey) -> Result<Vec<u8>> {
    let mut plain_bytes = serialize_vault(data).into_bytes();
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
    let write_res = encoder.write_all(&plain_bytes);
    zeroize_bytes(&mut plain_bytes);
    write_res?;
    let mut ciphertext = encoder.finish()?;

    let nonce = generate_nonce()?;
    chacha20_xor_in_place(&key.enc_key, &nonce, 1, &mut ciphertext);

    let mut header = Vec::with_capacity(HEADER_LEN);
    header.extend_from_slice(VAULT_MAGIC);
    header.push(VAULT_VERSION);
    header.extend_from_slice(&key.m_cost_kib.to_le_bytes());
    header.extend_from_slice(&key.t_cost.to_le_bytes());
    header.extend_from_slice(&key.p_cost.to_le_bytes());
    header.extend_from_slice(&key.salt);

    let mut auth_msg = Vec::with_capacity(HEADER_LEN + NONCE_LEN + ciphertext.len());
    auth_msg.extend_from_slice(&header);
    auth_msg.extend_from_slice(&nonce);
    auth_msg.extend_from_slice(&ciphertext);
    let tag = hmac_sha256(&key.mac_key, &auth_msg);

    let mut out = Vec::with_capacity(HEADER_LEN + NONCE_LEN + TAG_LEN + ciphertext.len());
    out.extend_from_slice(&header);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&tag);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

pub fn decrypt_vault(raw: &[u8], password: &str) -> Result<(VaultData, VaultKey)> {
    if raw.len() < HEADER_LEN + NONCE_LEN + TAG_LEN {
        bail!("Vault file is truncated");
    }
    if &raw[0..8] != VAULT_MAGIC {
        bail!("Invalid vault file magic");
    }
    let version = raw[8];
    if version != VAULT_VERSION {
        bail!("Unsupported vault version: {version}");
    }
    let m_cost_kib = u32::from_le_bytes(raw[9..13].try_into().unwrap());
    let t_cost = u32::from_le_bytes(raw[13..17].try_into().unwrap());
    let p_cost = u32::from_le_bytes(raw[17..21].try_into().unwrap());
    if !(4096..=131_072).contains(&m_cost_kib) || !(1..=4).contains(&t_cost) || !(1..=4).contains(&p_cost) {
        bail!("Vault Argon2id parameters out of safe bounds");
    }
    let salt: [u8; SALT_LEN] = raw[21..37].try_into().unwrap();
    let nonce: [u8; NONCE_LEN] = raw[37..49].try_into().unwrap();
    let tag: [u8; TAG_LEN] = raw[49..81].try_into().unwrap();
    let mut ciphertext = raw[81..].to_vec();

    let key = derive_vault_key_with_params(password, &salt, m_cost_kib, t_cost, p_cost)?;

    let mut auth_msg = Vec::with_capacity(HEADER_LEN + NONCE_LEN + ciphertext.len());
    auth_msg.extend_from_slice(&raw[..HEADER_LEN]);
    auth_msg.extend_from_slice(&nonce);
    auth_msg.extend_from_slice(&ciphertext);
    let expected_tag = hmac_sha256(&key.mac_key, &auth_msg);
    if !constant_time_eq(&tag, &expected_tag) {
        bail!("Authentication failed");
    }

    chacha20_xor_in_place(&key.enc_key, &nonce, 1, &mut ciphertext);
    let mut plain_bytes = Vec::new();
    let decomp_res = DeflateDecoder::new(&ciphertext[..])
        .take(MAX_VAULT_PLAIN_BYTES + 1)
        .read_to_end(&mut plain_bytes)
        .context("Failed to decompress vault payload");
    zeroize_bytes(&mut ciphertext);
    decomp_res?;
    if plain_bytes.len() as u64 > MAX_VAULT_PLAIN_BYTES {
        zeroize_bytes(&mut plain_bytes);
        bail!("Vault payload exceeds maximum safe size");
    }
    let plain = String::from_utf8(plain_bytes)
        .map_err(|e| {
            let mut bad = e.into_bytes();
            zeroize_bytes(&mut bad);
            anyhow::anyhow!("Decompressed vault payload is not valid UTF-8")
        })?;

    let data = parse_vault(&plain);
    let mut plain_buf = plain.into_bytes();
    zeroize_bytes(&mut plain_buf);
    Ok((data, key))
}

pub fn load_vault_from_path(path: &Path, password: &str) -> Result<(VaultData, VaultKey)> {
    let raw = std::fs::read(path).with_context(|| format!("Failed to read vault {:?}", path))?;
    decrypt_vault(&raw, password)
}

pub fn save_vault_to_path(path: &Path, data: &VaultData, key: &VaultKey) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let bytes = encrypt_vault(data, key)?;
    crate::engine::PdfEngine::write_atomic_private(path, &bytes)
        .with_context(|| format!("Failed to save vault {:?}", path))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Lossless Line-Based Serialization (Zero External Dependencies)
// ---------------------------------------------------------------------------

fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '|' => out.push_str("\\p"),
            _ => out.push(ch),
        }
    }
    out
}

fn unesc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('\\') => out.push('\\'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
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

fn serialize_vault(data: &VaultData) -> String {
    let mut out = String::new();
    out.push_str(&format!("revision={}\n", data.revision));
    out.push_str(&format!("water_goal={}\n", data.water_goal));
    out.push_str(&format!("yearly_book_target={}\n", data.yearly_book_target));
    out.push_str(&format!(
        "prayer={}|{}|{:.6}|{:.6}|{}|{}|{}|{}\n",
        esc(&data.prayer.country),
        esc(&data.prayer.city),
        data.prayer.lat,
        data.prayer.lon,
        data.prayer.tz_offset_min,
        data.prayer.method.to_code(),
        data.prayer.mazhab.to_code(),
        data.prayer.dst_mode.to_code(),
    ));
    out.push_str(&format!("scratchpad={}\n", esc(&data.scratchpad)));
    out.push_str(&format!("pomodoro={}|{}\n", esc(&data.pomodoro_day), data.pomodoro_mins));
    if data.pomodoro_muted {
        out.push_str("pomodoro_muted=1\n");
    }
    out.push_str(&format!(
        "card_heights={:.1}|{:.1}|{:.1}|{:.1}\n",
        data.card_heights[0], data.card_heights[1], data.card_heights[2], data.card_heights[3]
    ));
    out.push_str(&format!(
        "col_widths={:.4}|{:.4}\n",
        data.col_widths[0], data.col_widths[1]
    ));
    for (idx, tint) in data.card_tints.iter().enumerate() {
        if let Some((hue, sat)) = tint {
            out.push_str(&format!("card_tint={idx}|{}|{}\n", hue % 360, (*sat).min(100)));
        }
    }

    for (date, text) in &data.scratchpad_history {
        out.push_str(&format!("scratch_day={}|{}\n", esc(date), esc(text)));
    }
    for n in &data.scratchpad_notes {
        out.push_str(&format!(
            "scratch_note={}|{}|{}\n",
            esc(&n.date),
            esc(&n.time),
            esc(&n.text)
        ));
    }
    for t in &data.todos {
        out.push_str(&format!(
            "todo_v4={}|{}|{}|{}|{}|{}|{}|{}|{}|{}\n",
            t.id,
            u8::from(t.done),
            esc(&t.date),
            esc(&t.tag),
            t.priority.to_code(),
            esc(&t.deadline),
            esc(&t.recurrence.to_code()),
            esc(&t.text),
            esc(&t.task_note),
            esc(&t.ending_note),
        ));
        for sub in &t.subtasks {
            out.push_str(&format!(
                "todo_sub={}|{}|{}\n",
                t.id,
                u8::from(sub.done),
                esc(&sub.text),
            ));
        }
        if t.archived {
            out.push_str(&format!("todo_arch={}\n", t.id));
        }
    }
    for d in &data.diary {
        out.push_str(&format!("diary={}|{}|{}\n", esc(&d.date), esc(&d.time), esc(&d.text)));
    }
    for (date, cups) in &data.water_cups {
        out.push_str(&format!("water={}|{}\n", esc(date), cups));
    }
    for (date, pages) in &data.epub_daily_pages {
        out.push_str(&format!("epub_day={}|{}\n", esc(date), pages));
    }
    for k in &data.epub_visited_pages {
        out.push_str(&format!("epub_visit={}\n", esc(k)));
    }
    for b in &data.finished_epubs {
        out.push_str(&format!(
            "finished_book_v3={}|{}|{}|{}|{}|{}|{}\n",
            esc(&b.title),
            esc(&b.author),
            esc(&b.genre),
            esc(&b.finish_date),
            b.pages,
            b.rating.clamp(1, 5),
            esc(&b.finish_time),
        ));
    }
    for &(surah, ayah) in &data.quran_bookmarks {
        out.push_str(&format!("quran_bm={surah}:{ayah}\n"));
    }
    out
}

fn parse_vault(raw: &str) -> VaultData {
    let mut data = VaultData::default();
    for line in raw.lines() {
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        match key {
            "revision" => {
                if let Ok(r) = val.trim().parse::<u64>() {
                    data.revision = r;
                }
            }
            "water_goal" => {
                if let Ok(g) = val.trim().parse::<u8>() {
                    data.water_goal = g.clamp(1, 24);
                }
            }
            "yearly_book_target" => {
                if let Ok(t) = val.trim().parse::<u32>() {
                    data.yearly_book_target = t.clamp(1, 500);
                }
            }
            "prayer" => {
                let parts: Vec<&str> = val.split('|').collect();
                if parts.len() >= 7 {
                    data.prayer.country = unesc(parts[0]);
                    data.prayer.city = unesc(parts[1]);
                    if let Ok(lat) = parts[2].parse::<f64>() {
                        data.prayer.lat = lat.clamp(-90.0, 90.0);
                    }
                    if let Ok(lon) = parts[3].parse::<f64>() {
                        data.prayer.lon = lon.clamp(-180.0, 180.0);
                    }
                    if let Ok(tz) = parts[4].parse::<i32>() {
                        data.prayer.tz_offset_min = tz.clamp(-720, 840);
                    }
                    data.prayer.method = CalcMethod::from_code(parts[5]);
                    data.prayer.mazhab = Mazhab::from_code(parts[6]);
                    data.prayer.dst_mode = parts
                        .get(7)
                        .map(|v| DstMode::from_code(v))
                        .unwrap_or(DstMode::Auto);
                }
            }
            "scratchpad" => {
                data.scratchpad = unesc(val);
            }
            "scratch_day" => {
                if let Some((d, t)) = val.split_once('|') {
                    data.scratchpad_history.insert(unesc(d), unesc(t));
                }
            }
            "scratch_note" => {
                let parts: Vec<&str> = val.splitn(3, '|').collect();
                if parts.len() == 3 {
                    data.scratchpad_notes.push(ScratchNote {
                        date: unesc(parts[0]),
                        time: unesc(parts[1]),
                        text: unesc(parts[2]),
                    });
                }
            }
            "pomodoro" => {
                if let Some((d, m)) = val.split_once('|') {
                    data.pomodoro_day = unesc(d);
                    if let Ok(mins) = m.trim().parse::<u32>() {
                        data.pomodoro_mins = mins;
                    }
                }
            }
            "pomodoro_muted" => {
                data.pomodoro_muted = val.trim() == "1" || val.trim().eq_ignore_ascii_case("true");
            }
            "card_heights" => {
                let parts: Vec<&str> = val.split('|').collect();
                if parts.len() == 4 {
                    for (i, p) in parts.iter().enumerate() {
                        if let Ok(h) = p.trim().parse::<f32>() {
                            data.card_heights[i] = h.clamp(220.0, 820.0);
                        }
                    }
                }
            }
            "col_widths" => {
                let parts: Vec<&str> = val.split('|').collect();
                if parts.len() == 2 {
                    if let Ok(r0) = parts[0].trim().parse::<f32>() {
                        data.col_widths[0] = r0.clamp(0.45, 0.82);
                    }
                    if let Ok(r1) = parts[1].trim().parse::<f32>() {
                        data.col_widths[1] = r1.clamp(0.25, 0.75);
                    }
                }
            }
            "card_tint" => {
                let parts: Vec<&str> = val.split('|').collect();
                if parts.len() == 3 {
                    if let (Ok(idx), Ok(hue), Ok(sat)) = (
                        parts[0].trim().parse::<usize>(),
                        parts[1].trim().parse::<u16>(),
                        parts[2].trim().parse::<u8>(),
                    ) {
                        if idx < data.card_tints.len() {
                            data.card_tints[idx] = Some((hue % 360, sat.min(100)));
                        }
                    }
                }
            }
            "todo" => {
                let parts: Vec<&str> = val.splitn(3, '|').collect();
                if parts.len() == 3 {
                    let id = parts[0].parse::<u64>().unwrap_or(0);
                    let done = parts[1] == "1";
                    let text = unesc(parts[2]);
                    data.todos.push(TodoItem {
                        id,
                        text,
                        done,
                        date: String::new(),
                        tag: String::new(),
                        priority: TodoPriority::Medium,
                        deadline: String::new(),
                        recurrence: TodoRecurrence::None,
                        task_note: String::new(),
                        ending_note: String::new(),
                        subtasks: Vec::new(),
                        archived: false,
                    });
                }
            }
            "todo_v2" => {
                let parts: Vec<&str> = val.splitn(5, '|').collect();
                if parts.len() == 5 {
                    let id = parts[0].parse::<u64>().unwrap_or(0);
                    let done = parts[1] == "1";
                    let date = unesc(parts[2]);
                    let tag = unesc(parts[3]);
                    let text = unesc(parts[4]);
                    data.todos.push(TodoItem {
                        id,
                        text,
                        done,
                        date,
                        tag,
                        priority: TodoPriority::Medium,
                        deadline: String::new(),
                        recurrence: TodoRecurrence::None,
                        task_note: String::new(),
                        ending_note: String::new(),
                        subtasks: Vec::new(),
                        archived: false,
                    });
                }
            }
            "todo_v3" => {
                let parts: Vec<&str> = val.splitn(6, '|').collect();
                if parts.len() == 6 {
                    let id = parts[0].parse::<u64>().unwrap_or(0);
                    let done = parts[1] == "1";
                    let date = unesc(parts[2]);
                    let tag = unesc(parts[3]);
                    let priority = TodoPriority::from_code(parts[4]);
                    let text = unesc(parts[5]);
                    data.todos.push(TodoItem {
                        id,
                        text,
                        done,
                        date,
                        tag,
                        priority,
                        deadline: String::new(),
                        recurrence: TodoRecurrence::None,
                        task_note: String::new(),
                        ending_note: String::new(),
                        subtasks: Vec::new(),
                        archived: false,
                    });
                }
            }
            "todo_v4" => {
                let parts: Vec<&str> = val.splitn(10, '|').collect();
                if parts.len() == 10 {
                    let id = parts[0].parse::<u64>().unwrap_or(0);
                    let done = parts[1] == "1";
                    let date = unesc(parts[2]);
                    let tag = unesc(parts[3]);
                    let priority = TodoPriority::from_code(parts[4]);
                    let deadline = unesc(parts[5]);
                    let recurrence = TodoRecurrence::from_code(&unesc(parts[6]));
                    let text = unesc(parts[7]);
                    let task_note = unesc(parts[8]);
                    let ending_note = unesc(parts[9]);
                    data.todos.push(TodoItem {
                        id,
                        text,
                        done,
                        date,
                        tag,
                        priority,
                        deadline,
                        recurrence,
                        task_note,
                        ending_note,
                        subtasks: Vec::new(),
                        archived: false,
                    });
                }
            }
            "todo_sub" => {
                let parts: Vec<&str> = val.splitn(3, '|').collect();
                if parts.len() == 3 {
                    let parent_id = parts[0].parse::<u64>().unwrap_or(0);
                    let done = parts[1] == "1";
                    let text = unesc(parts[2]);
                    if !text.is_empty() {
                        if let Some(todo) = data.todos.iter_mut().rev().find(|t| t.id == parent_id) {
                            todo.subtasks.push(TodoSubtask { text, done });
                        }
                    }
                }
            }
            "todo_arch" => {
                if let Ok(parent_id) = val.trim().parse::<u64>() {
                    if let Some(todo) = data.todos.iter_mut().rev().find(|t| t.id == parent_id) {
                        todo.archived = true;
                    }
                }
            }
            "diary" => {
                let parts: Vec<&str> = val.splitn(3, '|').collect();
                if parts.len() == 3 {
                    data.diary.push(DiaryEntry {
                        date: unesc(parts[0]),
                        time: unesc(parts[1]),
                        text: unesc(parts[2]),
                    });
                }
            }
            "water" => {
                if let Some((d, c)) = val.split_once('|') {
                    if let Ok(cups) = c.parse::<u8>() {
                        data.water_cups.insert(unesc(d), cups.min(32));
                    }
                }
            }
            "epub_day" => {
                if let Some((d, p)) = val.split_once('|') {
                    if let Ok(pages) = p.parse::<u32>() {
                        data.epub_daily_pages.insert(unesc(d), pages);
                    }
                }
            }
            "epub_visit" => {
                let v = unesc(val);
                if !v.is_empty() {
                    data.epub_visited_pages.insert(v);
                }
            }
            "finished_book" => {
                let parts: Vec<&str> = val.splitn(5, '|').collect();
                if parts.len() == 5 {
                    let pages = parts[4].parse::<u32>().unwrap_or(0);
                    data.finished_epubs.push(FinishedEpub {
                        title: unesc(parts[0]),
                        author: unesc(parts[1]),
                        genre: unesc(parts[2]),
                        finish_date: unesc(parts[3]),
                        finish_time: String::new(),
                        pages,
                        rating: 5,
                    });
                }
            }
            "finished_book_v2" => {
                let parts: Vec<&str> = val.splitn(6, '|').collect();
                if parts.len() == 6 {
                    let pages = parts[4].parse::<u32>().unwrap_or(0);
                    let rating = parts[5].parse::<u8>().unwrap_or(5).clamp(1, 5);
                    data.finished_epubs.push(FinishedEpub {
                        title: unesc(parts[0]),
                        author: unesc(parts[1]),
                        genre: unesc(parts[2]),
                        finish_date: unesc(parts[3]),
                        finish_time: String::new(),
                        pages,
                        rating,
                    });
                }
            }
            "finished_book_v3" => {
                let parts: Vec<&str> = val.splitn(7, '|').collect();
                if parts.len() == 7 {
                    let pages = parts[4].parse::<u32>().unwrap_or(0);
                    let rating = parts[5].parse::<u8>().unwrap_or(5).clamp(1, 5);
                    data.finished_epubs.push(FinishedEpub {
                        title: unesc(parts[0]),
                        author: unesc(parts[1]),
                        genre: unesc(parts[2]),
                        finish_date: unesc(parts[3]),
                        finish_time: unesc(parts[6]),
                        pages,
                        rating,
                    });
                }
            }
            "quran_bm" => {
                if let Some((s, a)) = val.split_once(':') {
                    if let (Ok(surah), Ok(ayah)) = (s.parse::<u8>(), a.parse::<u16>()) {
                        if (78..=114).contains(&surah) && ayah >= 1 {
                            data.quran_bookmarks.push((surah, ayah));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vault_round_trip_and_portability() {
        let mut data = VaultData::default();
        data.scratchpad = "Line 1\nLine 2 | pipe \\ slash".to_string();
        data.scratchpad_history.insert("2026-11-28".to_string(), data.scratchpad.clone());
        data.scratchpad_notes.push(ScratchNote {
            date: "2026-11-28".to_string(),
            time: "14:22".to_string(),
            text: "Archived scratch note".to_string(),
        });
        data.pomodoro_day = "2026-11-28".to_string();
        data.pomodoro_mins = 50;
        data.pomodoro_muted = true;
        data.card_heights = [360.0, 320.0, 280.0, 440.0];
        data.card_tints[0] = Some((38, 72));
        data.card_tints[4] = Some((210, 65));
        data.todos.push(TodoItem {
            id: 42,
            text: "Test | todo".to_string(),
            done: true,
            date: "2026-11-28".to_string(),
            tag: "09:30".to_string(),
            priority: TodoPriority::Emergency,
            deadline: "2026-12-15".to_string(),
            recurrence: TodoRecurrence::Quarterly,
            task_note: "Line 1\nLine 2 | pipe".to_string(),
            ending_note: "Wrapped up cleanly.".to_string(),
            subtasks: vec![
                TodoSubtask { text: "Step 1 | pipe".to_string(), done: true },
                TodoSubtask { text: "Step 2".to_string(), done: false },
            ],
            archived: true,
        });
        data.diary.push(DiaryEntry {
            date: "2026-11-28".to_string(),
            time: "09:15".to_string(),
            text: "Built portable Argon2id vault".to_string(),
        });
        data.water_cups.insert("2026-11-28".to_string(), 6);
        data.epub_daily_pages.insert("2026-11-28".to_string(), 34);
        data.finished_epubs.push(FinishedEpub {
            title: "Clean Craft".to_string(),
            author: "A. Rahman".to_string(),
            genre: "Engineering".to_string(),
            finish_date: "2026-11-11".to_string(),
            finish_time: "21:30".to_string(),
            pages: 310,
            rating: 5,
        });
        data.quran_bookmarks.push((94, 5));

        let key = derive_vault_key_new("secret-pass-123").unwrap();
        let encrypted = encrypt_vault(&data, &key).unwrap();

        // Wrong password fails
        assert!(decrypt_vault(&encrypted, "wrong-pass").is_err());

        // Tampered ciphertext fails
        let mut tampered = encrypted.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0xFF;
        assert!(decrypt_vault(&tampered, "secret-pass-123").is_err());

        // Correct password decrypts identically
        let (decoded, _) = decrypt_vault(&encrypted, "secret-pass-123").unwrap();
        assert_eq!(decoded, data);
    }

    #[test]
    fn todo_v3_backward_compat_and_recurrence_math() {
        let raw = "todo_v3=7|0|2026-12-01||high|Legacy task\n\
                   todo_v4=8|0|2026-12-01||emerg|2026-12-11|days:5|New task|Note\\nLine2|End\n";
        let parsed = parse_vault(raw);
        assert_eq!(parsed.todos.len(), 2);
        assert_eq!(parsed.todos[0].priority, TodoPriority::High);
        assert_eq!(parsed.todos[0].deadline, "");
        assert_eq!(parsed.todos[0].recurrence, TodoRecurrence::None);
        assert_eq!(parsed.todos[1].priority, TodoPriority::Emergency);
        assert_eq!(parsed.todos[1].recurrence, TodoRecurrence::EveryNDays(5));
        assert_eq!(parsed.todos[1].task_note, "Note\nLine2");
        assert_eq!(parsed.todos[1].ending_note, "End");

        assert_eq!(TodoRecurrence::Daily.next_deadline("2026-12-31", "2026-12-11"), "2027-01-01");
        assert_eq!(TodoRecurrence::Weekly.next_deadline("2026-12-11", "2026-12-11"), "2026-12-18");
        assert_eq!(TodoRecurrence::Biweekly.next_deadline("2026-12-11", "2026-12-11"), "2026-12-25");
        assert_eq!(TodoRecurrence::Monthly.next_deadline("2026-01-31", "2026-12-11"), "2026-02-28");
        assert_eq!(TodoRecurrence::Quarterly.next_deadline("2026-11-30", "2026-12-11"), "2027-02-28");
        assert_eq!(TodoRecurrence::HalfYearly.next_deadline("2026-08-31", "2026-12-11"), "2027-02-28");
        assert_eq!(TodoRecurrence::Yearly.next_deadline("2024-02-29", "2026-12-11"), "2025-02-28");
        assert_eq!(TodoRecurrence::EveryNDays(10).next_deadline("2026-12-11", "2026-12-11"), "2026-12-21");
    }
}
