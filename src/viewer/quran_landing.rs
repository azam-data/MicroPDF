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

const BISMILLAH: &str = "بِسْمِ اللَّهِ الرَّحْمَٰنِ الرَّحِيمِ";
const DROPDOWN_MAX_VIS: usize = 12;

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

fn draw_pane_scrollbar(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    area_x: i32,
    area_y: i32,
    area_w: u32,
    area_h: u32,
    scroll: f32,
    content_h: f32,
    color: u32,
) {
    let view_h = area_h as f32;
    if content_h <= view_h + 2.0 || view_h < 24.0 {
        return;
    }
    let bar_w = 4u32;
    let bx = area_x + area_w as i32 - bar_w as i32 - 3;
    let thumb_h = ((view_h / content_h) * view_h).clamp(18.0, view_h - 6.0);
    let max_scroll = (content_h - view_h).max(1.0);
    let ratio = (scroll / max_scroll).clamp(0.0, 1.0);
    let by = area_y + ((view_h - thumb_h) * ratio).round() as i32;
    fill_rounded_rect(buffer, buf_w, buf_h, bx, by, bar_w, thumb_h.round() as u32, 2.0, color);
}

fn build_wrapped_segments(
    items: &[(usize, String)],
    area_x: i32,
    area_w: u32,
    start_y: i32,
    line_h: i32,
    size_px: f32,
    pad_x: i32,
    rtl: bool,
) -> (Vec<SegmentLine>, i32) {
    let max_w = (area_w as f32 - (pad_x * 2 + 8) as f32).max(60.0);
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
            let mut rx = area_x + area_w as i32 - pad_x - 6;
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

    fn build_pane_segments(
        &self,
        surah: &QuranSurah,
        pane: QuranHit,
        area_x: i32,
        area_w: u32,
        inner_y: i32,
        scroll: f32,
        s: f32,
    ) -> (Vec<SegmentLine>, Option<i32>, i32) {
        let pad_x = (12.0 * s).round() as i32;
        let ar_sz = self.quran_arabic_px(s);
        let q_body_sz = self.quran_body_px(s);
        let q_body_lh = (q_body_sz * 1.58).round().max(16.0) as i32;

        match pane {
            QuranHit::ArabicScroll => {
                let bismillah_h = (ar_sz * 1.55).round() as i32;
                let items: Vec<(usize, String)> = surah
                    .ayahs
                    .iter()
                    .enumerate()
                    .map(|(i, a)| (i, format!("{} ﴿{}﴾", a.ar, to_arabic_digits(a.num as usize))))
                    .collect();
                let line_h = (ar_sz * 1.72).round() as i32;
                let start_y = inner_y + bismillah_h - scroll.max(0.0) as i32;
                let (segs, end_y) = build_wrapped_segments(&items, area_x, area_w, start_y, line_h, ar_sz, pad_x, true);
                let total_h = (end_y - (inner_y - scroll.max(0.0) as i32)).max(0);
                (segs, None, total_h)
            }
            QuranHit::TransScroll => {
                let start_y = inner_y - scroll.max(0.0) as i32;
                match self.quran_lang {
                    QuranLang::En => {
                        let items: Vec<(usize, String)> = surah
                            .ayahs
                            .iter()
                            .enumerate()
                            .map(|(i, a)| (i, format!("[{}] {}", a.num, a.en_trans)))
                            .collect();
                        let (segs, end_y) = build_wrapped_segments(&items, area_x, area_w, start_y, q_body_lh, q_body_sz, pad_x, false);
                        (segs, None, (end_y - start_y).max(0))
                    }
                    QuranLang::Bn => {
                        let items: Vec<(usize, String)> = surah
                            .ayahs
                            .iter()
                            .enumerate()
                            .map(|(i, a)| (i, format!("[{}] {}", a.num, a.bn_trans)))
                            .collect();
                        let (segs, end_y) = build_wrapped_segments(&items, area_x, area_w, start_y, q_body_lh, q_body_sz, pad_x, false);
                        (segs, None, (end_y - start_y).max(0))
                    }
                    QuranLang::Both => {
                        let en_items: Vec<(usize, String)> = surah
                            .ayahs
                            .iter()
                            .enumerate()
                            .map(|(i, a)| (i, format!("[{}] {}", a.num, a.en_trans)))
                            .collect();
                        let (mut segs, mid_y) = build_wrapped_segments(&en_items, area_x, area_w, start_y, q_body_lh, q_body_sz, pad_x, false);
                        let div_y = mid_y + (6.0 * s).round() as i32;
                        let bn_items: Vec<(usize, String)> = surah
                            .ayahs
                            .iter()
                            .enumerate()
                            .map(|(i, a)| (i, format!("[{}] {}", a.num, a.bn_trans)))
                            .collect();
                        let (bn_segs, end_y) = build_wrapped_segments(&bn_items, area_x, area_w, div_y + (8.0 * s).round() as i32, q_body_lh, q_body_sz, pad_x, false);
                        segs.extend(bn_segs);
                        (segs, Some(div_y), (end_y - start_y).max(0))
                    }
                }
            }
            QuranHit::TafsirScroll => {
                let start_y = inner_y - scroll.max(0.0) as i32;
                let fmt_groups = |is_bn: bool| -> Vec<(usize, String)> {
                    surah
                        .tafsir_groups(is_bn)
                        .into_iter()
                        .map(|(st, en, txt)| {
                            let a_st = surah.ayahs.get(st).map(|a| a.num).unwrap_or(st as u16 + 1);
                            let a_en = surah.ayahs.get(en).map(|a| a.num).unwrap_or(en as u16 + 1);
                            let tag = if a_st == a_en {
                                format!("[{a_st}]")
                            } else {
                                format!("[{a_st}-{a_en}]")
                            };
                            (st, format!("{tag} {txt}"))
                        })
                        .collect()
                };
                match self.quran_lang {
                    QuranLang::En => {
                        let items = fmt_groups(false);
                        let (segs, end_y) = build_wrapped_segments(&items, area_x, area_w, start_y, q_body_lh, q_body_sz, pad_x, false);
                        (segs, None, (end_y - start_y).max(0))
                    }
                    QuranLang::Bn => {
                        let items = fmt_groups(true);
                        let (segs, end_y) = build_wrapped_segments(&items, area_x, area_w, start_y, q_body_lh, q_body_sz, pad_x, false);
                        (segs, None, (end_y - start_y).max(0))
                    }
                    QuranLang::Both => {
                        let en_items = fmt_groups(false);
                        let (mut segs, mid_y) = build_wrapped_segments(&en_items, area_x, area_w, start_y, q_body_lh, q_body_sz, pad_x, false);
                        let div_y = mid_y + (6.0 * s).round() as i32;
                        let bn_items = fmt_groups(true);
                        let (bn_segs, end_y) = build_wrapped_segments(&bn_items, area_x, area_w, div_y + (8.0 * s).round() as i32, q_body_lh, q_body_sz, pad_x, false);
                        segs.extend(bn_segs);
                        (segs, Some(div_y), (end_y - start_y).max(0))
                    }
                }
            }
            _ => (Vec::new(), None, 0),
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
        if !self.quran_pending_sync_scroll || self.quran_show_library {
            return;
        }
        self.quran_pending_sync_scroll = false;
        let Some(surah) = self.active_surah().cloned() else {
            return;
        };
        let s = sf as f32;
        let hdr_h = (24.0 * s).round() as i32;
        let sel_idx = self.quran_selected_ayah.min(surah.ayahs.len().saturating_sub(1));
        let (hits, _, _) = self.layout_quran_landing(buf_w, buf_h, top_bars_h, status_bar_h, sf);

        for pane in [QuranHit::ArabicScroll, QuranHit::TransScroll, QuranHit::TafsirScroll] {
            if let Some(b) = hits.iter().find(|h| h.hit == UiHit::Quran(pane)) {
                let inner_y = b.y + hdr_h + (4.0 * s).round() as i32;
                let inner_h = b.h.saturating_sub(hdr_h as u32 + (6.0 * s).round() as u32) as i32;
                let (segs, _, _) = self.build_pane_segments(&surah, pane, b.x, b.w, inner_y, 0.0, s);
                let target_idx = if pane == QuranHit::TafsirScroll {
                    surah.tafsir_group_start(sel_idx, self.quran_lang == QuranLang::Bn)
                } else {
                    sel_idx
                };
                if let Some(first) = segs.iter().find(|sg| sg.ayah_idx == target_idx) {
                    let rel_y = (first.y - inner_y).max(0);
                    let cur_scroll = match pane {
                        QuranHit::ArabicScroll => self.quran_ar_scroll,
                        QuranHit::TransScroll => self.quran_tr_scroll,
                        _ => self.quran_tj_scroll,
                    };
                    let target = if (rel_y as f32) < cur_scroll
                        || (rel_y as f32 + first.h as f32) > cur_scroll + inner_h as f32
                    {
                        (rel_y as f32 - (12.0 * s)).max(0.0)
                    } else {
                        cur_scroll
                    };
                    match pane {
                        QuranHit::ArabicScroll => self.quran_ar_scroll = target,
                        QuranHit::TransScroll => self.quran_tr_scroll = target,
                        _ => self.quran_tj_scroll = target,
                    }
                }
            }
        }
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
        let cw = buf_w.saturating_sub((pad_x * 2) as u32).min((1260.0 * s).round() as u32);
        let cx = ((buf_w.saturating_sub(cw)) / 2) as i32;
        let cy = top_bars_h as i32 + pad_y;
        let gap = (16.0 * s).round() as i32;

        let left_w = ((cw as i32 - gap) as f32 * 0.33).round().max(260.0 * s) as u32;
        let right_x = cx + left_w as i32 + gap;
        let right_w = cw.saturating_sub(left_w + gap as u32);
        let card_h = avail_h.saturating_sub((pad_y * 2) as u32).max((340.0 * s).round() as u32);

        let mut hits = Vec::new();

        // Left Drop Card buttons & recent files
        let l_pad = (18.0 * s).round() as i32;
        let btn_y = cy + (132.0 * s).round() as i32;
        let btn_h = (30.0 * s).round() as u32;
        let open_w = ((left_w as i32 - l_pad * 2 - (8.0 * s).round() as i32) / 2).max(80) as u32;
        hits.push(QuranHitBox {
            x: cx + l_pad,
            y: btn_y,
            w: open_w,
            h: btn_h,
            hit: UiHit::Overlay(OverlayHit::WelcomeOpen),
        });
        hits.push(QuranHitBox {
            x: cx + l_pad + open_w as i32 + (8.0 * s).round() as i32,
            y: btn_y,
            w: open_w,
            h: btn_h,
            hit: UiHit::Overlay(OverlayHit::WelcomeFavorites),
        });

        let rec_y0 = cy + (210.0 * s).round() as i32;
        let rec_h = (28.0 * s).round() as u32;
        for i in 0..self.recent_files.len().min(7) {
            let ry = rec_y0 + (i as i32) * (rec_h as i32 + (4.0 * s).round() as i32);
            if ry + rec_h as i32 <= cy + card_h as i32 - (14.0 * s).round() as i32 {
                hits.push(QuranHitBox {
                    x: cx + l_pad,
                    y: ry,
                    w: left_w.saturating_sub((l_pad * 2) as u32),
                    h: rec_h,
                    hit: UiHit::Overlay(OverlayHit::WelcomeRecent(i)),
                });
            }
        }

        // Right Quran Card: Compact Header
        let r_pad = (14.0 * s).round() as i32;
        let row1_y = cy + (10.0 * s).round() as i32;
        let row1_h = (26.0 * s).round() as u32;

        let font_btn_w = (26.0 * s).round() as u32;
        let bm_btn_w = (108.0 * s).round() as u32;
        let rnd_btn_w = (62.0 * s).round() as u32;
        let lang_w = (120.0 * s).round() as u32;
        let sm_gap = (5.0 * s).round() as i32;

        let mut rx_cur = right_x + right_w as i32 - r_pad;
        rx_cur -= font_btn_w as i32;
        hits.push(QuranHitBox { x: rx_cur, y: row1_y, w: font_btn_w, h: row1_h, hit: UiHit::Quran(QuranHit::ArabicSize(2)) });
        rx_cur -= font_btn_w as i32 + (3.0 * s).round() as i32;
        hits.push(QuranHitBox { x: rx_cur, y: row1_y, w: font_btn_w, h: row1_h, hit: UiHit::Quran(QuranHit::ArabicSize(-2)) });
        rx_cur -= bm_btn_w as i32 + sm_gap;
        hits.push(QuranHitBox { x: rx_cur, y: row1_y, w: bm_btn_w, h: row1_h, hit: UiHit::Quran(QuranHit::ToggleLibrary) });
        rx_cur -= rnd_btn_w as i32 + sm_gap;
        hits.push(QuranHitBox { x: rx_cur, y: row1_y, w: rnd_btn_w, h: row1_h, hit: UiHit::Quran(QuranHit::Random) });
        rx_cur -= lang_w as i32 + sm_gap;
        let lw_each = lang_w / 3;
        hits.push(QuranHitBox { x: rx_cur, y: row1_y, w: lw_each, h: row1_h, hit: UiHit::Quran(QuranHit::Lang(QuranLang::En)) });
        hits.push(QuranHitBox { x: rx_cur + lw_each as i32, y: row1_y, w: lw_each, h: row1_h, hit: UiHit::Quran(QuranHit::Lang(QuranLang::Bn)) });
        hits.push(QuranHitBox { x: rx_cur + lw_each as i32 * 2, y: row1_y, w: lw_each, h: row1_h, hit: UiHit::Quran(QuranHit::Lang(QuranLang::Both)) });

        let label_w = (60.0 * s).round() as i32;
        let dd_x = right_x + r_pad + label_w;
        let dd_w = (rx_cur - (8.0 * s).round() as i32 - dd_x).max(120) as u32;
        hits.push(QuranHitBox { x: dd_x, y: row1_y, w: dd_w, h: row1_h, hit: UiHit::Quran(QuranHit::SurahDropdown) });

        // Slim Row 2
        let row2_y = row1_y + row1_h as i32 + (6.0 * s).round() as i32;
        let row2_h = (22.0 * s).round() as u32;
        if !self.quran_show_library {
            let nav_x = right_x + r_pad + (88.0 * s).round() as i32;
            let nav_w = (22.0 * s).round() as u32;
            hits.push(QuranHitBox { x: nav_x, y: row2_y, w: nav_w, h: row2_h, hit: UiHit::Quran(QuranHit::PrevAyah) });
            hits.push(QuranHitBox { x: nav_x + nav_w as i32 + (4.0 * s).round() as i32, y: row2_y, w: nav_w, h: row2_h, hit: UiHit::Quran(QuranHit::NextAyah) });
            hits.push(QuranHitBox { x: nav_x + nav_w as i32 * 2 + (10.0 * s).round() as i32, y: row2_y, w: (94.0 * s).round() as u32, h: row2_h, hit: UiHit::Quran(QuranHit::ToggleBookmarkSelected) });
            hits.push(QuranHitBox { x: right_x + right_w as i32 - r_pad - (106.0 * s).round() as i32, y: row2_y, w: (106.0 * s).round() as u32, h: row2_h, hit: UiHit::Quran(QuranHit::ReturnToday) });
        }

        // Body geometry
        let body_y = row2_y + row2_h as i32 + (10.0 * s).round() as i32;
        let body_h = (cy + card_h as i32 - body_y - (12.0 * s).round() as i32).max((200.0 * s).round() as i32) as u32;
        let sec_gap = (10.0 * s).round() as i32;
        let sec_h = ((body_h as i32 - sec_gap * 2) / 3).max((64.0 * s).round() as i32) as u32;

        if self.quran_show_library {
            hits.push(QuranHitBox {
                x: right_x + right_w as i32 - r_pad - (118.0 * s).round() as i32,
                y: body_y,
                w: (118.0 * s).round() as u32,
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

        // Scrollable 37-Surah Dropdown
        if self.quran_dropdown_open && !self.quran_surahs.is_empty() {
            let item_h = (24.0 * s).round() as u32;
            let vis = DROPDOWN_MAX_VIS.min(self.quran_surahs.len());
            let max_off = self.quran_surahs.len().saturating_sub(vis);
            let start = self.quran_dropdown_scroll.min(max_off);
            for slot in 0..vis {
                let idx = start + slot;
                hits.push(QuranHitBox {
                    x: dd_x,
                    y: row1_y + row1_h as i32 + 2 + (slot as i32) * item_h as i32,
                    w: dd_w,
                    h: item_h,
                    hit: UiHit::Quran(QuranHit::SurahOption(idx)),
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

        // LEFT: Clean Drop-a-Document Card with Centered Document Icon Badge
        fill_rounded_rect(buffer, buf_w, buf_h, lx, ly, lw, lh, rad, pal.card);
        stroke_rounded_rect(buffer, buf_w, buf_h, lx, ly, lw, lh, rad, pal.border);

        let l_pad = (18.0 * s).round() as i32;
        let dz_h = (160.0 * s).round() as u32;
        fill_rounded_rect(buffer, buf_w, buf_h, lx + l_pad, ly + l_pad, lw.saturating_sub((l_pad * 2) as u32), dz_h, 10.0, pal.card_inner);
        draw_dashed_rect(buffer, buf_w, buf_h, lx + l_pad, ly + l_pad, lw.saturating_sub((l_pad * 2) as u32), dz_h, 5, 5, pal.border);

        let ic_bg = (38.0 * s).round() as u32;
        let ic_x = lx + ((lw.saturating_sub(ic_bg)) / 2) as i32;
        let ic_y = ly + (30.0 * s).round() as i32;
        fill_rounded_rect(buffer, buf_w, buf_h, ic_x, ic_y, ic_bg, ic_bg, 9.0, pal.accent_soft);
        let ic_sz = (20.0 * s).round() as u32;
        draw_icon(buffer, buf_w, buf_h, UiIcon::Document, ic_x + ((ic_bg - ic_sz) / 2) as i32, ic_y + ((ic_bg - ic_sz) / 2) as i32, ic_sz, pal.accent);

        let title = "Drop a document here to open";
        let tw = measure_text(title, h2_sz, true);
        draw_text(buffer, buf_w, buf_h, lx + ((lw as f32 - tw) * 0.5).round() as i32, ly + (78.0 * s).round() as i32, title, h2_sz, pal.fg, true);
        let sub = "Fast, local, and lightweight";
        let sw = measure_text(sub, small_sz, false);
        draw_text(buffer, buf_w, buf_h, lx + ((lw as f32 - sw) * 0.5).round() as i32, ly + (100.0 * s).round() as i32, sub, small_sz, pal.muted, false);

        for hb in &hits {
            let hov = self.hovered_widget == Some(hb.hit);
            match hb.hit {
                UiHit::Overlay(OverlayHit::WelcomeOpen) => {
                    fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 6.0, pal.accent);
                    let lbl = "Open (O)";
                    let w = measure_text(lbl, small_sz, true);
                    draw_text_vcenter(buffer, buf_w, buf_h, hb.x + ((hb.w as f32 - w) * 0.5).round() as i32, hb.y, hb.h, hb.x + hb.w as i32, lbl, small_sz, pal.accent_fg, true);
                }
                UiHit::Overlay(OverlayHit::WelcomeFavorites) => {
                    fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 6.0, if hov { pal.pill } else { pal.card });
                    stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 6.0, pal.border);
                    let lbl = "Favorites (Ctrl+D)";
                    let w = measure_text(lbl, small_sz, false);
                    draw_text_vcenter(buffer, buf_w, buf_h, hb.x + ((hb.w as f32 - w) * 0.5).round() as i32, hb.y, hb.h, hb.x + hb.w as i32, lbl, small_sz, pal.fg, false);
                }
                UiHit::Overlay(OverlayHit::WelcomeRecent(idx)) => {
                    if let Some(path) = self.recent_files.get(idx) {
                        fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 6.0, if hov { pal.accent_soft } else { pal.card_inner });
                        let dic = (13.0 * s).round() as u32;
                        draw_icon(buffer, buf_w, buf_h, UiIcon::Document, hb.x + (8.0 * s).round() as i32, hb.y + ((hb.h.saturating_sub(dic)) / 2) as i32, dic, pal.accent);
                        let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("document.pdf");
                        let tx = hb.x + (26.0 * s).round() as i32;
                        let short = truncate_ellipsis(fname, (hb.x + hb.w as i32 - tx - 8).max(20) as f32, body_sz, false);
                        draw_text_vcenter(buffer, buf_w, buf_h, tx, hb.y, hb.h, hb.x + hb.w as i32 - 6, &short, body_sz, pal.fg, false);
                    }
                }
                _ => {}
            }
        }
        draw_text(buffer, buf_w, buf_h, lx + l_pad, ly + (190.0 * s).round() as i32, "Recent Files", small_sz, pal.muted, true);

        // RIGHT: Quran Ampara Widget
        fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, rad, pal.card);
        stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, rad, pal.border);

        let r_pad = (14.0 * s).round() as i32;
        draw_text(buffer, buf_w, buf_h, rx + r_pad, ry + (15.0 * s).round() as i32, "Ampara", body_sz, pal.accent, true);

        let daily_num = self.daily_pick_num();
        let surah_opt = self.active_surah();
        let surah_num = surah_opt.map(|su| su.num).unwrap_or(94);
        let surah_name = surah_opt
            .map(|su| format!("{}. {} ({})", su.num, su.name_en, su.meaning_en))
            .unwrap_or_default();
        let ayahs_len = surah_opt.map(|su| su.ayahs.len()).unwrap_or(0);
        let sel_idx = self.quran_selected_ayah.min(ayahs_len.saturating_sub(1));
        let ic_sm = (11.0 * s).round() as u32;

        for hb in &hits {
            let UiHit::Quran(qh) = hb.hit else { continue };
            let hov = self.hovered_widget == Some(hb.hit);
            match qh {
                QuranHit::SurahDropdown => {
                    fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 5.0, pal.card_inner);
                    stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 5.0, if self.quran_dropdown_open { pal.accent } else { pal.border });
                    let short = truncate_ellipsis(&surah_name, (hb.w as f32 - (26.0 * s)).max(40.0), small_sz, false);
                    draw_text_vcenter(buffer, buf_w, buf_h, hb.x + (8.0 * s).round() as i32, hb.y, hb.h, hb.x + hb.w as i32 - (20.0 * s).round() as i32, &short, small_sz, pal.fg, false);
                    draw_icon(buffer, buf_w, buf_h, UiIcon::ChevronDown, hb.x + hb.w as i32 - ic_sm as i32 - (6.0 * s).round() as i32, hb.y + ((hb.h.saturating_sub(ic_sm)) / 2) as i32, ic_sm, pal.muted);
                }
                QuranHit::Lang(l) => {
                    let active = self.quran_lang == l;
                    fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 4.0, if active { pal.accent } else { pal.card_inner });
                    stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 4.0, pal.border);
                    let col = if active { pal.accent_fg } else { pal.muted };
                    if l == QuranLang::Bn {
                        let w = measure_shaped_text("বাংলা", small_sz);
                        draw_shaped_text_clipped(buffer, buf_w, buf_h, hb.x + ((hb.w as f32 - w) * 0.5).round().max(2.0) as i32, hb.y + (5.0 * s).round() as i32, hb.x + hb.w as i32 - 2, hb.y, hb.y + hb.h as i32, "বাংলা", small_sz, col, false);
                    } else {
                        let lbl = if l == QuranLang::En { "EN" } else { "Both" };
                        let w = measure_text(lbl, small_sz, active);
                        draw_text_vcenter(buffer, buf_w, buf_h, hb.x + ((hb.w as f32 - w) * 0.5).round() as i32, hb.y, hb.h, hb.x + hb.w as i32, lbl, small_sz, col, active);
                    }
                }
                QuranHit::Random => {
                    fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 5.0, if hov { pal.pill } else { pal.card_inner });
                    stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 5.0, pal.border);
                    let w = measure_text("Random", small_sz, false);
                    draw_text_vcenter(buffer, buf_w, buf_h, hb.x + ((hb.w as f32 - w) * 0.5).round() as i32, hb.y, hb.h, hb.x + hb.w as i32, "Random", small_sz, pal.fg, false);
                }
                QuranHit::ToggleLibrary => {
                    let active = self.quran_show_library;
                    fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 5.0, if active { pal.bookmark } else if hov { pal.bookmark_soft } else { pal.card_inner });
                    stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 5.0, if active { pal.bookmark } else { pal.border });
                    let fg = if active { pal.accent_fg } else { pal.bookmark };
                    draw_icon(buffer, buf_w, buf_h, UiIcon::Star, hb.x + (7.0 * s).round() as i32, hb.y + ((hb.h.saturating_sub(ic_sm)) / 2) as i32, ic_sm, fg);
                    let lbl = format!("Bookmarks ({})", self.vault_data.quran_bookmarks.len());
                    draw_text_vcenter(buffer, buf_w, buf_h, hb.x + (21.0 * s).round() as i32, hb.y, hb.h, hb.x + hb.w as i32 - 4, &lbl, small_sz, fg, true);
                }
                QuranHit::ArabicSize(d) => {
                    fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 5.0, if hov { pal.pill } else { pal.card_inner });
                    stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 5.0, pal.border);
                    let lbl = if d < 0 { "A-" } else { "A+" };
                    let w = measure_text(lbl, small_sz, false);
                    draw_text_vcenter(buffer, buf_w, buf_h, hb.x + ((hb.w as f32 - w) * 0.5).round() as i32, hb.y, hb.h, hb.x + hb.w as i32, lbl, small_sz, pal.muted, false);
                }
                QuranHit::PrevAyah | QuranHit::NextAyah => {
                    fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 4.0, if hov { pal.pill } else { pal.card_inner });
                    stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 4.0, pal.border);
                    let ic = if qh == QuranHit::PrevAyah { UiIcon::ChevronLeft } else { UiIcon::ChevronRight };
                    draw_icon(buffer, buf_w, buf_h, ic, hb.x + ((hb.w.saturating_sub(ic_sm)) / 2) as i32, hb.y + ((hb.h.saturating_sub(ic_sm)) / 2) as i32, ic_sm, pal.fg);
                }
                QuranHit::ToggleBookmarkSelected => {
                    let is_bm = self.is_ayah_bookmarked(surah_num, (sel_idx + 1) as u16);
                    fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 4.0, if is_bm { pal.bookmark_soft } else { pal.card_inner });
                    stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 4.0, if is_bm { pal.bookmark } else { pal.border });
                    let fg = if is_bm { pal.bookmark } else { pal.fg };
                    draw_icon(buffer, buf_w, buf_h, UiIcon::Star, hb.x + (6.0 * s).round() as i32, hb.y + ((hb.h.saturating_sub(ic_sm)) / 2) as i32, ic_sm, if is_bm { pal.bookmark } else { pal.muted });
                    let lbl = if is_bm { "Bookmarked" } else { "Bookmark" };
                    draw_text_vcenter(buffer, buf_w, buf_h, hb.x + (20.0 * s).round() as i32, hb.y, hb.h, hb.x + hb.w as i32 - 4, lbl, small_sz, fg, is_bm);
                }
                QuranHit::ReturnToday => {
                    let is_daily = surah_num == daily_num;
                    let lbl = if is_daily { "Today's Pick" } else { "Today's Surah" };
                    let col = if is_daily { pal.muted } else { pal.accent };
                    if is_daily {
                        draw_icon(buffer, buf_w, buf_h, UiIcon::Star, hb.x + (4.0 * s).round() as i32, hb.y + ((hb.h.saturating_sub(ic_sm)) / 2) as i32, ic_sm, pal.accent);
                        draw_text_vcenter(buffer, buf_w, buf_h, hb.x + (18.0 * s).round() as i32, hb.y, hb.h, hb.x + hb.w as i32, lbl, small_sz, col, false);
                    } else {
                        draw_text_vcenter(buffer, buf_w, buf_h, hb.x + (8.0 * s).round() as i32, hb.y, hb.h, hb.x + hb.w as i32, lbl, small_sz, col, true);
                    }
                }
                QuranHit::BackToReader => {
                    fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 5.0, if hov { pal.pill } else { pal.card_inner });
                    stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 5.0, pal.border);
                    draw_icon(buffer, buf_w, buf_h, UiIcon::ChevronLeft, hb.x + (6.0 * s).round() as i32, hb.y + ((hb.h.saturating_sub(ic_sm)) / 2) as i32, ic_sm, pal.fg);
                    draw_text_vcenter(buffer, buf_w, buf_h, hb.x + (20.0 * s).round() as i32, hb.y, hb.h, hb.x + hb.w as i32 - 4, "Back to Reader", small_sz, pal.fg, true);
                }
                _ => {}
            }
        }

        if !self.quran_show_library {
            let row2_y = ry + (42.0 * s).round() as i32;
            let ayah_lbl = format!("Ayah {surah_num}:{}", sel_idx + 1);
            draw_text(buffer, buf_w, buf_h, rx + r_pad, row2_y + (4.0 * s).round() as i32, &ayah_lbl, small_sz, pal.accent, true);

            if let Some(surah) = surah_opt {
                let ar_box = hits.iter().find(|h| h.hit == UiHit::Quran(QuranHit::ArabicScroll));
                let tr_box = hits.iter().find(|h| h.hit == UiHit::Quran(QuranHit::TransScroll));
                let tj_box = hits.iter().find(|h| h.hit == UiHit::Quran(QuranHit::TafsirScroll));
                let ar_sz = self.quran_arabic_px(s);
                let q_body_sz = self.quran_body_px(s);

                // 1. Arabic Landscape Section (with centered Bismillah + amber bookmark dots + underline)
                if let Some(b) = ar_box {
                    let (inner_y, inner_h) = self.draw_quran_section_header(buffer, buf_w, buf_h, b, "ARABIC", &surah.name_ar, pal, small_sz, s, true);
                    let bis_y = inner_y - self.quran_ar_scroll.max(0.0) as i32;
                    let bis_sz = (ar_sz * 0.85).clamp(13.0, 32.0);
                    if bis_y + (bis_sz * 1.4) as i32 > inner_y && bis_y < inner_y + inner_h as i32 {
                        let bw = measure_shaped_text(BISMILLAH, bis_sz);
                        let bx = b.x + ((b.w as f32 - bw) * 0.5).round().max(8.0) as i32;
                        draw_shaped_text_clipped(buffer, buf_w, buf_h, bx, bis_y, b.x + b.w as i32 - 8, inner_y, inner_y + inner_h as i32, BISMILLAH, bis_sz, pal.muted, true);
                    }
                    let (segs, _, total_h) = self.build_pane_segments(surah, QuranHit::ArabicScroll, b.x, b.w, inner_y, self.quran_ar_scroll, s);
                    for seg in segs {
                        if seg.y + seg.h as i32 > inner_y && seg.y < inner_y + inner_h as i32 {
                            if seg.ayah_idx == sel_idx {
                                let hi_y = seg.y.max(inner_y);
                                let hi_h = (seg.y + seg.h as i32).min(inner_y + inner_h as i32) - hi_y;
                                if hi_h > 2 {
                                    fill_rounded_rect(buffer, buf_w, buf_h, seg.x - 2, hi_y, seg.w + 4, hi_h as u32, 4.0, pal.accent_soft);
                                    if seg.y + seg.h as i32 <= inner_y + inner_h as i32 {
                                        fill_rect_clipped(buffer, buf_w, buf_h, seg.x - 2, seg.y + seg.h as i32 - 2, seg.w + 4, 2, pal.accent);
                                    }
                                }
                            }
                            draw_shaped_text_clipped(buffer, buf_w, buf_h, seg.x, seg.y, b.x + b.w as i32 - 10, inner_y, inner_y + inner_h as i32, &seg.text, ar_sz, pal.fg, true);
                            if let Some(a) = surah.ayahs.get(seg.ayah_idx) {
                                if self.is_ayah_bookmarked(surah.num, a.num) && seg.y >= inner_y {
                                    fill_circle_aa(buffer, buf_w, buf_h, seg.x as f32 + 3.0, seg.y as f32 + 5.0, 2.5 * s, pal.bookmark);
                                }
                            }
                        }
                    }
                    draw_pane_scrollbar(buffer, buf_w, buf_h, b.x, inner_y, b.w, inner_h, self.quran_ar_scroll, total_h as f32, pal.border);
                }

                let lang_lbl = match self.quran_lang {
                    QuranLang::En => "English",
                    QuranLang::Bn => "বাংলা",
                    QuranLang::Both => "English & বাংলা",
                };
                let right_is_shaped = self.quran_lang != QuranLang::En;

                // 2. Translation Landscape Paragraph Section
                if let Some(b) = tr_box {
                    let (inner_y, inner_h) = self.draw_quran_section_header(buffer, buf_w, buf_h, b, "TRANSLATION", lang_lbl, pal, small_sz, s, right_is_shaped);
                    let (segs, div_y, total_h) = self.build_pane_segments(surah, QuranHit::TransScroll, b.x, b.w, inner_y, self.quran_tr_scroll, s);
                    if let Some(dy) = div_y {
                        if dy > inner_y && dy < inner_y + inner_h as i32 {
                            fill_rect_clipped(buffer, buf_w, buf_h, b.x + (12.0 * s).round() as i32, dy, b.w.saturating_sub((24.0 * s).round() as u32), 1, pal.border);
                        }
                    }
                    for seg in segs {
                        if seg.y + seg.h as i32 > inner_y && seg.y < inner_y + inner_h as i32 {
                            if seg.ayah_idx == sel_idx {
                                let hi_y = seg.y.max(inner_y);
                                let hi_h = (seg.y + seg.h as i32).min(inner_y + inner_h as i32) - hi_y;
                                if hi_h > 2 {
                                    fill_rounded_rect(buffer, buf_w, buf_h, seg.x - 2, hi_y, seg.w + 4, hi_h as u32, 4.0, pal.accent_soft);
                                    if seg.y + seg.h as i32 <= inner_y + inner_h as i32 {
                                        fill_rect_clipped(buffer, buf_w, buf_h, seg.x - 2, seg.y + seg.h as i32 - 2, seg.w + 4, 2, pal.accent);
                                    }
                                }
                            }
                            draw_shaped_text_clipped(buffer, buf_w, buf_h, seg.x, seg.y, b.x + b.w as i32 - 10, inner_y, inner_y + inner_h as i32, &seg.text, q_body_sz, pal.fg, false);
                        }
                    }
                    draw_pane_scrollbar(buffer, buf_w, buf_h, b.x, inner_y, b.w, inner_h, self.quran_tr_scroll, total_h as f32, pal.border);
                }

                // 3. Tafsir / Torjoma Landscape Paragraph Section
                if let Some(b) = tj_box {
                    let (inner_y, inner_h) = self.draw_quran_section_header(buffer, buf_w, buf_h, b, "TAFSIR / TORJOMA", lang_lbl, pal, small_sz, s, right_is_shaped);
                    let (segs, div_y, total_h) = self.build_pane_segments(surah, QuranHit::TafsirScroll, b.x, b.w, inner_y, self.quran_tj_scroll, s);
                    if let Some(dy) = div_y {
                        if dy > inner_y && dy < inner_y + inner_h as i32 {
                            fill_rect_clipped(buffer, buf_w, buf_h, b.x + (12.0 * s).round() as i32, dy, b.w.saturating_sub((24.0 * s).round() as u32), 1, pal.border);
                        }
                    }
                    let tafsir_sel_en = surah.tafsir_group_start(sel_idx, false);
                    let tafsir_sel_bn = surah.tafsir_group_start(sel_idx, true);
                    for seg in segs {
                        if seg.y + seg.h as i32 > inner_y && seg.y < inner_y + inner_h as i32 {
                            let is_sel = match self.quran_lang {
                                QuranLang::En => seg.ayah_idx == tafsir_sel_en,
                                QuranLang::Bn => seg.ayah_idx == tafsir_sel_bn,
                                QuranLang::Both => seg.ayah_idx == tafsir_sel_en || seg.ayah_idx == tafsir_sel_bn,
                            };
                            if is_sel {
                                let hi_y = seg.y.max(inner_y);
                                let hi_h = (seg.y + seg.h as i32).min(inner_y + inner_h as i32) - hi_y;
                                if hi_h > 2 {
                                    fill_rounded_rect(buffer, buf_w, buf_h, seg.x - 2, hi_y, seg.w + 4, hi_h as u32, 4.0, pal.accent_soft);
                                    if seg.y + seg.h as i32 <= inner_y + inner_h as i32 {
                                        fill_rect_clipped(buffer, buf_w, buf_h, seg.x - 2, seg.y + seg.h as i32 - 2, seg.w + 4, 2, pal.accent);
                                    }
                                }
                            }
                            draw_shaped_text_clipped(buffer, buf_w, buf_h, seg.x, seg.y, b.x + b.w as i32 - 10, inner_y, inner_y + inner_h as i32, &seg.text, q_body_sz, pal.muted, false);
                        }
                    }
                    draw_pane_scrollbar(buffer, buf_w, buf_h, b.x, inner_y, b.w, inner_h, self.quran_tj_scroll, total_h as f32, pal.border);
                }
            }
        } else {
            // Bookmark Library View (Arabic + Translation + Tafsir preview + Scrollbar)
            let body_y = ry + (74.0 * s).round() as i32;
            draw_text(buffer, buf_w, buf_h, rx + r_pad, body_y, "Bookmark Library — Select any ayah to open in Reader", h2_sz, pal.fg, true);
            if let Some(area) = hits.iter().find(|h| h.hit == UiHit::Quran(QuranHit::LibraryScroll)) {
                let mut by = area.y - self.quran_lib_scroll.max(0.0) as i32;
                let card_h = (104.0 * s).round() as i32;
                let card_gap = (8.0 * s).round() as i32;
                let item_w = area.w.saturating_sub((10.0 * s).round() as u32);
                let ar_lib_sz = (16.0 * s).clamp(13.0, 26.0);
                for &(s_num, a_num) in &self.vault_data.quran_bookmarks {
                    if let Some(surah) = self.quran_surahs.iter().find(|su| su.num == s_num) {
                        let a_idx = a_num.saturating_sub(1) as usize;
                        if let Some(a) = surah.ayahs.get(a_idx) {
                            if by >= area.y && by + card_h <= area.y + area.h as i32 {
                                fill_rounded_rect(buffer, buf_w, buf_h, area.x, by, item_w, card_h as u32, 8.0, pal.card_inner);
                                stroke_rounded_rect(buffer, buf_w, buf_h, area.x, by, item_w, card_h as u32, 8.0, pal.border);

                                let hdr = format!("{} ({}:{})", surah.name_en, s_num, a_num);
                                draw_text_clipped(buffer, buf_w, buf_h, area.x + (12.0 * s).round() as i32, by + (7.0 * s).round() as i32, area.x + item_w as i32 - (165.0 * s).round() as i32, &hdr, small_sz, pal.bookmark, true);
                                draw_text(buffer, buf_w, buf_h, area.x + item_w as i32 - (155.0 * s).round() as i32, by + (7.0 * s).round() as i32, "Open in Reader", small_sz, pal.accent, false);
                                draw_text(buffer, buf_w, buf_h, area.x + item_w as i32 - (62.0 * s).round() as i32, by + (7.0 * s).round() as i32, "Remove", small_sz, pal.muted, false);

                                let ar_w = measure_shaped_text(&a.ar, ar_lib_sz);
                                let ar_x = (area.x + item_w as i32 - (12.0 * s).round() as i32 - ar_w.round() as i32).max(area.x + (12.0 * s).round() as i32);
                                draw_shaped_text_clipped(buffer, buf_w, buf_h, ar_x, by + (26.0 * s).round() as i32, area.x + item_w as i32 - (10.0 * s).round() as i32, area.y, area.y + area.h as i32, &a.ar, ar_lib_sz, pal.fg, true);

                                let tr = if self.quran_lang == QuranLang::Bn { &a.bn_trans } else { &a.en_trans };
                                draw_shaped_text_clipped(buffer, buf_w, buf_h, area.x + (12.0 * s).round() as i32, by + (56.0 * s).round() as i32, area.x + item_w as i32 - (12.0 * s).round() as i32, area.y, area.y + area.h as i32, tr, small_sz, pal.fg, false);

                                let tj = if self.quran_lang == QuranLang::Bn {
                                    format!("তাফসীর: {}", surah.tafsir_for_ayah(a_idx, true))
                                } else {
                                    format!("Tafsir: {}", surah.tafsir_for_ayah(a_idx, false))
                                };
                                draw_shaped_text_clipped(buffer, buf_w, buf_h, area.x + (12.0 * s).round() as i32, by + (78.0 * s).round() as i32, area.x + item_w as i32 - (12.0 * s).round() as i32, area.y, area.y + area.h as i32, &tj, small_sz, pal.muted, false);
                            }
                            by += card_h + card_gap;
                        }
                    }
                }
                let total_h = (self.vault_data.quran_bookmarks.len() as f32) * ((card_h + card_gap) as f32);
                draw_pane_scrollbar(buffer, buf_w, buf_h, area.x, area.y, area.w, area.h, self.quran_lib_scroll, total_h, pal.border);
                if self.vault_data.quran_bookmarks.is_empty() {
                    draw_text(buffer, buf_w, buf_h, area.x + (12.0 * s).round() as i32, area.y + (16.0 * s).round() as i32, "No bookmarked ayahs yet. Click any ayah in the reader and press Bookmark.", body_sz, pal.muted, false);
                }
            }
        }

        // Scrollable 37-Surah Dropdown Overlay (drawn last)
        if self.quran_dropdown_open {
            let dd_items: Vec<&QuranHitBox> = hits
                .iter()
                .filter(|h| matches!(h.hit, UiHit::Quran(QuranHit::SurahOption(_))))
                .collect();
            if let (Some(first), Some(last)) = (dd_items.first(), dd_items.last()) {
                let dd_h = (last.y + last.h as i32 - first.y) as u32;
                let theme = self.ui_theme();
                draw_soft_shadow(buffer, buf_w, buf_h, first.x, first.y, first.w, dd_h, 6.0, 10, 3, theme.shadow_rgb, theme.shadow_max_alpha);
                fill_rounded_rect(buffer, buf_w, buf_h, first.x, first.y, first.w, dd_h, 6.0, pal.card_inner);
                for hb in &dd_items {
                    if let UiHit::Quran(QuranHit::SurahOption(i)) = hb.hit {
                        if let Some(s_item) = self.quran_surahs.get(i) {
                            let is_cur = s_item.num == surah_num;
                            let is_hov = self.hovered_widget == Some(hb.hit);
                            if is_cur || is_hov {
                                fill_rect_clipped(buffer, buf_w, buf_h, hb.x + 1, hb.y, hb.w.saturating_sub(2), hb.h, if is_cur { pal.accent_soft } else { pal.pill });
                            }
                            let lbl = format!("{}. {} ({}){}", s_item.num, s_item.name_en, s_item.meaning_en, if s_item.num == daily_num { " [Today]" } else { "" });
                            let short = truncate_ellipsis(&lbl, (hb.w as f32 - (18.0 * s)).max(40.0), small_sz, is_cur);
                            draw_text_vcenter(buffer, buf_w, buf_h, hb.x + (8.0 * s).round() as i32, hb.y, hb.h, hb.x + hb.w as i32 - 8, &short, small_sz, if is_cur { pal.accent } else { pal.fg }, is_cur);
                        }
                    }
                }
                stroke_rounded_rect(buffer, buf_w, buf_h, first.x, first.y, first.w, dd_h, 6.0, pal.border);
                draw_pane_scrollbar(
                    buffer,
                    buf_w,
                    buf_h,
                    first.x,
                    first.y,
                    first.w,
                    dd_h,
                    (self.quran_dropdown_scroll as f32) * (first.h as f32),
                    (self.quran_surahs.len() as f32) * (first.h as f32),
                    pal.border,
                );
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
        s: f32,
        right_is_shaped: bool,
    ) -> (i32, u32) {
        fill_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, 8.0, pal.card_inner);
        stroke_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, 8.0, pal.border);
        let hdr_h = (24.0 * s).round() as u32;
        fill_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, hdr_h, 6.0, pal.card);
        fill_rect_clipped(buffer, buf_w, buf_h, b.x + 1, b.y + hdr_h as i32 - 1, b.w.saturating_sub(2), 1, pal.border);
        draw_text_vcenter(buffer, buf_w, buf_h, b.x + (10.0 * s).round() as i32, b.y, hdr_h, b.x + b.w as i32 - (130.0 * s).round() as i32, title, small_sz, pal.muted, true);
        if right_is_shaped {
            let sz = (12.0 * s).clamp(10.0, 20.0);
            let rw = measure_shaped_text(right_lbl, sz);
            draw_shaped_text_clipped(buffer, buf_w, buf_h, b.x + b.w as i32 - (10.0 * s).round() as i32 - rw.round() as i32, b.y + (4.0 * s).round() as i32, b.x + b.w as i32 - 6, b.y, b.y + hdr_h as i32, right_lbl, sz, pal.accent, false);
        } else {
            let rw = measure_text(right_lbl, small_sz, false);
            draw_text_vcenter(buffer, buf_w, buf_h, b.x + b.w as i32 - (10.0 * s).round() as i32 - rw.round() as i32, b.y, hdr_h, b.x + b.w as i32 - 4, right_lbl, small_sz, pal.accent, false);
        }
        (b.y + hdr_h as i32 + (4.0 * s).round() as i32, b.h.saturating_sub(hdr_h + (6.0 * s).round() as u32))
    }

    pub(super) fn hit_test_quran_landing(&self, mx: f64, my: f64, buf_w: u32, buf_h: u32, top_bars_h: u32, status_bar_h: u32, sf: f64) -> Option<UiHit> {
        let (hits, _, _) = self.layout_quran_landing(buf_w, buf_h, top_bars_h, status_bar_h, sf);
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
                if let UiHit::Quran(pane @ (QuranHit::ArabicScroll | QuranHit::TransScroll | QuranHit::TafsirScroll)) = hb.hit {
                    if let Some(ayah_idx) = self.hit_test_quran_ayah_in_pane(mx, my, hb, pane, sf) {
                        return Some(UiHit::Quran(QuranHit::SelectAyah(ayah_idx)));
                    }
                }
                if hb.hit == UiHit::Quran(QuranHit::LibraryScroll) {
                    let s = sf as f32;
                    let card_h = (104.0 * s).round() as i32 + (8.0 * s).round() as i32;
                    let rel_y = (my as i32 - hb.y + self.quran_lib_scroll.max(0.0) as i32).max(0);
                    let idx = (rel_y / card_h) as usize;
                    if idx < self.vault_data.quran_bookmarks.len() {
                        if mx >= (hb.x + hb.w as i32 - (78.0 * s).round() as i32) as f64 && (rel_y % card_h) < (26.0 * s).round() as i32 {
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
        let hdr_h = (24.0 * s).round() as i32;
        let inner_y = b.y + hdr_h + (4.0 * s).round() as i32;
        let scroll = match pane {
            QuranHit::ArabicScroll => self.quran_ar_scroll,
            QuranHit::TransScroll => self.quran_tr_scroll,
            QuranHit::TafsirScroll => self.quran_tj_scroll,
            _ => return None,
        };
        let (segs, _, _) = self.build_pane_segments(surah, pane, b.x, b.w, inner_y, scroll, s);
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
                if self.quran_dropdown_open {
                    if let Some(pos) = self.quran_surahs.iter().position(|su| su.num == self.quran_active_surah) {
                        let max_off = self.quran_surahs.len().saturating_sub(DROPDOWN_MAX_VIS);
                        self.quran_dropdown_scroll = pos.saturating_sub(3).min(max_off);
                    }
                }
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
                self.quran_pending_sync_scroll = true;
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
                self.quran_pending_sync_scroll = true;
            }
            QuranHit::PrevAyah => {
                self.quran_selected_ayah = self.quran_selected_ayah.saturating_sub(1);
                self.quran_pending_sync_scroll = true;
            }
            QuranHit::NextAyah => {
                let len = self.active_surah().map(|s| s.ayahs.len()).unwrap_or(1);
                if self.quran_selected_ayah + 1 < len {
                    self.quran_selected_ayah += 1;
                    self.quran_pending_sync_scroll = true;
                }
            }
            QuranHit::SelectAyah(idx) => {
                self.quran_selected_ayah = idx;
                self.quran_dropdown_open = false;
                self.quran_pending_sync_scroll = true;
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
                    self.quran_pending_sync_scroll = true;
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
        if self.quran_dropdown_open && !self.quran_surahs.is_empty() {
            let max_off = self.quran_surahs.len().saturating_sub(DROPDOWN_MAX_VIS);
            if delta_y < -0.1 {
                self.quran_dropdown_scroll = (self.quran_dropdown_scroll + 2).min(max_off);
            } else if delta_y > 0.1 {
                self.quran_dropdown_scroll = self.quran_dropdown_scroll.saturating_sub(2);
            }
            self.request_redraw();
            return true;
        }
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
