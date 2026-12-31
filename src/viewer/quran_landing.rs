//! Dual Landing Page — Left: Drop-a-Document + Recent Files sidebar (2 cards),
//! Right: Resizable Ampara (Juz 30) Quran Explorer matching the Light/Dark desktop design
//! (Unified top control bar, collapsible/resizable Arabic Mushaf hero card,
//! side-by-side resizable Translation & Tafsir panes with per-ayah cards, and Bookmark Library).

use crate::prayer_times::local_now_civil;
use crate::quran_data::{
    daily_surah_num, load_ampara_from_path, load_ampara_with_override, surah_revelation_and_page,
    to_arabic_digits, QuranDatasetSource, QuranSurah, EXTERNAL_PACK_PLAIN, EXTERNAL_PACK_ZLIB,
};

use super::bidi_shaper::{draw_shaped_text_clipped, measure_shaped_text};
use super::overlays::OverlayHit;
use super::state::{
    LandingPageMode, PdfViewerApp, QuranHit, QuranLang, QuranPaneKind, QuranScrollTarget,
    QuranSplitter, UiHit,
};
use super::theme::DashboardPalette;
use super::ui_draw::{
    draw_icon, draw_text, draw_text_clipped, fill_rounded_rect, measure_text,
    stroke_rounded_rect, truncate_ellipsis, UiIcon,
};

#[inline]
#[allow(clippy::too_many_arguments)]
fn fill_rect(buffer: &mut [u32], buf_w: u32, buf_h: u32, x: i32, y: i32, w: u32, h: u32, color: u32) {
    fill_rounded_rect(buffer, buf_w, buf_h, x, y, w, h, 0.0, color);
}

#[derive(Clone, Debug)]
struct QuranHitBox {
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    hit: UiHit,
}

#[derive(Clone, Debug)]
struct SegmentLine {
    ayah_idx: usize,
    text: String,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
}

#[derive(Clone, Debug)]
struct CardBlock {
    ayah_idx: usize,
    y: i32,
    h: u32,
    header: String,
    lines: Vec<String>,
    /// Optional second language block (used in `Both` mode for Translation cards).
    bn_lines: Vec<String>,
}

#[derive(Clone, Debug)]
enum TafsirBlock {
    Paragraph(Vec<String>),
    ArabicCallout(Vec<String>),
}

#[derive(Clone, Debug)]
struct TafsirCardBlock {
    ayah_idx: usize,
    y: i32,
    h: u32,
    header: String,
    blocks: Vec<TafsirBlock>,
}

fn format_recent_meta(path: &std::path::Path) -> String {
    if let Ok(meta) = std::fs::metadata(path) {
        let len = meta.len();
        let size_str = if len >= 1024 * 1024 {
            format!("{:.1} MB", len as f64 / (1024.0 * 1024.0))
        } else if len >= 1024 {
            format!("{:.0} KB", len as f64 / 1024.0)
        } else {
            format!("{len} B")
        };
        if let Ok(mtime) = meta.modified() {
            if let Ok(elapsed) = mtime.elapsed() {
                let secs = elapsed.as_secs();
                let rel = if secs < 3600 {
                    "Just now".to_string()
                } else if secs < 86_400 {
                    "Today".to_string()
                } else if secs < 172_800 {
                    "Yesterday".to_string()
                } else if secs < 7 * 86_400 {
                    format!("{} days ago", secs / 86_400)
                } else if secs < 30 * 86_400 {
                    format!("{} weeks ago", (secs / (7 * 86_400)).max(1))
                } else {
                    format!("{} months ago", (secs / (30 * 86_400)).max(1))
                };
                return format!("{size_str} • {rel}");
            }
        }
        return size_str;
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_uppercase();
    let parent = path.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or("");
    if ext.is_empty() {
        parent.to_string()
    } else if parent.is_empty() {
        ext
    } else {
        format!("{ext} • {parent}")
    }
}

fn is_arabic_quote_segment(s: &str) -> bool {
    let ar_chars = s
        .chars()
        .filter(|&c| {
            let u = c as u32;
            (0x0600..=0x06FF).contains(&u) || (0xFB50..=0xFDFF).contains(&u) || (0xFE70..=0xFEFF).contains(&u)
        })
        .count();
    ar_chars >= 12
}

/// Splits raw Ibn Kathir commentary into structured prose paragraphs and centered Arabic callout boxes.
fn split_tafsir_raw_blocks(text: &str) -> Vec<(bool, String)> {
    let mut out: Vec<(bool, String)> = Vec::new();
    let mut rest = text.trim();

    let push_prose = |prose: &str, dst: &mut Vec<(bool, String)>| {
        let cleaned = prose.trim();
        if cleaned.is_empty() {
            return;
        }
        // Group every ~3 sentences into clean readable paragraphs
        let mut cur = String::new();
        let mut sent_count = 0usize;
        for word in cleaned.split_whitespace() {
            if !cur.is_empty() {
                cur.push(' ');
            }
            cur.push_str(word);
            if word.ends_with('.') || word.ends_with('।') || word.ends_with('?') || word.ends_with('!') {
                sent_count += 1;
                if sent_count >= 3 && cur.len() >= 140 {
                    dst.push((false, std::mem::take(&mut cur)));
                    sent_count = 0;
                }
            }
        }
        if !cur.trim().is_empty() {
            dst.push((false, cur));
        }
    };

    while let Some(open_idx) = rest.find('«') {
        let before = &rest[..open_idx];
        let after_open = &rest[open_idx + '«'.len_utf8()..];
        if let Some(close_idx) = after_open.find('»') {
            let quoted = after_open[..close_idx].trim();
            if is_arabic_quote_segment(quoted) {
                push_prose(before, &mut out);
                out.push((true, quoted.to_string()));
            } else {
                let mut combined = before.to_string();
                combined.push('«');
                combined.push_str(quoted);
                combined.push('»');
                push_prose(&combined, &mut out);
            }
            rest = &after_open[close_idx + '»'.len_utf8()..];
        } else {
            break;
        }
    }
    push_prose(rest, &mut out);
    if out.is_empty() {
        out.push((false, text.to_string()));
    }
    out
}

/// Draws an RTL Arabic line where verse medallions `﴿...﴾` are tinted in golden-amber.
#[allow(clippy::too_many_arguments)]
fn draw_arabic_with_gold_markers(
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
    text_color: u32,
    gold_color: u32,
) {
    // Split into (is_marker, slice) chunks; in RTL visual order, trailing markers appear on the LEFT.
    let mut parts: Vec<(bool, &str)> = Vec::new();
    let mut cur = text;
    while let Some(s_idx) = cur.find('﴿') {
        if s_idx > 0 {
            parts.push((false, &cur[..s_idx]));
        }
        let after = &cur[s_idx..];
        if let Some(e_idx) = after.find('﴾') {
            let end = e_idx + '﴾'.len_utf8();
            parts.push((true, &after[..end]));
            cur = &after[end..];
        } else {
            parts.push((false, after));
            cur = "";
            break;
        }
    }
    if !cur.is_empty() {
        parts.push((false, cur));
    }
    if parts.len() <= 1 {
        let col = if parts.first().is_some_and(|p| p.0) { gold_color } else { text_color };
        draw_shaped_text_clipped(buffer, buf_w, buf_h, x, y_top, max_x, clip_y0, clip_y1, text, size_px, col, true);
        return;
    }
    // Draw from left to right in visual RTL order (reverse logical order)
    let mut pen_x = x;
    for (is_marker, slice) in parts.into_iter().rev() {
        let col = if is_marker { gold_color } else { text_color };
        pen_x = draw_shaped_text_clipped(buffer, buf_w, buf_h, pen_x, y_top, max_x, clip_y0, clip_y1, slice, size_px, col, true);
    }
}

fn pt_in(px: f64, py: f64, x: i32, y: i32, w: u32, h: u32) -> bool {
    px >= x as f64 && px < (x + w as i32) as f64 && py >= y as f64 && py < (y + h as i32) as f64
}

fn draw_pane_scrollbar(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    scroll: f32,
    total_h: f32,
    track_color: u32,
    thumb_color: u32,
    active: bool,
) {
    if total_h <= h as f32 + 2.0 || h < 16 {
        return;
    }
    let track_y = y + 3;
    let track_h = h.saturating_sub(6);
    fill_rounded_rect(
        buffer,
        buf_w,
        buf_h,
        x + w as i32 - 8,
        track_y,
        6,
        track_h,
        3.0,
        track_color,
    );
    let inner_h = h.saturating_sub(8) as f32;
    let thumb_h = ((h as f32 / total_h) * inner_h).clamp(20.0, inner_h);
    let max_scroll = (total_h - h as f32).max(1.0);
    let ratio = (scroll / max_scroll).clamp(0.0, 1.0);
    let ty = y + 4 + ((inner_h - thumb_h) * ratio).round() as i32;
    let tw = if active { 6 } else { 5 };
    let tx = x + w as i32 - if active { 8 } else { 7 };
    fill_rounded_rect(
        buffer,
        buf_w,
        buf_h,
        tx,
        ty,
        tw,
        thumb_h.round() as u32,
        (tw as f32) * 0.5,
        thumb_color,
    );
}

/// Wraps plain or shaped text into lines fitting `max_w` using exact shaped measurement.
/// For LTR scripts (Latin & Bangla), word widths are summed in O(W) instead of re-shaping
/// the growing line on every word.
fn wrap_text_lines(text: &str, max_w: f32, size_px: f32) -> Vec<String> {
    let has_arabic = text.chars().any(|c| {
        let u = c as u32;
        (0x0600..=0x06FF).contains(&u)
            || (0x0750..=0x077F).contains(&u)
            || (0xFB50..=0xFDFF).contains(&u)
            || (0xFE70..=0xFEFF).contains(&u)
    });
    let mut lines = Vec::new();
    let mut cur = String::new();
    if !has_arabic {
        let space_w = measure_shaped_text(" ", size_px).max(size_px * 0.24);
        let mut cur_w = 0.0f32;
        for word in text.split_whitespace() {
            let ww = measure_shaped_text(word, size_px);
            if cur.is_empty() {
                cur.push_str(word);
                cur_w = ww;
                continue;
            }
            if cur_w + space_w + ww > max_w {
                lines.push(std::mem::take(&mut cur));
                cur.push_str(word);
                cur_w = ww;
            } else {
                cur.push(' ');
                cur.push_str(word);
                cur_w += space_w + ww;
            }
        }
    } else {
        for word in text.split_whitespace() {
            if cur.is_empty() {
                cur.push_str(word);
                continue;
            }
            let mut cand = String::with_capacity(cur.len() + 1 + word.len());
            cand.push_str(&cur);
            cand.push(' ');
            cand.push_str(word);
            if measure_shaped_text(&cand, size_px) > max_w {
                lines.push(std::mem::take(&mut cur));
                cur.push_str(word);
            } else {
                cur = cand;
            }
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// Unified vertical metrics for Arabic Mushaf layout/hit-test/scroll calculations.
fn arabic_metrics(ar_sz: f32, surah_num: u8) -> (i32, i32) {
    let bismillah_h = if surah_num == 1 || surah_num == 9 {
        0
    } else {
        (ar_sz * 1.55).round() as i32
    };
    let line_h = (ar_sz * 1.85).round() as i32;
    (bismillah_h, line_h)
}

/// Wraps Arabic `(ayah_idx, text)` items into **centered** RTL visual lines inside the Mushaf card.
fn build_centered_arabic_segments(
    items: &[(usize, String)],
    area_x: i32,
    area_w: u32,
    start_y: i32,
    line_h: i32,
    size_px: f32,
    pad_x: i32,
) -> (Vec<SegmentLine>, i32) {
    let max_w = (area_w as f32 - (pad_x * 2 + 10) as f32).max(80.0);
    let mut lines_out: Vec<Vec<(usize, String, f32)>> = vec![Vec::new()];
    let mut cur_line_w = 0.0f32;

    for (ayah_idx, text) in items {
        for word in text.split_whitespace() {
            let chunk = format!("{word} ");
            let w = measure_shaped_text(&chunk, size_px);
            if cur_line_w > 0.0 && cur_line_w + w > max_w {
                lines_out.push(Vec::new());
                cur_line_w = 0.0;
            }
            let last_line = lines_out.last_mut().unwrap();
            if let Some(last_seg) = last_line.last_mut() {
                if last_seg.0 == *ayah_idx {
                    last_seg.1.push_str(&chunk);
                    last_seg.2 += w;
                    cur_line_w += w;
                    continue;
                }
            }
            last_line.push((*ayah_idx, chunk, w));
            cur_line_w += w;
        }
    }

    let mut segs = Vec::new();
    let mut y = start_y;
    for line in lines_out {
        let total_line_w: f32 = line.iter().map(|(_, _, w)| *w).sum();
        let center_start_right = area_x + ((area_w as f32 + total_line_w) * 0.5).round() as i32;
        let max_right = area_x + area_w as i32 - pad_x - 6;
        let mut rx = center_start_right.min(max_right);
        for (ayah_idx, txt, w) in line {
            let wi = w.ceil().max(8.0) as u32;
            rx -= wi as i32;
            segs.push(SegmentLine {
                ayah_idx,
                text: txt,
                x: rx,
                y,
                w: wi,
                h: line_h as u32,
            });
        }
        y += line_h;
    }
    (segs, y)
}

#[derive(Clone, Debug)]
struct QuranLayout {
    hits: Vec<QuranHitBox>,
    left_drop_rect: (i32, i32, u32, u32),
    left_recent_rect: (i32, i32, u32, u32),
    sidebar_splitter_rect: (i32, i32, u32, u32),
    topbar_rect: (i32, i32, u32, u32),
    arabic_rect: Option<(i32, i32, u32, u32)>,
    top_collapsed_bar: Option<(QuranPaneKind, (i32, i32, u32, u32))>,
    arabic_v_splitter_rect: Option<(i32, i32, u32, u32)>,
    trans_rect: Option<(i32, i32, u32, u32)>,
    tafsir_rect: Option<(i32, i32, u32, u32)>,
    panes_h_splitter_rect: Option<(i32, i32, u32, u32)>,
    library_rect: Option<(i32, i32, u32, u32)>,
    /// Right workspace bounds `(rx, ry, rw, rh)` for splitter drag math.
    right_workspace: (i32, i32, u32, u32),
}

/// Shared typography and chrome metrics passed to split `draw_quran_*` pane helpers (R4).
struct QuranWorkspaceCtx {
    s: f32,
    hdr_h: i32,
    foot_h: i32,
    gold_marker_col: u32,
    body_sz: f32,
    small_sz: f32,
    tiny_sz: f32,
    ar_sz: f32,
    q_body_sz: f32,
    q_body_lh: i32,
}

impl<'a> PdfViewerApp<'a> {
    pub(super) fn should_show_quran_landing(&self) -> bool {
        self.landing_page_mode == LandingPageMode::QuranAmpara
    }

    pub(super) fn quran_dataset_search_dirs(&self) -> Vec<std::path::PathBuf> {
        let mut dirs = Vec::new();
        if let Some(p) = self.portable_session_ini_path().parent() {
            if !p.as_os_str().is_empty() {
                dirs.push(p.to_path_buf());
            }
        }
        if let Some(p) = Self::fallback_os_config_ini_path().parent() {
            if !p.as_os_str().is_empty() && !dirs.iter().any(|d| d == p) {
                dirs.push(p.to_path_buf());
            }
        }
        dirs
    }

    pub(super) fn ensure_quran_loaded(&mut self) {
        if !self.quran.surahs.is_empty() {
            return;
        }
        let (surahs, src) = load_ampara_with_override(&self.quran_dataset_search_dirs());
        self.quran.surahs = surahs;
        self.quran.dataset_is_external = matches!(src, QuranDatasetSource::External(_));
        if self.quran.active_surah == 0 {
            let (y, m, d, _, _) = local_now_civil();
            self.quran.active_surah = daily_surah_num(y, m, d, &self.quran.surahs);
        }
    }

    pub(super) fn import_quran_dataset_from_path(
        &mut self,
        src_path: &std::path::Path,
    ) -> Result<usize, String> {
        let surahs = load_ampara_from_path(src_path)?;
        let raw = std::fs::read(src_path)
            .map_err(|e| format!("Could not read {}: {e}", src_path.display()))?;
        let is_plain = src_path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("txt"))
            .unwrap_or(false);
        let target_name = if is_plain {
            EXTERNAL_PACK_PLAIN
        } else {
            EXTERNAL_PACK_ZLIB
        };

        let mut saved_to: Option<std::path::PathBuf> = None;
        let mut last_err = String::new();
        for dir in self.quran_dataset_search_dirs() {
            let _ = std::fs::create_dir_all(&dir);
            let dst = dir.join(target_name);
            // If user picked a file already at destination, keep it in place
            if dst == src_path {
                saved_to = Some(dst);
                break;
            }
            match crate::engine::PdfEngine::write_atomic(&dst, &raw) {
                Ok(()) => {
                    // Remove the alternate filename if present so the newly imported pack wins
                    let alt = dir.join(if is_plain {
                        EXTERNAL_PACK_ZLIB
                    } else {
                        EXTERNAL_PACK_PLAIN
                    });
                    if alt.exists() {
                        let _ = std::fs::remove_file(&alt);
                    }
                    saved_to = Some(dst);
                    break;
                }
                Err(e) => {
                    last_err = format!("{e}");
                }
            }
        }
        let Some(dst_path) = saved_to else {
            return Err(format!("Could not save imported pack: {last_err}"));
        };

        let count = surahs.len();
        self.quran.surahs = surahs;
        self.quran.dataset_is_external = true;
        self.quran.ar_scroll = 0.0;
        self.quran.tr_scroll = 0.0;
        self.quran.tj_scroll = 0.0;
        if !self.quran.surahs.iter().any(|s| s.num == self.quran.active_surah) {
            self.quran.active_surah = self.quran.surahs.first().map(|s| s.num).unwrap_or(78);
            self.quran.selected_ayah = 0;
        }
        self.status_notice = Some(format!(
            "Imported Ampara pack ({count} surahs) to {}",
            dst_path.display()
        ));
        Ok(count)
    }

    pub(super) fn drop_quran_if_unused(&mut self) {
        if self.active_screen() != super::screen::ActiveScreen::QuranLanding {
            if !self.quran.surahs.is_empty() {
                self.quran.surahs.clear();
                self.quran.surahs.shrink_to_fit();
            }
        }
    }

    fn quran_arabic_px(&self, s: f32) -> f32 {
        (self.quran.arabic_size * s).clamp(15.0, 48.0)
    }

    fn quran_body_px(&self, s: f32) -> f32 {
        ((self.quran.arabic_size * 0.62).clamp(10.5, 22.0) * s).clamp(10.5, 34.0)
    }

    fn daily_pick_num(&self) -> u8 {
        let (y, m, d, _, _) = local_now_civil();
        daily_surah_num(y, m, d, &self.quran.surahs)
    }

    fn active_surah(&self) -> Option<&QuranSurah> {
        self.quran.surahs
            .iter()
            .find(|s| s.num == self.quran.active_surah)
            .or_else(|| self.quran.surahs.first())
    }

    fn is_ayah_bookmarked(&self, surah: u8, ayah_1based: u16) -> bool {
        self.vault.data.quran_bookmarks.contains(&(surah, ayah_1based))
    }

    fn is_quran_pane_visible(&self, kind: QuranPaneKind) -> bool {
        match kind {
            QuranPaneKind::Arabic => self.quran.show_arabic,
            QuranPaneKind::Translation => self.quran.show_trans,
            QuranPaneKind::Tafsir => self.quran.show_tafsir,
        }
    }

    fn quran_pane_toggle_hit(kind: QuranPaneKind) -> QuranHit {
        match kind {
            QuranPaneKind::Arabic => QuranHit::ToggleArabic,
            QuranPaneKind::Translation => QuranHit::ToggleTrans,
            QuranPaneKind::Tafsir => QuranHit::ToggleTafsir,
        }
    }

    fn build_translation_cards(
        &self,
        surah: &QuranSurah,
        area_w: u32,
        start_y: i32,
        s: f32,
    ) -> (std::sync::Arc<Vec<CardBlock>>, i32) {
        use std::sync::{Arc, Mutex, OnceLock};
        type Key = (u8, usize, u8, u32, i32, u16, bool);
        static CACHE: OnceLock<Mutex<Option<(Key, Arc<Vec<CardBlock>>, i32)>>> = OnceLock::new();

        let body_sz = self.quran_body_px(s);
        let key: Key = (
            surah.num,
            surah.ayahs.len(),
            self.quran.lang as u8,
            area_w,
            start_y,
            (body_sz * 16.0).round() as u16,
            self.quran.dataset_is_external,
        );
        let cell = CACHE.get_or_init(|| Mutex::new(None));
        if let Ok(guard) = cell.lock() {
            if let Some((k, ref cards, total_h)) = *guard {
                if k == key {
                    return (Arc::clone(cards), total_h);
                }
            }
        }

        let body_lh = (body_sz * 1.48).round().max(16.0) as i32;
        let hdr_h = (20.0 * s).round() as i32;
        let pad_v = (9.0 * s).round() as i32;
        let card_gap = (8.0 * s).round() as i32;
        let text_max_w = (area_w as f32 - (64.0 * s)).max(80.0);

        let mut cards = Vec::with_capacity(surah.ayahs.len());
        let mut y = start_y;
        for (i, a) in surah.ayahs.iter().enumerate() {
            let header = format!("[{}:{}]", surah.num, a.num);
            let (lines, bn_lines) = match self.quran.lang {
                QuranLang::En => (wrap_text_lines(&a.en_trans, text_max_w, body_sz), Vec::new()),
                QuranLang::Bn => (wrap_text_lines(&a.bn_trans, text_max_w, body_sz), Vec::new()),
                QuranLang::Both => (
                    wrap_text_lines(&a.en_trans, text_max_w, body_sz),
                    wrap_text_lines(&a.bn_trans, text_max_w, body_sz),
                ),
            };
            let mut h = pad_v + hdr_h + (lines.len() as i32 * body_lh) + pad_v;
            if !bn_lines.is_empty() {
                h += (10.0 * s).round() as i32 + (bn_lines.len() as i32 * body_lh);
            }
            cards.push(CardBlock {
                ayah_idx: i,
                y,
                h: h.max(40) as u32,
                header,
                lines,
                bn_lines,
            });
            y += h + card_gap;
        }
        let total_h = if cards.is_empty() {
            0
        } else {
            (y - card_gap - start_y).max(0)
        };
        let arc = Arc::new(cards);
        if let Ok(mut guard) = cell.lock() {
            *guard = Some((key, Arc::clone(&arc), total_h));
        }
        (arc, total_h)
    }

    fn build_tafsir_cards(
        &self,
        surah: &QuranSurah,
        area_w: u32,
        start_y: i32,
        s: f32,
    ) -> (std::sync::Arc<Vec<TafsirCardBlock>>, i32) {
        use std::sync::{Arc, Mutex, OnceLock};
        type Key = (u8, usize, u8, u32, i32, u16, bool);
        static CACHE: OnceLock<Mutex<Option<(Key, Arc<Vec<TafsirCardBlock>>, i32)>>> =
            OnceLock::new();

        let body_sz = self.quran_body_px(s);
        let key: Key = (
            surah.num,
            surah.ayahs.len(),
            self.quran.lang as u8,
            area_w,
            start_y,
            (body_sz * 16.0).round() as u16,
            self.quran.dataset_is_external,
        );
        let cell = CACHE.get_or_init(|| Mutex::new(None));
        if let Ok(guard) = cell.lock() {
            if let Some((k, ref cards, total_h)) = *guard {
                if k == key {
                    return (Arc::clone(cards), total_h);
                }
            }
        }
        let body_lh = (body_sz * 1.50).round().max(16.0) as i32;
        let ar_callout_sz = (body_sz * 1.18).clamp(13.0, 26.0);
        let ar_callout_lh = (ar_callout_sz * 1.65).round().max(22.0) as i32;
        let hdr_h = (24.0 * s).round() as i32;
        let pad_v = (10.0 * s).round() as i32;
        let para_gap = (7.0 * s).round() as i32;
        let callout_pad = (8.0 * s).round() as i32;
        let card_gap = (10.0 * s).round() as i32;
        let text_max_w = (area_w as f32 - (64.0 * s)).max(80.0);
        let callout_max_w = (text_max_w - 24.0 * s).max(60.0);

        let mut cards = Vec::new();
        let mut y = start_y;

        let is_ext = self.quran.dataset_is_external;
        let mut push_groups = |is_bn: bool| {
            for (st, en, txt) in surah.tafsir_groups(is_bn) {
                let a_st = surah.ayahs.get(st).map(|a| a.num).unwrap_or(st as u16 + 1);
                let a_en = if !is_ext && !is_bn {
                    a_st
                } else {
                    surah.ayahs.get(en).map(|a| a.num).unwrap_or(en as u16 + 1)
                };
                let header = if is_bn {
                    let src_lbl = if is_ext { "বাহ্যিক প্যাক" } else { "ড. যাকারিয়া · QuranEnc" };
                    if a_st == a_en {
                        format!("তাফসীর (আয়াত {a_st}) • {src_lbl}")
                    } else {
                        format!("তাফসীর (আয়াত {a_st}–{a_en}) • {src_lbl}")
                    }
                } else if !is_ext {
                    format!("Commentary on Ayah {a_st} • Yusuf Ali (1938, PD)")
                } else if a_st == a_en {
                    format!("Tafsir of Ayah {a_st} • External Pack")
                } else {
                    format!("Context & Tafsir of Ayahs {a_st}–{a_en} • External Pack")
                };
                let raw_blocks = split_tafsir_raw_blocks(txt);
                let has_ar = raw_blocks.iter().any(|(is_ar, _)| *is_ar);
                let mut blocks = Vec::with_capacity(raw_blocks.len() + 1);
                let mut h = pad_v + hdr_h;
                // Bangla Ibn Kathir dataset stores prose without inline Arabic verse callouts;
                // prepend the Arabic Ayah group callout so Bangla matches English formatting.
                if is_bn && !has_ar {
                    let ar_group: String = (st..=en)
                        .filter_map(|i| surah.ayahs.get(i))
                        .map(|a| format!("{} ﴿{}﴾", a.ar, to_arabic_digits(a.num as usize)))
                        .collect::<Vec<_>>()
                        .join(" ");
                    if !ar_group.is_empty() {
                        let lines = wrap_text_lines(&ar_group, callout_max_w, ar_callout_sz);
                        h += callout_pad * 2 + (lines.len() as i32 * ar_callout_lh);
                        blocks.push(TafsirBlock::ArabicCallout(lines));
                    }
                }
                for (is_ar, btxt) in raw_blocks {
                    if !blocks.is_empty() {
                        h += para_gap;
                    }
                    if is_ar {
                        let lines = wrap_text_lines(&btxt, callout_max_w, ar_callout_sz);
                        h += callout_pad * 2 + (lines.len() as i32 * ar_callout_lh);
                        blocks.push(TafsirBlock::ArabicCallout(lines));
                    } else {
                        let lines = wrap_text_lines(&btxt, text_max_w, body_sz);
                        h += lines.len() as i32 * body_lh;
                        blocks.push(TafsirBlock::Paragraph(lines));
                    }
                }
                h += pad_v;
                cards.push(TafsirCardBlock {
                    ayah_idx: st,
                    y,
                    h: h.max(48) as u32,
                    header,
                    blocks,
                });
                y += h + card_gap;
            }
        };

        match self.quran.lang {
            QuranLang::En => push_groups(false),
            QuranLang::Bn => push_groups(true),
            QuranLang::Both => {
                push_groups(false);
                push_groups(true);
            }
        }
        let total_h = if cards.is_empty() {
            0
        } else {
            (y - card_gap - start_y).max(0)
        };
        let arc = Arc::new(cards);
        if let Ok(mut guard) = cell.lock() {
            *guard = Some((key, Arc::clone(&arc), total_h));
        }
        (arc, total_h)
    }

    fn quran_pane_body_and_max_scroll(
        &self,
        kind: QuranPaneKind,
        rect: (i32, i32, u32, u32),
        surah: &QuranSurah,
        s: f32,
    ) -> (i32, i32, f32) {
        let hdr_h = (32.0 * s).round() as i32;
        let foot_h = (24.0 * s).round() as i32;
        match kind {
            QuranPaneKind::Arabic => {
                let (ax, ay, aw, ah) = rect;
                let body_y = ay + hdr_h + (4.0 * s).round() as i32;
                let body_h = ah.saturating_sub((hdr_h + foot_h + (8.0 * s).round() as i32) as u32) as i32;
                let ar_sz = self.quran_arabic_px(s);
                let (bis_h, line_h) = arabic_metrics(ar_sz, surah.num);
                let items: Vec<(usize, String)> = surah
                    .ayahs
                    .iter()
                    .enumerate()
                    .map(|(i, a)| (i, format!("{} ﴿{}﴾", a.ar, to_arabic_digits(a.num as usize))))
                    .collect();
                let (_, probe_end_y) = build_centered_arabic_segments(&items, ax, aw, 0, line_h, ar_sz, (16.0 * s).round() as i32);
                let content_h = (bis_h + probe_end_y).max(0) as f32;
                let max_scroll = (content_h - body_h.max(1) as f32).max(0.0);
                (body_y, body_h, max_scroll)
            }
            QuranPaneKind::Translation => {
                let (_, ty, tw, th) = rect;
                let body_y = ty + hdr_h + (8.0 * s).round() as i32;
                let body_h = th.saturating_sub((hdr_h + foot_h + (12.0 * s).round() as i32) as u32) as i32;
                let (_, total_h) = self.build_translation_cards(surah, tw, body_y, s);
                let max_scroll = (total_h.max(0) as f32 - body_h.max(1) as f32).max(0.0);
                (body_y, body_h, max_scroll)
            }
            QuranPaneKind::Tafsir => {
                let (_, jy, jw, jh) = rect;
                let body_y = jy + hdr_h + (8.0 * s).round() as i32;
                let body_h = jh.saturating_sub((hdr_h + foot_h + (12.0 * s).round() as i32) as u32) as i32;
                let (_, total_h) = self.build_tafsir_cards(surah, jw, body_y, s);
                let max_scroll = (total_h.max(0) as f32 - body_h.max(1) as f32).max(0.0);
                (body_y, body_h, max_scroll)
            }
        }
    }

    /// Auto-scrolls Arabic, Translation, and Tafsir panes so `quran_selected_ayah` is visible.
    pub(super) fn sync_quran_scroll_to_selected(
        &mut self,
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) {
        if !self.quran.pending_sync_scroll || self.quran.show_library {
            return;
        }
        self.quran.pending_sync_scroll = false;
        let Some(surah) = self.active_surah().cloned() else {
            return;
        };
        let s = sf as f32;
        let sel_idx = self.quran.selected_ayah.min(surah.ayahs.len().saturating_sub(1));
        let lay = self.layout_quran_landing(buf_w, buf_h, top_bars_h, status_bar_h, sf);

        // 1. Arabic pane
        if let Some((ax, ay, aw, ah)) = lay.arabic_rect {
            let (body_y, body_h, max_scroll) = self.quran_pane_body_and_max_scroll(QuranPaneKind::Arabic, (ax, ay, aw, ah), &surah, s);
            let ar_sz = self.quran_arabic_px(s);
            let (bismillah_h, line_h) = arabic_metrics(ar_sz, surah.num);
            let items: Vec<(usize, String)> = surah
                .ayahs
                .iter()
                .enumerate()
                .map(|(i, a)| (i, format!("{} ﴿{}﴾", a.ar, to_arabic_digits(a.num as usize))))
                .collect();
            let (segs, _) = build_centered_arabic_segments(&items, ax, aw, body_y + bismillah_h, line_h, ar_sz, (16.0 * s).round() as i32);
            if let Some(first) = segs.iter().find(|sg| sg.ayah_idx == sel_idx) {
                let rel_y = (first.y - body_y).max(0) as f32;
                if rel_y < self.quran.ar_scroll || rel_y + first.h as f32 > self.quran.ar_scroll + body_h as f32 {
                    self.quran.ar_scroll = (rel_y - 14.0 * s).clamp(0.0, max_scroll);
                }
            }
            self.quran.ar_scroll = self.quran.ar_scroll.clamp(0.0, max_scroll);
        }

        // 2. Translation pane
        if let Some((tx, ty, tw, th)) = lay.trans_rect {
            let (body_y, body_h, max_scroll) = self.quran_pane_body_and_max_scroll(QuranPaneKind::Translation, (tx, ty, tw, th), &surah, s);
            let (cards, _) = self.build_translation_cards(&surah, tw, body_y, s);
            if let Some(card) = cards.iter().find(|c| c.ayah_idx == sel_idx) {
                let rel_y = (card.y - body_y).max(0) as f32;
                if rel_y < self.quran.tr_scroll || rel_y + card.h as f32 > self.quran.tr_scroll + body_h as f32 {
                    self.quran.tr_scroll = (rel_y - 8.0 * s).clamp(0.0, max_scroll);
                }
            }
            self.quran.tr_scroll = self.quran.tr_scroll.clamp(0.0, max_scroll);
        }

        // 3. Tafsir pane
        if let Some((jx, jy, jw, jh)) = lay.tafsir_rect {
            let (body_y, body_h, max_scroll) = self.quran_pane_body_and_max_scroll(QuranPaneKind::Tafsir, (jx, jy, jw, jh), &surah, s);
            let (cards, _) = self.build_tafsir_cards(&surah, jw, body_y, s);
            let target_idx = surah.tafsir_group_start(sel_idx, self.quran.lang == QuranLang::Bn);
            if let Some(card) = cards.iter().find(|c| c.ayah_idx == target_idx) {
                let rel_y = (card.y - body_y).max(0) as f32;
                if rel_y < self.quran.tj_scroll || rel_y + card.h as f32 > self.quran.tj_scroll + body_h as f32 {
                    self.quran.tj_scroll = (rel_y - 8.0 * s).clamp(0.0, max_scroll);
                }
            }
            self.quran.tj_scroll = self.quran.tj_scroll.clamp(0.0, max_scroll);
        }
    }

    pub(super) fn handle_quran_splitter_drag(
        &mut self,
        splitter: QuranSplitter,
        px: f64,
        py: f64,
        win_w: u32,
        win_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) {
        let s = sf as f32;
        let rail_w = self.format_rail_width_px(sf);
        let pad = (10.0 * s).round() as i32;
        let cx = rail_w as i32 + pad;
        let avail_w = win_w.saturating_sub(rail_w + (pad * 2) as u32).max(400);
        let avail_h = win_h.saturating_sub(top_bars_h + status_bar_h + (pad * 2) as u32).max(300);
        match splitter {
            QuranSplitter::Sidebar => {
                let new_w_px = (px as f32 - cx as f32).clamp(190.0 * s, (avail_w as f32 * 0.44).max(200.0 * s));
                self.quran.sidebar_w = (new_w_px / s).clamp(190.0, 520.0);
            }
            QuranSplitter::ArabicVertical => {
                let bar_h = (42.0 * s).round() as i32;
                let top_y = top_bars_h as i32 + pad + bar_h + (8.0 * s).round() as i32;
                let rem_h = (avail_h as i32 - bar_h - (8.0 * s).round() as i32).max(200) as f32;
                let frac = ((py as f32 - top_y as f32) / rem_h).clamp(0.18, 0.72);
                self.quran.arabic_frac = frac;
            }
            QuranSplitter::PanesHorizontal => {
                let lay = self.layout_quran_landing(win_w, win_h, top_bars_h, status_bar_h, sf);
                let (rx, _, rw, _) = lay.right_workspace;
                let ratio = ((px as f32 - rx as f32) / (rw.max(1) as f32)).clamp(0.24, 0.76);
                self.quran.split_ratio = ratio;
            }
            QuranSplitter::Scrollbar(target) => {
                let lay = self.layout_quran_landing(win_w, win_h, top_bars_h, status_bar_h, sf);
                let scroll_from_y = |body_y: i32, body_h: i32, max_scroll: f32| -> f32 {
                    if max_scroll <= 0.0 || body_h < 16 {
                        return 0.0;
                    }
                    let inner_h = (body_h as u32).saturating_sub(8) as f32;
                    let total_h = body_h.max(1) as f32 + max_scroll;
                    let thumb_h = ((body_h.max(1) as f32 / total_h) * inner_h).clamp(20.0, inner_h);
                    let denom = (inner_h - thumb_h).max(1.0);
                    let ratio = ((py as f32 - (body_y + 4) as f32 - thumb_h * 0.5) / denom).clamp(0.0, 1.0);
                    (ratio * max_scroll).clamp(0.0, max_scroll)
                };
                match target {
                    QuranScrollTarget::Arabic => {
                        if let (Some(rect), Some(surah)) = (lay.arabic_rect, self.active_surah()) {
                            let (body_y, body_h, max_s) = self.quran_pane_body_and_max_scroll(QuranPaneKind::Arabic, rect, surah, s);
                            self.quran.ar_scroll = scroll_from_y(body_y, body_h, max_s);
                        }
                    }
                    QuranScrollTarget::Translation => {
                        if let (Some(rect), Some(surah)) = (lay.trans_rect, self.active_surah()) {
                            let (body_y, body_h, max_s) = self.quran_pane_body_and_max_scroll(QuranPaneKind::Translation, rect, surah, s);
                            self.quran.tr_scroll = scroll_from_y(body_y, body_h, max_s);
                        }
                    }
                    QuranScrollTarget::Tafsir => {
                        if let (Some(rect), Some(surah)) = (lay.tafsir_rect, self.active_surah()) {
                            let (body_y, body_h, max_s) = self.quran_pane_body_and_max_scroll(QuranPaneKind::Tafsir, rect, surah, s);
                            self.quran.tj_scroll = scroll_from_y(body_y, body_h, max_s);
                        }
                    }
                    QuranScrollTarget::Library => {
                        if let Some((_, ly, _, lh)) = lay.library_rect {
                            let area_y = ly + (46.0 * s).round() as i32;
                            let area_h = lh.saturating_sub((56.0 * s).round() as u32) as i32;
                            let card_h = (104.0 * s).round() as i32;
                            let card_gap = (8.0 * s).round() as i32;
                            let total_h = (self.vault.data.quran_bookmarks.len() as f32) * ((card_h + card_gap) as f32);
                            let max_s = (total_h - area_h.max(1) as f32).max(0.0);
                            self.quran.lib_scroll = scroll_from_y(area_y, area_h, max_s);
                        }
                    }
                }
            }
        }
        self.request_redraw();
    }

    fn layout_quran_landing(
        &self,
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) -> QuranLayout {
        let s = sf as f32;
        let rail_w = self.format_rail_width_px(sf);
        let pad = (10.0 * s).round() as i32;
        let avail_w = buf_w.saturating_sub(rail_w + (pad * 2) as u32).max(400);
        let avail_h = buf_h.saturating_sub(top_bars_h + status_bar_h + (pad * 2) as u32).max(320);
        let cx = rail_w as i32 + pad;
        let cy = top_bars_h as i32 + pad;
        let split_w = (10.0 * s).round() as i32;
        let gap = (8.0 * s).round() as i32;

        // Left sidebar split into 2 cards (Drop Zone + Recent Files) — omitted in Docubench for 100% width
        let show_left_sidebar = !self.ui_skin.is_docubench();
        let (left_drop_rect, left_recent_rect, sidebar_splitter_rect, rx, rw) = if show_left_sidebar {
            let left_w = (self.quran.sidebar_w * s)
                .clamp(190.0 * s, (avail_w as f32 * 0.44).max(200.0 * s))
                .round() as u32;
            let drop_h = ((avail_h as i32 - gap) as f32 * 0.48).round().max(175.0 * s) as u32;
            let recent_y = cy + drop_h as i32 + gap;
            let recent_h = avail_h.saturating_sub(drop_h + gap as u32);
            (
                (cx, cy, left_w, drop_h),
                (cx, recent_y, left_w, recent_h),
                (cx + left_w as i32, cy, split_w as u32, avail_h),
                cx + left_w as i32 + split_w,
                avail_w.saturating_sub(left_w + split_w as u32).max(280),
            )
        } else {
            ((0, 0, 0, 0), (0, 0, 0, 0), (0, 0, 0, 0), cx, avail_w)
        };
        let right_workspace = (rx, cy, rw, avail_h);

        let mut hits = Vec::new();
        if show_left_sidebar {
            let (_, _, left_w, drop_h) = left_drop_rect;
            let (_, recent_y, _, recent_h) = left_recent_rect;
            hits.push(QuranHitBox {
                x: sidebar_splitter_rect.0,
                y: sidebar_splitter_rect.1,
                w: sidebar_splitter_rect.2,
                h: sidebar_splitter_rect.3,
                hit: UiHit::Quran(QuranHit::DragSplitter(QuranSplitter::Sidebar)),
            });

            // Left Drop Card buttons (full-width stacked)
            let l_pad = (14.0 * s).round() as i32;
            let btn_w = left_w.saturating_sub((l_pad * 2) as u32).max(80);
            let btn_h = (30.0 * s).round() as u32;
            let btn_gap = (7.0 * s).round() as i32;
            let fav_btn_y = cy + drop_h as i32 - l_pad - btn_h as i32;
            let open_btn_y = fav_btn_y - btn_gap - btn_h as i32;
            hits.push(QuranHitBox {
                x: cx + l_pad,
                y: open_btn_y,
                w: btn_w,
                h: btn_h,
                hit: UiHit::Overlay(OverlayHit::WelcomeOpen),
            });
            hits.push(QuranHitBox {
                x: cx + l_pad,
                y: fav_btn_y,
                w: btn_w,
                h: btn_h,
                hit: UiHit::Overlay(OverlayHit::WelcomeFavorites),
            });

            // Left Recent Files refresh icon + rows
            let ref_sz = (18.0 * s).round() as u32;
            hits.push(QuranHitBox {
                x: cx + left_w as i32 - (10.0 * s).round() as i32 - ref_sz as i32,
                y: recent_y + (6.0 * s).round() as i32,
                w: ref_sz,
                h: ref_sz,
                hit: UiHit::Quran(QuranHit::RefreshRecent),
            });
            let rec_list_y = recent_y + (34.0 * s).round() as i32;
            let rec_row_h = (34.0 * s).round() as i32;
            let max_rec = ((recent_h as i32 - (40.0 * s).round() as i32) / rec_row_h).clamp(1, 10) as usize;
            for i in 0..self.recent_files.len().min(max_rec) {
                hits.push(QuranHitBox {
                    x: cx + (8.0 * s).round() as i32,
                    y: rec_list_y + (i as i32) * rec_row_h,
                    w: left_w.saturating_sub((16.0 * s).round() as u32),
                    h: (rec_row_h - 3) as u32,
                    hit: UiHit::Overlay(OverlayHit::WelcomeRecent(i)),
                });
            }
        }

        // Right Row 1: Unified Single-Line Top Control Bar (uniform 28px control height)
        let bar_h = (44.0 * s).round() as u32;
        let topbar_rect = (rx, cy, rw, bar_h);
        let ctrl_h = (28.0 * s).round() as u32;
        let ctrl_y = cy + ((bar_h.saturating_sub(ctrl_h)) / 2) as i32;
        let inner_pad = (10.0 * s).round() as i32;

        // Right-aligned controls (anchored from right edge so nothing ever overlaps!)
        let mut r_cur = rx + rw as i32 - inner_pad;
        let sz_w = (28.0 * s).round() as u32;
        r_cur -= sz_w as i32;
        hits.push(QuranHitBox { x: r_cur, y: ctrl_y, w: sz_w, h: ctrl_h, hit: UiHit::Quran(QuranHit::ArabicSize(1)) });
        r_cur -= sz_w as i32;
        hits.push(QuranHitBox { x: r_cur, y: ctrl_y, w: sz_w, h: ctrl_h, hit: UiHit::Quran(QuranHit::ArabicSize(-1)) });
        r_cur -= (7.0 * s).round() as i32;

        let pack_w = (58.0 * s).round() as u32;
        r_cur -= pack_w as i32;
        hits.push(QuranHitBox { x: r_cur, y: ctrl_y, w: pack_w, h: ctrl_h, hit: UiHit::Quran(QuranHit::ImportDataset) });
        r_cur -= (7.0 * s).round() as i32;

        let bm_lib_w = (106.0 * s).round() as u32;
        r_cur -= bm_lib_w as i32;
        hits.push(QuranHitBox { x: r_cur, y: ctrl_y, w: bm_lib_w, h: ctrl_h, hit: UiHit::Quran(QuranHit::ToggleLibrary) });
        r_cur -= (7.0 * s).round() as i32;

        let rand_w = (76.0 * s).round() as u32;
        r_cur -= rand_w as i32;
        hits.push(QuranHitBox { x: r_cur, y: ctrl_y, w: rand_w, h: ctrl_h, hit: UiHit::Quran(QuranHit::Random) });
        r_cur -= (7.0 * s).round() as i32;

        let lang_seg_w = (40.0 * s).round() as u32;
        for lang in [QuranLang::Both, QuranLang::Bn, QuranLang::En] {
            r_cur -= lang_seg_w as i32;
            hits.push(QuranHitBox { x: r_cur, y: ctrl_y, w: lang_seg_w, h: ctrl_h, hit: UiHit::Quran(QuranHit::Lang(lang)) });
        }
        let right_controls_left_edge = r_cur - (8.0 * s).round() as i32;

        // Left-aligned controls: optional `← Today` toggle (when vault unlocked) + Surah dropdown + Ayah nav/Bookmark group + Today's Pick pill
        let mut l_cur = rx + inner_pad;
        if self.vault.unlocked {
            let today_w = (74.0 * s).round() as u32;
            hits.push(QuranHitBox { x: l_cur, y: ctrl_y, w: today_w, h: ctrl_h, hit: UiHit::Quran(QuranHit::BackToToday) });
            l_cur += today_w as i32 + (8.0 * s).round() as i32;
        }
        let dd_w = ((right_controls_left_edge - l_cur) as f32 * 0.46)
            .clamp(150.0 * s, 240.0 * s)
            .round() as u32;
        hits.push(QuranHitBox { x: l_cur, y: ctrl_y, w: dd_w, h: ctrl_h, hit: UiHit::Quran(QuranHit::SurahDropdown) });
        l_cur += dd_w as i32 + (8.0 * s).round() as i32;

        // Ayah Nav + Bookmark pill group
        let nav_lbl_w = (72.0 * s).round() as i32;
        let nav_btn_w = (22.0 * s).round() as u32;
        let bm_sel_w = (76.0 * s).round() as u32;
        let nav_total_w = nav_lbl_w + (nav_btn_w as i32) * 2 + bm_sel_w as i32 + (10.0 * s).round() as i32;
        if l_cur + nav_total_w <= right_controls_left_edge {
            let prev_x = l_cur + nav_lbl_w;
            let next_x = prev_x + nav_btn_w as i32;
            let bm_x = next_x + nav_btn_w as i32 + (6.0 * s).round() as i32;
            hits.push(QuranHitBox { x: prev_x, y: ctrl_y, w: nav_btn_w, h: ctrl_h, hit: UiHit::Quran(QuranHit::PrevAyah) });
            hits.push(QuranHitBox { x: next_x, y: ctrl_y, w: nav_btn_w, h: ctrl_h, hit: UiHit::Quran(QuranHit::NextAyah) });
            hits.push(QuranHitBox { x: bm_x, y: ctrl_y, w: bm_sel_w, h: ctrl_h, hit: UiHit::Quran(QuranHit::ToggleBookmarkSelected) });
            l_cur += nav_total_w + (8.0 * s).round() as i32;
        }

        // Optional "Today's Pick" / "Return to Today's Pick" pill ONLY if plenty of room remains
        let pill_w = (90.0 * s).round() as u32;
        if l_cur + pill_w as i32 <= right_controls_left_edge {
            hits.push(QuranHitBox { x: l_cur, y: ctrl_y, w: pill_w, h: ctrl_h, hit: UiHit::Quran(QuranHit::ReturnToday) });
        }

        let body_top = cy + bar_h as i32 + gap;
        let body_rem_h = avail_h.saturating_sub(bar_h + gap as u32);

        let mut arabic_rect = None;
        let mut top_collapsed_bar = None;
        let mut arabic_v_splitter_rect = None;
        let mut trans_rect = None;
        let mut tafsir_rect = None;
        let mut panes_h_splitter_rect = None;
        let mut library_rect = None;

        if self.quran.show_library {
            library_rect = Some((rx, body_top, rw, body_rem_h));
            hits.push(QuranHitBox {
                x: rx + (14.0 * s).round() as i32,
                y: body_top + (10.0 * s).round() as i32,
                w: (132.0 * s).round() as u32,
                h: (26.0 * s).round() as u32,
                hit: UiHit::Quran(QuranHit::BackToReader),
            });
            let area_x = rx + (14.0 * s).round() as i32;
            let area_y = body_top + (46.0 * s).round() as i32;
            let area_w = rw.saturating_sub((28.0 * s).round() as u32);
            let area_h = body_rem_h.saturating_sub((56.0 * s).round() as u32);
            hits.push(QuranHitBox {
                x: area_x,
                y: area_y,
                w: area_w,
                h: area_h,
                hit: UiHit::Quran(QuranHit::LibraryScroll),
            });
            let card_h = (104.0 * s).round() as i32;
            let card_gap = (8.0 * s).round() as i32;
            let total_h = (self.vault.data.quran_bookmarks.len() as f32) * ((card_h + card_gap) as f32);
            if total_h > area_h as f32 + 2.0 && area_h >= 16 {
                let sb_w = (16.0 * s).round().max(12.0) as u32;
                hits.push(QuranHitBox {
                    x: area_x + area_w as i32 - sb_w as i32,
                    y: area_y,
                    w: sb_w,
                    h: area_h,
                    hit: UiHit::Quran(QuranHit::DragScrollbar(QuranScrollTarget::Library)),
                });
            }
        } else {
            let slot0 = self.quran.pane_slots[0];
            let slot1 = self.quran.pane_slots[1];
            let slot2 = self.quran.pane_slots[2];
            let vis0 = self.is_quran_pane_visible(slot0);
            let vis1 = self.is_quran_pane_visible(slot1);
            let vis2 = self.is_quran_pane_visible(slot2);
            let any_bottom = vis1 || vis2;
            let bottom_y;
            let bottom_h;
            let surah_opt = self.active_surah();

            let push_pane_rect = |kind: QuranPaneKind,
                                  rect: (i32, i32, u32, u32),
                                  arabic_rect: &mut Option<(i32, i32, u32, u32)>,
                                  trans_rect: &mut Option<(i32, i32, u32, u32)>,
                                  tafsir_rect: &mut Option<(i32, i32, u32, u32)>,
                                  hits: &mut Vec<QuranHitBox>| {
                let (scroll_hit, sb_target) = match kind {
                    QuranPaneKind::Arabic => {
                        *arabic_rect = Some(rect);
                        (QuranHit::ArabicScroll, QuranScrollTarget::Arabic)
                    }
                    QuranPaneKind::Translation => {
                        *trans_rect = Some(rect);
                        (QuranHit::TransScroll, QuranScrollTarget::Translation)
                    }
                    QuranPaneKind::Tafsir => {
                        *tafsir_rect = Some(rect);
                        (QuranHit::TafsirScroll, QuranScrollTarget::Tafsir)
                    }
                };
                hits.push(QuranHitBox {
                    x: rect.0,
                    y: rect.1,
                    w: rect.2,
                    h: rect.3,
                    hit: UiHit::Quran(scroll_hit),
                });
                if let Some(su) = surah_opt {
                    let (body_y, body_h, max_scroll) = self.quran_pane_body_and_max_scroll(kind, rect, su, s);
                    if max_scroll > 0.5 && body_h >= 16 {
                        let sb_w = (16.0 * s).round().max(12.0) as u32;
                        hits.push(QuranHitBox {
                            x: rect.0 + rect.2 as i32 - sb_w as i32,
                            y: body_y,
                            w: sb_w,
                            h: body_h as u32,
                            hit: UiHit::Quran(QuranHit::DragScrollbar(sb_target)),
                        });
                    }
                }
            };

            if vis0 {
                let top_h = if any_bottom {
                    ((body_rem_h as f32 * self.quran.arabic_frac)
                        .clamp(130.0 * s, (body_rem_h as f32 - 140.0 * s).max(130.0 * s)))
                    .round() as u32
                } else {
                    body_rem_h
                };
                push_pane_rect(
                    slot0,
                    (rx, body_top, rw, top_h),
                    &mut arabic_rect,
                    &mut trans_rect,
                    &mut tafsir_rect,
                    &mut hits,
                );

                // Top Wide header buttons (from right edge): [L] [R] [Hide] + [Panes: slot1 | slot2]
                let hdr_btn_h = (20.0 * s).round() as u32;
                let hdr_btn_y = body_top + (6.0 * s).round() as i32;
                let hide_w = (44.0 * s).round() as u32;
                let hide_x = rx + rw as i32 - (10.0 * s).round() as i32 - hide_w as i32;
                hits.push(QuranHitBox {
                    x: hide_x,
                    y: hdr_btn_y,
                    w: hide_w,
                    h: hdr_btn_h,
                    hit: UiHit::Quran(Self::quran_pane_toggle_hit(slot0)),
                });
                let swap_w = (22.0 * s).round() as u32;
                let swap_r_x = hide_x - swap_w as i32 - (4.0 * s).round() as i32;
                let swap_l_x = swap_r_x - swap_w as i32 - (3.0 * s).round() as i32;
                hits.push(QuranHitBox {
                    x: swap_l_x,
                    y: hdr_btn_y,
                    w: swap_w,
                    h: hdr_btn_h,
                    hit: UiHit::Quran(QuranHit::SwapPaneSlot(slot0, 1)),
                });
                hits.push(QuranHitBox {
                    x: swap_r_x,
                    y: hdr_btn_y,
                    w: swap_w,
                    h: hdr_btn_h,
                    hit: UiHit::Quran(QuranHit::SwapPaneSlot(slot0, 2)),
                });

                let meta_w = if slot0 == QuranPaneKind::Arabic { (118.0 * s).round() as i32 } else { (6.0 * s).round() as i32 };
                let btn2_w = if slot2 == QuranPaneKind::Translation { (76.0 * s).round() as u32 } else { (58.0 * s).round() as u32 };
                let btn1_w = if slot1 == QuranPaneKind::Translation { (76.0 * s).round() as u32 } else { (58.0 * s).round() as u32 };
                let btn2_x = swap_l_x - meta_w - btn2_w as i32 - (6.0 * s).round() as i32;
                let btn1_x = btn2_x - btn1_w as i32 - (4.0 * s).round() as i32;
                if btn1_x > rx + (210.0 * s).round() as i32 {
                    hits.push(QuranHitBox { x: btn1_x, y: hdr_btn_y, w: btn1_w, h: hdr_btn_h, hit: UiHit::Quran(Self::quran_pane_toggle_hit(slot1)) });
                    hits.push(QuranHitBox { x: btn2_x, y: hdr_btn_y, w: btn2_w, h: hdr_btn_h, hit: UiHit::Quran(Self::quran_pane_toggle_hit(slot2)) });
                }

                if any_bottom {
                    let h_split_h = (10.0 * s).round() as u32;
                    let hs_y = body_top + top_h as i32;
                    arabic_v_splitter_rect = Some((rx, hs_y, rw, h_split_h));
                    hits.push(QuranHitBox {
                        x: rx,
                        y: hs_y,
                        w: rw,
                        h: h_split_h,
                        hit: UiHit::Quran(QuranHit::DragSplitter(QuranSplitter::ArabicVertical)),
                    });
                    bottom_y = hs_y + h_split_h as i32;
                    bottom_h = body_rem_h.saturating_sub(top_h + h_split_h);
                } else {
                    bottom_y = body_top + top_h as i32;
                    bottom_h = 0;
                }
            } else {
                // Collapsed top slot compact restore bar
                let col_h = (32.0 * s).round() as u32;
                top_collapsed_bar = Some((slot0, (rx, body_top, rw, col_h)));
                let btn_y = body_top + (5.0 * s).round() as i32;
                let btn_h = (22.0 * s).round() as u32;
                hits.push(QuranHitBox {
                    x: rx + (10.0 * s).round() as i32,
                    y: btn_y,
                    w: (146.0 * s).round() as u32,
                    h: btn_h,
                    hit: UiHit::Quran(Self::quran_pane_toggle_hit(slot0)),
                });
                let btn2_w = if slot2 == QuranPaneKind::Translation { (78.0 * s).round() as u32 } else { (62.0 * s).round() as u32 };
                let btn1_w = if slot1 == QuranPaneKind::Translation { (78.0 * s).round() as u32 } else { (62.0 * s).round() as u32 };
                let btn2_x = rx + rw as i32 - (10.0 * s).round() as i32 - btn2_w as i32;
                let btn1_x = btn2_x - btn1_w as i32 - (6.0 * s).round() as i32;
                hits.push(QuranHitBox { x: btn1_x, y: btn_y, w: btn1_w, h: btn_h, hit: UiHit::Quran(Self::quran_pane_toggle_hit(slot1)) });
                hits.push(QuranHitBox { x: btn2_x, y: btn_y, w: btn2_w, h: btn_h, hit: UiHit::Quran(Self::quran_pane_toggle_hit(slot2)) });
                bottom_y = body_top + col_h as i32 + gap;
                bottom_h = body_rem_h.saturating_sub(col_h + gap as u32);
            }

            // Bottom Side-by-Side Slot 1 (Left) & Slot 2 (Right) Panes
            if bottom_h >= 60 {
                let hdr_btn_h = (20.0 * s).round() as u32;
                let hdr_btn_y = bottom_y + (6.0 * s).round() as i32;
                let close_sz = (20.0 * s).round() as u32;
                let swap_w = (22.0 * s).round() as u32;
                let push_bottom_hdr_btns = |kind: QuranPaneKind, other_slot: usize, x: i32, w: u32, hits: &mut Vec<QuranHitBox>| {
                    let close_x = x + w as i32 - close_sz as i32 - (8.0 * s).round() as i32;
                    let swap_other_x = close_x - swap_w as i32 - (4.0 * s).round() as i32;
                    let swap_top_x = swap_other_x - swap_w as i32 - (3.0 * s).round() as i32;
                    hits.push(QuranHitBox { x: close_x, y: hdr_btn_y, w: close_sz, h: hdr_btn_h, hit: UiHit::Quran(Self::quran_pane_toggle_hit(kind)) });
                    hits.push(QuranHitBox { x: swap_other_x, y: hdr_btn_y, w: swap_w, h: hdr_btn_h, hit: UiHit::Quran(QuranHit::SwapPaneSlot(kind, other_slot)) });
                    hits.push(QuranHitBox { x: swap_top_x, y: hdr_btn_y, w: swap_w, h: hdr_btn_h, hit: UiHit::Quran(QuranHit::SwapPaneSlot(kind, 0)) });
                };

                match (vis1, vis2) {
                    (true, true) => {
                        let v_split_w = (10.0 * s).round() as u32;
                        let left_w = ((rw.saturating_sub(v_split_w) as f32 * self.quran.split_ratio)
                            .clamp(160.0 * s, (rw.saturating_sub(v_split_w) as f32 - 160.0 * s).max(160.0 * s)))
                        .round() as u32;
                        let sp_x = rx + left_w as i32;
                        let right_x = sp_x + v_split_w as i32;
                        let right_w = rw.saturating_sub(left_w + v_split_w);
                        push_pane_rect(slot1, (rx, bottom_y, left_w, bottom_h), &mut arabic_rect, &mut trans_rect, &mut tafsir_rect, &mut hits);
                        panes_h_splitter_rect = Some((sp_x, bottom_y, v_split_w, bottom_h));
                        hits.push(QuranHitBox { x: sp_x, y: bottom_y, w: v_split_w, h: bottom_h, hit: UiHit::Quran(QuranHit::DragSplitter(QuranSplitter::PanesHorizontal)) });
                        push_pane_rect(slot2, (right_x, bottom_y, right_w, bottom_h), &mut arabic_rect, &mut trans_rect, &mut tafsir_rect, &mut hits);
                        push_bottom_hdr_btns(slot1, 2, rx, left_w, &mut hits);
                        push_bottom_hdr_btns(slot2, 1, right_x, right_w, &mut hits);
                    }
                    (true, false) => {
                        push_pane_rect(slot1, (rx, bottom_y, rw, bottom_h), &mut arabic_rect, &mut trans_rect, &mut tafsir_rect, &mut hits);
                        push_bottom_hdr_btns(slot1, 2, rx, rw, &mut hits);
                    }
                    (false, true) => {
                        push_pane_rect(slot2, (rx, bottom_y, rw, bottom_h), &mut arabic_rect, &mut trans_rect, &mut tafsir_rect, &mut hits);
                        push_bottom_hdr_btns(slot2, 1, rx, rw, &mut hits);
                    }
                    (false, false) => {}
                }
            }
        }

        // Scrollable Surah Dropdown Overlay (37 Surahs)
        if self.quran.dropdown_open {
            let item_h = (25.0 * s).round() as i32;
            let visible = 12usize.min(self.quran.surahs.len());
            let max_start = self.quran.surahs.len().saturating_sub(visible);
            let start = self.quran.dropdown_scroll.min(max_start);
            let dd_x = rx + inner_pad;
            let dd_y = ctrl_y + ctrl_h as i32 + 4;
            let dd_menu_w = dd_w.max((260.0 * s).round() as u32);
            for slot in 0..visible {
                let idx = start + slot;
                hits.push(QuranHitBox {
                    x: dd_x,
                    y: dd_y + (slot as i32) * item_h,
                    w: dd_menu_w,
                    h: item_h as u32,
                    hit: UiHit::Quran(QuranHit::SurahOption(idx)),
                });
            }
        }

        QuranLayout {
            hits,
            left_drop_rect,
            left_recent_rect,
            sidebar_splitter_rect,
            topbar_rect,
            arabic_rect,
            top_collapsed_bar,
            arabic_v_splitter_rect,
            trans_rect,
            tafsir_rect,
            panes_h_splitter_rect,
            library_rect,
            right_workspace,
        }
    }

    pub(super) fn hit_test_quran_landing(
        &self,
        px: f64,
        py: f64,
        win_w: u32,
        win_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) -> Option<UiHit> {
        let lay = self.layout_quran_landing(win_w, win_h, top_bars_h, status_bar_h, sf);
        let s = sf as f32;

        // 1. Dropdown overlay takes highest priority
        if self.quran.dropdown_open {
            for h in lay.hits.iter().rev() {
                if matches!(h.hit, UiHit::Quran(QuranHit::SurahOption(_))) && pt_in(px, py, h.x, h.y, h.w, h.h) {
                    return Some(h.hit);
                }
            }
        }

        // 1b. Pane & Library scrollbars take priority over card/ayah clicks
        for h in lay.hits.iter().rev() {
            if matches!(h.hit, UiHit::Quran(QuranHit::DragScrollbar(_))) && pt_in(px, py, h.x, h.y, h.w, h.h) {
                return Some(h.hit);
            }
        }

        // 2. Bookmark Library card clicks
        if self.quran.show_library {
            if let Some((lx, ly, lw, lh)) = lay.library_rect {
                let area_x = lx + (14.0 * s).round() as i32;
                let area_y = ly + (46.0 * s).round() as i32;
                let area_w = lw.saturating_sub((28.0 * s).round() as u32);
                let area_h = lh.saturating_sub((56.0 * s).round() as u32);
                if pt_in(px, py, area_x, area_y, area_w, area_h) {
                    let card_h = (104.0 * s).round() as i32;
                    let card_gap = (8.0 * s).round() as i32;
                    let mut by = area_y - self.quran.lib_scroll.max(0.0) as i32;
                    for idx in 0..self.vault.data.quran_bookmarks.len() {
                        if pt_in(px, py, area_x, by, area_w, card_h as u32) {
                            if px >= (area_x + area_w as i32 - (84.0 * s).round() as i32) as f64 {
                                return Some(UiHit::Quran(QuranHit::RemoveBookmark(idx)));
                            }
                            return Some(UiHit::Quran(QuranHit::OpenBookmark(idx)));
                        }
                        by += card_h + card_gap;
                    }
                }
            }
        }

        // 3. Explicit interactive controls (splitters, buttons, toggles, dropdown) BEFORE scroll panes
        for h in lay.hits.iter().rev() {
            if matches!(
                h.hit,
                UiHit::Quran(
                    QuranHit::ArabicScroll
                        | QuranHit::TransScroll
                        | QuranHit::TafsirScroll
                        | QuranHit::LibraryScroll
                )
            ) {
                continue;
            }
            if pt_in(px, py, h.x, h.y, h.w, h.h) {
                return Some(h.hit);
            }
        }

        // 4. Per-ayah clicks inside Arabic, Translation, and Tafsir panes
        if !self.quran.show_library {
            if let Some(surah) = self.active_surah() {
                let hdr_h = (32.0 * s).round() as i32;
                let foot_h = (24.0 * s).round() as i32;

                if let Some((ax, ay, aw, ah)) = lay.arabic_rect {
                    let body_y = ay + hdr_h + (4.0 * s).round() as i32;
                    let body_h = ah.saturating_sub((hdr_h + foot_h + (8.0 * s).round() as i32) as u32);
                    if pt_in(px, py, ax, body_y, aw, body_h) {
                        let ar_sz = self.quran_arabic_px(s);
                        let (bismillah_h, line_h) = arabic_metrics(ar_sz, surah.num);
                        let items: Vec<(usize, String)> = surah
                            .ayahs
                            .iter()
                            .enumerate()
                            .map(|(i, a)| (i, format!("{} ﴿{}﴾", a.ar, to_arabic_digits(a.num as usize))))
                            .collect();
                        let (probe_segs, probe_end_y) = build_centered_arabic_segments(&items, ax, aw, 0, line_h, ar_sz, (16.0 * s).round() as i32);
                        let content_h = bismillah_h + probe_end_y;
                        let v_off = if (content_h as u32) < body_h {
                            ((body_h as i32 - content_h) / 2).max(0)
                        } else {
                            0
                        };
                        let max_scroll = (content_h as f32 - body_h.max(1) as f32).max(0.0);
                        let shift_y = body_y + v_off + bismillah_h - self.quran.ar_scroll.clamp(0.0, max_scroll) as i32;
                        for mut seg in probe_segs {
                            seg.y += shift_y;
                            if pt_in(px, py, seg.x - 4, seg.y, seg.w + 8, seg.h) {
                                return Some(UiHit::Quran(QuranHit::SelectAyah(seg.ayah_idx)));
                            }
                        }
                    }
                }

                if let Some((tx, ty, tw, th)) = lay.trans_rect {
                    let body_y = ty + hdr_h + (8.0 * s).round() as i32;
                    let body_h = th.saturating_sub((hdr_h + foot_h + (12.0 * s).round() as i32) as u32);
                    if pt_in(px, py, tx, body_y, tw, body_h) {
                        let (cards, total_h) = self.build_translation_cards(surah, tw, body_y, s);
                        let max_s = (total_h.max(0) as f32 - body_h.max(1) as f32).max(0.0);
                        let scroll_off = self.quran.tr_scroll.clamp(0.0, max_s) as i32;
                        for c in cards.iter() {
                            let cy = c.y - scroll_off;
                            if pt_in(px, py, tx + (10.0 * s).round() as i32, cy, tw.saturating_sub((24.0 * s).round() as u32), c.h) {
                                return Some(UiHit::Quran(QuranHit::SelectAyah(c.ayah_idx)));
                            }
                        }
                    }
                }

                if let Some((jx, jy, jw, jh)) = lay.tafsir_rect {
                    let body_y = jy + hdr_h + (8.0 * s).round() as i32;
                    let body_h = jh.saturating_sub((hdr_h + foot_h + (12.0 * s).round() as i32) as u32);
                    if pt_in(px, py, jx, body_y, jw, body_h) {
                        let (cards, total_h) = self.build_tafsir_cards(surah, jw, body_y, s);
                        let max_s = (total_h.max(0) as f32 - body_h.max(1) as f32).max(0.0);
                        let scroll_off = self.quran.tj_scroll.clamp(0.0, max_s) as i32;
                        for c in cards.iter() {
                            let cy = c.y - scroll_off;
                            if pt_in(px, py, jx + (10.0 * s).round() as i32, cy, jw.saturating_sub((24.0 * s).round() as u32), c.h) {
                                return Some(UiHit::Quran(QuranHit::SelectAyah(c.ayah_idx)));
                            }
                        }
                    }
                }
            }
        }

        // 5. Fallback to scroll pane hits
        for h in lay.hits.iter().rev() {
            if pt_in(px, py, h.x, h.y, h.w, h.h) {
                return Some(h.hit);
            }
        }
        None
    }

    pub(super) fn handle_quran_click(&mut self, hit: QuranHit) {
        self.ensure_quran_loaded();
        match hit {
            QuranHit::SurahDropdown => {
                self.quran.dropdown_open = !self.quran.dropdown_open;
                if self.quran.dropdown_open {
                    if let Some(pos) = self.quran.surahs.iter().position(|s| s.num == self.quran.active_surah) {
                        let max_start = self.quran.surahs.len().saturating_sub(12);
                        self.quran.dropdown_scroll = pos.saturating_sub(4).min(max_start);
                    }
                }
            }
            QuranHit::SurahOption(idx) => {
                if let Some(s) = self.quran.surahs.get(idx) {
                    self.quran.active_surah = s.num;
                    self.quran.selected_ayah = 0;
                    self.quran.ar_scroll = 0.0;
                    self.quran.tr_scroll = 0.0;
                    self.quran.tj_scroll = 0.0;
                    self.quran.show_library = false;
                }
                self.quran.dropdown_open = false;
            }
            QuranHit::Lang(lang) => {
                self.quran.lang = lang;
                self.quran.tr_scroll = 0.0;
                self.quran.tj_scroll = 0.0;
            }
            QuranHit::Random => {
                if !self.quran.surahs.is_empty() {
                    let nanos = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.subsec_nanos() as usize)
                        .unwrap_or(7);
                    let mut idx = nanos % self.quran.surahs.len();
                    if self.quran.surahs[idx].num == self.quran.active_surah {
                        idx = (idx + 1) % self.quran.surahs.len();
                    }
                    self.quran.active_surah = self.quran.surahs[idx].num;
                    self.quran.selected_ayah = 0;
                    self.quran.ar_scroll = 0.0;
                    self.quran.tr_scroll = 0.0;
                    self.quran.tj_scroll = 0.0;
                    self.quran.show_library = false;
                }
            }
            QuranHit::ToggleLibrary => {
                self.quran.show_library = !self.quran.show_library;
                self.quran.dropdown_open = false;
            }
            QuranHit::BackToReader => {
                self.quran.show_library = false;
            }
            QuranHit::ArabicSize(delta) => {
                self.quran.arabic_size = (self.quran.arabic_size + delta as f32 * 2.0).clamp(14.0, 34.0);
            }
            QuranHit::PrevAyah => {
                if self.quran.selected_ayah > 0 {
                    self.quran.selected_ayah -= 1;
                    self.quran.pending_sync_scroll = true;
                }
            }
            QuranHit::NextAyah => {
                let max_idx = self.active_surah().map(|s| s.ayahs.len().saturating_sub(1)).unwrap_or(0);
                if self.quran.selected_ayah < max_idx {
                    self.quran.selected_ayah += 1;
                    self.quran.pending_sync_scroll = true;
                }
            }
            QuranHit::SelectAyah(idx) => {
                self.quran.selected_ayah = idx;
                self.quran.pending_sync_scroll = true;
                self.quran.dropdown_open = false;
            }
            QuranHit::ReturnToday => {
                self.quran.active_surah = self.daily_pick_num();
                self.quran.selected_ayah = 0;
                self.quran.ar_scroll = 0.0;
                self.quran.tr_scroll = 0.0;
                self.quran.tj_scroll = 0.0;
                self.quran.show_library = false;
            }
            QuranHit::BackToToday => {
                if self.vault.unlocked {
                    self.showing_quran_tab = false;
                    self.showing_today_tab = true;
                    self.showing_landing_tab = false;
                    self.drop_quran_if_unused();
                    self.update_title_bar();
                }
            }
            QuranHit::ToggleArabic => {
                self.quran.show_arabic = !self.quran.show_arabic;
                if !self.quran.show_arabic && !self.quran.show_trans && !self.quran.show_tafsir {
                    self.quran.show_trans = true;
                }
            }
            QuranHit::ToggleTrans => {
                self.quran.show_trans = !self.quran.show_trans;
                if !self.quran.show_arabic && !self.quran.show_trans && !self.quran.show_tafsir {
                    self.quran.show_arabic = true;
                }
            }
            QuranHit::ToggleTafsir => {
                self.quran.show_tafsir = !self.quran.show_tafsir;
                if !self.quran.show_arabic && !self.quran.show_trans && !self.quran.show_tafsir {
                    self.quran.show_arabic = true;
                }
            }
            QuranHit::RefreshRecent => {
                self.recent_files.retain(|p| p.exists());
            }
            QuranHit::DragSplitter(sp) => {
                self.quran.drag_splitter = Some(sp);
            }
            QuranHit::DragScrollbar(target) => {
                self.quran.drag_splitter = Some(QuranSplitter::Scrollbar(target));
                self.quran.dropdown_open = false;
                match target {
                    QuranScrollTarget::Arabic => self.quran.active_pane = QuranPaneKind::Arabic,
                    QuranScrollTarget::Translation => self.quran.active_pane = QuranPaneKind::Translation,
                    QuranScrollTarget::Tafsir => self.quran.active_pane = QuranPaneKind::Tafsir,
                    QuranScrollTarget::Library => {}
                }
            }
            QuranHit::ToggleBookmarkSelected => {
                let key = (self.quran.active_surah, (self.quran.selected_ayah + 1) as u16);
                if let Some(pos) = self.vault.data.quran_bookmarks.iter().position(|k| *k == key) {
                    self.vault.data.quran_bookmarks.remove(pos);
                } else {
                    self.vault.data.quran_bookmarks.push(key);
                }
                self.save_vault();
            }
            QuranHit::OpenBookmark(idx) => {
                if let Some(&(s_num, a_num)) = self.vault.data.quran_bookmarks.get(idx) {
                    self.quran.active_surah = s_num;
                    self.quran.selected_ayah = a_num.saturating_sub(1) as usize;
                    self.quran.show_library = false;
                    self.quran.pending_sync_scroll = true;
                }
            }
            QuranHit::RemoveBookmark(idx) => {
                if idx < self.vault.data.quran_bookmarks.len() {
                    self.vault.data.quran_bookmarks.remove(idx);
                    self.save_vault();
                }
            }
            QuranHit::ArabicScroll => {
                self.quran.active_pane = QuranPaneKind::Arabic;
                self.quran.dropdown_open = false;
            }
            QuranHit::TransScroll => {
                self.quran.active_pane = QuranPaneKind::Translation;
                self.quran.dropdown_open = false;
            }
            QuranHit::TafsirScroll => {
                self.quran.active_pane = QuranPaneKind::Tafsir;
                self.quran.dropdown_open = false;
            }
            QuranHit::LibraryScroll => {
                self.quran.dropdown_open = false;
            }
            QuranHit::SwapPaneSlot(kind, target_slot) => {
                if target_slot < 3 {
                    if let Some(cur_slot) = self.quran.pane_slots.iter().position(|&k| k == kind) {
                        if cur_slot != target_slot {
                            self.quran.pane_slots.swap(cur_slot, target_slot);
                            self.save_session_to_ini();
                        }
                    }
                }
            }
            QuranHit::ImportDataset => {
                self.quran.dropdown_open = false;
                let picked = rfd::FileDialog::new()
                    .set_title("Import Ampara Quran Pack (ampara_juz30.bin.z or .txt)")
                    .add_filter("MicroPDF Quran Pack", &["z", "txt"])
                    .pick_file();
                if let Some(path) = picked {
                    if let Err(err) = self.import_quran_dataset_from_path(&path) {
                        self.status_notice = Some(err);
                    }
                }
            }
        }
        self.request_redraw();
    }

    pub(super) fn update_quran_active_pane_hover(
        &mut self,
        px: f64,
        py: f64,
        win_w: u32,
        win_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) {
        if self.quran.show_library {
            return;
        }
        let lay = self.layout_quran_landing(win_w, win_h, top_bars_h, status_bar_h, sf);
        if let Some((ax, ay, aw, ah)) = lay.arabic_rect {
            if pt_in(px, py, ax, ay, aw, ah) {
                self.quran.active_pane = QuranPaneKind::Arabic;
                return;
            }
        }
        if let Some((tx, ty, tw, th)) = lay.trans_rect {
            if pt_in(px, py, tx, ty, tw, th) {
                self.quran.active_pane = QuranPaneKind::Translation;
                return;
            }
        }
        if let Some((jx, jy, jw, jh)) = lay.tafsir_rect {
            if pt_in(px, py, jx, jy, jw, jh) {
                self.quran.active_pane = QuranPaneKind::Tafsir;
            }
        }
    }

    pub(super) fn handle_quran_wheel(
        &mut self,
        px: f64,
        py: f64,
        delta_y: f32,
        win_w: u32,
        win_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) -> bool {
        let lay = self.layout_quran_landing(win_w, win_h, top_bars_h, status_bar_h, sf);
        let s = sf as f32;
        if self.quran.dropdown_open {
            for h in &lay.hits {
                if matches!(h.hit, UiHit::Quran(QuranHit::SurahOption(_))) && pt_in(px, py, h.x, h.y, h.w, h.h) {
                    let max_start = self.quran.surahs.len().saturating_sub(12);
                    if delta_y < 0.0 {
                        self.quran.dropdown_scroll = (self.quran.dropdown_scroll + 2).min(max_start);
                    } else if delta_y > 0.0 {
                        self.quran.dropdown_scroll = self.quran.dropdown_scroll.saturating_sub(2);
                    }
                    self.request_redraw();
                    return true;
                }
            }
        }
        // `delta_y` from `input.rs` is already in pixels (`LineDelta * 36.0` or `PixelDelta`).
        let step = -delta_y;
        let surah_opt = self.active_surah().cloned();
        if let Some((ax, ay, aw, ah)) = lay.arabic_rect {
            if pt_in(px, py, ax, ay, aw, ah) {
                self.quran.active_pane = QuranPaneKind::Arabic;
                let max_s = surah_opt
                    .as_ref()
                    .map(|su| self.quran_pane_body_and_max_scroll(QuranPaneKind::Arabic, (ax, ay, aw, ah), su, s).2)
                    .unwrap_or(0.0);
                self.quran.ar_scroll = (self.quran.ar_scroll + step).clamp(0.0, max_s);
                self.request_redraw();
                return true;
            }
        }
        if let Some((tx, ty, tw, th)) = lay.trans_rect {
            if pt_in(px, py, tx, ty, tw, th) {
                self.quran.active_pane = QuranPaneKind::Translation;
                let max_s = surah_opt
                    .as_ref()
                    .map(|su| self.quran_pane_body_and_max_scroll(QuranPaneKind::Translation, (tx, ty, tw, th), su, s).2)
                    .unwrap_or(0.0);
                self.quran.tr_scroll = (self.quran.tr_scroll + step).clamp(0.0, max_s);
                self.request_redraw();
                return true;
            }
        }
        if let Some((jx, jy, jw, jh)) = lay.tafsir_rect {
            if pt_in(px, py, jx, jy, jw, jh) {
                self.quran.active_pane = QuranPaneKind::Tafsir;
                let max_s = surah_opt
                    .as_ref()
                    .map(|su| self.quran_pane_body_and_max_scroll(QuranPaneKind::Tafsir, (jx, jy, jw, jh), su, s).2)
                    .unwrap_or(0.0);
                self.quran.tj_scroll = (self.quran.tj_scroll + step).clamp(0.0, max_s);
                self.request_redraw();
                return true;
            }
        }
        if let Some((lx, ly, lw, lh)) = lay.library_rect {
            if pt_in(px, py, lx, ly, lw, lh) {
                let area_h = lh.saturating_sub((56.0 * s).round() as u32) as f32;
                let card_h = (104.0 * s).round() as i32;
                let card_gap = (8.0 * s).round() as i32;
                let total_h = (self.vault.data.quran_bookmarks.len() as f32) * ((card_h + card_gap) as f32);
                let max_s = (total_h - area_h).max(0.0);
                self.quran.lib_scroll = (self.quran.lib_scroll + step).clamp(0.0, max_s);
                self.request_redraw();
                return true;
            }
        }
        false
    }

    pub(super) fn handle_quran_key(
        &mut self,
        event: &winit::event::KeyEvent,
        win_w: u32,
        win_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) -> bool {
        if event.state != winit::event::ElementState::Pressed {
            return false;
        }
        self.handle_quran_logical_key(&event.logical_key, win_w, win_h, top_bars_h, status_bar_h, sf)
    }

    pub(super) fn handle_quran_logical_key(
        &mut self,
        logical_key: &winit::keyboard::Key,
        win_w: u32,
        win_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) -> bool {
        use winit::keyboard::{Key, NamedKey};
        if self.cmd_or_ctrl_pressed || self.ctrl_pressed || self.alt_pressed {
            return false;
        }
        let s = sf as f32;
        if self.quran.dropdown_open {
            match logical_key {
                Key::Named(NamedKey::Escape) => {
                    self.quran.dropdown_open = false;
                    self.request_redraw();
                    return true;
                }
                Key::Named(NamedKey::ArrowDown) => {
                    let max_start = self.quran.surahs.len().saturating_sub(12);
                    self.quran.dropdown_scroll = (self.quran.dropdown_scroll + 1).min(max_start);
                    self.request_redraw();
                    return true;
                }
                Key::Named(NamedKey::ArrowUp) => {
                    self.quran.dropdown_scroll = self.quran.dropdown_scroll.saturating_sub(1);
                    self.request_redraw();
                    return true;
                }
                _ => {}
            }
        }

        if let Key::Named(NamedKey::Escape) = logical_key {
            if self.quran.show_library {
                self.quran.show_library = false;
                self.request_redraw();
                return true;
            }
            return false;
        }

        let lay = self.layout_quran_landing(win_w, win_h, top_bars_h, status_bar_h, sf);
        if self.quran.show_library {
            if let Some((_, _, _, lh)) = lay.library_rect {
                let area_h = lh.saturating_sub((56.0 * s).round() as u32) as f32;
                let card_h = (104.0 * s).round() as i32;
                let card_gap = (8.0 * s).round() as i32;
                let total_h = (self.vault.data.quran_bookmarks.len() as f32) * ((card_h + card_gap) as f32);
                let max_s = (total_h - area_h).max(0.0);
                let line_step = 48.0 * s;
                let page_step = (area_h - 48.0 * s).max(line_step);
                let delta = match logical_key {
                    Key::Named(NamedKey::ArrowDown) => Some(line_step),
                    Key::Named(NamedKey::ArrowUp) => Some(-line_step),
                    Key::Named(NamedKey::PageDown | NamedKey::Space) => Some(page_step),
                    Key::Named(NamedKey::PageUp) => Some(-page_step),
                    Key::Named(NamedKey::Home) => {
                        self.quran.lib_scroll = 0.0;
                        self.request_redraw();
                        return true;
                    }
                    Key::Named(NamedKey::End) => {
                        self.quran.lib_scroll = max_s;
                        self.request_redraw();
                        return true;
                    }
                    _ => None,
                };
                if let Some(d) = delta {
                    self.quran.lib_scroll = (self.quran.lib_scroll + d).clamp(0.0, max_s);
                    self.request_redraw();
                    return true;
                }
            }
            return false;
        }

        // Previous / Next Ayah with Left / Right arrow keys
        match logical_key {
            Key::Named(NamedKey::ArrowLeft) => {
                if self.quran.selected_ayah > 0 {
                    self.quran.selected_ayah -= 1;
                    self.quran.pending_sync_scroll = true;
                    self.request_redraw();
                }
                return true;
            }
            Key::Named(NamedKey::ArrowRight) => {
                let max_idx = self.active_surah().map(|su| su.ayahs.len().saturating_sub(1)).unwrap_or(0);
                if self.quran.selected_ayah < max_idx {
                    self.quran.selected_ayah += 1;
                    self.quran.pending_sync_scroll = true;
                    self.request_redraw();
                }
                return true;
            }
            _ => {}
        }

        let Some(surah) = self.active_surah().cloned() else {
            return false;
        };
        let target_pane = [
            self.quran.active_pane,
            self.quran.pane_slots[0],
            self.quran.pane_slots[1],
            self.quran.pane_slots[2],
        ]
        .into_iter()
        .find(|&p| match p {
            QuranPaneKind::Arabic => lay.arabic_rect.is_some(),
            QuranPaneKind::Translation => lay.trans_rect.is_some(),
            QuranPaneKind::Tafsir => lay.tafsir_rect.is_some(),
        });
        let Some(pane) = target_pane else {
            return false;
        };
        let rect = match pane {
            QuranPaneKind::Arabic => lay.arabic_rect.unwrap(),
            QuranPaneKind::Translation => lay.trans_rect.unwrap(),
            QuranPaneKind::Tafsir => lay.tafsir_rect.unwrap(),
        };
        let (_, body_h, max_s) = self.quran_pane_body_and_max_scroll(pane, rect, &surah, s);
        let line_step = if pane == QuranPaneKind::Arabic {
            self.quran_arabic_px(s) * 1.85
        } else {
            (self.quran_body_px(s) * 1.52).max(16.0) * 1.5
        };
        // Keep ~1.5 lines overlapping so boundary sentences remain visible across PageDown/PageUp
        let page_step = (body_h as f32 - line_step * 1.5).max(line_step);
        let scroll_ref = match pane {
            QuranPaneKind::Arabic => &mut self.quran.ar_scroll,
            QuranPaneKind::Translation => &mut self.quran.tr_scroll,
            QuranPaneKind::Tafsir => &mut self.quran.tj_scroll,
        };
        match logical_key {
            Key::Named(NamedKey::ArrowDown) => {
                *scroll_ref = (*scroll_ref + line_step).clamp(0.0, max_s);
                self.request_redraw();
                true
            }
            Key::Named(NamedKey::ArrowUp) => {
                *scroll_ref = (*scroll_ref - line_step).clamp(0.0, max_s);
                self.request_redraw();
                true
            }
            Key::Named(NamedKey::PageDown | NamedKey::Space) => {
                *scroll_ref = (*scroll_ref + page_step).clamp(0.0, max_s);
                self.request_redraw();
                true
            }
            Key::Named(NamedKey::PageUp) => {
                *scroll_ref = (*scroll_ref - page_step).clamp(0.0, max_s);
                self.request_redraw();
                true
            }
            Key::Named(NamedKey::Home) => {
                *scroll_ref = 0.0;
                self.request_redraw();
                true
            }
            Key::Named(NamedKey::End) => {
                *scroll_ref = max_s;
                self.request_redraw();
                true
            }
            _ => false,
        }
    }

    pub(super) fn draw_quran_landing(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) {
        let s = sf as f32;
        let pal = DashboardPalette::from_reading_filter_and_theme(self.reading_filter, self.ui_theme_mode);
        let lay = self.layout_quran_landing(buf_w, buf_h, top_bars_h, status_bar_h, sf);

        let rail_w = self.format_rail_width_px(sf);
        let avail_h = buf_h.saturating_sub(top_bars_h + status_bar_h);
        fill_rect(buffer, buf_w, buf_h, rail_w as i32, top_bars_h as i32, buf_w.saturating_sub(rail_w), avail_h, pal.bg);

        let title_sz = (14.5 * s).clamp(12.0, 22.0);
        let body_sz = (12.5 * s).clamp(11.5, 18.0);
        let small_sz = (12.0 * s).clamp(11.0, 16.5);
        let tiny_sz = (11.5 * s).clamp(10.5, 15.0);
        let ar_sz = self.quran_arabic_px(s);
        let q_body_sz = self.quran_body_px(s);
        let q_body_lh = (q_body_sz * 1.52).round().max(16.0) as i32;

        let daily_num = self.daily_pick_num();
        let active_surah = self.active_surah();

        self.draw_quran_left_sidebar(
            buffer, buf_w, buf_h, &lay, &pal, s, title_sz, body_sz, small_sz, tiny_sz,
        );
        self.draw_quran_control_bar(
            buffer, buf_w, buf_h, &lay, &pal, s, small_sz, tiny_sz, daily_num, active_surah,
        );
        self.draw_quran_workspace_body(
            buffer, buf_w, buf_h, &lay, &pal, s, body_sz, small_sz, tiny_sz, ar_sz,
            q_body_sz, q_body_lh, active_surah,
        );
        self.draw_quran_surah_dropdown(buffer, buf_w, buf_h, &lay, &pal, s, small_sz);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_quran_left_sidebar(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        lay: &QuranLayout,
        pal: &DashboardPalette,
        s: f32,
        title_sz: f32,
        body_sz: f32,
        small_sz: f32,
        tiny_sz: f32,
    ) {
        // =====================================================================
        // 1. LEFT SIDEBAR (2 separate cards: Drop Zone + Recent Files)
        // =====================================================================
        if lay.left_drop_rect.2 == 0 {
            return;
        }
        let (dx, dy, dw, dh) = lay.left_drop_rect;
        fill_rounded_rect(buffer, buf_w, buf_h, dx, dy, dw, dh, 8.0, pal.card);
        stroke_rounded_rect(buffer, buf_w, buf_h, dx, dy, dw, dh, 8.0, pal.border);

        let open_hit = lay.hits.iter().find(|h| h.hit == UiHit::Overlay(OverlayHit::WelcomeOpen));
        let fav_hit = lay.hits.iter().find(|h| h.hit == UiHit::Overlay(OverlayHit::WelcomeFavorites));
        let top_zone_h = open_hit.map(|h| h.y - dy).unwrap_or(dh as i32 / 2);

        // Centered document icon badge + title + subtitle
        let icon_box = (52.0 * s).round() as u32;
        let ib_x = dx + ((dw.saturating_sub(icon_box)) / 2) as i32;
        let ib_y = dy + ((top_zone_h - (104.0 * s).round() as i32).max(12) / 2);
        fill_rounded_rect(buffer, buf_w, buf_h, ib_x, ib_y, icon_box, icon_box, 12.0, pal.accent_soft);
        stroke_rounded_rect(buffer, buf_w, buf_h, ib_x, ib_y, icon_box, icon_box, 12.0, pal.accent);
        draw_icon(
            buffer,
            buf_w,
            buf_h,
            UiIcon::Document,
            ib_x + ((icon_box as i32 - (24.0 * s).round() as i32) / 2),
            ib_y + ((icon_box as i32 - (24.0 * s).round() as i32) / 2),
            (24.0 * s).round() as u32,
            pal.accent,
        );

        let drop_t = "Drop a document here";
        let dt_w = measure_text(drop_t, title_sz, true);
        draw_text(buffer, buf_w, buf_h, dx + ((dw as f32 - dt_w) * 0.5).round() as i32, ib_y + icon_box as i32 + (10.0 * s).round() as i32, drop_t, title_sz, pal.fg, true);

        let sub_t = "Fast, offline & lightweight";
        let st_w = measure_text(sub_t, small_sz, false);
        draw_text(buffer, buf_w, buf_h, dx + ((dw as f32 - st_w) * 0.5).round() as i32, ib_y + icon_box as i32 + (30.0 * s).round() as i32, sub_t, small_sz, pal.muted, false);

        if let Some(b) = open_hit {
            fill_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, 6.0, pal.accent);
            let lbl = "Open Document (O)";
            let lw = measure_text(lbl, body_sz, true);
            draw_text(buffer, buf_w, buf_h, b.x + ((b.w as f32 - lw) * 0.5).round() as i32, b.y + (8.0 * s).round() as i32, lbl, body_sz, pal.accent_fg, true);
        }
        if let Some(b) = fav_hit {
            fill_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, 6.0, pal.card_inner);
            stroke_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, 6.0, pal.border);
            let lbl = "Favorites (Ctrl+D)";
            let lw = measure_text(lbl, body_sz, false);
            let ico_sz = (12.0 * s).round() as u32;
            let total_w = ico_sz as f32 + 6.0 * s + lw;
            let sx = b.x + ((b.w as f32 - total_w) * 0.5).round() as i32;
            draw_icon(buffer, buf_w, buf_h, UiIcon::Star, sx, b.y + ((b.h.saturating_sub(ico_sz)) / 2) as i32, ico_sz, pal.bookmark);
            draw_text(buffer, buf_w, buf_h, sx + ico_sz as i32 + (6.0 * s).round() as i32, b.y + (8.0 * s).round() as i32, lbl, body_sz, pal.fg, false);
        }

        // Bottom Left Card: Recent Files
        let (rcx, rcy, rcw, rch) = lay.left_recent_rect;
        fill_rounded_rect(buffer, buf_w, buf_h, rcx, rcy, rcw, rch, 8.0, pal.card);
        stroke_rounded_rect(buffer, buf_w, buf_h, rcx, rcy, rcw, rch, 8.0, pal.border);
        draw_text(buffer, buf_w, buf_h, rcx + (12.0 * s).round() as i32, rcy + (10.0 * s).round() as i32, "RECENT FILES", tiny_sz, pal.muted, true);
        if let Some(ref_b) = lay.hits.iter().find(|h| h.hit == UiHit::Quran(QuranHit::RefreshRecent)) {
            let hovered = self.hovered_widget == Some(ref_b.hit);
            if hovered {
                fill_rounded_rect(buffer, buf_w, buf_h, ref_b.x, ref_b.y, ref_b.w, ref_b.h, 4.0, pal.card_inner);
            }
            let ico_sz = (11.0 * s).round() as u32;
            draw_icon(
                buffer,
                buf_w,
                buf_h,
                UiIcon::Rotate,
                ref_b.x + ((ref_b.w.saturating_sub(ico_sz)) / 2) as i32,
                ref_b.y + ((ref_b.h.saturating_sub(ico_sz)) / 2) as i32,
                ico_sz,
                if hovered { pal.fg } else { pal.muted },
            );
        }
        fill_rect(buffer, buf_w, buf_h, rcx + 1, rcy + (28.0 * s).round() as i32, rcw.saturating_sub(2), 1, pal.border);

        if self.recent_files.is_empty() {
            draw_text(buffer, buf_w, buf_h, rcx + (12.0 * s).round() as i32, rcy + (40.0 * s).round() as i32, "No recent files yet", small_sz, pal.muted, false);
        } else {
            for h in &lay.hits {
                if let UiHit::Overlay(OverlayHit::WelcomeRecent(i)) = h.hit {
                    if let Some(path) = self.recent_files.get(i) {
                        let hovered = self.hovered_widget == Some(h.hit);
                        if hovered {
                            fill_rounded_rect(buffer, buf_w, buf_h, h.x, h.y, h.w, h.h, 5.0, pal.card_inner);
                            stroke_rounded_rect(buffer, buf_w, buf_h, h.x, h.y, h.w, h.h, 5.0, pal.border);
                        }
                        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("Document");
                        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_uppercase();
                        let ico_col = if ext == "PDF" { 0x00EF4444 } else { pal.accent };
                        let ico_sz = (13.0 * s).round() as u32;
                        draw_icon(buffer, buf_w, buf_h, UiIcon::Document, h.x + (6.0 * s).round() as i32, h.y + (9.0 * s).round() as i32, ico_sz, ico_col);
                        let tx = h.x + (24.0 * s).round() as i32;
                        let tr_name = truncate_ellipsis(name, (h.w as f32 - 30.0 * s).max(40.0), small_sz, true);
                        draw_text_clipped(buffer, buf_w, buf_h, tx, h.y + (4.0 * s).round() as i32, h.x + h.w as i32 - 6, &tr_name, small_sz, pal.fg, true);
                        let sub = format_recent_meta(path);
                        let tr_sub = truncate_ellipsis(&sub, (h.w as f32 - 30.0 * s).max(40.0), tiny_sz, false);
                        draw_text_clipped(buffer, buf_w, buf_h, tx, h.y + (18.0 * s).round() as i32, h.x + h.w as i32 - 6, &tr_sub, tiny_sz, pal.muted, false);
                    }
                }
            }
        }

        // Sidebar Vertical Splitter Handle
        let (sx, sy, sw, sh) = lay.sidebar_splitter_rect;
        let sb_active = self.quran.drag_splitter == Some(QuranSplitter::Sidebar)
            || self.hovered_widget == Some(UiHit::Quran(QuranHit::DragSplitter(QuranSplitter::Sidebar)));
        let grip_col = if sb_active { pal.accent } else { pal.border };
        let grip_h = if sb_active { (44.0 * s).round() as u32 } else { (28.0 * s).round() as u32 };
        fill_rounded_rect(buffer, buf_w, buf_h, sx + (sw as i32 / 2) - 1, sy + ((sh.saturating_sub(grip_h)) / 2) as i32, 3, grip_h, 1.5, grip_col);

    }

    #[allow(clippy::too_many_arguments)]
    fn draw_quran_control_bar(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        lay: &QuranLayout,
        pal: &DashboardPalette,
        s: f32,
        small_sz: f32,
        tiny_sz: f32,
        daily_num: u8,
        active_surah: Option<&QuranSurah>,
    ) {
        // =====================================================================
        // 2. RIGHT WORKSPACE — ROW 1: UNIFIED SINGLE-LINE TOP CONTROL BAR
        // =====================================================================
        let (bx, by, bw, bh) = lay.topbar_rect;
        fill_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, 8.0, pal.card);
        stroke_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, 8.0, pal.border);

        let ctrl_text_y_off = (7.0 * s).round() as i32;

        // Compact `← Today` toggle pill (when Vault is unlocked)
        if let Some(b) = lay.hits.iter().find(|h| h.hit == UiHit::Quran(QuranHit::BackToToday)) {
            let hov = self.hovered_widget == Some(b.hit);
            fill_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, 6.0, pal.accent_soft);
            stroke_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, 6.0, if hov { pal.accent } else { pal.border });
            let ic_sz = (11.0 * s).round() as u32;
            draw_icon(buffer, buf_w, buf_h, UiIcon::ChevronLeft, b.x + (7.0 * s).round() as i32, b.y + ((b.h.saturating_sub(ic_sz)) / 2) as i32, ic_sz, pal.accent);
            draw_text_clipped(buffer, buf_w, buf_h, b.x + (21.0 * s).round() as i32, b.y + ctrl_text_y_off, b.x + b.w as i32 - (6.0 * s).round() as i32, "Today", small_sz, pal.accent, true);
        }

        // Surah Dropdown
        if let Some(b) = lay.hits.iter().find(|h| h.hit == UiHit::Quran(QuranHit::SurahDropdown)) {
            fill_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, 6.0, pal.card_inner);
            stroke_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, 6.0, pal.border);
            let label = active_surah
                .map(|su| format!("{}. {} ({})", su.num, su.name_en, su.meaning_en))
                .unwrap_or_else(|| "Select Surah".to_string());
            let tr = truncate_ellipsis(&label, (b.w as f32 - 24.0 * s).max(30.0), small_sz, true);
            draw_text_clipped(buffer, buf_w, buf_h, b.x + (8.0 * s).round() as i32, b.y + ctrl_text_y_off, b.x + b.w as i32 - (18.0 * s).round() as i32, &tr, small_sz, pal.fg, true);
            draw_icon(buffer, buf_w, buf_h, UiIcon::ChevronDown, b.x + b.w as i32 - (16.0 * s).round() as i32, b.y + (9.0 * s).round() as i32, (10.0 * s).round() as u32, pal.muted);
        }

        // Ayah Nav + Bookmark Recessed Group
        if let (Some(prev_b), Some(next_b), Some(bm_b)) = (
            lay.hits.iter().find(|h| h.hit == UiHit::Quran(QuranHit::PrevAyah)),
            lay.hits.iter().find(|h| h.hit == UiHit::Quran(QuranHit::NextAyah)),
            lay.hits.iter().find(|h| h.hit == UiHit::Quran(QuranHit::ToggleBookmarkSelected)),
        ) {
            let grp_x = prev_b.x - (72.0 * s).round() as i32;
            let grp_w = (bm_b.x + bm_b.w as i32 - grp_x) as u32 + 2;
            fill_rounded_rect(buffer, buf_w, buf_h, grp_x, prev_b.y, grp_w, prev_b.h, 6.0, pal.card_inner);
            stroke_rounded_rect(buffer, buf_w, buf_h, grp_x, prev_b.y, grp_w, prev_b.h, 6.0, pal.border);

            let sel_1 = self.quran.selected_ayah + 1;
            let ayah_lbl = format!("Ayah {}:{}", self.quran.active_surah, sel_1);
            draw_text_clipped(buffer, buf_w, buf_h, grp_x + (7.0 * s).round() as i32, prev_b.y + ctrl_text_y_off, prev_b.x - 2, &ayah_lbl, small_sz, pal.accent, true);

            let ico_sz = (10.0 * s).round() as u32;
            draw_icon(buffer, buf_w, buf_h, UiIcon::ChevronLeft, prev_b.x + ((prev_b.w.saturating_sub(ico_sz)) / 2) as i32, prev_b.y + ((prev_b.h.saturating_sub(ico_sz)) / 2) as i32, ico_sz, pal.fg);
            draw_icon(buffer, buf_w, buf_h, UiIcon::ChevronRight, next_b.x + ((next_b.w.saturating_sub(ico_sz)) / 2) as i32, next_b.y + ((next_b.h.saturating_sub(ico_sz)) / 2) as i32, ico_sz, pal.fg);
            fill_rect(buffer, buf_w, buf_h, next_b.x + next_b.w as i32 + 2, prev_b.y + 5, 1, prev_b.h.saturating_sub(10), pal.border);

            let is_bm = self.is_ayah_bookmarked(self.quran.active_surah, sel_1 as u16);
            if is_bm {
                fill_rounded_rect(buffer, buf_w, buf_h, bm_b.x, bm_b.y + 2, bm_b.w - 2, bm_b.h.saturating_sub(4), 4.0, pal.bookmark_soft);
            }
            let st_ico = (11.0 * s).round() as u32;
            draw_icon(buffer, buf_w, buf_h, UiIcon::Star, bm_b.x + (5.0 * s).round() as i32, bm_b.y + ((bm_b.h.saturating_sub(st_ico)) / 2) as i32, st_ico, pal.bookmark);
            let bm_txt = if is_bm { "Saved" } else { "Bookmark" };
            draw_text(buffer, buf_w, buf_h, bm_b.x + (19.0 * s).round() as i32, bm_b.y + ctrl_text_y_off, bm_txt, small_sz, pal.bookmark, is_bm);
        }

        // Today's Pick Pill (with star icon)
        if let Some(b) = lay.hits.iter().find(|h| h.hit == UiHit::Quran(QuranHit::ReturnToday)) {
            let is_today = self.quran.active_surah == daily_num;
            let bg = if is_today { pal.bookmark_soft } else { pal.card_inner };
            let fg = if is_today { pal.bookmark } else { pal.accent };
            fill_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, (b.h as f32) * 0.5, bg);
            stroke_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, (b.h as f32) * 0.5, if is_today { pal.bookmark } else { pal.border });
            let ico_sz = (10.0 * s).round() as u32;
            let lbl = if is_today { "Today's Pick" } else { "Daily Pick" };
            let lw = measure_text(lbl, tiny_sz, true);
            let total_w = ico_sz as f32 + 4.0 * s + lw;
            let sx_p = b.x + ((b.w as f32 - total_w) * 0.5).round() as i32;
            draw_icon(buffer, buf_w, buf_h, UiIcon::Star, sx_p, b.y + ((b.h.saturating_sub(ico_sz)) / 2) as i32, ico_sz, fg);
            draw_text(buffer, buf_w, buf_h, sx_p + ico_sz as i32 + (4.0 * s).round() as i32, b.y + (8.0 * s).round() as i32, lbl, tiny_sz, fg, true);
        }

        // Connected Language Segmented Control [ EN | বাংলা | Both ]
        if let (Some(en_b), Some(both_b)) = (
            lay.hits.iter().find(|h| h.hit == UiHit::Quran(QuranHit::Lang(QuranLang::En))),
            lay.hits.iter().find(|h| h.hit == UiHit::Quran(QuranHit::Lang(QuranLang::Both))),
        ) {
            let seg_w = (both_b.x + both_b.w as i32 - en_b.x) as u32;
            fill_rounded_rect(buffer, buf_w, buf_h, en_b.x, en_b.y, seg_w, en_b.h, 6.0, pal.card_inner);
            stroke_rounded_rect(buffer, buf_w, buf_h, en_b.x, en_b.y, seg_w, en_b.h, 6.0, pal.border);
        }
        for (lang, lbl) in [(QuranLang::En, "EN"), (QuranLang::Bn, "বাংলা"), (QuranLang::Both, "Both")] {
            if let Some(b) = lay.hits.iter().find(|h| h.hit == UiHit::Quran(QuranHit::Lang(lang))) {
                let active = self.quran.lang == lang;
                if active {
                    fill_rounded_rect(buffer, buf_w, buf_h, b.x + 2, b.y + 2, b.w.saturating_sub(4), b.h.saturating_sub(4), 4.0, pal.accent);
                } else if lang != QuranLang::En {
                    fill_rect(buffer, buf_w, buf_h, b.x, b.y + 6, 1, b.h.saturating_sub(12), pal.border);
                }
                let col = if active { pal.accent_fg } else { pal.muted };
                if lang == QuranLang::Bn {
                    let lw = measure_shaped_text(lbl, small_sz);
                    draw_shaped_text_clipped(buffer, buf_w, buf_h, b.x + ((b.w as f32 - lw) * 0.5).round() as i32, b.y + (6.0 * s).round() as i32, b.x + b.w as i32 - 2, b.y, b.y + b.h as i32, lbl, small_sz, col, false);
                } else {
                    let lw = measure_text(lbl, small_sz, active);
                    draw_text(buffer, buf_w, buf_h, b.x + ((b.w as f32 - lw) * 0.5).round() as i32, b.y + ctrl_text_y_off, lbl, small_sz, col, active);
                }
            }
        }

        // Random Button (with icon)
        if let Some(b) = lay.hits.iter().find(|h| h.hit == UiHit::Quran(QuranHit::Random)) {
            fill_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, 6.0, pal.card_inner);
            stroke_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, 6.0, pal.border);
            let ico_sz = (11.0 * s).round() as u32;
            let lw = measure_text("Random", small_sz, false);
            let total_w = ico_sz as f32 + 4.0 * s + lw;
            let sx_r = b.x + ((b.w as f32 - total_w) * 0.5).round() as i32;
            draw_icon(buffer, buf_w, buf_h, UiIcon::Rotate, sx_r, b.y + ((b.h.saturating_sub(ico_sz)) / 2) as i32, ico_sz, pal.muted);
            draw_text(buffer, buf_w, buf_h, sx_r + ico_sz as i32 + (4.0 * s).round() as i32, b.y + ctrl_text_y_off, "Random", small_sz, pal.fg, false);
        }

        // Bookmarks [N] Button
        if let Some(b) = lay.hits.iter().find(|h| h.hit == UiHit::Quran(QuranHit::ToggleLibrary)) {
            let active = self.quran.show_library;
            fill_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, 6.0, if active { pal.bookmark_soft } else { pal.card_inner });
            stroke_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, 6.0, if active { pal.bookmark } else { pal.border });
            let ico_sz = (11.0 * s).round() as u32;
            draw_icon(buffer, buf_w, buf_h, UiIcon::Star, b.x + (7.0 * s).round() as i32, b.y + ((b.h.saturating_sub(ico_sz)) / 2) as i32, ico_sz, pal.bookmark);
            draw_text(buffer, buf_w, buf_h, b.x + (21.0 * s).round() as i32, b.y + ctrl_text_y_off, "Bookmarks", small_sz, pal.bookmark, active);
            let cnt = format!("{}", self.vault.data.quran_bookmarks.len());
            let cw_pill = (measure_text(&cnt, tiny_sz, true) + 9.0 * s).max(16.0 * s).round() as u32;
            let px_c = b.x + b.w as i32 - cw_pill as i32 - (5.0 * s).round() as i32;
            let py_c = b.y + (6.0 * s).round() as i32;
            let ph_c = b.h.saturating_sub((12.0 * s).round() as u32);
            fill_rounded_rect(buffer, buf_w, buf_h, px_c, py_c, cw_pill, ph_c, (ph_c as f32) * 0.5, pal.bookmark_soft);
            let cnt_w = measure_text(&cnt, tiny_sz, true);
            draw_text(buffer, buf_w, buf_h, px_c + ((cw_pill as f32 - cnt_w) * 0.5).round() as i32, py_c + (2.0 * s).round() as i32, &cnt, tiny_sz, pal.bookmark, true);
        }

        // Pack (Import External Dataset) Button
        if let Some(b) = lay.hits.iter().find(|h| h.hit == UiHit::Quran(QuranHit::ImportDataset)) {
            let ext = self.quran.dataset_is_external;
            let hov = self.hovered_widget == Some(UiHit::Quran(QuranHit::ImportDataset));
            fill_rounded_rect(
                buffer,
                buf_w,
                buf_h,
                b.x,
                b.y,
                b.w,
                b.h,
                6.0,
                if ext || hov { pal.accent_soft } else { pal.card_inner },
            );
            stroke_rounded_rect(
                buffer,
                buf_w,
                buf_h,
                b.x,
                b.y,
                b.w,
                b.h,
                6.0,
                if ext || hov { pal.accent } else { pal.border },
            );
            let lbl = if ext { "Pack*" } else { "Pack" };
            let lw = measure_text(lbl, small_sz, ext);
            draw_text(
                buffer,
                buf_w,
                buf_h,
                b.x + ((b.w as f32 - lw) * 0.5).round() as i32,
                b.y + ctrl_text_y_off,
                lbl,
                small_sz,
                if ext { pal.accent } else { pal.fg },
                ext,
            );
        }

        // Connected A- | A+ Stepper
        if let (Some(minus_b), Some(plus_b)) = (
            lay.hits.iter().find(|h| h.hit == UiHit::Quran(QuranHit::ArabicSize(-1))),
            lay.hits.iter().find(|h| h.hit == UiHit::Quran(QuranHit::ArabicSize(1))),
        ) {
            let st_w = (plus_b.x + plus_b.w as i32 - minus_b.x) as u32;
            fill_rounded_rect(buffer, buf_w, buf_h, minus_b.x, minus_b.y, st_w, minus_b.h, 6.0, pal.card_inner);
            stroke_rounded_rect(buffer, buf_w, buf_h, minus_b.x, minus_b.y, st_w, minus_b.h, 6.0, pal.border);
            fill_rect(buffer, buf_w, buf_h, plus_b.x, minus_b.y + 6, 1, minus_b.h.saturating_sub(12), pal.border);
            for (b, lbl) in [(minus_b, "A-"), (plus_b, "A+")] {
                let lw = measure_text(lbl, small_sz, true);
                draw_text(buffer, buf_w, buf_h, b.x + ((b.w as f32 - lw) * 0.5).round() as i32, b.y + ctrl_text_y_off, lbl, small_sz, pal.fg, true);
            }
        }

    }

    #[allow(clippy::too_many_arguments)]
    fn draw_quran_workspace_body(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        lay: &QuranLayout,
        pal: &DashboardPalette,
        s: f32,
        body_sz: f32,
        small_sz: f32,
        tiny_sz: f32,
        ar_sz: f32,
        q_body_sz: f32,
        q_body_lh: i32,
        active_surah: Option<&QuranSurah>,
    ) {
        let ctx = QuranWorkspaceCtx {
            s,
            hdr_h: (32.0 * s).round() as i32,
            foot_h: (24.0 * s).round() as i32,
            gold_marker_col: if DashboardPalette::is_dark(self.reading_filter, self.ui_theme_mode) {
                0x00F59E0B
            } else {
                0x00D97706
            },
            body_sz,
            small_sz,
            tiny_sz,
            ar_sz,
            q_body_sz,
            q_body_lh,
        };

        if !self.quran.show_library {
            let Some(surah) = active_surah else {
                return;
            };
            let sel_idx = self.quran.selected_ayah.min(surah.ayahs.len().saturating_sub(1));
            let slot1 = self.quran.pane_slots[1];
            let slot2 = self.quran.pane_slots[2];

            // Collapsed Top Slot Compact Restore Bar
            if let Some((col_kind, (cx_b, cy_b, cw_b, ch_b))) = lay.top_collapsed_bar {
                fill_rounded_rect(buffer, buf_w, buf_h, cx_b, cy_b, cw_b, ch_b, 8.0, pal.card);
                stroke_rounded_rect(buffer, buf_w, buf_h, cx_b, cy_b, cw_b, ch_b, 8.0, pal.border);
                if let Some(b) = lay.hits.iter().find(|h| h.hit == UiHit::Quran(Self::quran_pane_toggle_hit(col_kind))) {
                    let lbl = format!("Show {} Panel", col_kind.label());
                    fill_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, 5.0, pal.accent_soft);
                    stroke_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, 5.0, pal.accent);
                    let lw = measure_text(&lbl, tiny_sz, true);
                    draw_text(buffer, buf_w, buf_h, b.x + ((b.w as f32 - lw) * 0.5).round() as i32, b.y + (5.0 * s).round() as i32, &lbl, tiny_sz, pal.accent, true);
                }
                for &other in &[slot1, slot2] {
                    if let Some(b) = lay.hits.iter().find(|h| h.hit == UiHit::Quran(Self::quran_pane_toggle_hit(other))) {
                        let on = self.is_quran_pane_visible(other);
                        let lbl = other.label();
                        fill_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, 5.0, if on { pal.accent } else { pal.card_inner });
                        let lw = measure_text(lbl, tiny_sz, true);
                        draw_text(buffer, buf_w, buf_h, b.x + ((b.w as f32 - lw) * 0.5).round() as i32, b.y + (5.0 * s).round() as i32, lbl, tiny_sz, if on { pal.accent_fg } else { pal.muted }, true);
                    }
                }
            }

            if let Some(rect) = lay.arabic_rect {
                self.draw_quran_arabic_pane(buffer, buf_w, buf_h, lay, pal, surah, sel_idx, rect, &ctx);
            }
            if let Some((hx, hy, hw, hh)) = lay.arabic_v_splitter_rect {
                let active = self.quran.drag_splitter == Some(QuranSplitter::ArabicVertical)
                    || self.hovered_widget == Some(UiHit::Quran(QuranHit::DragSplitter(QuranSplitter::ArabicVertical)));
                let mid_y = hy + (hh as i32 / 2);
                fill_rect(buffer, buf_w, buf_h, hx + 8, mid_y, hw.saturating_sub(16), 1, if active { pal.accent } else { pal.border });
                let pill_w = (54.0 * s).round() as u32;
                let pill_h = (8.0 * s).round().max(6.0) as u32;
                let px_p = hx + ((hw.saturating_sub(pill_w)) / 2) as i32;
                let py_p = mid_y - (pill_h as i32 / 2);
                fill_rounded_rect(buffer, buf_w, buf_h, px_p, py_p, pill_w, pill_h, (pill_h as f32) * 0.5, pal.card);
                stroke_rounded_rect(buffer, buf_w, buf_h, px_p, py_p, pill_w, pill_h, (pill_h as f32) * 0.5, if active { pal.accent } else { pal.border });
                let dot_col = if active { pal.accent } else { pal.muted };
                for d in 0..5 {
                    let dx_d = px_p + (10.0 * s).round() as i32 + (d as f32 * 8.5 * s).round() as i32;
                    fill_rounded_rect(buffer, buf_w, buf_h, dx_d, mid_y - 1, 3, 3, 1.5, dot_col);
                }
            }
            if let Some(rect) = lay.trans_rect {
                self.draw_quran_translation_pane(buffer, buf_w, buf_h, lay, pal, surah, sel_idx, rect, &ctx);
            }
            if let Some((vx, vy, vw, vh)) = lay.panes_h_splitter_rect {
                let active = self.quran.drag_splitter == Some(QuranSplitter::PanesHorizontal)
                    || self.hovered_widget == Some(UiHit::Quran(QuranHit::DragSplitter(QuranSplitter::PanesHorizontal)));
                let mid_x = vx + (vw as i32 / 2);
                let mid_y = vy + (vh as i32 / 2);
                fill_rect(buffer, buf_w, buf_h, mid_x, vy + 10, 1, vh.saturating_sub(20), if active { pal.accent } else { pal.border });
                let pill_w = (8.0 * s).round().max(7.0) as u32;
                let pill_h = (36.0 * s).round() as u32;
                let px_p = mid_x - (pill_w as i32 / 2);
                let py_p = mid_y - (pill_h as i32 / 2);
                fill_rounded_rect(buffer, buf_w, buf_h, px_p, py_p, pill_w, pill_h, (pill_w as f32) * 0.5, pal.card);
                stroke_rounded_rect(buffer, buf_w, buf_h, px_p, py_p, pill_w, pill_h, (pill_w as f32) * 0.5, if active { pal.accent } else { pal.border });
                let dot_col = if active { pal.accent } else { pal.muted };
                for d in -1i32..=1 {
                    fill_rounded_rect(buffer, buf_w, buf_h, mid_x - 1, mid_y + d * (7.0 * s).round() as i32 - 1, 3, 3, 1.5, dot_col);
                }
            }
            if let Some(rect) = lay.tafsir_rect {
                self.draw_quran_tafsir_pane(buffer, buf_w, buf_h, lay, pal, surah, sel_idx, rect, &ctx);
            }
        } else if let Some(rect) = lay.library_rect {
            self.draw_quran_library_card(buffer, buf_w, buf_h, lay, pal, rect, &ctx);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_quran_pane_chrome(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        lay: &QuranLayout,
        pal: &DashboardPalette,
        surah: &QuranSurah,
        kind: QuranPaneKind,
        (px, py, pw, ph): (i32, i32, u32, u32),
        ctx: &QuranWorkspaceCtx,
    ) {
        let &QuranWorkspaceCtx { s, hdr_h, gold_marker_col, small_sz, tiny_sz, .. } = ctx;
        let slot0 = self.quran.pane_slots[0];
        let slot1 = self.quran.pane_slots[1];
        let slot2 = self.quran.pane_slots[2];
        let is_top_wide = kind == slot0;
        fill_rounded_rect(buffer, buf_w, buf_h, px, py, pw, ph, 8.0, pal.card);
        stroke_rounded_rect(buffer, buf_w, buf_h, px, py, pw, ph, 8.0, pal.border);
        if !is_top_wide {
            fill_rounded_rect(buffer, buf_w, buf_h, px + 1, py + 1, pw.saturating_sub(2), hdr_h as u32, 7.0, pal.card_inner);
        }
        fill_rect(buffer, buf_w, buf_h, px + 1, py + hdr_h, pw.saturating_sub(2), 1, pal.border);

        let title_end = match kind {
            QuranPaneKind::Arabic => {
                fill_rounded_rect(buffer, buf_w, buf_h, px + (12.0 * s).round() as i32, py + (9.0 * s).round() as i32, (4.0 * s).round().max(3.0) as u32, (14.0 * s).round() as u32, 2.0, gold_marker_col);
                let surah_up = format!("SURAH {} • ", surah.name_en.to_uppercase());
                let tx_end = draw_text(buffer, buf_w, buf_h, px + (22.0 * s).round() as i32, py + (9.0 * s).round() as i32, &surah_up, small_sz, pal.muted, true);
                let max_ar_x = if is_top_wide { px + pw as i32 - (310.0 * s).round() as i32 } else { px + pw as i32 - (100.0 * s).round() as i32 };
                draw_shaped_text_clipped(buffer, buf_w, buf_h, tx_end, py + (5.0 * s).round() as i32, max_ar_x, py, py + hdr_h, &surah.name_ar, (15.0 * s).clamp(12.0, 22.0), pal.muted, true)
            }
            QuranPaneKind::Translation => {
                fill_rounded_rect(buffer, buf_w, buf_h, px + (12.0 * s).round() as i32, py + (11.0 * s).round() as i32, (8.0 * s).round() as u32, (8.0 * s).round() as u32, 4.0, pal.accent);
                let hdr_end = draw_text(buffer, buf_w, buf_h, px + (25.0 * s).round() as i32, py + (9.0 * s).round() as i32, "TRANSLATION", small_sz, pal.fg, true);
                let ed_badge = if !self.quran.dataset_is_external {
                    match self.quran.lang {
                        QuranLang::En => "Rowwad v1.0.21 (QuranEnc)",
                        QuranLang::Bn => "Dr. Zakaria (QuranEnc)",
                        QuranLang::Both => "Rowwad + Zakaria (QuranEnc)",
                    }
                } else {
                    match self.quran.lang {
                        QuranLang::En => "External Pack (EN)",
                        QuranLang::Bn => "External Pack (BN)",
                        QuranLang::Both => "External Pack (EN + BN)",
                    }
                };
                let eb_w = (measure_text(ed_badge, tiny_sz, false) + 12.0 * s).round() as u32;
                let eb_x = hdr_end + (8.0 * s).round() as i32;
                let reserve_r = if is_top_wide { (320.0 * s).round() as i32 } else { (130.0 * s).round() as i32 };
                if eb_x + eb_w as i32 + reserve_r < (px + pw as i32) {
                    fill_rounded_rect(buffer, buf_w, buf_h, eb_x, py + (7.0 * s).round() as i32, eb_w, (18.0 * s).round() as u32, 4.0, pal.card);
                    stroke_rounded_rect(buffer, buf_w, buf_h, eb_x, py + (7.0 * s).round() as i32, eb_w, (18.0 * s).round() as u32, 4.0, pal.border);
                    draw_text(buffer, buf_w, buf_h, eb_x + (6.0 * s).round() as i32, py + (9.0 * s).round() as i32, ed_badge, tiny_sz, pal.muted, false);
                    eb_x + eb_w as i32
                } else {
                    hdr_end
                }
            }
            QuranPaneKind::Tafsir => {
                fill_rounded_rect(buffer, buf_w, buf_h, px + (12.0 * s).round() as i32, py + (11.0 * s).round() as i32, (8.0 * s).round() as u32, (8.0 * s).round() as u32, 4.0, pal.success);
                let hdr_end = draw_text(buffer, buf_w, buf_h, px + (25.0 * s).round() as i32, py + (9.0 * s).round() as i32, "TAFSIR", small_sz, pal.fg, true);
                let ed_badge = if self.quran.dataset_is_external {
                    "External Tafsir Pack"
                } else {
                    match self.quran.lang {
                        QuranLang::En => "Yusuf Ali (1938, Public Domain)",
                        QuranLang::Bn => "Dr. Zakaria Tafsir (QuranEnc)",
                        QuranLang::Both => "Yusuf Ali (1938) + Dr. Zakaria",
                    }
                };
                let eb_w = (measure_text(ed_badge, tiny_sz, false) + 12.0 * s).round() as u32;
                let eb_x = hdr_end + (8.0 * s).round() as i32;
                let reserve_r = if is_top_wide { (320.0 * s).round() as i32 } else { (130.0 * s).round() as i32 };
                if eb_x + eb_w as i32 + reserve_r < (px + pw as i32) {
                    fill_rounded_rect(buffer, buf_w, buf_h, eb_x, py + (7.0 * s).round() as i32, eb_w, (18.0 * s).round() as u32, 4.0, pal.card);
                    stroke_rounded_rect(buffer, buf_w, buf_h, eb_x, py + (7.0 * s).round() as i32, eb_w, (18.0 * s).round() as u32, 4.0, pal.border);
                    draw_text(buffer, buf_w, buf_h, eb_x + (6.0 * s).round() as i32, py + (9.0 * s).round() as i32, ed_badge, tiny_sz, pal.muted, false);
                    eb_x + eb_w as i32
                } else {
                    hdr_end
                }
            }
        };

        let mut left_most_swap_x = px + pw as i32 - (36.0 * s).round() as i32;
        for h in &lay.hits {
            if let UiHit::Quran(QuranHit::SwapPaneSlot(hk, target)) = h.hit {
                if hk == kind {
                    left_most_swap_x = left_most_swap_x.min(h.x);
                    let hovered = self.hovered_widget == Some(h.hit);
                    let lbl = match target {
                        0 => "T",
                        1 => "L",
                        _ => "R",
                    };
                    fill_rounded_rect(buffer, buf_w, buf_h, h.x, h.y, h.w, h.h, 4.0, if hovered { pal.accent_soft } else { pal.card });
                    stroke_rounded_rect(buffer, buf_w, buf_h, h.x, h.y, h.w, h.h, 4.0, if hovered { pal.accent } else { pal.border });
                    let lw = measure_text(lbl, tiny_sz, true);
                    draw_text(buffer, buf_w, buf_h, h.x + ((h.w as f32 - lw) * 0.5).round() as i32, h.y + (4.0 * s).round() as i32, lbl, tiny_sz, if hovered { pal.accent } else { pal.muted }, true);
                }
            }
        }

        if is_top_wide {
            let th1 = Self::quran_pane_toggle_hit(slot1);
            let th2 = Self::quran_pane_toggle_hit(slot2);
            if let (Some(b1), Some(b2)) = (
                lay.hits.iter().find(|h| h.hit == UiHit::Quran(th1)),
                lay.hits.iter().find(|h| h.hit == UiHit::Quran(th2)),
            ) {
                let lbl_x = b1.x - (44.0 * s).round() as i32;
                let grp_x = lbl_x - (6.0 * s).round() as i32;
                let grp_w = (b2.x + b2.w as i32 - grp_x) as u32 + (4.0 * s).round() as u32;
                fill_rounded_rect(buffer, buf_w, buf_h, grp_x, b1.y - 2, grp_w, b1.h + 4, 5.0, pal.card_inner);
                stroke_rounded_rect(buffer, buf_w, buf_h, grp_x, b1.y - 2, grp_w, b1.h + 4, 5.0, pal.border);
                draw_text(buffer, buf_w, buf_h, lbl_x, b1.y + (4.0 * s).round() as i32, "Panes:", tiny_sz, pal.muted, true);

                for (b, on, lbl) in [
                    (b1, self.is_quran_pane_visible(slot1), slot1.label()),
                    (b2, self.is_quran_pane_visible(slot2), slot2.label()),
                ] {
                    fill_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, 4.0, if on { pal.accent } else { pal.card });
                    if !on {
                        stroke_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, 4.0, pal.border);
                    }
                    let dot_sz = (5.0 * s).round().max(4.0) as u32;
                    let lw = measure_text(lbl, tiny_sz, true);
                    let total_w = dot_sz as f32 + 4.0 * s + lw;
                    let sx_p = b.x + ((b.w as f32 - total_w) * 0.5).round() as i32;
                    fill_rounded_rect(buffer, buf_w, buf_h, sx_p, b.y + ((b.h.saturating_sub(dot_sz)) / 2) as i32, dot_sz, dot_sz, (dot_sz as f32) * 0.5, if on { pal.accent_fg } else { pal.muted });
                    draw_text(buffer, buf_w, buf_h, sx_p + dot_sz as i32 + (4.0 * s).round() as i32, b.y + (4.0 * s).round() as i32, lbl, tiny_sz, if on { pal.accent_fg } else { pal.muted }, true);
                }
            }
            if kind == QuranPaneKind::Arabic {
                let rev = if surah.revelation.eq_ignore_ascii_case("makkah") { "Makkiyah" } else { "Madaniyah" };
                let meta = format!("{rev} • {} Verses", surah.ayahs.len());
                let mw = (measure_text(&meta, tiny_sz, false) + 14.0 * s).round() as u32;
                let mx = left_most_swap_x - mw as i32 - (6.0 * s).round() as i32;
                fill_rounded_rect(buffer, buf_w, buf_h, mx, py + (6.0 * s).round() as i32, mw, (20.0 * s).round() as u32, 4.0, pal.card_inner);
                stroke_rounded_rect(buffer, buf_w, buf_h, mx, py + (6.0 * s).round() as i32, mw, (20.0 * s).round() as u32, 4.0, pal.border);
                draw_text(buffer, buf_w, buf_h, mx + (7.0 * s).round() as i32, py + (10.0 * s).round() as i32, &meta, tiny_sz, pal.muted, false);
            }
            if let Some(hide_b) = lay.hits.iter().find(|h| h.hit == UiHit::Quran(Self::quran_pane_toggle_hit(slot0))) {
                fill_rounded_rect(buffer, buf_w, buf_h, hide_b.x, hide_b.y, hide_b.w, hide_b.h, 4.0, pal.card_inner);
                stroke_rounded_rect(buffer, buf_w, buf_h, hide_b.x, hide_b.y, hide_b.w, hide_b.h, 4.0, pal.border);
                let lw = measure_text("Hide", tiny_sz, false);
                draw_text(buffer, buf_w, buf_h, hide_b.x + ((hide_b.w as f32 - lw) * 0.5).round() as i32, hide_b.y + (4.0 * s).round() as i32, "Hide", tiny_sz, pal.muted, false);
            }
        } else {
            let close_sz = (20.0 * s).round() as u32;
            let close_x = px + pw as i32 - close_sz as i32 - (8.0 * s).round() as i32;
            let close_y = py + (6.0 * s).round() as i32;
            draw_text(buffer, buf_w, buf_h, close_x + (6.0 * s).round() as i32, close_y + (3.0 * s).round() as i32, "x", small_sz, pal.muted, true);

            if matches!(kind, QuranPaneKind::Translation | QuranPaneKind::Tafsir) {
                let lang_r = match self.quran.lang {
                    QuranLang::En => "English",
                    QuranLang::Bn => "বাংলা",
                    QuranLang::Both => "EN + বাংলা",
                };
                let lr_w = measure_shaped_text(lang_r, small_sz);
                let lx = left_most_swap_x - (8.0 * s).round() as i32 - lr_w.round() as i32;
                if lx > title_end + (6.0 * s).round() as i32 {
                    let col = if kind == QuranPaneKind::Translation { pal.accent } else { pal.success };
                    draw_shaped_text_clipped(buffer, buf_w, buf_h, lx, py + (9.0 * s).round() as i32, left_most_swap_x - 3, py, py + hdr_h, lang_r, small_sz, col, false);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_quran_arabic_pane(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        lay: &QuranLayout,
        pal: &DashboardPalette,
        surah: &QuranSurah,
        sel_idx: usize,
        (ax, ay, aw, ah): (i32, i32, u32, u32),
        ctx: &QuranWorkspaceCtx,
    ) {
        let &QuranWorkspaceCtx { s, hdr_h, foot_h, gold_marker_col, tiny_sz, ar_sz, .. } = ctx;
        self.draw_quran_pane_chrome(buffer, buf_w, buf_h, lay, pal, surah, QuranPaneKind::Arabic, (ax, ay, aw, ah), ctx);

        let body_y = ay + hdr_h + (4.0 * s).round() as i32;
        let body_h = ah.saturating_sub((hdr_h + foot_h + (8.0 * s).round() as i32) as u32);
        let bismillah = "بِسْمِ ٱللَّهِ ٱلرَّحْمَٰنِ ٱلرَّحِيمِ";
        let bis_sz = (ar_sz * 0.84).clamp(14.0, 32.0);
        let (bis_h, line_h) = arabic_metrics(ar_sz, surah.num);
        let items: Vec<(usize, String)> = surah
            .ayahs
            .iter()
            .enumerate()
            .map(|(i, a)| (i, format!("{} ﴿{}﴾", a.ar, to_arabic_digits(a.num as usize))))
            .collect();
        let (probe_segs, probe_end_y) = build_centered_arabic_segments(&items, ax, aw, 0, line_h, ar_sz, (16.0 * s).round() as i32);
        let content_h = bis_h + probe_end_y;
        let v_off = if (content_h as u32) < body_h {
            ((body_h as i32 - content_h) / 2).max(0)
        } else {
            0
        };
        let total_h = content_h.max(0) as f32;
        let max_ar = (total_h - body_h.max(1) as f32).max(0.0);
        let clamped_ar = self.quran.ar_scroll.clamp(0.0, max_ar);
        let bis_y = body_y + v_off - clamped_ar as i32;
        if bis_h > 0 && bis_y + bis_h > body_y && bis_y < body_y + body_h as i32 {
            let bw_txt = measure_shaped_text(bismillah, bis_sz);
            let bx_c = ax + ((aw as f32 - bw_txt) * 0.5).round() as i32;
            draw_shaped_text_clipped(buffer, buf_w, buf_h, bx_c, bis_y, ax + aw as i32 - 12, body_y, body_y + body_h as i32, bismillah, bis_sz, gold_marker_col, true);
        }

        let shift_y = body_y + v_off + bis_h - clamped_ar as i32;
        for mut seg in probe_segs {
            seg.y += shift_y;
            if seg.y + seg.h as i32 > body_y && seg.y < body_y + body_h as i32 {
                if seg.ayah_idx == sel_idx {
                    let hi_y = seg.y.max(body_y);
                    let hi_h = (seg.y + seg.h as i32).min(body_y + body_h as i32) - hi_y;
                    if hi_h > 2 {
                        fill_rounded_rect(buffer, buf_w, buf_h, seg.x - 4, hi_y, seg.w + 8, hi_h as u32, 5.0, pal.accent_soft);
                        if seg.y + seg.h as i32 <= body_y + body_h as i32 {
                            fill_rect(buffer, buf_w, buf_h, seg.x - 4, seg.y + seg.h as i32 - 2, seg.w + 8, 2, gold_marker_col);
                        }
                    }
                }
                draw_arabic_with_gold_markers(
                    buffer,
                    buf_w,
                    buf_h,
                    seg.x,
                    seg.y,
                    ax + aw as i32 - 12,
                    body_y,
                    body_y + body_h as i32,
                    &seg.text,
                    ar_sz,
                    pal.fg,
                    gold_marker_col,
                );
            }
        }
        let ar_sb_active = self.quran.drag_splitter == Some(QuranSplitter::Scrollbar(QuranScrollTarget::Arabic))
            || self.hovered_widget == Some(UiHit::Quran(QuranHit::DragScrollbar(QuranScrollTarget::Arabic)));
        draw_pane_scrollbar(
            buffer,
            buf_w,
            buf_h,
            ax,
            body_y,
            aw,
            body_h,
            clamped_ar,
            total_h,
            pal.card_inner,
            if ar_sb_active { pal.accent } else { pal.muted },
            ar_sb_active,
        );

        let fy = ay + ah as i32 - foot_h;
        fill_rect(buffer, buf_w, buf_h, ax + 1, fy, aw.saturating_sub(2), 1, pal.border);
        let foot_l = if surah.num >= 78 {
            let (rev_ord, mushaf_page) = surah_revelation_and_page(surah.num);
            format!("Revelation Order: {rev_ord} • Juz 30 • Page {mushaf_page}")
        } else {
            format!("Surah {} • {} Verses", surah.num, surah.ayahs.len())
        };
        draw_text(buffer, buf_w, buf_h, ax + (12.0 * s).round() as i32, fy + (6.0 * s).round() as i32, &foot_l, tiny_sz, pal.muted, false);
        let foot_r = "Rasm Uthmani";
        let fr_w = measure_text(foot_r, tiny_sz, true);
        draw_text(buffer, buf_w, buf_h, ax + aw as i32 - (12.0 * s).round() as i32 - fr_w.round() as i32, fy + (6.0 * s).round() as i32, foot_r, tiny_sz, pal.muted, true);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_quran_translation_pane(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        lay: &QuranLayout,
        pal: &DashboardPalette,
        surah: &QuranSurah,
        sel_idx: usize,
        (tx, ty, tw, th): (i32, i32, u32, u32),
        ctx: &QuranWorkspaceCtx,
    ) {
        let &QuranWorkspaceCtx { s, hdr_h, foot_h, small_sz, tiny_sz, q_body_sz, q_body_lh, .. } = ctx;
        self.draw_quran_pane_chrome(buffer, buf_w, buf_h, lay, pal, surah, QuranPaneKind::Translation, (tx, ty, tw, th), ctx);

        let body_y = ty + hdr_h + (8.0 * s).round() as i32;
        let body_h = th.saturating_sub((hdr_h + foot_h + (12.0 * s).round() as i32) as u32);
        let clip_bot = body_y + body_h as i32;
        let (cards, total_h) = self.build_translation_cards(surah, tw, body_y, s);
        let max_tr = (total_h.max(0) as f32 - body_h.max(1) as f32).max(0.0);
        let clamped_tr = self.quran.tr_scroll.clamp(0.0, max_tr);
        let scroll_off = clamped_tr as i32;
        let card_x = tx + (10.0 * s).round() as i32;
        let card_w = tw.saturating_sub((24.0 * s).round() as u32);
        let pad_v = (9.0 * s).round() as i32;
        let card_hdr_h = (20.0 * s).round() as i32;

        if self.quran.lang == QuranLang::Bn && !surah.has_bangla_trans() {
            self.draw_quran_pack_hint_card(
                buffer,
                buf_w,
                buf_h,
                pal,
                (card_x, body_y + (8.0 * s).round() as i32, card_w, body_h.saturating_sub((16.0 * s).round() as u32)),
                "Bangla translation not in built-in open pack",
                "The built-in pack includes open-licensed Arabic (Tanzil) + English (Pickthall). To add Bangla & Tafsir locally, run scripts/build_quran_dataset.py --mode full and click 'Pack' above (see Help -> User Guide -> Today & Ampara).",
                s,
                small_sz,
                tiny_sz,
            );
        } else {
        for c in cards.iter() {
            let cy = c.y - scroll_off;
            if cy + c.h as i32 <= body_y || cy >= clip_bot {
                continue;
            }
            let is_sel = c.ayah_idx == sel_idx;
            let vy0 = cy.max(body_y);
            let vy1 = (cy + c.h as i32).min(clip_bot);
            let vh = (vy1 - vy0).max(0) as u32;
            if vh > 2 {
                let fill_c = if is_sel { pal.accent_soft } else { pal.card_inner };
                fill_rounded_rect(buffer, buf_w, buf_h, card_x, vy0, card_w, vh, 6.0, fill_c);
                stroke_rounded_rect(buffer, buf_w, buf_h, card_x, vy0, card_w, vh, 6.0, if is_sel { pal.accent } else { pal.border });
                fill_rect(buffer, buf_w, buf_h, card_x, vy0 + 2, 4, vh.saturating_sub(4), if is_sel { pal.accent } else { pal.border });
            }
            let text_x = card_x + (13.0 * s).round() as i32;
            let max_tx = card_x + card_w as i32 - (10.0 * s).round() as i32;
            let hy = cy + pad_v;
            if hy >= body_y - 3 && hy + (14.0 * s).round() as i32 <= clip_bot + 3 {
                draw_text(buffer, buf_w, buf_h, text_x, hy, &c.header, small_sz, if is_sel { pal.accent } else { pal.muted }, true);
            }
            let mut ly = cy + pad_v + card_hdr_h;
            for line in &c.lines {
                if ly >= body_y - 4 && ly + q_body_lh <= clip_bot + 4 {
                    draw_shaped_text_clipped(buffer, buf_w, buf_h, text_x, ly, max_tx, body_y, clip_bot, line, q_body_sz, pal.fg, false);
                }
                ly += q_body_lh;
            }
            if !c.bn_lines.is_empty() {
                let div_y = ly + (3.0 * s).round() as i32;
                if div_y > body_y && div_y < clip_bot {
                    fill_rect(buffer, buf_w, buf_h, text_x, div_y, (max_tx - text_x).max(0) as u32, 1, pal.border);
                }
                ly += (10.0 * s).round() as i32;
                for line in &c.bn_lines {
                    if ly + q_body_lh > body_y && ly < clip_bot {
                        draw_shaped_text_clipped(buffer, buf_w, buf_h, text_x, ly, max_tx, body_y, clip_bot, line, q_body_sz, pal.fg, false);
                    }
                    ly += q_body_lh;
                }
            }
        }
        }
        let tr_sb_active = self.quran.drag_splitter == Some(QuranSplitter::Scrollbar(QuranScrollTarget::Translation))
            || self.hovered_widget == Some(UiHit::Quran(QuranHit::DragScrollbar(QuranScrollTarget::Translation)));
        draw_pane_scrollbar(
            buffer,
            buf_w,
            buf_h,
            tx,
            body_y,
            tw,
            body_h,
            clamped_tr,
            total_h as f32,
            pal.card_inner,
            if tr_sb_active { pal.accent } else { pal.muted },
            tr_sb_active,
        );

        let fy = ty + th as i32 - foot_h;
        fill_rect(buffer, buf_w, buf_h, tx + 1, fy, tw.saturating_sub(2), 1, pal.border);
        let fl = format!("{} Verses Translated", surah.ayahs.len());
        draw_text(buffer, buf_w, buf_h, tx + (12.0 * s).round() as i32, fy + (6.0 * s).round() as i32, &fl, tiny_sz, pal.muted, false);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_quran_pack_hint_card(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        pal: &DashboardPalette,
        (x, y, w, h): (i32, i32, u32, u32),
        title: &str,
        body: &str,
        s: f32,
        title_sz: f32,
        body_sz: f32,
    ) {
        if w < 40 || h < 40 {
            return;
        }
        let pad = (14.0 * s).round() as i32;
        let max_w = (w as f32 - (pad * 2) as f32).max(60.0);
        let lines = wrap_text_lines(body, max_w, body_sz);
        let lh = (body_sz * 1.50).round().max(15.0) as i32;
        let card_h = ((pad * 2) + (24.0 * s).round() as i32 + (lines.len() as i32 * lh)).min(h as i32).max(60) as u32;
        fill_rounded_rect(buffer, buf_w, buf_h, x, y, w, card_h, 8.0, pal.card_inner);
        stroke_rounded_rect(buffer, buf_w, buf_h, x, y, w, card_h, 8.0, pal.border);
        fill_rect(buffer, buf_w, buf_h, x, y + 3, 4, card_h.saturating_sub(6), pal.accent);
        draw_text_clipped(
            buffer,
            buf_w,
            buf_h,
            x + pad,
            y + pad,
            x + w as i32 - pad,
            title,
            title_sz,
            pal.accent,
            true,
        );
        let mut ly = y + pad + (22.0 * s).round() as i32;
        let clip_bot = y + card_h as i32 - (4.0 * s).round() as i32;
        for ln in &lines {
            if ly + lh <= clip_bot {
                draw_text_clipped(buffer, buf_w, buf_h, x + pad, ly, x + w as i32 - pad, ln, body_sz, pal.muted, false);
            }
            ly += lh;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_quran_tafsir_pane(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        lay: &QuranLayout,
        pal: &DashboardPalette,
        surah: &QuranSurah,
        sel_idx: usize,
        (jx, jy, jw, jh): (i32, i32, u32, u32),
        ctx: &QuranWorkspaceCtx,
    ) {
        let &QuranWorkspaceCtx { s, hdr_h, foot_h, gold_marker_col, small_sz, tiny_sz, q_body_sz, q_body_lh, .. } = ctx;
        self.draw_quran_pane_chrome(buffer, buf_w, buf_h, lay, pal, surah, QuranPaneKind::Tafsir, (jx, jy, jw, jh), ctx);

        let body_y = jy + hdr_h + (8.0 * s).round() as i32;
        let body_h = jh.saturating_sub((hdr_h + foot_h + (12.0 * s).round() as i32) as u32);
        let clip_bot = body_y + body_h as i32;
        let (cards, total_h) = self.build_tafsir_cards(surah, jw, body_y, s);
        let max_tj = (total_h.max(0) as f32 - body_h.max(1) as f32).max(0.0);
        let clamped_tj = self.quran.tj_scroll.clamp(0.0, max_tj);
        let scroll_off = clamped_tj as i32;
        let card_x = jx + (10.0 * s).round() as i32;
        let card_w = jw.saturating_sub((24.0 * s).round() as u32);
        let pad_v = (10.0 * s).round() as i32;
        let card_hdr_h = (24.0 * s).round() as i32;
        let para_gap = (7.0 * s).round() as i32;
        let callout_pad = (8.0 * s).round() as i32;
        let ar_callout_sz = (q_body_sz * 1.18).clamp(13.0, 26.0);
        let ar_callout_lh = (ar_callout_sz * 1.65).round().max(22.0) as i32;
        let callout_bg = if matches!(self.reading_filter, super::state::ReadingFilter::DarkInvert | super::state::ReadingFilter::NightAmber) { 0x0022242A } else { 0x00FEFCE8 };
        let callout_border = if matches!(self.reading_filter, super::state::ReadingFilter::DarkInvert | super::state::ReadingFilter::NightAmber) { pal.border } else { 0x00FDE68A };
        let sel_en = surah.tafsir_group_start(sel_idx, false);
        let sel_bn = surah.tafsir_group_start(sel_idx, true);

        if cards.is_empty() {
            self.draw_quran_pack_hint_card(
                buffer,
                buf_w,
                buf_h,
                pal,
                (card_x, body_y + (8.0 * s).round() as i32, card_w, body_h.saturating_sub((16.0 * s).round() as u32)),
                "Optional Tafsir Pack Not Loaded",
                "Built-in pack: Arabic (Tanzil CC-BY 3.0) + English (Pickthall, Public Domain). To add Tafsir & Bangla locally, run scripts/build_quran_dataset.py --mode full and click 'Pack' in the top bar (see Help -> User Guide -> Today & Ampara).",
                s,
                small_sz,
                tiny_sz,
            );
        }

        for (ci, c) in cards.iter().enumerate() {
            let cy = c.y - scroll_off;
            if cy + c.h as i32 <= body_y || cy >= clip_bot {
                continue;
            }
            let is_sel = match self.quran.lang {
                QuranLang::En => c.ayah_idx == sel_en,
                QuranLang::Bn => c.ayah_idx == sel_bn,
                QuranLang::Both => c.ayah_idx == sel_en || c.ayah_idx == sel_bn,
            };
            let vy0 = cy.max(body_y);
            let vy1 = (cy + c.h as i32).min(clip_bot);
            let vh = (vy1 - vy0).max(0) as u32;
            let hdr_col = match ci % 3 {
                0 => pal.success,
                1 => pal.accent,
                _ => gold_marker_col,
            };
            if vh > 2 {
                fill_rounded_rect(buffer, buf_w, buf_h, card_x, vy0, card_w, vh, 6.0, pal.card_inner);
                stroke_rounded_rect(buffer, buf_w, buf_h, card_x, vy0, card_w, vh, 6.0, if is_sel { hdr_col } else { pal.border });
                if is_sel {
                    fill_rect(buffer, buf_w, buf_h, card_x, vy0 + 2, 4, vh.saturating_sub(4), hdr_col);
                }
            }
            let text_x = card_x + (13.0 * s).round() as i32;
            let max_tx = card_x + card_w as i32 - (10.0 * s).round() as i32;
            let hy = cy + pad_v;
            if hy >= body_y - 3 && hy + (16.0 * s).round() as i32 <= clip_bot + 3 {
                fill_rounded_rect(buffer, buf_w, buf_h, text_x, hy + (3.0 * s).round() as i32, (6.0 * s).round().max(5.0) as u32, (6.0 * s).round().max(5.0) as u32, 3.0, hdr_col);
                draw_shaped_text_clipped(buffer, buf_w, buf_h, text_x + (11.0 * s).round() as i32, hy, max_tx, body_y, clip_bot, &c.header, small_sz, hdr_col, false);
            }
            let mut ly = cy + pad_v + card_hdr_h;
            for (bi, blk) in c.blocks.iter().enumerate() {
                if bi > 0 {
                    ly += para_gap;
                }
                match blk {
                    TafsirBlock::Paragraph(lines) => {
                        for line in lines {
                            if ly >= body_y - 4 && ly + q_body_lh <= clip_bot + 4 {
                                draw_shaped_text_clipped(buffer, buf_w, buf_h, text_x, ly, max_tx, body_y, clip_bot, line, q_body_sz, pal.fg, false);
                            }
                            ly += q_body_lh;
                        }
                    }
                    TafsirBlock::ArabicCallout(lines) => {
                        let box_h = callout_pad * 2 + (lines.len() as i32 * ar_callout_lh);
                        let bx0 = text_x;
                        let bw0 = (max_tx - text_x).max(40) as u32;
                        let by0 = ly.max(body_y);
                        let by1 = (ly + box_h).min(clip_bot);
                        let bh0 = (by1 - by0).max(0) as u32;
                        if bh0 > 4 {
                            fill_rounded_rect(buffer, buf_w, buf_h, bx0, by0, bw0, bh0, 5.0, callout_bg);
                            stroke_rounded_rect(buffer, buf_w, buf_h, bx0, by0, bw0, bh0, 5.0, callout_border);
                            fill_rect(buffer, buf_w, buf_h, bx0, by0 + 2, 3, bh0.saturating_sub(4), gold_marker_col);
                        }
                        let mut qy = ly + callout_pad;
                        for line in lines {
                            if qy + ar_callout_lh > body_y && qy < clip_bot {
                                let lw = measure_shaped_text(line, ar_callout_sz);
                                let cx_q = (bx0 + ((bw0 as f32 - lw) * 0.5).round() as i32).max(bx0 + (10.0 * s).round() as i32);
                                draw_arabic_with_gold_markers(
                                    buffer,
                                    buf_w,
                                    buf_h,
                                    cx_q,
                                    qy,
                                    bx0 + bw0 as i32 - (8.0 * s).round() as i32,
                                    body_y,
                                    clip_bot,
                                    line,
                                    ar_callout_sz,
                                    pal.fg,
                                    gold_marker_col,
                                );
                            }
                            qy += ar_callout_lh;
                        }
                        ly += box_h;
                    }
                }
            }
        }
        let tj_sb_active = self.quran.drag_splitter == Some(QuranSplitter::Scrollbar(QuranScrollTarget::Tafsir))
            || self.hovered_widget == Some(UiHit::Quran(QuranHit::DragScrollbar(QuranScrollTarget::Tafsir)));
        draw_pane_scrollbar(
            buffer,
            buf_w,
            buf_h,
            jx,
            body_y,
            jw,
            body_h,
            clamped_tj,
            total_h as f32,
            pal.card_inner,
            if tj_sb_active { pal.accent } else { pal.muted },
            tj_sb_active,
        );

        let fy = jy + jh as i32 - foot_h;
        fill_rect(buffer, buf_w, buf_h, jx + 1, fy, jw.saturating_sub(2), 1, pal.border);
        let fl = if self.quran.dataset_is_external { "External Tafsir Pack" } else { "Yusuf Ali (1938) + Dr. Zakaria" };
        draw_text(buffer, buf_w, buf_h, jx + (12.0 * s).round() as i32, fy + (6.0 * s).round() as i32, fl, tiny_sz, pal.muted, false);
        let fr = if self.quran.dataset_is_external { "Local Pack (Offline)" } else { "Tanzil + QuranEnc + Public Domain" };
        let fr_w = measure_text(fr, tiny_sz, false);
        draw_text(buffer, buf_w, buf_h, jx + jw as i32 - (12.0 * s).round() as i32 - fr_w.round() as i32, fy + (6.0 * s).round() as i32, fr, tiny_sz, pal.muted, false);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_quran_library_card(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        lay: &QuranLayout,
        pal: &DashboardPalette,
        (lx, ly, lw, lh): (i32, i32, u32, u32),
        ctx: &QuranWorkspaceCtx,
    ) {
        let &QuranWorkspaceCtx { s, body_sz, small_sz, .. } = ctx;
        fill_rounded_rect(buffer, buf_w, buf_h, lx, ly, lw, lh, 8.0, pal.card);
        stroke_rounded_rect(buffer, buf_w, buf_h, lx, ly, lw, lh, 8.0, pal.border);

        if let Some(b) = lay.hits.iter().find(|h| h.hit == UiHit::Quran(QuranHit::BackToReader)) {
            fill_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, 6.0, pal.accent_soft);
            stroke_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, 6.0, pal.accent);
            draw_icon(buffer, buf_w, buf_h, UiIcon::ChevronLeft, b.x + (8.0 * s).round() as i32, b.y + (8.0 * s).round() as i32, (10.0 * s).round() as u32, pal.accent);
            draw_text(buffer, buf_w, buf_h, b.x + (22.0 * s).round() as i32, b.y + (6.0 * s).round() as i32, "Back to Reader", small_sz, pal.accent, true);
        }
        draw_text(buffer, buf_w, buf_h, lx + (158.0 * s).round() as i32, ly + (16.0 * s).round() as i32, "Bookmark Library — Click any ayah to open in Reader", body_sz, pal.fg, true);

        let area_x = lx + (14.0 * s).round() as i32;
        let area_y = ly + (46.0 * s).round() as i32;
        let area_w = lw.saturating_sub((28.0 * s).round() as u32);
        let area_h = lh.saturating_sub((56.0 * s).round() as u32);
        let card_h = (104.0 * s).round() as i32;
        let card_gap = (8.0 * s).round() as i32;
        let item_w = area_w.saturating_sub((10.0 * s).round() as u32);
        let ar_lib_sz = (16.0 * s).clamp(13.0, 26.0);
        let mut by = area_y - self.quran.lib_scroll.max(0.0) as i32;

        for &(s_num, a_num) in &self.vault.data.quran_bookmarks {
            if let Some(surah) = self.quran.surahs.iter().find(|su| su.num == s_num) {
                let a_idx = a_num.saturating_sub(1) as usize;
                if let Some(a) = surah.ayahs.get(a_idx) {
                    if by >= area_y && by + card_h <= area_y + area_h as i32 {
                        fill_rounded_rect(buffer, buf_w, buf_h, area_x, by, item_w, card_h as u32, 8.0, pal.card_inner);
                        stroke_rounded_rect(buffer, buf_w, buf_h, area_x, by, item_w, card_h as u32, 8.0, pal.border);

                        let hdr = format!("{} ({}:{})", surah.name_en, s_num, a_num);
                        draw_text_clipped(buffer, buf_w, buf_h, area_x + (12.0 * s).round() as i32, by + (7.0 * s).round() as i32, area_x + item_w as i32 - (165.0 * s).round() as i32, &hdr, small_sz, pal.bookmark, true);
                        draw_text(buffer, buf_w, buf_h, area_x + item_w as i32 - (155.0 * s).round() as i32, by + (7.0 * s).round() as i32, "Open in Reader", small_sz, pal.accent, false);
                        draw_text(buffer, buf_w, buf_h, area_x + item_w as i32 - (62.0 * s).round() as i32, by + (7.0 * s).round() as i32, "Remove", small_sz, pal.muted, false);

                        let ar_w = measure_shaped_text(&a.ar, ar_lib_sz);
                        let ar_x = (area_x + item_w as i32 - (12.0 * s).round() as i32 - ar_w.round() as i32).max(area_x + (12.0 * s).round() as i32);
                        draw_shaped_text_clipped(buffer, buf_w, buf_h, ar_x, by + (26.0 * s).round() as i32, area_x + item_w as i32 - (10.0 * s).round() as i32, area_y, area_y + area_h as i32, &a.ar, ar_lib_sz, pal.fg, true);

                        let tr = if self.quran.lang == QuranLang::Bn { &a.bn_trans } else { &a.en_trans };
                        draw_shaped_text_clipped(buffer, buf_w, buf_h, area_x + (12.0 * s).round() as i32, by + (56.0 * s).round() as i32, area_x + item_w as i32 - (12.0 * s).round() as i32, area_y, area_y + area_h as i32, tr, small_sz, pal.fg, false);

                        let tj = if self.quran.lang == QuranLang::Bn {
                            format!("তাফসীর: {}", surah.tafsir_for_ayah(a_idx, true))
                        } else {
                            format!("Tafsir: {}", surah.tafsir_for_ayah(a_idx, false))
                        };
                        draw_shaped_text_clipped(buffer, buf_w, buf_h, area_x + (12.0 * s).round() as i32, by + (78.0 * s).round() as i32, area_x + item_w as i32 - (12.0 * s).round() as i32, area_y, area_y + area_h as i32, &tj, small_sz, pal.muted, false);
                    }
                    by += card_h + card_gap;
                }
            }
        }
        let total_h = (self.vault.data.quran_bookmarks.len() as f32) * ((card_h + card_gap) as f32);
        let lib_sb_active = self.quran.drag_splitter == Some(QuranSplitter::Scrollbar(QuranScrollTarget::Library))
            || self.hovered_widget == Some(UiHit::Quran(QuranHit::DragScrollbar(QuranScrollTarget::Library)));
        draw_pane_scrollbar(
            buffer,
            buf_w,
            buf_h,
            area_x,
            area_y,
            area_w,
            area_h,
            self.quran.lib_scroll,
            total_h,
            pal.card_inner,
            if lib_sb_active { pal.accent } else { pal.muted },
            lib_sb_active,
        );
        if self.vault.data.quran_bookmarks.is_empty() {
            draw_text(buffer, buf_w, buf_h, area_x + (12.0 * s).round() as i32, area_y + (16.0 * s).round() as i32, "No bookmarked ayahs yet. Click any ayah in the reader and press Bookmark.", body_sz, pal.muted, false);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_quran_surah_dropdown(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        lay: &QuranLayout,
        pal: &DashboardPalette,
        s: f32,
        small_sz: f32,
    ) {
        // =====================================================================
        // 4. SCROLLABLE 37-SURAH DROPDOWN OVERLAY (DRAWN LAST)
        // =====================================================================
        if self.quran.dropdown_open {
            let dd_items: Vec<&QuranHitBox> = lay
                .hits
                .iter()
                .filter(|h| matches!(h.hit, UiHit::Quran(QuranHit::SurahOption(_))))
                .collect();
            if let (Some(first), Some(last)) = (dd_items.first(), dd_items.last()) {
                let menu_h = (last.y + last.h as i32 - first.y) as u32;
                fill_rounded_rect(buffer, buf_w, buf_h, first.x - 2, first.y - 2, first.w + 4, menu_h + 4, 7.0, pal.card);
                stroke_rounded_rect(buffer, buf_w, buf_h, first.x - 2, first.y - 2, first.w + 4, menu_h + 4, 7.0, pal.border);
                for h in &dd_items {
                    if let UiHit::Quran(QuranHit::SurahOption(idx)) = h.hit {
                        if let Some(su) = self.quran.surahs.get(idx) {
                            let is_cur = su.num == self.quran.active_surah;
                            let hovered = self.hovered_widget == Some(h.hit);
                            if is_cur {
                                fill_rounded_rect(buffer, buf_w, buf_h, h.x + 2, h.y + 1, h.w.saturating_sub(10), h.h.saturating_sub(2), 4.0, pal.accent_soft);
                            } else if hovered {
                                fill_rounded_rect(buffer, buf_w, buf_h, h.x + 2, h.y + 1, h.w.saturating_sub(10), h.h.saturating_sub(2), 4.0, pal.card_inner);
                            }
                            let lbl = format!("{}. {} ({})", su.num, su.name_en, su.meaning_en);
                            let tr = truncate_ellipsis(&lbl, (h.w as f32 - 22.0 * s).max(40.0), small_sz, is_cur);
                            draw_text_clipped(buffer, buf_w, buf_h, h.x + (8.0 * s).round() as i32, h.y + (6.0 * s).round() as i32, h.x + h.w as i32 - 12, &tr, small_sz, if is_cur { pal.accent } else { pal.fg }, is_cur);
                        }
                    }
                }
                let total_dd_h = self.quran.surahs.len() as f32 * first.h as f32;
                let scroll_dd = self.quran.dropdown_scroll as f32 * first.h as f32;
                draw_pane_scrollbar(buffer, buf_w, buf_h, first.x, first.y, first.w, menu_h, scroll_dd, total_dd_h, pal.card_inner, pal.muted, false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::PdfEngine;
    use crate::viewer::state::ReadingFilter;
    use std::path::PathBuf;

    fn save_argb_png(buf: &[u32], w: u32, h: u32, path: &std::path::Path) {
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for &px in buf {
            rgba.push(((px >> 16) & 0xFF) as u8);
            rgba.push(((px >> 8) & 0xFF) as u8);
            rgba.push((px & 0xFF) as u8);
            rgba.push(255);
        }
        let img = image::RgbaImage::from_raw(w, h, rgba).expect("valid rgba image");
        img.save(path).expect("save snapshot png");
    }

    #[test]
    fn snapshot_quran_landing_light_and_dark() {
        let Ok(out_dir) = std::env::var("MICROPDF_SNAPSHOT_DIR") else {
            return;
        };
        let Ok(engine) = PdfEngine::new() else {
            return;
        };
        let mut app = PdfViewerApp::new(&engine, None).expect("app");
        app.ui_skin = crate::viewer::theme::UiSkin::Distinct;
        app.landing_page_mode = LandingPageMode::QuranAmpara;
        app.vault.stealth_hidden = false;
        app.quran.active_surah = 108;
        app.recent_files = vec![
            PathBuf::from("C:/Docs/Holy-Quran-Hafs-Madina.pdf"),
            PathBuf::from("C:/Docs/Tafsir_Ibn_Kathir_Vol1.pdf"),
            PathBuf::from("C:/Docs/Tajweed_Rules_Summary.pdf"),
        ];

        let (w, h) = (1280u32, 960u32);
        let mut buf = vec![0u32; (w * h) as usize];

        app.reading_filter = ReadingFilter::Normal;
        app.render_frame_into_buffer(&mut buf, w, h, 1.0);
        save_argb_png(&buf, w, h, &PathBuf::from(&out_dir).join("quran_light_actual.png"));

        app.reading_filter = ReadingFilter::DarkInvert;
        app.render_frame_into_buffer(&mut buf, w, h, 1.0);
        save_argb_png(&buf, w, h, &PathBuf::from(&out_dir).join("quran_dark_actual.png"));
    }

    #[test]
    fn test_quran_scroll_clamp_bangla_callout_and_swap() {
        let Ok(engine) = PdfEngine::new() else {
            return;
        };
        let tmp_dir = std::env::temp_dir().join(format!("micropdf_quran_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let tmp_ini = tmp_dir.join("micropdf.ini");
        let mut app = PdfViewerApp::new(&engine, None).expect("app");
        app.ui_skin = crate::viewer::theme::UiSkin::Distinct;
        app.custom_session_ini_path = Some(tmp_ini.clone());
        app.quran.pane_slots = [QuranPaneKind::Arabic, QuranPaneKind::Translation, QuranPaneKind::Tafsir];
        app.landing_page_mode = LandingPageMode::QuranAmpara;
        assert!(app.should_show_quran_landing(), "Quran landing shows even with vault stealth hidden");

        // 0. Built-in open-licensed pack loads 37 surahs without external files
        app.ensure_quran_loaded();
        assert_eq!(app.quran.surahs.len(), 37);
        assert!(!app.quran.dataset_is_external);

        // Import an external pack containing Surah 78 with Bangla translation & Bangla Tafsir
        let mut ext_payload = String::from("S|78|النبإ|An-Naba|The Tidings|Makkah\n");
        for i in 1..=25u16 {
            ext_payload.push_str(&format!(
                "A|{i}|عَمَّ يَتَسَاءَلُونَ عَنِ النَّبَإِ الْعَظِيمِ|Of what are they asking one another? About the great news.|English tafsir commentary for verse {i} explaining the context and meaning in detail.|তারা একে অপরকে কিসের বিষয়ে জিজ্ঞাসা করছে? মহাসংবাদ সম্পর্কে যে বিষয়ে তারা মতবিরোধ করছে।|এই আয়াতে কিয়ামতের মহাসংবাদ এবং পুনরুত্থানের সত্যতা সম্পর্কে বিস্তারিত তাফসীর ও ব্যাখ্যা প্রদান করা হয়েছে যাতে পাঠক স্পষ্টভাবে বুঝতে পারেন।\n"
            ));
        }
        let ext_src = tmp_dir.join("custom_pack.txt");
        std::fs::write(&ext_src, &ext_payload).unwrap();
        assert_eq!(app.import_quran_dataset_from_path(&ext_src).expect("import pack"), 1);
        assert!(app.quran.dataset_is_external);

        app.quran.active_surah = 78; // Long surah for scrolling tests
        app.quran.lang = QuranLang::Bn;
        let surah = app.active_surah().cloned().expect("surah 78");

        // 1. Bangla Tafsir cards include Arabic ayah callouts & all lines wrap strictly inside max_w
        let area_w = 340u32;
        let max_allowed = (area_w as f32 - 64.0).max(80.0);
        let body_px = app.quran_body_px(1.0);
        let (bn_cards, _) = app.build_tafsir_cards(&surah, area_w, 0, 1.0);
        assert!(!bn_cards.is_empty());
        assert!(
            bn_cards.iter().any(|c| c.blocks.iter().any(|b| matches!(b, TafsirBlock::ArabicCallout(_)))),
            "Bangla Tafsir cards must prepend Arabic ayah callouts"
        );
        let (bn_cards_cached, _) = app.build_tafsir_cards(&surah, area_w, 0, 1.0);
        assert!(
            std::sync::Arc::ptr_eq(&bn_cards, &bn_cards_cached),
            "Repeated build_tafsir_cards calls with same layout params must hit the Arc cache"
        );
        let (tr_cards1, _) = app.build_translation_cards(&surah, area_w, 120, 1.0);
        let (tr_cards2, _) = app.build_translation_cards(&surah, area_w, 120, 1.0);
        assert!(
            std::sync::Arc::ptr_eq(&tr_cards1, &tr_cards2),
            "Repeated build_translation_cards calls with same layout params must hit the Arc cache"
        );
        for c in bn_cards.iter() {
            for b in &c.blocks {
                if let TafsirBlock::Paragraph(lines) = b {
                    for ln in lines {
                        assert!(
                            measure_shaped_text(ln, body_px) <= max_allowed + 1.0,
                            "Bangla line overflowed max_allowed={max_allowed}: {ln}"
                        );
                    }
                }
            }
        }

        // 2. Swappable 3-pane slots
        assert_eq!(
            app.quran.pane_slots,
            [QuranPaneKind::Arabic, QuranPaneKind::Translation, QuranPaneKind::Tafsir]
        );
        app.handle_quran_click(QuranHit::SwapPaneSlot(QuranPaneKind::Tafsir, 0));
        assert_eq!(app.quran.pane_slots[0], QuranPaneKind::Tafsir);
        assert_eq!(app.quran.pane_slots[2], QuranPaneKind::Arabic);

        // 3. Wheel & keyboard scrolling clamps cleanly within [0.0, max_scroll]
        let lay = app.layout_quran_landing(1280, 900, 56, 26, 1.0);
        let (tx, ty, tw, th) = lay.trans_rect.expect("trans rect");
        let (_, _, max_tr) = app.quran_pane_body_and_max_scroll(QuranPaneKind::Translation, (tx, ty, tw, th), &surah, 1.0);
        assert!(max_tr > 50.0);
        assert!(app.handle_quran_wheel(tx as f64 + 20.0, ty as f64 + 60.0, -50_000.0, 1280, 900, 56, 26, 1.0));
        assert!(
            (app.quran.tr_scroll - max_tr).abs() < 0.01,
            "Wheel scroll must clamp to max_tr={max_tr}, got {}",
            app.quran.tr_scroll
        );
        assert!(app.handle_quran_wheel(tx as f64 + 20.0, ty as f64 + 60.0, 50_000.0, 1280, 900, 56, 26, 1.0));
        assert_eq!(app.quran.tr_scroll, 0.0);

        app.quran.active_pane = QuranPaneKind::Translation;
        assert!(app.handle_quran_logical_key(
            &winit::keyboard::Key::Named(winit::keyboard::NamedKey::ArrowDown),
            1280,
            900,
            56,
            26,
            1.0,
        ));
        assert!(app.quran.tr_scroll > 0.0);

        // 4. Translation & Tafsir scrollbar hitboxes + drag-to-scroll
        let tr_sb = lay
            .hits
            .iter()
            .find(|h| h.hit == UiHit::Quran(QuranHit::DragScrollbar(QuranScrollTarget::Translation)))
            .expect("Translation scrollbar hitbox");
        let mid_x = tr_sb.x as f64 + (tr_sb.w as f64 * 0.5);
        let mid_y = tr_sb.y as f64 + (tr_sb.h as f64 * 0.5);
        assert_eq!(
            app.hit_test_quran_landing(mid_x, mid_y, 1280, 900, 56, 26, 1.0),
            Some(UiHit::Quran(QuranHit::DragScrollbar(QuranScrollTarget::Translation)))
        );
        app.handle_quran_splitter_drag(
            QuranSplitter::Scrollbar(QuranScrollTarget::Translation),
            mid_x,
            mid_y,
            1280,
            900,
            56,
            26,
            1.0,
        );
        assert!(app.quran.tr_scroll > max_tr * 0.25 && app.quran.tr_scroll < max_tr * 0.75);

        let tj_sb = lay
            .hits
            .iter()
            .find(|h| h.hit == UiHit::Quran(QuranHit::DragScrollbar(QuranScrollTarget::Tafsir)))
            .expect("Tafsir scrollbar hitbox");
        app.handle_quran_splitter_drag(
            QuranSplitter::Scrollbar(QuranScrollTarget::Tafsir),
            tj_sb.x as f64 + 4.0,
            tj_sb.y as f64 + tj_sb.h as f64,
            1280,
            900,
            56,
            26,
            1.0,
        );
        assert!(app.quran.tj_scroll > 50.0);

        // 5. Left Format Drawer Rail and Bottom Bar stay hidden on Quran Landing (reclaiming full width & height),
        //    and re-appear cleanly on open document tabs or when Help -> Bottom Bar in Today & Quran is enabled.
        let tmp_md = std::env::temp_dir().join(format!("micropdf_quran_tab_{}.md", std::process::id()));
        std::fs::write(&tmp_md, "# Note\nHello").unwrap();
        app.open_document_in_new_tab(tmp_md.clone()).expect("open md tab");
        assert_eq!(app.format_rail_width_px(1.0), 38, "Rail shows while viewing a document tab");
        assert!(app.status_bar_height_px(1.0) > 0, "Bottom bar shows while viewing a document tab");

        app.showing_landing_tab = true;
        assert_eq!(app.format_rail_width_px(1.0), 0, "Rail hidden on Quran Landing");
        assert_eq!(app.status_bar_height_px(1.0), 0, "Bottom bar hidden by default on Quran Landing");
        let lay_clean = app.layout_quran_landing(1280, 900, 56, 0, 1.0);
        assert!(
            lay_clean.left_drop_rect.0 < 30 && lay_clean.left_recent_rect.0 < 30,
            "Quran Landing reclaims left edge when rail is hidden, got {:?} / {:?}",
            lay_clean.left_drop_rect,
            lay_clean.left_recent_rect
        );

        app.show_bottom_bar_in_home_and_quran = true;
        assert!(app.status_bar_height_px(1.0) > 0, "Bottom bar shows when Help toggle is ON");
        let _ = std::fs::remove_file(&tmp_md);
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}

