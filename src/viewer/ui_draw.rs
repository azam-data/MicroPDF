//! Lightweight CPU 2D UI primitives, crisp procedural icons, and antialiased proportional
//! typography (powered by `skrifa` + bounded alpha-only glyph cache).
//! Draws directly into the existing `softbuffer` `0x00RRGGBB` pixel slice with zero GPU overhead.

use crate::font_raster::SkrifaFont;
use std::collections::HashMap;
use std::io::Read;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

/// Maximum memory allowed for cached alpha-only glyph bitmaps (4 MB).
pub const MAX_GLYPH_CACHE_BYTES: usize = 4 * 1024 * 1024;

/// Text-only UI font size multiplier (`1.00` = 100% .. `2.00` = 200%).
/// Applied exclusively to UI chrome text helpers (`measure_text`, `truncate_ellipsis`,
/// `draw_text*`), leaving UI chrome geometry, icons, and document body typography unaffected.
static UI_FONT_SCALE_BITS: AtomicU32 = AtomicU32::new(1.0_f32.to_bits());

#[inline]
pub fn ui_font_scale() -> f32 {
    f32::from_bits(UI_FONT_SCALE_BITS.load(Ordering::Relaxed)).clamp(1.0, 2.0)
}

#[inline]
pub fn set_ui_font_scale(scale: f32) {
    let clamped = if scale.is_finite() {
        scale.clamp(1.0, 2.0)
    } else {
        1.0
    };
    UI_FONT_SCALE_BITS.store(clamped.to_bits(), Ordering::Relaxed);
}

static REGULAR_FONT_Z: &[u8] = include_bytes!("../../assets/ui_regular.ttf.z");
static BOLD_FONT_Z: &[u8] = include_bytes!("../../assets/ui_bold.ttf.z");
static BOOK_SERIF_REGULAR_Z: &[u8] = include_bytes!("../../assets/book_serif_regular.ttf.z");
static BOOK_SERIF_BOLD_Z: &[u8] = include_bytes!("../../assets/book_serif_bold.ttf.z");
static BOOK_SERIF_ITALIC_Z: &[u8] = include_bytes!("../../assets/book_serif_italic.ttf.z");
static CODE_MONO_REGULAR_Z: &[u8] = include_bytes!("../../assets/code_mono_regular.ttf.z");

/// Supported typography families for MicroPDF's CPU text engine.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum FontFamily {
    UiSans,
    BookSerif,
    CodeMono,
    CustomOs,
}

/// Complete styled text parameters for `measure_text_styled` and `draw_text_styled_clipped`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct TextStyle {
    pub family: FontFamily,
    pub size_px: f32,
    pub bold: bool,
    pub italic: bool,
}

impl TextStyle {
    pub const fn ui(size_px: f32, bold: bool) -> Self {
        Self {
            family: FontFamily::UiSans,
            size_px,
            bold,
            italic: false,
        }
    }

    #[allow(dead_code)]
    pub const fn book(size_px: f32, bold: bool, italic: bool) -> Self {
        Self {
            family: FontFamily::BookSerif,
            size_px,
            bold,
            italic,
        }
    }

    #[allow(dead_code)]
    pub const fn mono(size_px: f32) -> Self {
        Self {
            family: FontFamily::CodeMono,
            size_px,
            bold: false,
            italic: false,
        }
    }
}

impl Default for TextStyle {
    fn default() -> Self {
        Self::ui(12.0, false)
    }
}

struct CustomOsFontSlot {
    requested_name: Option<String>,
    font: Option<SkrifaFont>,
    is_native_italic: bool,
}

impl CustomOsFontSlot {
    fn empty() -> Self {
        Self {
            requested_name: None,
            font: None,
            is_native_italic: false,
        }
    }
}

struct FontBank {
    regular: Option<SkrifaFont>,
    bold: Option<SkrifaFont>,
    book_regular: OnceLock<Option<SkrifaFont>>,
    book_bold: OnceLock<Option<SkrifaFont>>,
    book_italic: OnceLock<Option<SkrifaFont>>,
    code_mono: OnceLock<Option<SkrifaFont>>,
    custom_os: Mutex<CustomOsFontSlot>,
    fallback: Mutex<Option<Option<SkrifaFont>>>,
    cache: Mutex<GlyphCache>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
struct GlyphKey {
    ch: char,
    size_q4: u16,
    family: FontFamily,
    bold: bool,
    italic: bool,
}

struct CachedGlyph {
    width: u32,
    height: u32,
    left: i32,
    top: i32,
    advance: f32,
    gid: u16,
    from_primary: bool,
    alpha: Vec<u8>,
}

struct GlyphCache {
    entries: HashMap<GlyphKey, CachedGlyph>,
    total_bytes: usize,
}

impl GlyphCache {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
            total_bytes: 0,
        }
    }

    #[cfg(test)]
    fn byte_len(&self) -> usize {
        self.total_bytes
    }
}

fn decompress_font(compressed: &[u8]) -> Option<SkrifaFont> {
    let mut decoder = flate2::read::ZlibDecoder::new(compressed);
    let mut raw = Vec::new();
    decoder.read_to_end(&mut raw).ok()?;
    SkrifaFont::try_from_vec(raw)
}

fn load_os_fallback_font() -> Option<SkrifaFont> {
    let candidates: &[&str] = &[
        #[cfg(target_os = "windows")]
        r"C:\Windows\Fonts\segoeui.ttf",
        #[cfg(target_os = "windows")]
        r"C:\Windows\Fonts\arial.ttf",
        #[cfg(target_os = "windows")]
        r"C:\Windows\Fonts\Nirmala.ttc",
        #[cfg(target_os = "macos")]
        "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
        #[cfg(target_os = "macos")]
        "/System/Library/Fonts/Helvetica.ttc",
        #[cfg(target_os = "linux")]
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        #[cfg(target_os = "linux")]
        "/usr/share/fonts/truetype/freefont/FreeSans.ttf",
        #[cfg(target_os = "linux")]
        "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
    ];
    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            if let Some(font) = SkrifaFont::try_from_vec_and_index(bytes, 0) {
                return Some(font);
            }
        }
    }
    None
}

fn font_bank() -> &'static FontBank {
    static BANK: OnceLock<FontBank> = OnceLock::new();
    BANK.get_or_init(|| FontBank {
        regular: decompress_font(REGULAR_FONT_Z),
        bold: decompress_font(BOLD_FONT_Z),
        book_regular: OnceLock::new(),
        book_bold: OnceLock::new(),
        book_italic: OnceLock::new(),
        code_mono: OnceLock::new(),
        custom_os: Mutex::new(CustomOsFontSlot::empty()),
        fallback: Mutex::new(None),
        cache: Mutex::new(GlyphCache::new()),
    })
}

/// Returns `(font_ref, is_native_italic)` for a built-in embedded font family.
fn resolve_builtin_font(
    family: FontFamily,
    bold: bool,
    italic: bool,
) -> (Option<&'static SkrifaFont>, bool) {
    let bank = font_bank();
    match family {
        FontFamily::UiSans => {
            let f = if bold {
                bank.bold.as_ref().or(bank.regular.as_ref())
            } else {
                bank.regular.as_ref()
            };
            (f, false)
        }
        FontFamily::BookSerif | FontFamily::CustomOs => {
            if italic && !bold {
                let f = bank
                    .book_italic
                    .get_or_init(|| decompress_font(BOOK_SERIF_ITALIC_Z))
                    .as_ref();
                if f.is_some() {
                    return (f, true);
                }
            }
            if bold {
                let f = bank
                    .book_bold
                    .get_or_init(|| decompress_font(BOOK_SERIF_BOLD_Z))
                    .as_ref();
                if f.is_some() {
                    return (f, false);
                }
            }
            let f = bank
                .book_regular
                .get_or_init(|| decompress_font(BOOK_SERIF_REGULAR_Z))
                .as_ref();
            (f, false)
        }
        FontFamily::CodeMono => {
            let f = bank
                .code_mono
                .get_or_init(|| decompress_font(CODE_MONO_REGULAR_Z))
                .as_ref();
            (f, false)
        }
    }
}

/// Lazily loads (or clears when `None`) an OS TrueType/OpenType font into the `CustomOs` slot
/// using `crate::fonts::global_system_fonts()`. Uses 0 bytes of RAM until called with `Some(...)`.
#[allow(dead_code)]
pub fn set_custom_os_font(font_name: Option<&str>) -> bool {
    let bank = font_bank();
    let trimmed = font_name.map(|s| s.trim()).filter(|s| !s.is_empty());

    let Some(name) = trimmed else {
        if let Ok(mut guard) = bank.custom_os.lock() {
            *guard = CustomOsFontSlot::empty();
        }
        evict_custom_os_glyphs();
        return true;
    };

    if let Ok(guard) = bank.custom_os.lock() {
        if guard
            .requested_name
            .as_deref()
            .is_some_and(|n| n.eq_ignore_ascii_case(name))
            && guard.font.is_some()
        {
            return true;
        }
    }

    let catalog = crate::fonts::global_system_fonts();
    let needle = name.to_ascii_lowercase();
    let matched = catalog
        .iter()
        .find(|e| e.path.is_some() && e.display_name.eq_ignore_ascii_case(name))
        .or_else(|| {
            catalog.iter().find(|e| {
                e.path.is_some() && e.display_name.to_ascii_lowercase().starts_with(&needle)
            })
        })
        .or_else(|| {
            catalog.iter().find(|e| {
                e.path.is_some() && e.display_name.to_ascii_lowercase().contains(&needle)
            })
        });

    let loaded = matched.and_then(|entry| {
        let path = entry.path.as_ref()?;
        let bytes = std::fs::read(path).ok()?;
        let font = SkrifaFont::try_from_vec(bytes)?;
        let lower = entry.display_name.to_ascii_lowercase();
        let is_italic = lower.contains("italic") || lower.contains("oblique");
        Some((entry.display_name.clone(), font, is_italic))
    });

    let ok = loaded.is_some();
    if let Ok(mut guard) = bank.custom_os.lock() {
        if let Some((display_name, font, is_native_italic)) = loaded {
            *guard = CustomOsFontSlot {
                requested_name: Some(display_name),
                font: Some(font),
                is_native_italic,
            };
        } else {
            *guard = CustomOsFontSlot::empty();
        }
    }
    evict_custom_os_glyphs();
    ok
}

#[allow(dead_code)]
pub fn active_custom_os_font_name() -> Option<String> {
    font_bank()
        .custom_os
        .lock()
        .ok()
        .and_then(|g| g.requested_name.clone())
}

fn evict_custom_os_glyphs() {
    let bank = font_bank();
    let mut cache = bank.cache.lock().unwrap_or_else(|e| e.into_inner());
    let mut removed_bytes = 0usize;
    cache.entries.retain(|k, v| {
        if k.family == FontFamily::CustomOs {
            removed_bytes += v.alpha.len()
                + std::mem::size_of::<CachedGlyph>()
                + std::mem::size_of::<GlyphKey>()
                + 16;
            false
        } else {
            true
        }
    });
    cache.total_bytes = cache.total_bytes.saturating_sub(removed_bytes);
}

fn apply_synthetic_italic(
    w: u32,
    h: u32,
    left: i32,
    top: i32,
    ascent: f32,
    alpha: Vec<u8>,
) -> (u32, i32, Vec<u8>) {
    if w == 0 || h == 0 {
        return (w, left, alpha);
    }
    let shear = 0.21f32;
    let y_top_rel = (top as f32) - ascent;
    let y_bot_rel = ((top + h as i32) as f32) - ascent;
    let shift_top = -y_top_rel * shear;
    let shift_bot = -y_bot_rel * shear;
    let min_shift = shift_top.min(shift_bot).floor() as i32;
    let max_shift = shift_top.max(shift_bot).ceil() as i32;
    let extra_w = (max_shift - min_shift).max(0) as u32;
    let new_w = w + extra_w;
    let mut out = vec![0u8; (new_w * h) as usize];

    for row in 0..h {
        let y_rel = (top + row as i32) as f32 - ascent;
        let dx = -y_rel * shear - (min_shift as f32);
        let dx_i = dx.floor() as i32;
        let frac = dx - (dx_i as f32);
        let src_row = (row * w) as usize;
        let dst_row = (row * new_w) as usize;
        for col in 0..w {
            let a = alpha[src_row + col as usize] as f32;
            if a == 0.0 {
                continue;
            }
            let c0 = col as i32 + dx_i;
            let c1 = c0 + 1;
            if c0 >= 0 && (c0 as u32) < new_w {
                let idx = dst_row + c0 as usize;
                let v = (out[idx] as f32 + a * (1.0 - frac)).round().clamp(0.0, 255.0) as u8;
                out[idx] = v;
            }
            if c1 >= 0 && (c1 as u32) < new_w {
                let idx = dst_row + c1 as usize;
                let v = (out[idx] as f32 + a * frac).round().clamp(0.0, 255.0) as u8;
                out[idx] = v;
            }
        }
    }
    (new_w, left + min_shift, out)
}

fn rasterize_glyph_with_font(
    font: &SkrifaFont,
    ch: char,
    size_px: f32,
    synthetic_italic: bool,
    from_primary: bool,
) -> Option<CachedGlyph> {
    let gid = font.glyph_id(ch);
    if gid == 0 && ch != ' ' && ch != '\t' {
        return None;
    }
    let ppem = font.ppem_for_height(size_px);
    let advance = font.h_advance_for_ppem(gid, ppem);
    let ascent = font.ascent_for_height(size_px).round();
    let small_stem_boost = size_px <= 16.5;
    if let Some(rg) = font.rasterize_glyph(gid, ppem, ascent, small_stem_boost) {
        let (final_w, final_left, final_alpha) = if synthetic_italic {
            apply_synthetic_italic(rg.width, rg.height, rg.left, rg.top, ascent, rg.alpha)
        } else {
            (rg.width, rg.left, rg.alpha)
        };
        Some(CachedGlyph {
            width: final_w,
            height: rg.height,
            left: final_left,
            top: rg.top,
            advance,
            gid,
            from_primary,
            alpha: final_alpha,
        })
    } else {
        Some(CachedGlyph {
            width: 0,
            height: 0,
            left: 0,
            top: 0,
            advance,
            gid,
            from_primary,
            alpha: Vec::new(),
        })
    }
}

fn rasterize_glyph_styled(ch: char, size_px: f32, style: TextStyle) -> CachedGlyph {
    let bank = font_bank();
    let scale_px = size_px.max(6.0);

    // Try CustomOs font slot first if requested
    if style.family == FontFamily::CustomOs {
        if let Ok(guard) = bank.custom_os.lock() {
            if let Some(ref custom_font) = guard.font {
                let synth_italic = style.italic && !guard.is_native_italic;
                if let Some(g) = rasterize_glyph_with_font(custom_font, ch, scale_px, synth_italic, true) {
                    return g;
                }
            }
        }
    }

    let (primary, is_native_italic) = resolve_builtin_font(style.family, style.bold, style.italic);
    let synth_italic = style.italic && !is_native_italic;

    if let Some(font) = primary {
        if let Some(g) = rasterize_glyph_with_font(font, ch, scale_px, synth_italic, true) {
            return g;
        }
    }

    // Lazy OS fallback only when a non-Latin character is missing from the embedded font.
    if !ch.is_ascii() {
        if let Ok(mut fb_guard) = bank.fallback.lock() {
            let fb_ref = fb_guard.get_or_insert_with(load_os_fallback_font);
            if let Some(font) = fb_ref.as_ref() {
                if let Some(g) = rasterize_glyph_with_font(font, ch, scale_px, synth_italic, false) {
                    return g;
                }
            }
        }
    }

    // Final fallback: space or missing-glyph box using primary font's space advance
    let adv = primary
        .map(|f| f.h_advance_for_height(f.glyph_id(' '), scale_px))
        .unwrap_or(size_px * 0.5);
    CachedGlyph {
        width: 0,
        height: 0,
        left: 0,
        top: 0,
        advance: adv,
        gid: 0,
        from_primary: false,
        alpha: Vec::new(),
    }
}

fn snap_size_q4(size_px: f32) -> (u16, f32) {
    let q4 = (size_px.clamp(6.0, 96.0) * 4.0).round() as u16;
    (q4, (q4 as f32) / 4.0)
}

#[cfg(test)]
pub fn glyph_cache_bytes() -> usize {
    font_bank()
        .cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .byte_len()
}

#[inline]
fn measure_char_fallback(ch: char, size_px: f32, primary_space_adv: f32) -> f32 {
    if !ch.is_ascii() {
        let bank = font_bank();
        if let Ok(mut fb_guard) = bank.fallback.lock() {
            let fb_ref = fb_guard.get_or_insert_with(load_os_fallback_font);
            if let Some(font) = fb_ref.as_ref() {
                let gid = font.glyph_id(ch);
                if gid != 0 {
                    return font.h_advance_for_height(gid, size_px);
                }
            }
        }
    }
    primary_space_adv
}

fn measure_text_with_font(text: &str, font: &SkrifaFont, size_px: f32) -> f32 {
    let ppem = font.ppem_for_height(size_px);
    let space_adv = font.h_advance_for_ppem(font.glyph_id(' '), ppem);
    let mut w = 0.0f32;
    let mut prev_gid: Option<u16> = None;
    for ch in text.chars() {
        let gid = font.glyph_id(ch);
        if gid != 0 || ch == ' ' || ch == '\t' {
            if let Some(pg) = prev_gid {
                w += font.kern_for_ppem(pg, gid, ppem);
            }
            w += font.h_advance_for_ppem(gid, ppem);
            prev_gid = Some(gid);
        } else {
            prev_gid = None;
            w += measure_char_fallback(ch, size_px, space_adv);
        }
    }
    w
}

/// Measures the horizontal advance width of `text` using `style` (including real kerning pairs)
/// directly from font metrics without rasterizing glyph bitmaps or locking the glyph cache.
pub fn measure_text_styled(text: &str, style: TextStyle) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    if !text.is_ascii() {
        let script = super::bidi_shaper::detect_script(text);
        if script != super::bidi_shaper::ScriptKind::Latin
            && super::bidi_shaper::has_script_font(script)
        {
            return super::bidi_shaper::measure_shaped_text(text, style.size_px);
        }
    }
    let (_, snapped_px) = snap_size_q4(style.size_px);
    if style.family == FontFamily::CustomOs {
        if let Ok(guard) = font_bank().custom_os.lock() {
            if let Some(ref custom_font) = guard.font {
                return measure_text_with_font(text, custom_font, snapped_px);
            }
        }
    }
    let (primary, _) = resolve_builtin_font(style.family, style.bold, style.italic);
    if let Some(font) = primary {
        measure_text_with_font(text, font, snapped_px)
    } else {
        text.chars().count() as f32 * snapped_px * 0.5
    }
}

/// Measures the horizontal advance width of `text` at `size_px` using `UiSans`.
pub fn measure_text(text: &str, size_px: f32, bold: bool) -> f32 {
    measure_text_styled(text, TextStyle::ui(size_px * ui_font_scale(), bold))
}

fn truncate_with_font(text: &str, budget: f32, font: &SkrifaFont, size_px: f32) -> String {
    let ppem = font.ppem_for_height(size_px);
    let space_adv = font.h_advance_for_ppem(font.glyph_id(' '), ppem);
    let mut out = String::new();
    let mut cur_w = 0.0f32;
    let mut prev_gid: Option<u16> = None;
    for ch in text.chars() {
        let gid = font.glyph_id(ch);
        let (adv, k, next_prev) = if gid != 0 || ch == ' ' || ch == '\t' {
            let k = prev_gid.map(|pg| font.kern_for_ppem(pg, gid, ppem)).unwrap_or(0.0);
            (font.h_advance_for_ppem(gid, ppem), k, Some(gid))
        } else {
            (measure_char_fallback(ch, size_px, space_adv), 0.0, None)
        };
        if cur_w + k + adv > budget {
            break;
        }
        cur_w += k + adv;
        prev_gid = next_prev;
        out.push(ch);
    }
    out
}

/// Truncates `text` with `"…"` so its styled measured width does not exceed `max_w`.
#[allow(dead_code)]
pub fn truncate_ellipsis_styled(text: &str, max_w: f32, style: TextStyle) -> String {
    if max_w <= 4.0 {
        return String::new();
    }
    if measure_text_styled(text, style) <= max_w {
        return text.to_string();
    }
    let (_, snapped_px) = snap_size_q4(style.size_px);
    let ell = "…";
    let ell_w = measure_text_styled(ell, style);
    let budget = (max_w - ell_w).max(0.0);
    let mut out = if style.family == FontFamily::CustomOs {
        if let Ok(guard) = font_bank().custom_os.lock() {
            if let Some(ref custom_font) = guard.font {
                truncate_with_font(text, budget, custom_font, snapped_px)
            } else if let (Some(font), _) = resolve_builtin_font(style.family, style.bold, style.italic) {
                truncate_with_font(text, budget, font, snapped_px)
            } else {
                String::new()
            }
        } else {
            String::new()
        }
    } else if let (Some(font), _) = resolve_builtin_font(style.family, style.bold, style.italic) {
        truncate_with_font(text, budget, font, snapped_px)
    } else {
        String::new()
    };
    out.push_str(ell);
    out
}

/// Truncates `text` with `"..."` so its measured width does not exceed `max_w`.
pub fn truncate_ellipsis(text: &str, max_w: f32, size_px: f32, bold: bool) -> String {
    truncate_ellipsis_styled(text, max_w, TextStyle::ui(size_px * ui_font_scale(), bold))
}

/// Draws antialiased proportional styled text (with real kerning pairs) starting at `(x, y_top)`
/// and clipped horizontally to `max_x`. Returns the x-coordinate after the last drawn glyph.
#[allow(clippy::too_many_arguments)]
pub fn draw_text_styled_clipped(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    x: i32,
    y_top: i32,
    max_x: i32,
    text: &str,
    style: TextStyle,
    color: u32,
) -> i32 {
    if !text.is_ascii() {
        let script = super::bidi_shaper::detect_script(text);
        if script != super::bidi_shaper::ScriptKind::Latin
            && super::bidi_shaper::has_script_font(script)
        {
            return super::bidi_shaper::draw_shaped_text_clipped(
                buffer,
                buf_w,
                buf_h,
                x,
                y_top,
                max_x,
                0,
                buf_h as i32,
                text,
                style.size_px,
                color,
                script == super::bidi_shaper::ScriptKind::Arabic,
            );
        }
    }
    let clip_right = max_x.min(buf_w as i32);
    let (size_q4, snapped_px) = snap_size_q4(style.size_px);
    let mut pen_x = x as f32;
    let mut prev_gid: Option<u16> = None;

    let bank = font_bank();
    let mut custom_guard = if style.family == FontFamily::CustomOs {
        bank.custom_os.lock().ok()
    } else {
        None
    };
    let builtin_primary = if custom_guard.as_ref().and_then(|g| g.font.as_ref()).is_none() {
        resolve_builtin_font(style.family, style.bold, style.italic).0
    } else {
        None
    };
    let mut cache = bank.cache.lock().unwrap_or_else(|e| e.into_inner());

    for ch in text.chars() {
        if pen_x.floor() as i32 >= clip_right {
            break;
        }
        let key = GlyphKey {
            ch,
            size_q4,
            family: style.family,
            bold: style.bold,
            italic: style.italic,
        };
        if !cache.entries.contains_key(&key) {
            // Drop BOTH locks before rasterizing: rasterize_glyph_styled locks `custom_os`
            // for `FontFamily::CustomOs` and may perform OS fallback font I/O.
            drop(cache);
            drop(custom_guard);
            let glyph = rasterize_glyph_styled(ch, snapped_px, style);
            let bytes = glyph.alpha.len()
                + std::mem::size_of::<CachedGlyph>()
                + std::mem::size_of::<GlyphKey>()
                + 16;
            custom_guard = if style.family == FontFamily::CustomOs {
                bank.custom_os.lock().ok()
            } else {
                None
            };
            cache = bank.cache.lock().unwrap_or_else(|e| e.into_inner());
            if cache.total_bytes + bytes > MAX_GLYPH_CACHE_BYTES {
                cache.entries.clear();
                cache.total_bytes = 0;
            }
            cache.total_bytes += bytes;
            cache.entries.insert(key, glyph);
        }
        let g = &cache.entries[&key];
        if g.from_primary {
            if let Some(pg) = prev_gid {
                if pg != 0 && g.gid != 0 {
                    if let Some(ref custom_font) = custom_guard.as_ref().and_then(|cg| cg.font.as_ref()) {
                        pen_x += custom_font.kern_for_height(pg, g.gid, snapped_px);
                    } else if let Some(f) = builtin_primary {
                        pen_x += f.kern_for_height(pg, g.gid, snapped_px);
                    }
                }
            }
            prev_gid = Some(g.gid);
        } else {
            prev_gid = None;
        }
        if pen_x.floor() as i32 >= clip_right {
            break;
        }

        let gx0 = pen_x.round() as i32 + g.left;
        let gy0 = y_top + g.top;
        let row_start = (-gy0).max(0) as usize;
        let row_end = (buf_h as i32 - gy0).clamp(0, g.height as i32) as usize;
        let col_start = (-gx0).max(0) as usize;
        let col_end = (clip_right - gx0).clamp(0, g.width as i32) as usize;
        if row_start < row_end && col_start < col_end {
            let gw = g.width as usize;
            for row in row_start..row_end {
                let dst_row = ((gy0 + row as i32) as u32 * buf_w) as usize;
                let src_row = row * gw;
                for col in col_start..col_end {
                    let a = g.alpha[src_row + col] as u32;
                    if a == 0 {
                        continue;
                    }
                    let idx = dst_row + (gx0 + col as i32) as usize;
                    if a == 255 {
                        buffer[idx] = color;
                    } else {
                        buffer[idx] = blend_pixel(buffer[idx], color, a);
                    }
                }
            }
        }
        pen_x += g.advance;
    }
    pen_x.round() as i32
}

/// Computes the largest font size `<= base_size_px * ui_font_scale()` that fits
/// inside optional horizontal (`max_w`) and vertical (`max_h`) bounds without spilling over.
///
/// - At 100% (`ui_font_scale() <= 1.001`), returns `base_size_px` immediately.
/// - Above 100%, each UI element grows up to the user's chosen `ui_font_scale()` until
///   it reaches its own container's maximum non-overflowing size, then stops growing
///   while more spacious elements continue scaling.
#[inline(never)]
pub fn fit_ui_font_size(
    text: &str,
    base_size_px: f32,
    bold: bool,
    max_w: Option<f32>,
    max_h: Option<f32>,
) -> f32 {
    let scale = ui_font_scale();
    if scale <= 1.001 || text.is_empty() {
        return base_size_px * scale;
    }
    let mut eff = base_size_px * scale;
    if let Some(mh) = max_h {
        if mh > 2.0 {
            let v_cap = (mh * 0.84).max(base_size_px);
            eff = eff.min(v_cap);
        }
    }
    if let Some(mw) = max_w {
        if mw > 4.0 && eff > base_size_px {
            let cur_w = measure_text_styled(text, TextStyle::ui(eff, bold));
            if cur_w > mw && cur_w > 1.0 {
                eff = (eff * (mw / cur_w) * 0.98).clamp(base_size_px, eff);
            }
        }
    }
    eff
}

/// Draws antialiased proportional text starting at `(x, y_top)` and clipped horizontally to `max_x`.
/// Returns the x-coordinate after the last drawn glyph.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub fn draw_text_clipped(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    x: i32,
    y_top: i32,
    max_x: i32,
    text: &str,
    size_px: f32,
    color: u32,
    bold: bool,
) -> i32 {
    let avail_w = (max_x - x).max(0) as f32;
    let eff_sz = fit_ui_font_size(
        text,
        size_px,
        bold,
        if avail_w > 4.0 { Some(avail_w) } else { None },
        None,
    );
    draw_text_styled_clipped(
        buffer,
        buf_w,
        buf_h,
        x,
        y_top,
        max_x,
        text,
        TextStyle::ui(eff_sz, bold),
        color,
    )
}

/// Convenience wrapper without an explicit right clip beyond `buf_w`.
#[allow(clippy::too_many_arguments)]
pub fn draw_text(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    x: i32,
    y_top: i32,
    text: &str,
    size_px: f32,
    color: u32,
    bold: bool,
) -> i32 {
    draw_text_clipped(buffer, buf_w, buf_h, x, y_top, buf_w as i32, text, size_px, color, bold)
}

/// Draws styled text vertically centered inside `(box_y, box_y + box_h)`.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
#[allow(dead_code)]
pub fn draw_text_vcenter_styled(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    x: i32,
    box_y: i32,
    box_h: u32,
    max_x: i32,
    text: &str,
    style: TextStyle,
    color: u32,
) -> i32 {
    let y_top = box_y + ((box_h as f32 - style.size_px * 1.15) * 0.5).round() as i32;
    draw_text_styled_clipped(buffer, buf_w, buf_h, x, y_top, max_x, text, style, color)
}

/// Draws text vertically centered inside `(y, y + h)`.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub fn draw_text_vcenter(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    x: i32,
    box_y: i32,
    box_h: u32,
    max_x: i32,
    text: &str,
    size_px: f32,
    color: u32,
    bold: bool,
) -> i32 {
    let avail_w = (max_x - x).max(0) as f32;
    let eff_sz = fit_ui_font_size(
        text,
        size_px,
        bold,
        if avail_w > 4.0 { Some(avail_w) } else { None },
        Some(box_h as f32),
    );
    let y_top = box_y + ((box_h as f32 - eff_sz * 1.15) * 0.5).round() as i32;
    draw_text_styled_clipped(
        buffer,
        buf_w,
        buf_h,
        x,
        y_top,
        max_x,
        text,
        TextStyle::ui(eff_sz, bold),
        color,
    )
}

#[inline]
pub fn blend_pixel(dst: u32, color: u32, alpha: u32) -> u32 {
    if alpha == 0 {
        return dst;
    }
    if alpha >= 255 {
        return color;
    }
    let inv = 255 - alpha;
    // Bit-exact SWAR division by 255 for packed R+B and G channels (zero hardware divisions).
    let rb = (color & 0x00FF_00FF) * alpha + (dst & 0x00FF_00FF) * inv + 0x0080_0080;
    let rb = ((rb + ((rb >> 8) & 0x00FF_00FF)) >> 8) & 0x00FF_00FF;
    let g = (color & 0x0000_FF00) * alpha + (dst & 0x0000_FF00) * inv + 0x0000_8000;
    let g = ((g + (g >> 8)) >> 8) & 0x0000_FF00;
    rb | g
}

#[inline]
pub fn put_pixel_alpha(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    x: i32,
    y: i32,
    color: u32,
    alpha: u32,
) {
    if x < 0 || y < 0 || x >= buf_w as i32 || y >= buf_h as i32 || alpha == 0 {
        return;
    }
    let idx = (y as u32 * buf_w + x as u32) as usize;
    buffer[idx] = blend_pixel(buffer[idx], color, alpha);
}

/// Antialiased rounded rectangle fill.
#[allow(clippy::too_many_arguments)]
pub fn fill_rounded_rect(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    rx: i32,
    ry: i32,
    rw: u32,
    rh: u32,
    radius: f32,
    color: u32,
) {
    fill_rounded_rect_alpha(buffer, buf_w, buf_h, rx, ry, rw, rh, radius, color, 255);
}

/// Antialiased rounded rectangle fill with opacity `alpha` (`0..=255`).
#[allow(clippy::too_many_arguments)]
pub fn fill_rounded_rect_alpha(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    rx: i32,
    ry: i32,
    rw: u32,
    rh: u32,
    radius: f32,
    color: u32,
    alpha: u32,
) {
    if rw == 0 || rh == 0 || alpha == 0 {
        return;
    }
    let r = radius.clamp(0.0, (rw.min(rh) as f32) * 0.5);
    let x0 = rx.max(0);
    let y0 = ry.max(0);
    let x1 = (rx + rw as i32).min(buf_w as i32);
    let y1 = (ry + rh as i32).min(buf_h as i32);
    if x1 <= x0 || y1 <= y0 {
        return;
    }

    let left = rx as f32;
    let top = ry as f32;
    let right = (rx + rw as i32) as f32;
    let bottom = (ry + rh as i32) as f32;
    let r_ceil = r.ceil() as i32;

    for y in y0..y1 {
        let in_top_band = y < ry + r_ceil;
        let in_bot_band = y >= ry + rh as i32 - r_ceil;
        let row_start = (y as u32 * buf_w) as usize;

        if !in_top_band && !in_bot_band {
            if alpha == 255 {
                buffer[row_start + x0 as usize..row_start + x1 as usize].fill(color);
            } else {
                for x in x0..x1 {
                    let idx = row_start + x as usize;
                    buffer[idx] = blend_pixel(buffer[idx], color, alpha);
                }
            }
            continue;
        }

        let py = y as f32 + 0.5;
        let cy = if in_top_band { top + r } else { bottom - r };
        let dy = py - cy;

        for x in x0..x1 {
            let px = x as f32 + 0.5;
            let cov = if px < left + r {
                let dx = px - (left + r);
                (r + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0)
            } else if px > right - r {
                let dx = px - (right - r);
                (r + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0)
            } else {
                1.0
            };
            if cov > 0.0 {
                let a = ((cov * alpha as f32).round() as u32).min(255);
                let idx = row_start + x as usize;
                buffer[idx] = blend_pixel(buffer[idx], color, a);
            }
        }
    }
}

/// Antialiased 1px rounded rectangle border.
#[allow(clippy::too_many_arguments)]
pub fn stroke_rounded_rect(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    rx: i32,
    ry: i32,
    rw: u32,
    rh: u32,
    radius: f32,
    color: u32,
) {
    if rw < 2 || rh < 2 {
        return;
    }
    let r = radius.clamp(0.0, (rw.min(rh) as f32) * 0.5);
    let x0 = rx.max(0);
    let y0 = ry.max(0);
    let x1 = (rx + rw as i32).min(buf_w as i32);
    let y1 = (ry + rh as i32).min(buf_h as i32);
    if x1 <= x0 || y1 <= y0 {
        return;
    }

    let left = rx as f32;
    let top = ry as f32;
    let right = (rx + rw as i32) as f32;
    let bottom = (ry + rh as i32) as f32;
    let r_ceil = r.ceil() as i32 + 1;

    // Straight top & bottom edges between corners
    let sx0 = (rx + r.ceil() as i32).max(0);
    let sx1 = (rx + rw as i32 - r.ceil() as i32).min(buf_w as i32);
    if sx1 > sx0 {
        if ry >= 0 && ry < buf_h as i32 {
            let row = (ry as u32 * buf_w) as usize;
            buffer[row + sx0 as usize..row + sx1 as usize].fill(color);
        }
        let by = ry + rh as i32 - 1;
        if by >= 0 && by < buf_h as i32 {
            let row = (by as u32 * buf_w) as usize;
            buffer[row + sx0 as usize..row + sx1 as usize].fill(color);
        }
    }

    // Straight left & right edges between corners
    let sy0 = (ry + r.ceil() as i32).max(0);
    let sy1 = (ry + rh as i32 - r.ceil() as i32).min(buf_h as i32);
    for y in sy0..sy1 {
        let row = (y as u32 * buf_w) as usize;
        if rx >= 0 && rx < buf_w as i32 {
            buffer[row + rx as usize] = color;
        }
        let bx = rx + rw as i32 - 1;
        if bx >= 0 && bx < buf_w as i32 {
            buffer[row + bx as usize] = color;
        }
    }

    if r <= 0.5 {
        return;
    }

    // Antialiased 4 corner arcs
    let corners = [
        (left + r, top + r, -1.0f32, -1.0f32, x0.max(rx), (rx + r_ceil).min(x1), y0.max(ry), (ry + r_ceil).min(y1)),
        (right - r, top + r, 1.0f32, -1.0f32, (rx + rw as i32 - r_ceil).max(x0), x1, y0.max(ry), (ry + r_ceil).min(y1)),
        (left + r, bottom - r, -1.0f32, 1.0f32, x0.max(rx), (rx + r_ceil).min(x1), (ry + rh as i32 - r_ceil).max(y0), y1),
        (right - r, bottom - r, 1.0f32, 1.0f32, (rx + rw as i32 - r_ceil).max(x0), x1, (ry + rh as i32 - r_ceil).max(y0), y1),
    ];
    for (cx, cy, sx, sy, cx0, cx1, cy0, cy1) in corners {
        for y in cy0..cy1 {
            let py = y as f32 + 0.5;
            let dy = py - cy;
            if dy * sy < 0.0 {
                continue;
            }
            for x in cx0..cx1 {
                let px = x as f32 + 0.5;
                let dx = px - cx;
                if dx * sx < 0.0 {
                    continue;
                }
                let dist = (dx * dx + dy * dy).sqrt();
                let ring = (1.0 - (dist - (r - 0.5)).abs()).clamp(0.0, 1.0);
                if ring > 0.0 {
                    let a = (ring * 255.0).round() as u32;
                    put_pixel_alpha(buffer, buf_w, buf_h, x, y, color, a);
                }
            }
        }
    }
}

/// Top-rounded-only rectangle fill (for browser/folder style tabs).
#[allow(clippy::too_many_arguments)]
pub fn fill_top_rounded_rect(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    rx: i32,
    ry: i32,
    rw: u32,
    rh: u32,
    radius: f32,
    color: u32,
) {
    if rw == 0 || rh == 0 {
        return;
    }
    let r = radius.clamp(0.0, (rw as f32 * 0.5).min(rh as f32));
    let x0 = rx.max(0);
    let y0 = ry.max(0);
    let x1 = (rx + rw as i32).min(buf_w as i32);
    let y1 = (ry + rh as i32).min(buf_h as i32);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let left = rx as f32;
    let top = ry as f32;
    let right = (rx + rw as i32) as f32;
    let r_ceil = r.ceil() as i32;

    for y in y0..y1 {
        let row_start = (y as u32 * buf_w) as usize;
        if y >= ry + r_ceil {
            buffer[row_start + x0 as usize..row_start + x1 as usize].fill(color);
            continue;
        }
        let py = y as f32 + 0.5;
        let dy = py - (top + r);
        for x in x0..x1 {
            let px = x as f32 + 0.5;
            let cov = if px < left + r {
                let dx = px - (left + r);
                (r + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0)
            } else if px > right - r {
                let dx = px - (right - r);
                (r + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0)
            } else {
                1.0
            };
            if cov > 0.0 {
                let idx = row_start + x as usize;
                buffer[idx] = blend_pixel(buffer[idx], color, (cov * 255.0).round() as u32);
            }
        }
    }
}

/// Draws a soft multi-step rectangular drop shadow behind pages, dropdowns, and cards.
#[allow(clippy::too_many_arguments)]
pub fn draw_soft_shadow(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    rx: i32,
    ry: i32,
    rw: u32,
    rh: u32,
    radius: f32,
    spread: i32,
    offset_y: i32,
    rgb: (u32, u32, u32),
    max_alpha: u32,
) {
    if spread <= 0 || max_alpha == 0 || rw == 0 || rh == 0 {
        return;
    }
    let color = (rgb.0 << 16) | (rgb.1 << 8) | rgb.2;
    let steps = spread.clamp(2, 10);
    // Paint only the outer perimeter bands around the box to avoid over-darkening the interior.
    let x0 = rx.saturating_sub(steps).max(0);
    let y0 = (ry.saturating_add(offset_y)).saturating_sub(steps).max(0);
    let x1 = rx.saturating_add(rw.min(i32::MAX as u32) as i32).saturating_add(steps).min(buf_w as i32);
    let y1 = ry.saturating_add(offset_y).saturating_add(rh.min(i32::MAX as u32) as i32).saturating_add(steps).min(buf_h as i32);
    if x1 <= x0 || y1 <= y0 {
        return;
    }

    let inner_left = rx as f32 + radius;
    let inner_right = (rx + rw as i32) as f32 - radius;
    let inner_top = (ry + offset_y) as f32 + radius;
    let inner_bottom = (ry + offset_y + rh as i32) as f32 - radius;
    let inv_spread = 1.0 / (steps as f32);
    let steps_f = steps as f32;
    let max_a_f = max_alpha as f32;

    let r_inset = radius.ceil() as i32;
    let skip_x0 = (rx + r_inset).clamp(x0, x1);
    let skip_x1 = (rx + rw as i32 - r_inset).clamp(skip_x0, x1);
    let skip_y0 = ry + r_inset;
    let skip_y1 = ry + rh as i32 - r_inset;

    let mut shade_span = |row_start: usize, py: f32, sx0: i32, sx1: i32| {
        let dy = if py < inner_top {
            inner_top - py
        } else if py > inner_bottom {
            py - inner_bottom
        } else {
            0.0
        };
        for x in sx0..sx1 {
            let px = x as f32 + 0.5;
            let dx = if px < inner_left {
                inner_left - px
            } else if px > inner_right {
                px - inner_right
            } else {
                0.0
            };
            let dist = if dx == 0.0 {
                dy - radius
            } else if dy == 0.0 {
                dx - radius
            } else {
                (dx * dx + dy * dy).sqrt() - radius
            };
            if dist >= 0.0 && dist < steps_f {
                let t = 1.0 - dist * inv_spread;
                let a = ((t * t) * max_a_f).round() as u32;
                if a > 0 {
                    let idx = row_start + x as usize;
                    buffer[idx] = blend_pixel(buffer[idx], color, a);
                }
            }
        }
    };

    for y in y0..y1 {
        let py = y as f32 + 0.5;
        let row_start = (y as u32 * buf_w) as usize;
        if y >= skip_y0 && y < skip_y1 {
            if x0 < skip_x0 {
                shade_span(row_start, py, x0, skip_x0);
            }
            if skip_x1 < x1 {
                shade_span(row_start, py, skip_x1, x1);
            }
        } else {
            shade_span(row_start, py, x0, x1);
        }
    }
}

/// Draws a dashed 1px rectangle border (for drop zones and printable margin guides).
#[allow(clippy::too_many_arguments)]
pub fn draw_dashed_rect(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    rx: i32,
    ry: i32,
    rw: u32,
    rh: u32,
    dash: i32,
    gap: i32,
    color: u32,
) {
    if rw < 2 || rh < 2 {
        return;
    }
    let period = (dash + gap).max(2);
    let x1 = rx + rw as i32 - 1;
    let y1 = ry + rh as i32 - 1;
    for dx in 0..rw as i32 {
        if dx % period < dash {
            put_pixel_alpha(buffer, buf_w, buf_h, rx + dx, ry, color, 255);
            put_pixel_alpha(buffer, buf_w, buf_h, rx + dx, y1, color, 255);
        }
    }
    for dy in 0..rh as i32 {
        if dy % period < dash {
            put_pixel_alpha(buffer, buf_w, buf_h, rx, ry + dy, color, 255);
            put_pixel_alpha(buffer, buf_w, buf_h, x1, ry + dy, color, 255);
        }
    }
}

/// Antialiased filled circle.
#[allow(clippy::too_many_arguments)]
pub fn fill_circle_aa(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    cx: f32,
    cy: f32,
    radius: f32,
    color: u32,
) {
    let x0 = ((cx - radius - 1.0).floor() as i32).max(0);
    let y0 = ((cy - radius - 1.0).floor() as i32).max(0);
    let x1 = ((cx + radius + 1.0).ceil() as i32).min(buf_w as i32);
    let y1 = ((cy + radius + 1.0).ceil() as i32).min(buf_h as i32);
    for y in y0..y1 {
        let dy = (y as f32 + 0.5) - cy;
        for x in x0..x1 {
            let dx = (x as f32 + 0.5) - cx;
            let cov = (radius + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0);
            if cov > 0.0 {
                put_pixel_alpha(buffer, buf_w, buf_h, x, y, color, (cov * 255.0).round() as u32);
            }
        }
    }
}

/// Antialiased circle outline.
#[allow(clippy::too_many_arguments)]
pub fn stroke_circle_aa(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    cx: f32,
    cy: f32,
    radius: f32,
    thickness: f32,
    color: u32,
) {
    let half_t = (thickness * 0.5).max(0.5);
    let outer = radius + half_t + 1.0;
    let x0 = ((cx - outer).floor() as i32).max(0);
    let y0 = ((cy - outer).floor() as i32).max(0);
    let x1 = ((cx + outer).ceil() as i32).min(buf_w as i32);
    let y1 = ((cy + outer).ceil() as i32).min(buf_h as i32);
    for y in y0..y1 {
        let dy = (y as f32 + 0.5) - cy;
        for x in x0..x1 {
            let dx = (x as f32 + 0.5) - cx;
            let dist = ((dx * dx + dy * dy).sqrt() - radius).abs();
            let cov = (half_t + 0.5 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                put_pixel_alpha(buffer, buf_w, buf_h, x, y, color, (cov * 255.0).round() as u32);
            }
        }
    }
}

/// Antialiased thick line segment (capsule SDF).
#[allow(clippy::too_many_arguments)]
pub fn draw_line_aa(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    thickness: f32,
    color: u32,
) {
    let half_t = (thickness * 0.5).max(0.5);
    let pad = half_t + 1.2;
    let bx0 = ((x0.min(x1) - pad).floor() as i32).max(0);
    let by0 = ((y0.min(y1) - pad).floor() as i32).max(0);
    let bx1 = ((x0.max(x1) + pad).ceil() as i32).min(buf_w as i32);
    let by1 = ((y0.max(y1) + pad).ceil() as i32).min(buf_h as i32);

    let vx = x1 - x0;
    let vy = y1 - y0;
    let len_sq = (vx * vx + vy * vy).max(1e-6);

    for y in by0..by1 {
        let py = y as f32 + 0.5;
        for x in bx0..bx1 {
            let px = x as f32 + 0.5;
            let t = (((px - x0) * vx + (py - y0) * vy) / len_sq).clamp(0.0, 1.0);
            let proj_x = x0 + t * vx;
            let proj_y = y0 + t * vy;
            let dist = ((px - proj_x).powi(2) + (py - proj_y).powi(2)).sqrt();
            let cov = (half_t + 0.5 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                put_pixel_alpha(buffer, buf_w, buf_h, x, y, color, (cov * 255.0).round() as u32);
            }
        }
    }
}

/// Crisp resolution-independent procedural UI icons.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum UiIcon {
    Sidebar,
    Grid,
    Open,
    Save,
    SaveAs,
    Print,
    ChevronLeft,
    ChevronRight,
    ChevronDown,
    MoveUp,
    MoveDown,
    ZoomOut,
    ZoomIn,
    FitPage,
    FitWidth,
    FitText,
    TwoPage,
    Continuous,
    TextView,
    Fullscreen,
    Presentation,
    Select,
    Hand,
    Highlight,
    Underline,
    Strikethrough,
    Note,
    Pen,
    TextBox,
    RectShape,
    ArrowShape,
    Redact,
    Crop,
    Stamp,
    Rotate,
    Search,
    Filter,
    Sun,
    Moon,
    Close,
    Plus,
    Check,
    Document,
    Star,
    #[allow(dead_code)]
    DocPdf,
    #[allow(dead_code)]
    DocEpub,
    #[allow(dead_code)]
    DocMarkdown,
    #[allow(dead_code)]
    DocLatex,
    #[allow(dead_code)]
    DocWord,
    #[allow(dead_code)]
    DocComic,
    Undo,
    Redo,
    Export,
    Layers,
    Trash,
    Bookmark,
    Annotation,
}

const STAR_ICON_PTS: [(f32, f32); 10] = [
    (0.50, 0.12),
    (0.61, 0.37),
    (0.88, 0.40),
    (0.68, 0.59),
    (0.73, 0.86),
    (0.50, 0.72),
    (0.27, 0.86),
    (0.32, 0.59),
    (0.12, 0.40),
    (0.39, 0.37),
];

/// Draws a 5-point star icon inside `(x, y, size, size)`, optionally filled with `fill_color`.
#[allow(clippy::too_many_arguments)]
pub fn draw_star_icon(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    x: i32,
    y: i32,
    size: u32,
    fill_color: Option<u32>,
    stroke_color: u32,
) {
    if size < 4 {
        return;
    }
    if let Some(fill) = fill_color {
        let s = size as f32;
        let fx = x as f32;
        let fy = y as f32;
        let poly: [(f32, f32); 10] = std::array::from_fn(|i| {
            (fx + STAR_ICON_PTS[i].0 * s, fy + STAR_ICON_PTS[i].1 * s)
        });
        let y_min = y.max(0);
        let y_max = (y + size as i32).min(buf_h as i32);
        let mut xs = [0.0f32; 10];
        for py in y_min..y_max {
            let scan_y = py as f32 + 0.5;
            let mut n = 0usize;
            for i in 0..poly.len() {
                let (x0, y0) = poly[i];
                let (x1, y1) = poly[(i + 1) % poly.len()];
                if (y0 <= scan_y && y1 > scan_y) || (y1 <= scan_y && y0 > scan_y) {
                    let t = (scan_y - y0) / (y1 - y0);
                    xs[n] = x0 + t * (x1 - x0);
                    n += 1;
                }
            }
            xs[..n].sort_by(|a, b| a.total_cmp(b));
            let row_off = (py as usize) * (buf_w as usize);
            let mut k = 0usize;
            while k + 1 < n {
                let x0 = (xs[k].floor() as i32).max(0);
                let x1 = (xs[k + 1].ceil() as i32).min(buf_w as i32);
                for px in x0..x1 {
                    buffer[row_off + px as usize] = fill;
                }
                k += 2;
            }
        }
    }
    draw_icon(buffer, buf_w, buf_h, UiIcon::Star, x, y, size, stroke_color);
}

/// Draws `icon` inside the square `(x, y, size, size)` with stroke scaled proportionally.
#[allow(clippy::too_many_arguments)]
pub fn draw_icon(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    icon: UiIcon,
    x: i32,
    y: i32,
    size: u32,
    color: u32,
) {
    let s = size as f32;
    let fx = x as f32;
    let fy = y as f32;
    let t = (s / 11.5).clamp(1.15, 2.4);
    let p = |u: f32, v: f32| -> (f32, f32) { (fx + u * s, fy + v * s) };
    let line = |buf: &mut [u32], u0: f32, v0: f32, u1: f32, v1: f32| {
        let (ax, ay) = p(u0, v0);
        let (bx, by) = p(u1, v1);
        draw_line_aa(buf, buf_w, buf_h, ax, ay, bx, by, t, color);
    };

    match icon {
        UiIcon::Sidebar => {
            stroke_rounded_rect(buffer, buf_w, buf_h, x + (s * 0.12) as i32, y + (s * 0.16) as i32, (s * 0.76) as u32, (s * 0.68) as u32, (s * 0.12).max(1.5), color);
            line(buffer, 0.38, 0.20, 0.38, 0.80);
        }
        UiIcon::Grid => {
            let g = (s * 0.32).round() as u32;
            let o1 = (s * 0.13).round() as i32;
            let o2 = (s * 0.55).round() as i32;
            let rad = (s * 0.08).max(1.0);
            stroke_rounded_rect(buffer, buf_w, buf_h, x + o1, y + o1, g, g, rad, color);
            stroke_rounded_rect(buffer, buf_w, buf_h, x + o2, y + o1, g, g, rad, color);
            stroke_rounded_rect(buffer, buf_w, buf_h, x + o1, y + o2, g, g, rad, color);
            stroke_rounded_rect(buffer, buf_w, buf_h, x + o2, y + o2, g, g, rad, color);
        }
        UiIcon::Open => {
            // Folder outline
            line(buffer, 0.14, 0.24, 0.42, 0.24);
            line(buffer, 0.42, 0.24, 0.52, 0.35);
            line(buffer, 0.52, 0.35, 0.86, 0.35);
            line(buffer, 0.86, 0.35, 0.86, 0.78);
            line(buffer, 0.86, 0.78, 0.14, 0.78);
            line(buffer, 0.14, 0.78, 0.14, 0.24);
        }
        UiIcon::Save => {
            // Floppy outline + inner label
            line(buffer, 0.18, 0.16, 0.70, 0.16);
            line(buffer, 0.70, 0.16, 0.84, 0.30);
            line(buffer, 0.84, 0.30, 0.84, 0.84);
            line(buffer, 0.84, 0.84, 0.18, 0.84);
            line(buffer, 0.18, 0.84, 0.18, 0.16);
            line(buffer, 0.34, 0.16, 0.34, 0.38);
            line(buffer, 0.34, 0.38, 0.64, 0.38);
            line(buffer, 0.64, 0.38, 0.64, 0.16);
            line(buffer, 0.30, 0.84, 0.30, 0.56);
            line(buffer, 0.30, 0.56, 0.72, 0.56);
            line(buffer, 0.72, 0.56, 0.72, 0.84);
        }
        UiIcon::Print => {
            // Top paper feed
            line(buffer, 0.30, 0.38, 0.30, 0.16);
            line(buffer, 0.30, 0.16, 0.70, 0.16);
            line(buffer, 0.70, 0.16, 0.70, 0.38);
            // Printer body
            stroke_rounded_rect(buffer, buf_w, buf_h, x + (s * 0.14) as i32, y + (s * 0.36) as i32, (s * 0.72) as u32, (s * 0.34) as u32, (s * 0.1).max(1.5), color);
            // Bottom paper sheet
            line(buffer, 0.30, 0.62, 0.70, 0.62);
            line(buffer, 0.30, 0.62, 0.30, 0.86);
            line(buffer, 0.30, 0.86, 0.70, 0.86);
            line(buffer, 0.70, 0.86, 0.70, 0.62);
        }
        UiIcon::ChevronLeft => {
            line(buffer, 0.62, 0.22, 0.34, 0.50);
            line(buffer, 0.34, 0.50, 0.62, 0.78);
        }
        UiIcon::ChevronRight => {
            line(buffer, 0.38, 0.22, 0.66, 0.50);
            line(buffer, 0.66, 0.50, 0.38, 0.78);
        }
        UiIcon::ChevronDown => {
            line(buffer, 0.22, 0.38, 0.50, 0.66);
            line(buffer, 0.50, 0.66, 0.78, 0.38);
        }
        UiIcon::ZoomOut => {
            line(buffer, 0.22, 0.50, 0.78, 0.50);
        }
        UiIcon::ZoomIn | UiIcon::Plus => {
            line(buffer, 0.22, 0.50, 0.78, 0.50);
            line(buffer, 0.50, 0.22, 0.50, 0.78);
        }
        UiIcon::FitPage => {
            stroke_rounded_rect(buffer, buf_w, buf_h, x + (s * 0.22) as i32, y + (s * 0.14) as i32, (s * 0.56) as u32, (s * 0.72) as u32, (s * 0.08).max(1.0), color);
            line(buffer, 0.34, 0.36, 0.66, 0.36);
            line(buffer, 0.34, 0.52, 0.66, 0.52);
            line(buffer, 0.34, 0.68, 0.54, 0.68);
        }
        UiIcon::FitWidth => {
            line(buffer, 0.14, 0.22, 0.14, 0.78);
            line(buffer, 0.86, 0.22, 0.86, 0.78);
            line(buffer, 0.24, 0.50, 0.76, 0.50);
            line(buffer, 0.36, 0.38, 0.24, 0.50);
            line(buffer, 0.36, 0.62, 0.24, 0.50);
            line(buffer, 0.64, 0.38, 0.76, 0.50);
            line(buffer, 0.64, 0.62, 0.76, 0.50);
        }
        UiIcon::TwoPage => {
            let pw = (s * 0.36) as u32;
            let ph = (s * 0.66) as u32;
            stroke_rounded_rect(buffer, buf_w, buf_h, x + (s * 0.10) as i32, y + (s * 0.17) as i32, pw, ph, 1.5, color);
            stroke_rounded_rect(buffer, buf_w, buf_h, x + (s * 0.54) as i32, y + (s * 0.17) as i32, pw, ph, 1.5, color);
        }
        UiIcon::Continuous => {
            stroke_rounded_rect(buffer, buf_w, buf_h, x + (s * 0.24) as i32, y + (s * 0.10) as i32, (s * 0.52) as u32, (s * 0.36) as u32, 1.5, color);
            stroke_rounded_rect(buffer, buf_w, buf_h, x + (s * 0.24) as i32, y + (s * 0.54) as i32, (s * 0.52) as u32, (s * 0.36) as u32, 1.5, color);
        }
        UiIcon::Select => {
            // I-beam text cursor
            line(buffer, 0.34, 0.18, 0.66, 0.18);
            line(buffer, 0.50, 0.18, 0.50, 0.82);
            line(buffer, 0.34, 0.82, 0.66, 0.82);
        }
        UiIcon::Hand => {
            // Open-palm pan / grab hand icon
            // Four fingers
            line(buffer, 0.36, 0.48, 0.36, 0.22);
            line(buffer, 0.48, 0.46, 0.48, 0.16);
            line(buffer, 0.60, 0.48, 0.60, 0.20);
            line(buffer, 0.72, 0.52, 0.72, 0.30);
            // Thumb on left
            line(buffer, 0.32, 0.64, 0.20, 0.48);
            // Palm outline & wrist base
            line(buffer, 0.32, 0.64, 0.36, 0.82);
            line(buffer, 0.36, 0.82, 0.68, 0.82);
            line(buffer, 0.68, 0.82, 0.72, 0.52);
        }
        UiIcon::Highlight => {
            // Diagonal highlighter pen + underline
            line(buffer, 0.22, 0.82, 0.78, 0.82);
            line(buffer, 0.30, 0.68, 0.66, 0.24);
            line(buffer, 0.66, 0.24, 0.78, 0.34);
            line(buffer, 0.78, 0.34, 0.42, 0.74);
            line(buffer, 0.42, 0.74, 0.30, 0.68);
        }
        UiIcon::Redact => {
            // Solid bar inside frame
            stroke_rounded_rect(buffer, buf_w, buf_h, x + (s * 0.14) as i32, y + (s * 0.20) as i32, (s * 0.72) as u32, (s * 0.60) as u32, 2.0, color);
            fill_rounded_rect(buffer, buf_w, buf_h, x + (s * 0.25) as i32, y + (s * 0.40) as i32, (s * 0.50) as u32, (s * 0.22) as u32, 1.0, color);
        }
        UiIcon::Crop => {
            line(buffer, 0.28, 0.14, 0.28, 0.72);
            line(buffer, 0.28, 0.72, 0.86, 0.72);
            line(buffer, 0.14, 0.28, 0.72, 0.28);
            line(buffer, 0.72, 0.28, 0.72, 0.86);
        }
        UiIcon::Stamp => {
            // Framed image mountain/sun
            stroke_rounded_rect(buffer, buf_w, buf_h, x + (s * 0.14) as i32, y + (s * 0.18) as i32, (s * 0.72) as u32, (s * 0.64) as u32, 2.0, color);
            line(buffer, 0.22, 0.70, 0.44, 0.48);
            line(buffer, 0.44, 0.48, 0.60, 0.62);
            line(buffer, 0.56, 0.58, 0.70, 0.44);
            line(buffer, 0.70, 0.44, 0.80, 0.68);
        }
        UiIcon::Rotate => {
            let (cx, cy) = p(0.50, 0.52);
            stroke_circle_aa(buffer, buf_w, buf_h, cx, cy, s * 0.30, t, color);
            // Arrow head on top-right
            line(buffer, 0.66, 0.16, 0.80, 0.30);
            line(buffer, 0.80, 0.30, 0.60, 0.34);
        }
        UiIcon::Search => {
            let (cx, cy) = p(0.43, 0.43);
            stroke_circle_aa(buffer, buf_w, buf_h, cx, cy, s * 0.26, t, color);
            line(buffer, 0.63, 0.63, 0.85, 0.85);
        }
        UiIcon::Filter => {
            let (cx, cy) = p(0.50, 0.50);
            stroke_circle_aa(buffer, buf_w, buf_h, cx, cy, s * 0.33, t, color);
            line(buffer, 0.50, 0.19, 0.50, 0.81);
            line(buffer, 0.50, 0.34, 0.76, 0.34);
            line(buffer, 0.50, 0.50, 0.80, 0.50);
            line(buffer, 0.50, 0.66, 0.76, 0.66);
        }
        UiIcon::Sun => {
            let (cx, cy) = p(0.50, 0.50);
            stroke_circle_aa(buffer, buf_w, buf_h, cx, cy, s * 0.19, t, color);
            line(buffer, 0.50, 0.12, 0.50, 0.22);
            line(buffer, 0.50, 0.78, 0.50, 0.88);
            line(buffer, 0.12, 0.50, 0.22, 0.50);
            line(buffer, 0.78, 0.50, 0.88, 0.50);
            line(buffer, 0.23, 0.23, 0.30, 0.30);
            line(buffer, 0.70, 0.70, 0.77, 0.77);
            line(buffer, 0.77, 0.23, 0.70, 0.30);
            line(buffer, 0.30, 0.70, 0.23, 0.77);
        }
        UiIcon::Moon => {
            // Crescent moon drawn via two offset arcs
            let (cx, cy) = p(0.52, 0.50);
            let r = s * 0.32;
            let cut_x = cx + s * 0.16;
            let cut_y = cy - s * 0.12;
            let cut_r = s * 0.27;
            let x0 = ((cx - r - 1.0).floor() as i32).max(0);
            let y0 = ((cy - r - 1.0).floor() as i32).max(0);
            let x1 = ((cx + r + 1.0).ceil() as i32).min(buf_w as i32);
            let y1 = ((cy + r + 1.0).ceil() as i32).min(buf_h as i32);
            for py_i in y0..y1 {
                let py = py_i as f32 + 0.5;
                for px_i in x0..x1 {
                    let px = px_i as f32 + 0.5;
                    let d_outer = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
                    let d_cut = ((px - cut_x).powi(2) + (py - cut_y).powi(2)).sqrt();
                    let cov_in = (r + 0.5 - d_outer).clamp(0.0, 1.0);
                    let cov_out = (d_cut - cut_r + 0.5).clamp(0.0, 1.0);
                    let cov = cov_in.min(cov_out);
                    if cov > 0.0 {
                        put_pixel_alpha(buffer, buf_w, buf_h, px_i, py_i, color, (cov * 255.0).round() as u32);
                    }
                }
            }
        }
        UiIcon::Close => {
            line(buffer, 0.25, 0.25, 0.75, 0.75);
            line(buffer, 0.75, 0.25, 0.25, 0.75);
        }
        UiIcon::Check => {
            line(buffer, 0.18, 0.54, 0.40, 0.76);
            line(buffer, 0.40, 0.76, 0.82, 0.26);
        }
        UiIcon::Document => {
            line(buffer, 0.22, 0.12, 0.60, 0.12);
            line(buffer, 0.60, 0.12, 0.78, 0.30);
            line(buffer, 0.78, 0.30, 0.78, 0.88);
            line(buffer, 0.78, 0.88, 0.22, 0.88);
            line(buffer, 0.22, 0.88, 0.22, 0.12);
            line(buffer, 0.60, 0.12, 0.60, 0.30);
            line(buffer, 0.60, 0.30, 0.78, 0.30);
            line(buffer, 0.34, 0.48, 0.66, 0.48);
            line(buffer, 0.34, 0.64, 0.66, 0.64);
        }
        UiIcon::Star => {
            for i in 0..STAR_ICON_PTS.len() {
                let (x0, y0) = STAR_ICON_PTS[i];
                let (x1, y1) = STAR_ICON_PTS[(i + 1) % STAR_ICON_PTS.len()];
                line(buffer, x0, y0, x1, y1);
            }
        }
        UiIcon::SaveAs => {
            // Floppy outline + small '+' badge on bottom-right
            line(buffer, 0.14, 0.14, 0.66, 0.14);
            line(buffer, 0.66, 0.14, 0.80, 0.28);
            line(buffer, 0.80, 0.28, 0.80, 0.56);
            line(buffer, 0.14, 0.14, 0.14, 0.84);
            line(buffer, 0.14, 0.84, 0.54, 0.84);
            line(buffer, 0.28, 0.14, 0.28, 0.38);
            line(buffer, 0.28, 0.38, 0.60, 0.38);
            line(buffer, 0.60, 0.38, 0.60, 0.14);
            // '+' badge
            line(buffer, 0.62, 0.76, 0.90, 0.76);
            line(buffer, 0.76, 0.62, 0.76, 0.90);
        }
        UiIcon::MoveUp => {
            line(buffer, 0.50, 0.20, 0.50, 0.82);
            line(buffer, 0.26, 0.44, 0.50, 0.20);
            line(buffer, 0.74, 0.44, 0.50, 0.20);
        }
        UiIcon::MoveDown => {
            line(buffer, 0.50, 0.18, 0.50, 0.80);
            line(buffer, 0.26, 0.56, 0.50, 0.80);
            line(buffer, 0.74, 0.56, 0.50, 0.80);
        }
        UiIcon::FitText => {
            // Left & right inward crop brackets + text lines between them
            line(buffer, 0.14, 0.22, 0.14, 0.78);
            line(buffer, 0.86, 0.22, 0.86, 0.78);
            line(buffer, 0.28, 0.32, 0.72, 0.32);
            line(buffer, 0.28, 0.50, 0.72, 0.50);
            line(buffer, 0.28, 0.68, 0.62, 0.68);
        }
        UiIcon::TextView => {
            line(buffer, 0.16, 0.24, 0.84, 0.24);
            line(buffer, 0.16, 0.42, 0.84, 0.42);
            line(buffer, 0.16, 0.60, 0.76, 0.60);
            line(buffer, 0.16, 0.78, 0.58, 0.78);
        }
        UiIcon::Fullscreen => {
            // Four outward corners
            line(buffer, 0.16, 0.36, 0.16, 0.16);
            line(buffer, 0.16, 0.16, 0.36, 0.16);
            line(buffer, 0.64, 0.16, 0.84, 0.16);
            line(buffer, 0.84, 0.16, 0.84, 0.36);
            line(buffer, 0.84, 0.64, 0.84, 0.84);
            line(buffer, 0.84, 0.84, 0.64, 0.84);
            line(buffer, 0.36, 0.84, 0.16, 0.84);
            line(buffer, 0.16, 0.84, 0.16, 0.64);
        }
        UiIcon::Presentation => {
            // Screen frame + play triangle
            line(buffer, 0.14, 0.18, 0.86, 0.18);
            line(buffer, 0.86, 0.18, 0.86, 0.72);
            line(buffer, 0.86, 0.72, 0.14, 0.72);
            line(buffer, 0.14, 0.72, 0.14, 0.18);
            line(buffer, 0.50, 0.72, 0.50, 0.86);
            line(buffer, 0.34, 0.86, 0.66, 0.86);
            line(buffer, 0.42, 0.33, 0.62, 0.45);
            line(buffer, 0.62, 0.45, 0.42, 0.57);
            line(buffer, 0.42, 0.57, 0.42, 0.33);
        }
        UiIcon::Underline => {
            // 'U' + bottom bar
            line(buffer, 0.28, 0.18, 0.28, 0.54);
            line(buffer, 0.28, 0.54, 0.38, 0.66);
            line(buffer, 0.38, 0.66, 0.62, 0.66);
            line(buffer, 0.62, 0.66, 0.72, 0.54);
            line(buffer, 0.72, 0.54, 0.72, 0.18);
            line(buffer, 0.20, 0.84, 0.80, 0.84);
        }
        UiIcon::Strikethrough => {
            // Stylized 'S' + center strike line
            line(buffer, 0.68, 0.24, 0.34, 0.24);
            line(buffer, 0.34, 0.24, 0.30, 0.38);
            line(buffer, 0.30, 0.38, 0.68, 0.58);
            line(buffer, 0.68, 0.58, 0.66, 0.76);
            line(buffer, 0.66, 0.76, 0.30, 0.76);
            line(buffer, 0.14, 0.50, 0.86, 0.50);
        }
        UiIcon::Note => {
            // Sticky note square with folded bottom-right corner
            line(buffer, 0.18, 0.16, 0.82, 0.16);
            line(buffer, 0.82, 0.16, 0.82, 0.62);
            line(buffer, 0.82, 0.62, 0.62, 0.82);
            line(buffer, 0.62, 0.82, 0.18, 0.82);
            line(buffer, 0.18, 0.82, 0.18, 0.16);
            line(buffer, 0.62, 0.82, 0.62, 0.62);
            line(buffer, 0.62, 0.62, 0.82, 0.62);
            line(buffer, 0.30, 0.34, 0.68, 0.34);
            line(buffer, 0.30, 0.50, 0.58, 0.50);
        }
        UiIcon::Pen => {
            // Diagonal fountain/ink pen + freehand wave
            line(buffer, 0.22, 0.78, 0.74, 0.22);
            line(buffer, 0.62, 0.16, 0.82, 0.34);
            line(buffer, 0.22, 0.78, 0.34, 0.74);
            line(buffer, 0.42, 0.84, 0.60, 0.74);
            line(buffer, 0.60, 0.74, 0.82, 0.84);
        }
        UiIcon::TextBox => {
            // Outer box + 'T' inside
            line(buffer, 0.14, 0.18, 0.86, 0.18);
            line(buffer, 0.86, 0.18, 0.86, 0.82);
            line(buffer, 0.86, 0.82, 0.14, 0.82);
            line(buffer, 0.14, 0.82, 0.14, 0.18);
            line(buffer, 0.32, 0.36, 0.68, 0.36);
            line(buffer, 0.50, 0.36, 0.50, 0.68);
        }
        UiIcon::RectShape => {
            line(buffer, 0.16, 0.24, 0.84, 0.24);
            line(buffer, 0.84, 0.24, 0.84, 0.76);
            line(buffer, 0.84, 0.76, 0.16, 0.76);
            line(buffer, 0.16, 0.76, 0.16, 0.24);
        }
        UiIcon::ArrowShape => {
            line(buffer, 0.20, 0.80, 0.78, 0.22);
            line(buffer, 0.46, 0.22, 0.78, 0.22);
            line(buffer, 0.78, 0.22, 0.78, 0.54);
        }
        UiIcon::DocPdf => {
            // Folded document outline + accent ribbon bars
            line(buffer, 0.20, 0.12, 0.60, 0.12);
            line(buffer, 0.60, 0.12, 0.80, 0.32);
            line(buffer, 0.80, 0.32, 0.80, 0.88);
            line(buffer, 0.80, 0.88, 0.20, 0.88);
            line(buffer, 0.20, 0.88, 0.20, 0.12);
            line(buffer, 0.60, 0.12, 0.60, 0.32);
            line(buffer, 0.60, 0.32, 0.80, 0.32);
            line(buffer, 0.32, 0.52, 0.68, 0.52);
            line(buffer, 0.32, 0.68, 0.58, 0.68);
        }
        UiIcon::DocEpub => {
            // Open-book silhouette with central spine
            line(buffer, 0.10, 0.22, 0.50, 0.28);
            line(buffer, 0.50, 0.28, 0.90, 0.22);
            line(buffer, 0.10, 0.22, 0.10, 0.74);
            line(buffer, 0.90, 0.22, 0.90, 0.74);
            line(buffer, 0.10, 0.74, 0.50, 0.80);
            line(buffer, 0.50, 0.80, 0.90, 0.74);
            line(buffer, 0.50, 0.28, 0.50, 0.80);
            line(buffer, 0.21, 0.44, 0.39, 0.47);
            line(buffer, 0.61, 0.47, 0.79, 0.44);
        }
        UiIcon::DocMarkdown => {
            // Rounded badge + 'M↓'
            stroke_rounded_rect(
                buffer,
                buf_w,
                buf_h,
                x + (s * 0.06).round() as i32,
                y + (s * 0.12).round() as i32,
                (s * 0.88).round().max(4.0) as u32,
                (s * 0.76).round().max(4.0) as u32,
                (s * 0.18).max(1.5),
                color,
            );
            line(buffer, 0.20, 0.68, 0.20, 0.32);
            line(buffer, 0.20, 0.32, 0.34, 0.52);
            line(buffer, 0.34, 0.52, 0.48, 0.32);
            line(buffer, 0.48, 0.32, 0.48, 0.68);
            line(buffer, 0.71, 0.30, 0.71, 0.68);
            line(buffer, 0.60, 0.55, 0.71, 0.68);
            line(buffer, 0.82, 0.55, 0.71, 0.68);
        }
        UiIcon::DocLatex => {
            // Rounded math-doc badge + 'Σ'
            stroke_rounded_rect(
                buffer,
                buf_w,
                buf_h,
                x + (s * 0.06).round() as i32,
                y + (s * 0.12).round() as i32,
                (s * 0.88).round().max(4.0) as u32,
                (s * 0.76).round().max(4.0) as u32,
                (s * 0.18).max(1.5),
                color,
            );
            line(buffer, 0.68, 0.30, 0.32, 0.30);
            line(buffer, 0.32, 0.30, 0.54, 0.50);
            line(buffer, 0.54, 0.50, 0.32, 0.70);
            line(buffer, 0.32, 0.70, 0.68, 0.70);
        }
        UiIcon::DocWord => {
            // Rounded Word badge + 'W'
            stroke_rounded_rect(
                buffer,
                buf_w,
                buf_h,
                x + (s * 0.06).round() as i32,
                y + (s * 0.12).round() as i32,
                (s * 0.88).round().max(4.0) as u32,
                (s * 0.76).round().max(4.0) as u32,
                (s * 0.18).max(1.5),
                color,
            );
            line(buffer, 0.21, 0.32, 0.32, 0.68);
            line(buffer, 0.32, 0.68, 0.50, 0.42);
            line(buffer, 0.50, 0.42, 0.68, 0.68);
            line(buffer, 0.68, 0.68, 0.79, 0.32);
        }
        UiIcon::DocComic => {
            // Comic multi-panel grid badge
            stroke_rounded_rect(
                buffer,
                buf_w,
                buf_h,
                x + (s * 0.06).round() as i32,
                y + (s * 0.12).round() as i32,
                (s * 0.88).round().max(4.0) as u32,
                (s * 0.76).round().max(4.0) as u32,
                (s * 0.18).max(1.5),
                color,
            );
            line(buffer, 0.08, 0.48, 0.92, 0.48);
            line(buffer, 0.45, 0.14, 0.45, 0.48);
            line(buffer, 0.62, 0.48, 0.62, 0.86);
        }
        UiIcon::Undo => {
            // Counter-clockwise curved arrow pointing left
            line(buffer, 0.36, 0.18, 0.16, 0.38);
            line(buffer, 0.16, 0.38, 0.36, 0.58);
            line(buffer, 0.18, 0.38, 0.62, 0.38);
            line(buffer, 0.62, 0.38, 0.80, 0.48);
            line(buffer, 0.80, 0.48, 0.82, 0.66);
            line(buffer, 0.82, 0.66, 0.66, 0.80);
            line(buffer, 0.66, 0.80, 0.34, 0.80);
        }
        UiIcon::Redo => {
            // Clockwise curved arrow pointing right
            line(buffer, 0.64, 0.18, 0.84, 0.38);
            line(buffer, 0.84, 0.38, 0.64, 0.58);
            line(buffer, 0.82, 0.38, 0.38, 0.38);
            line(buffer, 0.38, 0.38, 0.20, 0.48);
            line(buffer, 0.20, 0.48, 0.18, 0.66);
            line(buffer, 0.18, 0.66, 0.34, 0.80);
            line(buffer, 0.34, 0.80, 0.66, 0.80);
        }
        UiIcon::Export => {
            // Tray + upward export arrow
            line(buffer, 0.50, 0.62, 0.50, 0.16);
            line(buffer, 0.30, 0.34, 0.50, 0.16);
            line(buffer, 0.70, 0.34, 0.50, 0.16);
            line(buffer, 0.16, 0.56, 0.16, 0.82);
            line(buffer, 0.16, 0.82, 0.84, 0.82);
            line(buffer, 0.84, 0.82, 0.84, 0.56);
        }
        UiIcon::Layers => {
            // Stacked diamond layers
            line(buffer, 0.50, 0.14, 0.86, 0.34);
            line(buffer, 0.86, 0.34, 0.50, 0.54);
            line(buffer, 0.50, 0.54, 0.14, 0.34);
            line(buffer, 0.14, 0.34, 0.50, 0.14);
            line(buffer, 0.14, 0.54, 0.50, 0.74);
            line(buffer, 0.50, 0.74, 0.86, 0.54);
            line(buffer, 0.14, 0.72, 0.50, 0.90);
            line(buffer, 0.50, 0.90, 0.86, 0.72);
        }
        UiIcon::Trash => {
            // Minimal trash bin
            line(buffer, 0.18, 0.28, 0.82, 0.28);
            line(buffer, 0.38, 0.28, 0.38, 0.16);
            line(buffer, 0.38, 0.16, 0.62, 0.16);
            line(buffer, 0.62, 0.16, 0.62, 0.28);
            line(buffer, 0.26, 0.28, 0.30, 0.84);
            line(buffer, 0.30, 0.84, 0.70, 0.84);
            line(buffer, 0.70, 0.84, 0.74, 0.28);
            line(buffer, 0.43, 0.42, 0.43, 0.72);
            line(buffer, 0.57, 0.42, 0.57, 0.72);
        }
        UiIcon::Bookmark => {
            // Classic ribbon bookmark outline
            line(buffer, 0.24, 0.14, 0.76, 0.14);
            line(buffer, 0.76, 0.14, 0.76, 0.86);
            line(buffer, 0.76, 0.86, 0.50, 0.68);
            line(buffer, 0.50, 0.68, 0.24, 0.86);
            line(buffer, 0.24, 0.86, 0.24, 0.14);
        }
        UiIcon::Annotation => {
            // Speech-bubble / comment box outline with two subtle inner text lines
            line(buffer, 0.14, 0.18, 0.86, 0.18);
            line(buffer, 0.86, 0.18, 0.86, 0.66);
            line(buffer, 0.86, 0.66, 0.44, 0.66);
            line(buffer, 0.44, 0.66, 0.24, 0.84);
            line(buffer, 0.24, 0.84, 0.24, 0.66);
            line(buffer, 0.24, 0.66, 0.14, 0.66);
            line(buffer, 0.14, 0.66, 0.14, 0.18);
            line(buffer, 0.30, 0.35, 0.70, 0.35);
            line(buffer, 0.30, 0.50, 0.58, 0.50);
        }
    }
}

/// Draws a crisp, instantly recognizable color-coded file-type badge inside `(x, y, size, size)`:
/// - **PDF**: crimson red badge (`PDF` / `P`) with subtle folded-corner notch
/// - **Word**: royal blue badge (`W`)
/// - **EPUB**: warm amber book badge (`EP` / `E`) with left book-spine strip
/// - **Markdown**: indigo badge (`MD` / `M`)
/// - **LaTeX**: emerald/teal badge (`TeX` / `T`)
/// - **Comic**: vivid rose badge (`CBZ` / `C`)
#[allow(clippy::too_many_arguments)]
pub fn draw_doc_type_icon(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    kind: super::theme::DocKind,
    x: i32,
    y: i32,
    size: u32,
    dark_ui: bool,
) {
    if size < 6 {
        return;
    }
    let s = size as f32;
    let rad = (s * 0.22).clamp(2.5, 5.5);

    let (fill, border, short_lbl, wide_lbl) = match kind {
        super::theme::DocKind::Pdf => (
            if dark_ui { 0x00DC_2626 } else { 0x00DC_2626 },
            if dark_ui { 0x00F8_7171 } else { 0x00B9_1C1C },
            "P",
            "PDF",
        ),
        super::theme::DocKind::Word => (
            if dark_ui { 0x0025_63EB } else { 0x001D_4ED8 },
            if dark_ui { 0x0060_A5FA } else { 0x001E_40AF },
            "W",
            "W",
        ),
        super::theme::DocKind::Epub => (
            if dark_ui { 0x00D9_7706 } else { 0x00C2_620A },
            if dark_ui { 0x00FB_BF24 } else { 0x0092_400E },
            "E",
            "EP",
        ),
        super::theme::DocKind::Markdown => (
            if dark_ui { 0x004F_46E5 } else { 0x0043_38CA },
            if dark_ui { 0x0081_8CF8 } else { 0x0037_30A3 },
            "M",
            "MD",
        ),
        super::theme::DocKind::LaTeX => (
            if dark_ui { 0x000D_9488 } else { 0x000F_766E },
            if dark_ui { 0x002D_D4BF } else { 0x0011_5E59 },
            "T",
            "TeX",
        ),
        super::theme::DocKind::Comic => (
            if dark_ui { 0x00E1_1D48 } else { 0x00BE_123C },
            if dark_ui { 0x00FB_7185 } else { 0x009F_1239 },
            "C",
            "CBZ",
        ),
    };

    let bx = x + (s * 0.04).round() as i32;
    let by = y + (s * 0.06).round() as i32;
    let bw = (s * 0.92).round().max(6.0) as u32;
    let bh = (s * 0.88).round().max(6.0) as u32;

    fill_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, rad, fill);
    stroke_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, rad, border);

    // Subtle book-spine accent on EPUB left edge
    if matches!(kind, super::theme::DocKind::Epub) && bw >= 12 {
        let spine_w = (s * 0.14).round().max(2.0) as u32;
        fill_rounded_rect(
            buffer,
            buf_w,
            buf_h,
            bx + 1,
            by + 1,
            spine_w,
            bh.saturating_sub(2),
            (rad * 0.6).max(1.0),
            border,
        );
    }

    // Use compact single-letter label on small tab icons (<= 19px) and full label on sidebar badges (>= 20px)
    let use_wide = size >= 20 && wide_lbl.len() > 1;
    let lbl = if use_wide { wide_lbl } else { short_lbl };
    let font_sz = if !use_wide {
        (s * 0.62).clamp(9.5, 16.0)
    } else if lbl.len() >= 3 {
        (s * 0.36).clamp(8.5, 12.5)
    } else {
        (s * 0.45).clamp(9.5, 14.0)
    };
    let text_w = measure_text(lbl, font_sz, true);
    let spine_off = if matches!(kind, super::theme::DocKind::Epub) && bw >= 12 {
        (s * 0.06).round() as i32
    } else {
        0
    };
    let tx = bx + spine_off + (((bw as f32 - spine_off as f32) - text_w) * 0.5).round() as i32;
    draw_text_vcenter(
        buffer,
        buf_w,
        buf_h,
        tx,
        by,
        bh,
        bx + bw as i32,
        lbl,
        font_sz,
        0x00FF_FFFF,
        true,
    );
}

/// Draws a subtle vertical book-spine crease shadow centered at `spine_x` over `[top_y, top_y + height)`.
pub fn draw_book_spine_crease(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    spine_x: i32,
    top_y: i32,
    height: u32,
    half_w: i32,
) {
    if height == 0 || half_w <= 0 {
        return;
    }
    let y0 = top_y.max(0);
    let y1 = (top_y + height as i32).min(buf_h as i32);
    if y1 <= y0 {
        return;
    }
    let x0 = (spine_x - half_w).max(0);
    let x1 = (spine_x + half_w).min(buf_w as i32);
    if x1 <= x0 {
        return;
    }
    let span = (x1 - x0) as usize;
    let mut inv_table = Vec::with_capacity(span);
    for x in x0..x1 {
        let dist = (x - spine_x).abs() as f32 / half_w as f32;
        let alpha = ((1.0 - dist).powf(2.2) * 52.0).round() as u32;
        inv_table.push(255 - alpha);
    }
    let bw = buf_w as usize;
    let x0_u = x0 as usize;
    for y in y0..y1 {
        let row = &mut buffer[y as usize * bw + x0_u..y as usize * bw + x0_u + span];
        for (px, &inv) in row.iter_mut().zip(inv_table.iter()) {
            if inv < 255 {
                let dst = *px;
                let rb = (dst & 0x00FF_00FF) * inv + 0x0080_0080;
                let rb = ((rb + ((rb >> 8) & 0x00FF_00FF)) >> 8) & 0x00FF_00FF;
                let g = (dst & 0x0000_FF00) * inv + 0x0000_8000;
                let g = ((g + (g >> 8)) >> 8) & 0x0000_FF00;
                *px = rb | g;
            }
        }
    }
}

/// CPU-rendered Apple Books-inspired 3D hand-turned curved page-peel animation.
///
/// `buffer` already contains the newly revealed destination spread inside
/// `(spread_x, spread_y, spread_w, spread_h)`. `prev_spread` holds the `spread_w * spread_h`
/// pixel snapshot of the outgoing spread (freed as soon as the animation completes).
#[allow(clippy::too_many_arguments)]
pub fn draw_apple_books_page_curl(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    prev_spread: &[u32],
    spread_x: i32,
    spread_y: i32,
    spread_w: u32,
    spread_h: u32,
    linear_t: f32,
    direction: i8,
    paper_bg: u32,
    s: f32,
) {
    if spread_w < 8 || spread_h < 8 || prev_spread.len() < (spread_w as usize * spread_h as usize) {
        return;
    }
    let t = linear_t.clamp(0.0, 1.0);
    // Smooth S-curve easing for a natural hand sweep
    let e = t * t * (3.0 - 2.0 * t);
    let arch = (e * std::f32::consts::PI).sin();

    let w = spread_w as f32;
    let h = spread_h as f32;
    let inv_h = 1.0 / h.max(1.0);
    let forward = direction >= 0;

    // Slight diagonal tilt like a thumb lifting the bottom corner and sweeping across the book
    let tilt_dx = w * 0.11 * arch;
    // Apparent width of the curled-over back side of the turning sheet
    let curl_w = (w * (0.055 + 0.145 * arch)).clamp(16.0 * s, w * 0.23);
    let inv_curl_w = 1.0 / curl_w.max(1.0);
    // Drop shadow cast underneath onto the newly revealed page
    let under_shadow_w = (curl_w * 0.85 + 22.0 * s) * (0.35 + 0.65 * arch);
    let inv_under_shadow = 1.0 / under_shadow_w.max(1.0);
    // Soft outer shadow cast by the curled trailing lip onto the outgoing page
    let lip_shadow_w = (22.0 * s) * (0.30 + 0.70 * arch);
    let inv_lip_shadow = 1.0 / lip_shadow_w.max(1.0);

    let base_x = if forward {
        (w + curl_w * 0.15 + tilt_dx * 0.5) * (1.0 - e)
            - (curl_w + lip_shadow_w + tilt_dx * 0.5) * e
    } else {
        -(curl_w * 0.15 + tilt_dx * 0.5) * (1.0 - e)
            + (w + curl_w + lip_shadow_w + tilt_dx * 0.5) * e
    };

    let pr = ((paper_bg >> 16) & 0xFF) as f32;
    let pg = ((paper_bg >> 8) & 0xFF) as f32;
    let pb = (paper_bg & 0xFF) as f32;
    let is_dark_paper = (pr * 0.299 + pg * 0.587 + pb * 0.114) < 110.0;

    let y_start = 0.max(-spread_y) as u32;
    let y_end = spread_h.min((buf_h as i32 - spread_y).max(0) as u32);
    let x_start = 0.max(-spread_x) as u32;
    let x_end = spread_w.min((buf_w as i32 - spread_x).max(0) as u32);
    if y_end <= y_start || x_end <= x_start {
        return;
    }

    let sw_usize = spread_w as usize;
    let bw_usize = buf_w as usize;
    let w_max_i = (spread_w - 1) as i32;
    let h_max_i = (spread_h - 1) as i32;

    for ly in y_start..y_end {
        let yn = ly as f32 * inv_h;
        // Subtle vertical arc curvature so the fold bends slightly like real paper
        let bend = (yn - 0.5) * (yn - 0.5) * (w * 0.025 * arch);
        let fold_x = if forward {
            base_x - (yn - 0.5) * tilt_dx + bend
        } else {
            base_x + (yn - 0.5) * tilt_dx - bend
        };

        let dst_row = (spread_y + ly as i32) as usize * bw_usize;
        let prev_row = ly as usize * sw_usize;

        for lx in x_start..x_end {
            let fx = lx as f32;
            // Signed distance from fold crease:
            //   d > 0             : newly revealed destination page (already in `buffer`)
            //   -curl_w <= d <= 0 : 3D curled back-side of turning page
            //   d < -curl_w       : still-unturned outgoing page (`prev_spread`)
            let d = if forward { fx - fold_x } else { fold_x - fx };
            let dst_idx = dst_row + (spread_x + lx as i32) as usize;

            if d > 0.0 {
                if d < under_shadow_w {
                    let frac = 1.0 - d * inv_under_shadow;
                    let shadow = (frac * frac) * (0.46 * (0.42 + 0.58 * arch));
                    let keep = ((1.0 - shadow) * 255.0).round().clamp(0.0, 255.0) as u32;
                    let dst = buffer[dst_idx];
                    let r = (((dst >> 16) & 0xFF) * keep) / 255;
                    let g = (((dst >> 8) & 0xFF) * keep) / 255;
                    let b = ((dst & 0xFF) * keep) / 255;
                    buffer[dst_idx] = (r << 16) | (g << 8) | b;
                }
            } else if d >= -curl_w {
                let u = (-d) * inv_curl_w; // 0 at crease, 1 at curled lip edge
                // Sample mirrored outgoing page for realistic translucent paper bleed-through
                let sample_dist = (-d) * (1.05 + 0.25 * u);
                let src_lx = if forward {
                    (fold_x + sample_dist).round() as i32
                } else {
                    (fold_x - sample_dist).round() as i32
                }
                .clamp(0, w_max_i) as usize;
                let src_ly = (ly as f32 - (1.0 - u) * 5.0 * s * arch)
                    .round()
                    .clamp(0.0, h_max_i as f32) as usize;
                let ghost_px = prev_spread[src_ly * sw_usize + src_lx];
                let gr = ((ghost_px >> 16) & 0xFF) as f32;
                let gg = ((ghost_px >> 8) & 0xFF) as f32;
                let gb = (ghost_px & 0xFF) as f32;

                // Blend paper back-side (78%) with faint ghosted text from turning sheet (22%)
                let mut cr = pr * 0.78 + gr * 0.22;
                let mut cg = pg * 0.78 + gg * 0.22;
                let mut cb = pb * 0.78 + gb * 0.22;

                // 3D cylindrical illumination across the curved sheet:
                // darker inside the crease (u ~ 0), bright specular sheen on crest (u ~ 0.35),
                // softly rolling off toward trailing paper lip (u ~ 1)
                let crest = (u * std::f32::consts::PI).sin();
                let specular = (1.0 - ((u - 0.34) / 0.28).abs()).clamp(0.0, 1.0);
                let spec_boost = specular * specular * if is_dark_paper { 28.0 } else { 22.0 };
                let shade = 0.80 + 0.24 * crest - (1.0 - u).powi(3) * 0.14;

                cr = (cr * shade + spec_boost).clamp(0.0, 255.0);
                cg = (cg * shade + spec_boost).clamp(0.0, 255.0);
                cb = (cb * shade + spec_boost).clamp(0.0, 255.0);

                // Crisp 1px paper edge rim at the trailing lip
                if u > 0.955 {
                    let rim = if is_dark_paper { 1.18 } else { 0.88 };
                    cr = (cr * rim).clamp(0.0, 255.0);
                    cg = (cg * rim).clamp(0.0, 255.0);
                    cb = (cb * rim).clamp(0.0, 255.0);
                }

                buffer[dst_idx] =
                    ((cr as u32) << 16) | ((cg as u32) << 8) | (cb as u32);
            } else {
                let mut px = prev_spread[prev_row + lx as usize];
                let behind_d = -d - curl_w;
                if behind_d < lip_shadow_w {
                    let frac = 1.0 - behind_d * inv_lip_shadow;
                    let shadow = (frac * frac) * (0.32 * (0.35 + 0.65 * arch));
                    let keep = ((1.0 - shadow) * 255.0).round().clamp(0.0, 255.0) as u32;
                    let r = (((px >> 16) & 0xFF) * keep) / 255;
                    let g = (((px >> 8) & 0xFF) * keep) / 255;
                    let b = ((px & 0xFF) * keep) / 255;
                    px = (r << 16) | (g << 8) | b;
                }
                buffer[dst_idx] = px;
            }
        }
    }
}


