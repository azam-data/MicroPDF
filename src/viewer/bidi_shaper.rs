//! Complex-script text shaping (`rustybuzz` + `unicode-bidi`) for Arabic & Bangla.
//!
//! Rasterizes shaped OpenType glyph IDs directly into the `softbuffer` `0x00RRGGBB`
//! buffer using `ab_glyph`, with a strictly bounded glyph-alpha cache and lazy
//! embedded font decompression (zero idle RAM when unused).

use ab_glyph::{Font, FontRef, Glyph, GlyphId, PxScale, ScaleFont};
use std::collections::HashMap;
use std::io::Read;
use std::sync::{Mutex, OnceLock};
use unicode_bidi::BidiInfo;

static ARABIC_FONT_Z: &[u8] = include_bytes!("../../assets/arabic_regular.ttf.z");
static BANGLA_FONT_Z: &[u8] = include_bytes!("../../assets/bangla_regular.ttf.z");

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ScriptKind {
    Arabic,
    Bangla,
    Latin,
}

struct ScriptFontSlot {
    ab_font: FontRef<'static>,
    rb_face: rustybuzz::Face<'static>,
}

static ARABIC_FONT: OnceLock<Option<ScriptFontSlot>> = OnceLock::new();
static BANGLA_FONT: OnceLock<Option<ScriptFontSlot>> = OnceLock::new();
static LATIN_FONT: OnceLock<Option<ScriptFontSlot>> = OnceLock::new();

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
struct ShapedGlyphKey {
    script: ScriptKind,
    gid: u16,
    size_q4: u16,
}

struct ShapedGlyphBitmap {
    width: u32,
    height: u32,
    left: i32,
    top: i32,
    alpha: Vec<u8>,
}

struct ShapedCache {
    map: HashMap<ShapedGlyphKey, ShapedGlyphBitmap>,
    bytes: usize,
}

static SHAPED_CACHE: OnceLock<Mutex<ShapedCache>> = OnceLock::new();

fn build_script_font_slot(raw: Vec<u8>) -> Option<ScriptFontSlot> {
    // Validate before leaking into the process-lifetime OnceLock slot.
    if FontRef::try_from_slice_and_index(&raw, 0).is_err()
        || rustybuzz::Face::from_slice(&raw, 0).is_none()
    {
        return None;
    }
    let leaked: &'static [u8] = Box::leak(raw.into_boxed_slice());
    let ab_font = FontRef::try_from_slice_and_index(leaked, 0).ok()?;
    let rb_face = rustybuzz::Face::from_slice(leaked, 0)?;
    Some(ScriptFontSlot { ab_font, rb_face })
}

fn try_load_embedded_font(compressed: &[u8]) -> Option<ScriptFontSlot> {
    let mut decoder = flate2::read::ZlibDecoder::new(compressed);
    let mut raw = Vec::new();
    decoder.read_to_end(&mut raw).ok()?;
    build_script_font_slot(raw)
}

fn try_load_font_paths(paths: &[&str]) -> Option<ScriptFontSlot> {
    for p in paths {
        if let Ok(raw) = std::fs::read(p) {
            if let Some(slot) = build_script_font_slot(raw) {
                return Some(slot);
            }
        }
    }
    None
}

fn get_script_font(script: ScriptKind) -> Option<&'static ScriptFontSlot> {
    match script {
        ScriptKind::Arabic => ARABIC_FONT
            .get_or_init(|| {
                try_load_embedded_font(ARABIC_FONT_Z).or_else(|| {
                    try_load_font_paths(&[
                        #[cfg(target_os = "windows")]
                        r"C:\Windows\Fonts\trado.ttf",
                        #[cfg(target_os = "windows")]
                        r"C:\Windows\Fonts\segoeui.ttf",
                        #[cfg(target_os = "macos")]
                        "/System/Library/Fonts/GeezaPro.ttc",
                        #[cfg(target_os = "linux")]
                        "/usr/share/fonts/truetype/amiri/Amiri-Regular.ttf",
                    ])
                })
            })
            .as_ref(),
        ScriptKind::Bangla => BANGLA_FONT
            .get_or_init(|| {
                try_load_embedded_font(BANGLA_FONT_Z).or_else(|| {
                    try_load_font_paths(&[
                        #[cfg(target_os = "windows")]
                        r"C:\Windows\Fonts\Nirmala.ttc",
                        #[cfg(target_os = "windows")]
                        r"C:\Windows\Fonts\Nirmala.ttf",
                        #[cfg(target_os = "macos")]
                        "/System/Library/Fonts/KohinoorBangla.ttc",
                        #[cfg(target_os = "linux")]
                        "/usr/share/fonts/truetype/noto/NotoSansBengali-Regular.ttf",
                    ])
                })
            })
            .as_ref(),
        ScriptKind::Latin => LATIN_FONT
            .get_or_init(|| {
                try_load_font_paths(&[
                    #[cfg(target_os = "windows")]
                    r"C:\Windows\Fonts\segoeui.ttf",
                    #[cfg(target_os = "windows")]
                    r"C:\Windows\Fonts\arial.ttf",
                    #[cfg(target_os = "macos")]
                    "/System/Library/Fonts/Helvetica.ttc",
                    #[cfg(target_os = "linux")]
                    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
                ])
            })
            .as_ref(),
    }
}

pub fn has_script_font(script: ScriptKind) -> bool {
    get_script_font(script).is_some()
}

pub fn detect_script(text: &str) -> ScriptKind {
    for ch in text.chars() {
        let u = ch as u32;
        if (0x0600..=0x06FF).contains(&u)
            || (0x0750..=0x077F).contains(&u)
            || (0x08A0..=0x08FF).contains(&u)
            || (0xFB50..=0xFDFF).contains(&u)
            || (0xFE70..=0xFEFF).contains(&u)
        {
            return ScriptKind::Arabic;
        }
        if (0x0980..=0x09FF).contains(&u) {
            return ScriptKind::Bangla;
        }
    }
    ScriptKind::Latin
}

type ShapedGlyphRun = std::sync::Arc<[(u16, f32, f32, f32)]>;
static SHAPE_CACHE: OnceLock<Mutex<HashMap<(ScriptKind, u16, bool, String), ShapedGlyphRun>>> =
    OnceLock::new();

fn shape_run(text: &str, script: ScriptKind, size_px: f32, rtl: bool) -> ShapedGlyphRun {
    let size_q4 = (size_px.clamp(8.0, 72.0) * 16.0).round() as u16;
    if text.len() <= 512 {
        let cache = SHAPE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        if let Ok(guard) = cache.lock() {
            if let Some(hit) = guard.get(&(script, size_q4, rtl, text.to_string())) {
                return std::sync::Arc::clone(hit);
            }
        }
    }
    let Some(slot) = get_script_font(script) else {
        return std::sync::Arc::from([]);
    };
    let face = &slot.rb_face;
    let mut buf = rustybuzz::UnicodeBuffer::new();
    buf.push_str(text);
    buf.set_direction(if rtl {
        rustybuzz::Direction::RightToLeft
    } else {
        rustybuzz::Direction::LeftToRight
    });
    match script {
        ScriptKind::Arabic => buf.set_script(rustybuzz::script::ARABIC),
        ScriptKind::Bangla => buf.set_script(rustybuzz::script::BENGALI),
        ScriptKind::Latin => buf.set_script(rustybuzz::script::LATIN),
    }
    let output = rustybuzz::shape(face, &[], buf);
    let upem = face.units_per_em().max(1) as f32;
    let snapped_px = (size_q4 as f32) / 16.0;
    let scale = snapped_px / upem;

    let infos = output.glyph_infos();
    let poss = output.glyph_positions();
    let mut out = Vec::with_capacity(infos.len());
    for (info, pos) in infos.iter().zip(poss.iter()) {
        out.push((
            info.glyph_id as u16,
            pos.x_advance as f32 * scale,
            pos.x_offset as f32 * scale,
            pos.y_offset as f32 * scale,
        ));
    }
    let arc: ShapedGlyphRun = std::sync::Arc::from(out);
    if text.len() <= 512 {
        let cache = SHAPE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        if let Ok(mut guard) = cache.lock() {
            if guard.len() >= 4096 {
                guard.clear();
            }
            guard.insert((script, size_q4, rtl, text.to_string()), std::sync::Arc::clone(&arc));
        }
    }
    arc
}

fn char_strong_script(ch: char) -> Option<ScriptKind> {
    let u = ch as u32;
    if (0x0600..=0x06FF).contains(&u)
        || (0x0750..=0x077F).contains(&u)
        || (0x08A0..=0x08FF).contains(&u)
        || (0xFB50..=0xFDFF).contains(&u)
        || (0xFE70..=0xFEFF).contains(&u)
        || (0xFD3E..=0xFD3F).contains(&u)
    {
        return Some(ScriptKind::Arabic);
    }
    if (0x0980..=0x09FF).contains(&u) {
        return Some(ScriptKind::Bangla);
    }
    if ch.is_alphanumeric() {
        return Some(ScriptKind::Latin);
    }
    None
}

fn split_script_runs(text: &str) -> Vec<(ScriptKind, &str)> {
    let mut out = Vec::new();
    let mut cur_script: Option<ScriptKind> = None;
    let mut run_start = 0usize;

    for (idx, ch) in text.char_indices() {
        let strong = char_strong_script(ch);
        if let Some(sc) = strong {
            if let Some(cur) = cur_script {
                if cur != sc {
                    if idx > run_start {
                        out.push((cur, &text[run_start..idx]));
                    }
                    run_start = idx;
                    cur_script = Some(sc);
                }
            } else {
                cur_script = Some(sc);
            }
        }
    }
    if run_start < text.len() {
        out.push((cur_script.unwrap_or(ScriptKind::Latin), &text[run_start..]));
    }
    out
}

static MEASURE_CACHE: OnceLock<Mutex<HashMap<(ScriptKind, u16, String), f32>>> = OnceLock::new();

pub fn measure_shaped_text(text: &str, size_px: f32) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let script = detect_script(text);
    if script == ScriptKind::Latin {
        return super::ui_draw::measure_text(text, size_px, false);
    }
    let size_q4 = (size_px.clamp(8.0, 72.0) * 16.0).round() as u16;
    if text.len() <= 512 {
        let cache = MEASURE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        if let Ok(guard) = cache.lock() {
            if let Some(&w) = guard.get(&(script, size_q4, text.to_string())) {
                return w;
            }
        }
    }
    let snapped_px = (size_q4 as f32) / 16.0;
    let mut total = 0.0f32;
    for (run_script, run_slice) in split_script_runs(text) {
        if run_script == ScriptKind::Latin {
            total += super::ui_draw::measure_text(run_slice, size_px, false);
        } else if run_script == ScriptKind::Bangla {
            // Bangla is strictly LTR; bypass BidiInfo overhead and shape directly.
            for &(_, adv, _, _) in shape_run(run_slice, ScriptKind::Bangla, snapped_px, false).iter() {
                total += adv;
            }
        } else {
            let bidi = BidiInfo::new(run_slice, Some(unicode_bidi::Level::rtl()));
            for para in &bidi.paragraphs {
                let line_range = para.range.clone();
                let (levels, runs) = bidi.visual_runs(para, line_range);
                for run in runs {
                    let slice = &run_slice[run.clone()];
                    let rtl = levels[run.start].is_rtl();
                    for &(_, adv, _, _) in shape_run(slice, run_script, snapped_px, rtl).iter() {
                        total += adv;
                    }
                }
            }
        }
    }
    let measured = if total > 0.0 {
        total
    } else {
        super::ui_draw::measure_text(text, size_px, false)
    };
    if text.len() <= 512 {
        let cache = MEASURE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        if let Ok(mut guard) = cache.lock() {
            if guard.len() >= 8192 {
                guard.clear();
            }
            guard.insert((script, size_q4, text.to_string()), measured);
        }
    }
    measured
}

/// Draws complex-script (Arabic RTL or Bangla) or Latin text clipped to
/// `[x0..max_x, clip_y0..clip_y1]`. Returns the x-advance width drawn.
#[allow(clippy::too_many_arguments)]
pub fn draw_shaped_text_clipped(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    x: i32,
    y_top: i32,
    max_x: i32,
    clip_y0: i32,
    clip_y1: i32,
    text: &str,
    size_px: f32,
    color: u32,
    base_rtl: bool,
) -> i32 {
    let whole_script = detect_script(text);
    if whole_script == ScriptKind::Latin {
        if y_top + (size_px.ceil() as i32) < clip_y0 || y_top >= clip_y1 {
            return x;
        }
        return super::ui_draw::draw_text_clipped(buffer, buf_w, buf_h, x, y_top, max_x, text, size_px, color, false);
    }

    let size_q4 = (size_px.clamp(8.0, 72.0) * 16.0).round() as u16;
    let snapped_px = (size_q4 as f32) / 16.0;

    let sr = (color >> 16) & 0xFF;
    let sg = (color >> 8) & 0xFF;
    let sb = color & 0xFF;
    let clip_right = max_x.min(buf_w as i32);
    let y0_clip = clip_y0.max(0);
    let y1_clip = clip_y1.min(buf_h as i32);

    let cache_lock = SHAPED_CACHE.get_or_init(|| {
        Mutex::new(ShapedCache {
            map: HashMap::new(),
            bytes: 0,
        })
    });

    let mut pen_x = x as f32;
    let mut script_runs = split_script_runs(text);
    if base_rtl && script_runs.len() > 1 {
        script_runs.reverse();
    }

    for (script, run_slice) in script_runs {
        if script == ScriptKind::Latin {
            if y_top + (size_px.ceil() as i32) >= y0_clip && y_top < y1_clip {
                let end_x = super::ui_draw::draw_text_clipped(
                    buffer,
                    buf_w,
                    buf_h,
                    pen_x.round() as i32,
                    y_top,
                    max_x,
                    run_slice,
                    size_px,
                    color,
                    false,
                );
                pen_x = end_x as f32;
            } else {
                pen_x += super::ui_draw::measure_text(run_slice, size_px, false);
            }
            continue;
        }
        let Some(slot) = get_script_font(script) else {
            let end_x = super::ui_draw::draw_text_clipped(buffer, buf_w, buf_h, pen_x.round() as i32, y_top, max_x, run_slice, size_px, color, false);
            pen_x = end_x as f32;
            continue;
        };
        let upem = slot.ab_font.units_per_em().unwrap_or(1000.0).max(1.0);
        let ab_px_scale = PxScale::from(snapped_px * (slot.ab_font.height_unscaled() / upem));
        let ascent = slot.ab_font.as_scaled(ab_px_scale).ascent();
        let bidi = BidiInfo::new(
            run_slice,
            Some(if script == ScriptKind::Arabic {
                unicode_bidi::Level::rtl()
            } else {
                unicode_bidi::Level::ltr()
            }),
        );
        for para in &bidi.paragraphs {
            let line_range = para.range.clone();
            let (levels, runs) = bidi.visual_runs(para, line_range);
            for run in runs {
                let slice = &run_slice[run.clone()];
                let rtl = levels[run.start].is_rtl();
                let shaped = shape_run(slice, script, snapped_px, rtl);
                let mut guard = cache_lock.lock().unwrap();
                for &(gid, adv, x_off, y_off) in shaped.iter() {
                    let key = ShapedGlyphKey { script, gid, size_q4 };
                    if !guard.map.contains_key(&key) {
                    if guard.bytes > 2 * 1024 * 1024 {
                        guard.map.clear();
                        guard.bytes = 0;
                    }
                    let glyph = Glyph {
                        id: GlyphId(gid),
                        scale: ab_px_scale,
                        position: ab_glyph::point(0.0, ascent),
                    };
                    let bmp = if let Some(og) = slot.ab_font.outline_glyph(glyph) {
                        let bounds = og.px_bounds();
                        let w = bounds.width().ceil().max(0.0) as u32;
                        let h = bounds.height().ceil().max(0.0) as u32;
                        let mut alpha = vec![0u8; (w * h) as usize];
                        og.draw(|gx, gy, cov| {
                            if gx < w && gy < h {
                                alpha[(gy * w + gx) as usize] = (cov.clamp(0.0, 1.0) * 255.0).round() as u8;
                            }
                        });
                        ShapedGlyphBitmap {
                            width: w,
                            height: h,
                            left: bounds.min.x.floor() as i32,
                            top: bounds.min.y.floor() as i32,
                            alpha,
                        }
                    } else {
                        ShapedGlyphBitmap {
                            width: 0,
                            height: 0,
                            left: 0,
                            top: 0,
                            alpha: Vec::new(),
                        }
                    };
                    guard.bytes += bmp.alpha.len() + 48;
                    guard.map.insert(key, bmp);
                }

                if let Some(g) = guard.map.get(&key) {
                    let gx0 = (pen_x + x_off).round() as i32 + g.left;
                    let gy0 = y_top + g.top - y_off.round() as i32;
                    for row in 0..g.height {
                        let py = gy0 + row as i32;
                        if py < y0_clip || py >= y1_clip {
                            continue;
                        }
                        let dst_row = (py as u32 * buf_w) as usize;
                        let src_row = (row * g.width) as usize;
                        for col in 0..g.width {
                            let px = gx0 + col as i32;
                            if px < 0 || px >= clip_right {
                                continue;
                            }
                            let a = g.alpha[src_row + col as usize] as u32;
                            if a == 0 {
                                continue;
                            }
                            let idx = dst_row + px as usize;
                            if a == 255 {
                                buffer[idx] = color;
                            } else {
                                let dst = buffer[idx];
                                let dr = (dst >> 16) & 0xFF;
                                let dg = (dst >> 8) & 0xFF;
                                let db = dst & 0xFF;
                                let inv = 255 - a;
                                buffer[idx] = (((sr * a + dr * inv + 127) / 255) << 16)
                                    | (((sg * a + dg * inv + 127) / 255) << 8)
                                    | ((sb * a + db * inv + 127) / 255);
                            }
                        }
                    }
                }
                pen_x += adv;
            }
        }
        }
    }
    pen_x.round() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_bangla_and_arabic_fonts_load_and_shape() {
        assert!(
            get_script_font(ScriptKind::Bangla).is_some(),
            "Embedded Kalpurush Bangla font must load"
        );
        assert!(
            get_script_font(ScriptKind::Arabic).is_some(),
            "Embedded Amiri Arabic font must load"
        );

        let bn_sample = "[1] বলুন, তিনিই আল্লাহ, একক।";
        assert_eq!(detect_script(bn_sample), ScriptKind::Bangla);
        let bn_shaped = shape_run(bn_sample, ScriptKind::Bangla, 16.0, false);
        assert!(!bn_shaped.is_empty());
        assert!(measure_shaped_text(bn_sample, 16.0) > 40.0);

        let ar_sample = "قُلْ هُوَ ٱللَّهُ أَحَدٌ";
        assert_eq!(detect_script(ar_sample), ScriptKind::Arabic);
        let ar_shaped = shape_run(ar_sample, ScriptKind::Arabic, 22.0, true);
        assert!(!ar_shaped.is_empty());
        assert!(measure_shaped_text(ar_sample, 22.0) > 40.0);
    }
}

