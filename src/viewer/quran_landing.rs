//! Dual Landing Page & Offline Ampara (Juz 30) Quran Widget (`src/viewer/quran_landing.rs`).
//!
//! - When `landing_page_mode == Classic` or `vault_stealth_hidden == true`,
//!   falls back to the classic Drop-a-Document welcome card.
//! - Otherwise renders the 2-column layout: clean Drop-a-Document card on the left,
//!   and the compact-header, 3-landscape-section Ampara Reader + Bookmark Library on the right.

use super::bidi_shaper::{draw_shaped_text_clipped, measure_shaped_text};
use super::overlays::OverlayHit;
use super::render::fill_rect_clipped;
use super::state::*;
use super::theme::DashboardPalette;
use super::ui_draw::*;
use crate::prayer_times::now_civil;
use crate::quran_data::{QuranSurah, daily_surah_num, load_ampara_surahs, to_arabic_digits};

#[derive(Copy, Clone, Debug)]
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

fn build_wrapped_segments(
    items: &[(usize, String)],
    area_x: i32,
    area_w: u32,
    start_y: i32,
    line_h: i32,
    size_px: f32,
    rtl: bool,
) -> (Vec<SegmentLine>, i32) {
    let pad_x = 12i32;
    let max_w = (area_w as f32 - (pad_x * 2) as f32).max(60.0);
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
        if rtl {
            let mut rx = area_x + area_w as i32 - pad_x;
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
        } else {
            let mut lx = area_x + pad_x;
            for (ayah_idx, txt, w) in line {
                let wi = w.ceil().max(8.0) as u32;
                segs.push(SegmentLine {
                    ayah_idx,
                    text: txt,
                    x: lx,
                    y,
                    w: wi,
                    h: line_h as u32,
                });
                lx += wi as i32;
            }
        }
        y += line_h;
    }
    (segs, y)
}

impl<'a> PdfViewerApp<'a> {
    pub(super) fn should_show_quran_landing(&self) -> bool {
        self.landing_page_mode == LandingPageMode::QuranAmpara && !self.vault_stealth_hidden
    }

    pub(super) fn ensure_quran_loaded(&mut self) {
        if !self.quran_surahs.is_empty() {
            return;
        }
        self.quran_surahs = load_ampara_surahs();
        if self.quran_active_surah == 0 {
            let (y, m, d, _, _) = now_civil(self.vault_data.prayer.tz_offset_min);
            self.quran_active_surah = daily_surah_num(y, m, d, &self.quran_surahs);
        }
    }

    pub(super) fn drop_quran_if_unused(&mut self) {
        if !self.is_showing_landing_page() || !self.should_show_quran_landing() {
            if !self.quran_surahs.is_empty() {
                self.quran_surahs.clear();
                self.quran_surahs.shrink_to_fit();
            }
        }
    }

    fn quran_arabic_px(&self, s: f32) -> f32 {
        (self.quran_arabic_size * s).clamp(14.0, 48.0)
    }

    fn quran_body_px(&self, s: f32) -> f32 {
        ((self.quran_arabic_size * 0.62).clamp(10.0, 22.0) * s).clamp(10.0, 36.0)
    }

    fn daily_pick_num(&self) -> u8 {
        let (y, m, d, _, _) = now_civil(self.vault_data.prayer.tz_offset_min);
        daily_surah_num(y, m, d, &self.quran_surahs)
    }

    fn active_surah(&self) -> Option<&QuranSurah> {
        self.quran_surahs
            .iter()
            .find(|s| s.num == self.quran_active_surah)
            .or_else(|| self.quran_surahs.first())
    }

    fn is_ayah_bookmarked(&self, surah: u8, ayah_1based: u16) -> bool {
        self.vault_data.quran_bookmarks.contains(&(surah, ayah_1based))
    }

    fn layout_quran_landing(
        &self,
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) -> (Vec<QuranHitBox>, (i32, i32, u32, u32), (i32, i32, u32, u32)) {
        let s = sf as f32;
        let avail_h = buf_h.saturating_sub(top_bars_h + status_bar_h);
        let pad_x = (24.0 * s).round() as i32;
        let pad_y = (16.0 * s).round() as i32;
        let cw = buf_w.saturating_sub((pad_x * 2) as u32).min((1240.0 * s).round() as u32);
        let cx = ((buf_w.saturating_sub(cw)) / 2) as i32;
        let cy = top_bars_h as i32 + pad_y;
        let gap = (16.0 * s).round() as i32;

        let left_w = ((cw as i32 - gap) as f32 * 0.33).round().max(260.0) as u32;
        let right_x = cx + left_w as i32 + gap;
        let right_w = cw.saturating_sub(left_w + gap as u32);
        let card_h = avail_h.saturating_sub((pad_y * 2) as u32).max(320);

        let mut hits = Vec::new();

        // Left Drop Card buttons & recent files
        let l_pad = (18.0 * s).round() as i32;
        let btn_y = cy + (120.0 * s).round() as i32;
        let btn_h = (30.0 * s).round() as u32;
        let open_w = ((left_w as i32 - l_pad * 2 - 8) / 2).max(80) as u32;
        hits.push(QuranHitBox {
            x: cx + l_pad,
            y: btn_y,
            w: open_w,
            h: btn_h,
            hit: UiHit::Overlay(OverlayHit::WelcomeOpen),
        });
        hits.push(QuranHitBox {
            x: cx + l_pad + open_w as i32 + 8,
            y: btn_y,
            w: open_w,
            h: btn_h,
            hit: UiHit::Overlay(OverlayHit::WelcomeFavorites),
        });

        let rec_y0 = cy + (196.0 * s).round() as i32;
        let rec_h = (26.0 * s).round() as u32;
        for i in 0..self.recent_files.len().min(6) {
            let ry = rec_y0 + (i as i32) * (rec_h as i32 + 2);
            if ry + rec_h as i32 <= cy + card_h as i32 - 12 {
                hits.push(QuranHitBox {
                    x: cx + l_pad,
                    y: ry,
                    w: left_w.saturating_sub((l_pad * 2) as u32),
                    h: rec_h,
                    hit: UiHit::Overlay(OverlayHit::WelcomeRecent(i)),
                });
            }
        }

        // Right Quran Card: Compact Header (~62px total)
        let r_pad = (14.0 * s).round() as i32;
        let row1_y = cy + (10.0 * s).round() as i32;
        let row1_h = (26.0 * s).round() as u32;

        let font_btn_w = (26.0 * s).round() as u32;
        let bm_btn_w = (104.0 * s).round() as u32;
        let rnd_btn_w = (62.0 * s).round() as u32;
        let lang_w = (108.0 * s).round() as u32;

        let mut rx_cur = right_x + right_w as i32 - r_pad;
        rx_cur -= font_btn_w as i32;
        hits.push(QuranHitBox { x: rx_cur, y: row1_y, w: font_btn_w, h: row1_h, hit: UiHit::Quran(QuranHit::ArabicSize(2)) });
        rx_cur -= font_btn_w as i32 + 3;
        hits.push(QuranHitBox { x: rx_cur, y: row1_y, w: font_btn_w, h: row1_h, hit: UiHit::Quran(QuranHit::ArabicSize(-2)) });
        rx_cur -= bm_btn_w as i32 + 6;
        hits.push(QuranHitBox { x: rx_cur, y: row1_y, w: bm_btn_w, h: row1_h, hit: UiHit::Quran(QuranHit::ToggleLibrary) });
        rx_cur -= rnd_btn_w as i32 + 5;
        hits.push(QuranHitBox { x: rx_cur, y: row1_y, w: rnd_btn_w, h: row1_h, hit: UiHit::Quran(QuranHit::Random) });
        rx_cur -= lang_w as i32 + 6;
        let lw_each = lang_w / 3;
        hits.push(QuranHitBox { x: rx_cur, y: row1_y, w: lw_each, h: row1_h, hit: UiHit::Quran(QuranHit::Lang(QuranLang::En)) });
        hits.push(QuranHitBox { x: rx_cur + lw_each as i32, y: row1_y, w: lw_each, h: row1_h, hit: UiHit::Quran(QuranHit::Lang(QuranLang::Bn)) });
        hits.push(QuranHitBox { x: rx_cur + lw_each as i32 * 2, y: row1_y, w: lw_each, h: row1_h, hit: UiHit::Quran(QuranHit::Lang(QuranLang::Both)) });

        let label_w = (62.0 * s).round() as i32;
        let dd_x = right_x + r_pad + label_w;
        let dd_w = (rx_cur - 8 - dd_x).max(120) as u32;
        hits.push(QuranHitBox { x: dd_x, y: row1_y, w: dd_w, h: row1_h, hit: UiHit::Quran(QuranHit::SurahDropdown) });

        // Slim Row 2 (22px)
        let row2_y = row1_y + row1_h as i32 + (6.0 * s).round() as i32;
        let row2_h = (22.0 * s).round() as u32;
        if !self.quran_show_library {
            let nav_x = right_x + r_pad + (90.0 * s).round() as i32;
            hits.push(QuranHitBox { x: nav_x, y: row2_y, w: (22.0 * s).round() as u32, h: row2_h, hit: UiHit::Quran(QuranHit::PrevAyah) });
            hits.push(QuranHitBox { x: nav_x + (26.0 * s).round() as i32, y: row2_y, w: (22.0 * s).round() as u32, h: row2_h, hit: UiHit::Quran(QuranHit::NextAyah) });
            hits.push(QuranHitBox { x: nav_x + (54.0 * s).round() as i32, y: row2_y, w: (86.0 * s).round() as u32, h: row2_h, hit: UiHit::Quran(QuranHit::ToggleBookmarkSelected) });
            hits.push(QuranHitBox { x: right_x + right_w as i32 - r_pad - (100.0 * s).round() as i32, y: row2_y, w: (100.0 * s).round() as u32, h: row2_h, hit: UiHit::Quran(QuranHit::ReturnToday) });
        }

        // Body geometry
        let body_y = row2_y + row2_h as i32 + (10.0 * s).round() as i32;
        let body_h = (cy + card_h as i32 - body_y - (12.0 * s).round() as i32).max(200) as u32;
        let sec_gap = (10.0 * s).round() as i32;
        let sec_h = ((body_h as i32 - sec_gap * 2) / 3).max(64) as u32;

        if self.quran_show_library {
            hits.push(QuranHitBox {
                x: right_x + right_w as i32 - r_pad - (116.0 * s).round() as i32,
                y: body_y,
                w: (116.0 * s).round() as u32,
                h: (24.0 * s).round() as u32,
                hit: UiHit::Quran(QuranHit::BackToReader),
            });
            hits.push(QuranHitBox {
                x: right_x + r_pad,
                y: body_y + (34.0 * s).round() as i32,
                w: right_w.saturating_sub((r_pad * 2) as u32),
                h: body_h.saturating_sub((38.0 * s).round() as u32),
                hit: UiHit::Quran(QuranHit::LibraryScroll),
            });
        } else {
            let s1_y = body_y;
            let s2_y = body_y + sec_h as i32 + sec_gap;
            let s3_y = s2_y + sec_h as i32 + sec_gap;
            let sec_w = right_w.saturating_sub((r_pad * 2) as u32);
            hits.push(QuranHitBox { x: right_x + r_pad, y: s1_y, w: sec_w, h: sec_h, hit: UiHit::Quran(QuranHit::ArabicScroll) });
            hits.push(QuranHitBox { x: right_x + r_pad, y: s2_y, w: sec_w, h: sec_h, hit: UiHit::Quran(QuranHit::TransScroll) });
            hits.push(QuranHitBox { x: right_x + r_pad, y: s3_y, w: sec_w, h: sec_h, hit: UiHit::Quran(QuranHit::TafsirScroll) });
        }

        if self.quran_dropdown_open {
            let item_h = (22.0 * s).round() as u32;
            let max_vis = 12usize.min(self.quran_surahs.len());
            for i in 0..max_vis {
                hits.push(QuranHitBox {
                    x: dd_x,
                    y: row1_y + row1_h as i32 + 2 + (i as i32) * item_h as i32,
                    w: dd_w,
                    h: item_h,
                    hit: UiHit::Quran(QuranHit::SurahOption(i)),
                });
            }
        }

        (hits, (cx, cy, left_w, card_h), (right_x, cy, right_w, card_h))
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
        let pal = DashboardPalette::from_reading_filter(self.reading_filter);
        let s = sf as f32;
        fill_rect_clipped(buffer, buf_w, buf_h, 0, top_bars_h as i32, buf_w, buf_h.saturating_sub(top_bars_h + status_bar_h), pal.bg);

        let (hits, (lx, ly, lw, lh), (rx, ry, rw, rh)) = self.layout_quran_landing(buf_w, buf_h, top_bars_h, status_bar_h, sf);
        let rad = (12.0 * s).clamp(8.0, 16.0);
        let h2_sz = (13.0 * s).clamp(11.0, 22.0);
        let body_sz = (11.5 * s).clamp(10.0, 18.0);
        let small_sz = (10.0 * s).clamp(9.0, 16.0);

        // LEFT: Clean Drop-a-Document Card
        fill_rounded_rect(buffer, buf_w, buf_h, lx, ly, lw, lh, rad, pal.card);
        stroke_rounded_rect(buffer, buf_w, buf_h, lx, ly, lw, lh, rad, pal.border);

        let l_pad = (18.0 * s).round() as i32;
        let dz_h = (150.0 * s).round() as u32;
        draw_dashed_rect(buffer, buf_w, buf_h, lx + l_pad, ly + l_pad, lw.saturating_sub((l_pad * 2) as u32), dz_h, 5, 5, pal.border);

        let title = "Drop a document here to open";
        let tw = measure_text(title, h2_sz, true);
        draw_text(buffer, buf_w, buf_h, lx + ((lw as f32 - tw) * 0.5).round() as i32, ly + (44.0 * s).round() as i32, title, h2_sz, pal.fg, true);
        let sub = "Fast, local, and lightweight";
        let sw = measure_text(sub, small_sz, false);
        draw_text(buffer, buf_w, buf_h, lx + ((lw as f32 - sw) * 0.5).round() as i32, ly + (68.0 * s).round() as i32, sub, small_sz, pal.muted, false);

        for hb in &hits {
            match hb.hit {
                UiHit::Overlay(OverlayHit::WelcomeOpen) => {
                    fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 6.0, pal.accent);
                    let lbl = "Open (O)";
                    let w = measure_text(lbl, small_sz, true);
                    draw_text_vcenter(buffer, buf_w, buf_h, hb.x + ((hb.w as f32 - w) * 0.5).round() as i32, hb.y, hb.h, hb.x + hb.w as i32, lbl, small_sz, pal.accent_fg, true);
                }
                UiHit::Overlay(OverlayHit::WelcomeFavorites) => {
                    fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 6.0, pal.card_inner);
                    stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 6.0, pal.border);
                    let lbl = "Favorites (Ctrl+D)";
                    let w = measure_text(lbl, small_sz, false);
                    draw_text_vcenter(buffer, buf_w, buf_h, hb.x + ((hb.w as f32 - w) * 0.5).round() as i32, hb.y, hb.h, hb.x + hb.w as i32, lbl, small_sz, pal.fg, false);
                }
                UiHit::Overlay(OverlayHit::WelcomeRecent(idx)) => {
                    if let Some(path) = self.recent_files.get(idx) {
                        fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 5.0, pal.card_inner);
                        let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("document.pdf");
                        let short = truncate_ellipsis(fname, (hb.w as f32 - 16.0).max(20.0), body_sz, false);
                        draw_text_vcenter(buffer, buf_w, buf_h, hb.x + 8, hb.y, hb.h, hb.x + hb.w as i32 - 6, &short, body_sz, pal.fg, false);
                    }
                }
                _ => {}
            }
        }
        draw_text(buffer, buf_w, buf_h, lx + l_pad, ly + (176.0 * s).round() as i32, "Recent Files", small_sz, pal.muted, true);

        // RIGHT: Quran Ampara Widget
        fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, rad, pal.card);
        stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, rad, pal.border);

        let r_pad = (14.0 * s).round() as i32;
        draw_text(buffer, buf_w, buf_h, rx + r_pad, ry + (15.0 * s).round() as i32, "Ampara", body_sz, pal.accent, true);

        let daily_num = self.daily_pick_num();
        let surah_opt = self.active_surah();
        let surah_num = surah_opt.map(|s| s.num).unwrap_or(94);
        let surah_name = surah_opt.map(|s| format!("{}. {} ({})", s.num, s.name_en, s.meaning_en)).unwrap_or_default();
        let ayahs_len = surah_opt.map(|s| s.ayahs.len()).unwrap_or(0);
        let sel_idx = self.quran_selected_ayah.min(ayahs_len.saturating_sub(1));

        for hb in &hits {
            let UiHit::Quran(qh) = hb.hit else { continue };
            match qh {
                QuranHit::SurahDropdown => {
                    fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 5.0, pal.card_inner);
                    stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 5.0, pal.border);
                    let short = truncate_ellipsis(&surah_name, (hb.w as f32 - 22.0).max(40.0), small_sz, false);
                    draw_text_vcenter(buffer, buf_w, buf_h, hb.x + 8, hb.y, hb.h, hb.x + hb.w as i32 - 16, &short, small_sz, pal.fg, false);
                    draw_text_vcenter(buffer, buf_w, buf_h, hb.x + hb.w as i32 - 14, hb.y, hb.h, hb.x + hb.w as i32 - 4, "▾", small_sz, pal.muted, false);
                }
                QuranHit::Lang(l) => {
                    let active = self.quran_lang == l;
                    fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 4.0, if active { pal.accent } else { pal.card_inner });
                    let lbl = match l { QuranLang::En => "EN", QuranLang::Bn => "BN", QuranLang::Both => "Both" };
                    let w = measure_text(lbl, small_sz, active);
                    draw_text_vcenter(buffer, buf_w, buf_h, hb.x + ((hb.w as f32 - w) * 0.5).round() as i32, hb.y, hb.h, hb.x + hb.w as i32, lbl, small_sz, if active { pal.accent_fg } else { pal.muted }, active);
                }
                QuranHit::Random => {
                    fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 5.0, pal.card_inner);
                    stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 5.0, pal.border);
                    let w = measure_text("Random", small_sz, false);
                    draw_text_vcenter(buffer, buf_w, buf_h, hb.x + ((hb.w as f32 - w) * 0.5).round() as i32, hb.y, hb.h, hb.x + hb.w as i32, "Random", small_sz, pal.fg, false);
                }
                QuranHit::ToggleLibrary => {
                    let active = self.quran_show_library;
                    fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 5.0, if active { pal.bookmark } else { pal.card_inner });
                    stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 5.0, if active { pal.bookmark } else { pal.border });
                    let lbl = format!("Bookmarks ({})", self.vault_data.quran_bookmarks.len());
                    let w = measure_text(&lbl, small_sz, true);
                    draw_text_vcenter(buffer, buf_w, buf_h, hb.x + ((hb.w as f32 - w) * 0.5).round() as i32, hb.y, hb.h, hb.x + hb.w as i32, &lbl, small_sz, if active { pal.accent_fg } else { pal.bookmark }, true);
                }
                QuranHit::ArabicSize(d) => {
                    fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 5.0, pal.card_inner);
                    stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 5.0, pal.border);
                    let lbl = if d < 0 { "A-" } else { "A+" };
                    let w = measure_text(lbl, small_sz, false);
                    draw_text_vcenter(buffer, buf_w, buf_h, hb.x + ((hb.w as f32 - w) * 0.5).round() as i32, hb.y, hb.h, hb.x + hb.w as i32, lbl, small_sz, pal.muted, false);
                }
                QuranHit::PrevAyah | QuranHit::NextAyah => {
                    fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 4.0, pal.card_inner);
                    stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 4.0, pal.border);
                    let lbl = if qh == QuranHit::PrevAyah { "←" } else { "→" };
                    draw_text_vcenter(buffer, buf_w, buf_h, hb.x + 5, hb.y, hb.h, hb.x + hb.w as i32, lbl, small_sz, pal.fg, false);
                }
                QuranHit::ToggleBookmarkSelected => {
                    let is_bm = self.is_ayah_bookmarked(surah_num, (sel_idx + 1) as u16);
                    fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 4.0, if is_bm { pal.bookmark_soft } else { pal.card_inner });
                    stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 4.0, if is_bm { pal.bookmark } else { pal.border });
                    let lbl = if is_bm { "★ Bookmarked" } else { "☆ Bookmark" };
                    let w = measure_text(lbl, small_sz, is_bm);
                    draw_text_vcenter(buffer, buf_w, buf_h, hb.x + ((hb.w as f32 - w) * 0.5).round() as i32, hb.y, hb.h, hb.x + hb.w as i32, lbl, small_sz, if is_bm { pal.bookmark } else { pal.fg }, is_bm);
                }
                QuranHit::ReturnToday => {
                    let lbl = if surah_num == daily_num { "★ Today's Pick" } else { "Today's Surah" };
                    let col = if surah_num == daily_num { pal.muted } else { pal.accent };
                    draw_text_vcenter(buffer, buf_w, buf_h, hb.x, hb.y, hb.h, hb.x + hb.w as i32, lbl, small_sz, col, surah_num != daily_num);
                }
                QuranHit::BackToReader => {
                    fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 5.0, pal.card_inner);
                    stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 5.0, pal.border);
                    let w = measure_text("← Back to Reader", small_sz, true);
                    draw_text_vcenter(buffer, buf_w, buf_h, hb.x + ((hb.w as f32 - w) * 0.5).round() as i32, hb.y, hb.h, hb.x + hb.w as i32, "← Back to Reader", small_sz, pal.fg, true);
                }
                _ => {}
            }
        }

        if !self.quran_show_library {
            let row2_y = ry + (42.0 * s).round() as i32;
            let ayah_lbl = format!("Ayah {surah_num}:{}", sel_idx + 1);
            draw_text(buffer, buf_w, buf_h, rx + r_pad, row2_y + 4, &ayah_lbl, small_sz, pal.accent, true);

            // Draw the 3 Landscape Paragraph Sections
            if let Some(surah) = surah_opt {
                let ar_box = hits.iter().find(|h| h.hit == UiHit::Quran(QuranHit::ArabicScroll));
                let tr_box = hits.iter().find(|h| h.hit == UiHit::Quran(QuranHit::TransScroll));
                let tj_box = hits.iter().find(|h| h.hit == UiHit::Quran(QuranHit::TafsirScroll));

                let ar_sz = self.quran_arabic_px(s);
                let q_body_sz = self.quran_body_px(s);
                let q_body_lh = (q_body_sz * 1.55).round().max(16.0) as i32;

                if let Some(b) = ar_box {
                    let (inner_y, inner_h) = self.draw_quran_section_header(buffer, buf_w, buf_h, b, "ARABIC", &surah.name_ar, pal, small_sz, true);
                    let items: Vec<(usize, String)> = surah
                        .ayahs
                        .iter()
                        .enumerate()
                        .map(|(i, a)| {
                            let star = if self.is_ayah_bookmarked(surah.num, a.num) { "★" } else { "" };
                            (i, format!("{} ﴿{}﴾{}", a.ar, to_arabic_digits(a.num as usize), star))
                        })
                        .collect();
                    let line_h = (ar_sz * 1.65).round() as i32;
                    let (segs, _) = build_wrapped_segments(&items, b.x, b.w, inner_y - self.quran_ar_scroll.max(0.0) as i32, line_h, ar_sz, true);
                    for seg in segs {
                        if seg.y + seg.h as i32 > inner_y && seg.y < inner_y + inner_h as i32 {
                            if seg.ayah_idx == sel_idx {
                                fill_rounded_rect(buffer, buf_w, buf_h, seg.x - 2, seg.y, seg.w + 4, seg.h, 4.0, pal.accent_soft);
                            }
                            draw_shaped_text_clipped(buffer, buf_w, buf_h, seg.x, seg.y, b.x + b.w as i32 - 8, inner_y, inner_y + inner_h as i32, &seg.text, ar_sz, pal.fg, true);
                        }
                    }
                }

                let lang_lbl = match self.quran_lang { QuranLang::En => "English", QuranLang::Bn => "বাংলা", QuranLang::Both => "EN & বাংলা" };
                if let Some(b) = tr_box {
                    let (inner_y, inner_h) = self.draw_quran_section_header(buffer, buf_w, buf_h, b, "TRANSLATION", lang_lbl, pal, small_sz, false);
                    let items: Vec<(usize, String)> = surah
                        .ayahs
                        .iter()
                        .enumerate()
                        .map(|(i, a)| {
                            let star = if self.is_ayah_bookmarked(surah.num, a.num) { "★" } else { "" };
                            let txt = match self.quran_lang {
                                QuranLang::En => format!("[{}{}] {}", a.num, star, a.en_trans),
                                QuranLang::Bn => format!("[{}{}] {}", a.num, star, a.bn_trans),
                                QuranLang::Both => format!("[{}{}] {} ({})", a.num, star, a.en_trans, a.bn_trans),
                            };
                            (i, txt)
                        })
                        .collect();
                    let (segs, _) = build_wrapped_segments(&items, b.x, b.w, inner_y - self.quran_tr_scroll.max(0.0) as i32, q_body_lh, q_body_sz, false);
                    for seg in segs {
                        if seg.y + seg.h as i32 > inner_y && seg.y < inner_y + inner_h as i32 {
                            if seg.ayah_idx == sel_idx {
                                fill_rounded_rect(buffer, buf_w, buf_h, seg.x - 2, seg.y, seg.w + 4, seg.h, 4.0, pal.accent_soft);
                            }
                            draw_shaped_text_clipped(buffer, buf_w, buf_h, seg.x, seg.y, b.x + b.w as i32 - 8, inner_y, inner_y + inner_h as i32, &seg.text, q_body_sz, pal.fg, false);
                        }
                    }
                }

                if let Some(b) = tj_box {
                    let (inner_y, inner_h) = self.draw_quran_section_header(buffer, buf_w, buf_h, b, "TAFSIR / TORJOMA", lang_lbl, pal, small_sz, false);
                    let items: Vec<(usize, String)> = surah
                        .ayahs
                        .iter()
                        .enumerate()
                        .map(|(i, a)| {
                            let star = if self.is_ayah_bookmarked(surah.num, a.num) { "★" } else { "" };
                            let txt = match self.quran_lang {
                                QuranLang::En => format!("[{}{}] {}", a.num, star, a.en_tafsir),
                                QuranLang::Bn => format!("[{}{}] {}", a.num, star, a.bn_tafsir),
                                QuranLang::Both => format!("[{}{}] {} | {}", a.num, star, a.en_tafsir, a.bn_tafsir),
                            };
                            (i, txt)
                        })
                        .collect();
                    let (segs, _) = build_wrapped_segments(&items, b.x, b.w, inner_y - self.quran_tj_scroll.max(0.0) as i32, q_body_lh, q_body_sz, false);
                    for seg in segs {
                        if seg.y + seg.h as i32 > inner_y && seg.y < inner_y + inner_h as i32 {
                            if seg.ayah_idx == sel_idx {
                                fill_rounded_rect(buffer, buf_w, buf_h, seg.x - 2, seg.y, seg.w + 4, seg.h, 4.0, pal.accent_soft);
                            }
                            draw_shaped_text_clipped(buffer, buf_w, buf_h, seg.x, seg.y, b.x + b.w as i32 - 8, inner_y, inner_y + inner_h as i32, &seg.text, q_body_sz, pal.muted, false);
                        }
                    }
                }
            }
        } else {
            // Bookmark Library View
            let body_y = ry + (74.0 * s).round() as i32;
            draw_text(buffer, buf_w, buf_h, rx + r_pad, body_y, "Bookmark Library — Click any saved ayah to open", h2_sz, pal.fg, true);
            if let Some(area) = hits.iter().find(|h| h.hit == UiHit::Quran(QuranHit::LibraryScroll)) {
                let mut by = area.y - self.quran_lib_scroll.max(0.0) as i32;
                let card_h = (82.0 * s).round() as i32;
                for &(s_num, a_num) in &self.vault_data.quran_bookmarks {
                    if let Some(surah) = self.quran_surahs.iter().find(|s| s.num == s_num) {
                        if let Some(a) = surah.ayahs.get(a_num.saturating_sub(1) as usize) {
                            if by + card_h > area.y && by < area.y + area.h as i32 {
                                let cy_draw = by.max(area.y);
                                let ch_draw = (by + card_h).min(area.y + area.h as i32) - cy_draw;
                                if ch_draw > 24 {
                                    fill_rounded_rect(buffer, buf_w, buf_h, area.x, cy_draw, area.w, ch_draw as u32, 8.0, pal.card_inner);
                                    stroke_rounded_rect(buffer, buf_w, buf_h, area.x, cy_draw, area.w, ch_draw as u32, 8.0, pal.border);
                                    if by >= area.y {
                                        let hdr = format!("{} ({}:{})", surah.name_en, s_num, a_num);
                                        draw_text_clipped(buffer, buf_w, buf_h, area.x + 12, by + 6, area.x + area.w as i32 - 80, &hdr, small_sz, pal.bookmark, true);
                                        draw_text(buffer, buf_w, buf_h, area.x + area.w as i32 - 64, by + 6, "Remove", small_sz, pal.muted, false);
                                    }
                                    if by + 24 >= area.y && by + 44 <= area.y + area.h as i32 {
                                        draw_shaped_text_clipped(buffer, buf_w, buf_h, area.x + 12, by + 24, area.x + area.w as i32 - 12, area.y, area.y + area.h as i32, &a.ar, 16.0, pal.fg, true);
                                    }
                                    if by + 48 >= area.y && by + 68 <= area.y + area.h as i32 {
                                        let tr = if self.quran_lang == QuranLang::Bn { &a.bn_trans } else { &a.en_trans };
                                        draw_shaped_text_clipped(buffer, buf_w, buf_h, area.x + 12, by + 48, area.x + area.w as i32 - 12, area.y, area.y + area.h as i32, tr, small_sz, pal.muted, false);
                                    }
                                }
                            }
                            by += card_h + 8;
                        }
                    }
                }
                if self.vault_data.quran_bookmarks.is_empty() {
                    draw_text(buffer, buf_w, buf_h, area.x + 12, area.y + 16, "No bookmarked ayahs yet. Click any ayah in the reader and press Bookmark.", body_sz, pal.muted, false);
                }
            }
        }

        // Surah Dropdown overlay (drawn last so it sits on top)
        if self.quran_dropdown_open {
            for hb in hits.iter().filter(|h| matches!(h.hit, UiHit::Quran(QuranHit::SurahOption(_)))) {
                if let UiHit::Quran(QuranHit::SurahOption(i)) = hb.hit {
                    if let Some(s_item) = self.quran_surahs.get(i) {
                        fill_rect_clipped(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, if s_item.num == surah_num { pal.accent_soft } else { pal.card_inner });
                        let lbl = format!("{}. {} ({}){}", s_item.num, s_item.name_en, s_item.meaning_en, if s_item.num == daily_num { " ★" } else { "" });
                        let short = truncate_ellipsis(&lbl, (hb.w as f32 - 12.0).max(40.0), small_sz, false);
                        draw_text_vcenter(buffer, buf_w, buf_h, hb.x + 8, hb.y, hb.h, hb.x + hb.w as i32 - 4, &short, small_sz, pal.fg, s_item.num == surah_num);
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_quran_section_header(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        b: &QuranHitBox,
        title: &str,
        right_lbl: &str,
        pal: DashboardPalette,
        small_sz: f32,
        right_is_arabic: bool,
    ) -> (i32, u32) {
        fill_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, 8.0, pal.card_inner);
        stroke_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, 8.0, pal.border);
        let hdr_h = 24u32;
        fill_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, hdr_h, 6.0, pal.card);
        draw_text_vcenter(buffer, buf_w, buf_h, b.x + 10, b.y, hdr_h, b.x + b.w as i32 - 120, title, small_sz, pal.muted, true);
        if right_is_arabic {
            let rw = measure_shaped_text(right_lbl, 13.0);
            draw_shaped_text_clipped(buffer, buf_w, buf_h, b.x + b.w as i32 - 10 - rw.round() as i32, b.y + 3, b.x + b.w as i32 - 6, b.y, b.y + hdr_h as i32, right_lbl, 13.0, pal.accent, true);
        } else {
            let rw = measure_text(right_lbl, small_sz, false);
            draw_text_vcenter(buffer, buf_w, buf_h, b.x + b.w as i32 - 10 - rw.round() as i32, b.y, hdr_h, b.x + b.w as i32 - 4, right_lbl, small_sz, pal.accent, false);
        }
        (b.y + hdr_h as i32 + 4, b.h.saturating_sub(hdr_h + 6))
    }

    pub(super) fn hit_test_quran_landing(&self, mx: f64, my: f64, buf_w: u32, buf_h: u32, top_bars_h: u32, status_bar_h: u32, sf: f64) -> Option<UiHit> {
        let (hits, _, _) = self.layout_quran_landing(buf_w, buf_h, top_bars_h, status_bar_h, sf);
        // Check dropdown items first if open
        if self.quran_dropdown_open {
            for hb in hits.iter().filter(|h| matches!(h.hit, UiHit::Quran(QuranHit::SurahOption(_)))) {
                if mx >= hb.x as f64 && mx < (hb.x + hb.w as i32) as f64 && my >= hb.y as f64 && my < (hb.y + hb.h as i32) as f64 {
                    return Some(hb.hit);
                }
            }
        }
        for hb in hits.iter().rev() {
            if matches!(hb.hit, UiHit::Quran(QuranHit::SurahOption(_))) {
                continue;
            }
            if mx >= hb.x as f64 && mx < (hb.x + hb.w as i32) as f64 && my >= hb.y as f64 && my < (hb.y + hb.h as i32) as f64 {
                // If inside one of the 3 reader panes, resolve exact clicked ayah
                if let UiHit::Quran(pane @ (QuranHit::ArabicScroll | QuranHit::TransScroll | QuranHit::TafsirScroll)) = hb.hit {
                    if let Some(ayah_idx) = self.hit_test_quran_ayah_in_pane(mx, my, hb, pane, sf) {
                        return Some(UiHit::Quran(QuranHit::SelectAyah(ayah_idx)));
                    }
                }
                if hb.hit == UiHit::Quran(QuranHit::LibraryScroll) {
                    let card_h = (82.0 * sf as f32).round() as i32 + 8;
                    let rel_y = (my as i32 - hb.y + self.quran_lib_scroll.max(0.0) as i32).max(0);
                    let idx = (rel_y / card_h) as usize;
                    if idx < self.vault_data.quran_bookmarks.len() {
                        if mx >= (hb.x + hb.w as i32 - 76) as f64 && (rel_y % card_h) < 26 {
                            return Some(UiHit::Quran(QuranHit::RemoveBookmark(idx)));
                        }
                        return Some(UiHit::Quran(QuranHit::OpenBookmark(idx)));
                    }
                }
                return Some(hb.hit);
            }
        }
        None
    }

    fn hit_test_quran_ayah_in_pane(&self, mx: f64, my: f64, b: &QuranHitBox, pane: QuranHit, sf: f64) -> Option<usize> {
        let s = sf as f32;
        let surah = self.active_surah()?;
        let ar_sz = self.quran_arabic_px(s);
        let q_body_sz = self.quran_body_px(s);
        let q_body_lh = (q_body_sz * 1.55).round().max(16.0) as i32;
        let inner_y = b.y + 28;
        let (items, line_h, size_px, scroll, rtl) = match pane {
            QuranHit::ArabicScroll => (
                surah.ayahs.iter().enumerate().map(|(i, a)| {
                    let star = if self.is_ayah_bookmarked(surah.num, a.num) { "★" } else { "" };
                    (i, format!("{} ﴿{}﴾{}", a.ar, to_arabic_digits(a.num as usize), star))
                }).collect::<Vec<_>>(),
                (ar_sz * 1.65).round() as i32,
                ar_sz,
                self.quran_ar_scroll,
                true,
            ),
            QuranHit::TransScroll => (
                surah.ayahs.iter().enumerate().map(|(i, a)| {
                    let star = if self.is_ayah_bookmarked(surah.num, a.num) { "★" } else { "" };
                    let txt = match self.quran_lang {
                        QuranLang::En => format!("[{}{}] {}", a.num, star, a.en_trans),
                        QuranLang::Bn => format!("[{}{}] {}", a.num, star, a.bn_trans),
                        QuranLang::Both => format!("[{}{}] {} ({})", a.num, star, a.en_trans, a.bn_trans),
                    };
                    (i, txt)
                }).collect::<Vec<_>>(),
                q_body_lh,
                q_body_sz,
                self.quran_tr_scroll,
                false,
            ),
            QuranHit::TafsirScroll => (
                surah.ayahs.iter().enumerate().map(|(i, a)| {
                    let star = if self.is_ayah_bookmarked(surah.num, a.num) { "★" } else { "" };
                    let txt = match self.quran_lang {
                        QuranLang::En => format!("[{}{}] {}", a.num, star, a.en_tafsir),
                        QuranLang::Bn => format!("[{}{}] {}", a.num, star, a.bn_tafsir),
                        QuranLang::Both => format!("[{}{}] {} | {}", a.num, star, a.en_tafsir, a.bn_tafsir),
                    };
                    (i, txt)
                }).collect::<Vec<_>>(),
                q_body_lh,
                q_body_sz,
                self.quran_tj_scroll,
                false,
            ),
            _ => return None,
        };
        let (segs, _) = build_wrapped_segments(&items, b.x, b.w, inner_y - scroll.max(0.0) as i32, line_h, size_px, rtl);
        for seg in segs {
            if mx >= seg.x as f64 && mx <= (seg.x + seg.w as i32) as f64 && my >= seg.y as f64 && my <= (seg.y + seg.h as i32) as f64 {
                return Some(seg.ayah_idx);
            }
        }
        None
    }

    pub(super) fn handle_quran_click(&mut self, hit: QuranHit) {
        match hit {
            QuranHit::SurahDropdown => {
                self.quran_dropdown_open = !self.quran_dropdown_open;
            }
            QuranHit::SurahOption(idx) => {
                if let Some(s) = self.quran_surahs.get(idx) {
                    self.quran_active_surah = s.num;
                    self.quran_selected_ayah = 0;
                    self.quran_ar_scroll = 0.0;
                    self.quran_tr_scroll = 0.0;
                    self.quran_tj_scroll = 0.0;
                    self.quran_show_library = false;
                }
                self.quran_dropdown_open = false;
            }
            QuranHit::Lang(l) => {
                self.quran_lang = l;
            }
            QuranHit::Random => {
                if !self.quran_surahs.is_empty() {
                    let seed = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.subsec_nanos() as usize)
                        .unwrap_or(7);
                    let next_idx = seed % self.quran_surahs.len();
                    self.quran_active_surah = self.quran_surahs[next_idx].num;
                    self.quran_selected_ayah = 0;
                    self.quran_ar_scroll = 0.0;
                    self.quran_tr_scroll = 0.0;
                    self.quran_tj_scroll = 0.0;
                    self.quran_show_library = false;
                }
                self.quran_dropdown_open = false;
            }
            QuranHit::ToggleLibrary => {
                self.quran_show_library = !self.quran_show_library;
                self.quran_dropdown_open = false;
            }
            QuranHit::BackToReader => {
                self.quran_show_library = false;
            }
            QuranHit::ArabicSize(delta) => {
                self.quran_arabic_size = (self.quran_arabic_size + delta as f32).clamp(15.0, 30.0);
            }
            QuranHit::PrevAyah => {
                self.quran_selected_ayah = self.quran_selected_ayah.saturating_sub(1);
            }
            QuranHit::NextAyah => {
                let len = self.active_surah().map(|s| s.ayahs.len()).unwrap_or(1);
                if self.quran_selected_ayah + 1 < len {
                    self.quran_selected_ayah += 1;
                }
            }
            QuranHit::SelectAyah(idx) => {
                self.quran_selected_ayah = idx;
                self.quran_dropdown_open = false;
            }
            QuranHit::ToggleBookmarkSelected => {
                let s_num = self.active_surah().map(|s| s.num).unwrap_or(94);
                let a_num = (self.quran_selected_ayah + 1) as u16;
                if let Some(pos) = self.vault_data.quran_bookmarks.iter().position(|&x| x == (s_num, a_num)) {
                    self.vault_data.quran_bookmarks.remove(pos);
                } else {
                    self.vault_data.quran_bookmarks.push((s_num, a_num));
                }
                self.save_vault();
            }
            QuranHit::OpenBookmark(idx) => {
                if let Some(&(s_num, a_num)) = self.vault_data.quran_bookmarks.get(idx) {
                    self.quran_active_surah = s_num;
                    self.quran_selected_ayah = a_num.saturating_sub(1) as usize;
                    self.quran_show_library = false;
                }
            }
            QuranHit::RemoveBookmark(idx) => {
                if idx < self.vault_data.quran_bookmarks.len() {
                    self.vault_data.quran_bookmarks.remove(idx);
                    self.save_vault();
                }
            }
            QuranHit::ReturnToday => {
                self.quran_active_surah = self.daily_pick_num();
                self.quran_selected_ayah = 0;
                self.quran_ar_scroll = 0.0;
                self.quran_tr_scroll = 0.0;
                self.quran_tj_scroll = 0.0;
            }
            _ => {}
        }
        self.request_redraw();
    }

    pub(super) fn handle_quran_wheel(&mut self, mx: f64, my: f64, delta_y: f32, buf_w: u32, buf_h: u32, top_bars_h: u32, status_bar_h: u32, sf: f64) -> bool {
        let (hits, _, _) = self.layout_quran_landing(buf_w, buf_h, top_bars_h, status_bar_h, sf);
        let step = -delta_y * 24.0;
        for hb in &hits {
            if mx >= hb.x as f64 && mx < (hb.x + hb.w as i32) as f64 && my >= hb.y as f64 && my < (hb.y + hb.h as i32) as f64 {
                match hb.hit {
                    UiHit::Quran(QuranHit::ArabicScroll) => {
                        self.quran_ar_scroll = (self.quran_ar_scroll + step).max(0.0);
                        self.request_redraw();
                        return true;
                    }
                    UiHit::Quran(QuranHit::TransScroll) => {
                        self.quran_tr_scroll = (self.quran_tr_scroll + step).max(0.0);
                        self.request_redraw();
                        return true;
                    }
                    UiHit::Quran(QuranHit::TafsirScroll) => {
                        self.quran_tj_scroll = (self.quran_tj_scroll + step).max(0.0);
                        self.request_redraw();
                        return true;
                    }
                    UiHit::Quran(QuranHit::LibraryScroll) => {
                        self.quran_lib_scroll = (self.quran_lib_scroll + step).max(0.0);
                        self.request_redraw();
                        return true;
                    }
                    _ => {}
                }
            }
        }
        false
    }
}
