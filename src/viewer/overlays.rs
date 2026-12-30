//! Friendly light/dark overlays: Welcome drop-zone + Recent Files, Floating Search pill,
//! clickable interactive dialog cards (Optimize, Password, Jump, etc.), Help (? / F1), and About.

use super::get_current_rss_mb;
use super::render::{blend_rect_rgba, fill_rect_clipped};
use super::state::*;
use super::ui_draw::*;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum OverlayHit {
    WelcomeOpen,
    WelcomeFavorites,
    WelcomeRecent(usize),
    WelcomeRestoreSession,
    WelcomeDismissSession,
    SearchPrev,
    SearchNext,
    SearchCaseToggle,
    SearchWholeWordToggle,
    SearchClose,
    OptimizePreset(u8),
    OptimizeColor(u8),
    OptimizeScanMode(u8),
    OptimizeCycleGrain,
    OptimizeToggleFonts,
    OptimizeToggleClean,
    OptimizeTogglePreview,
    BatchPickInput,
    BatchPickOutput,
    BatchPreset(u8),
    BatchScanMode(u8),
    BatchCycleGrain,
    BatchToggleFonts,
    BatchToggleSkip,
    BatchToggleCsv,
    BatchStart,
    BatchClose,
    PageTurnPreset(u16),
    LayerToggle(usize),
    LayersShowAll,
    LayersHideAll,
    LayersScrollUp,
    LayersScrollDown,
    PromptSubmit,
    PromptCancel,
    InsideModal,
}

#[derive(Clone, Copy)]
pub(super) struct BoxHit {
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) w: u32,
    pub(super) h: u32,
    pub(super) hit: OverlayHit,
}

impl BoxHit {
    fn contains(self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.w as i32 && py >= self.y && py < self.y + self.h as i32
    }
}

impl<'a> PdfViewerApp<'a> {
    /// Computes Welcome card geometry and clickable regions when `!self.has_any_document()`.
    pub(super) fn layout_welcome(
        &self,
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) -> ((i32, i32, u32, u32), Vec<BoxHit>) {
        let s = sf as f32;
        let has_restore = matches!(self.input_mode, InputMode::RestoreSessionPrompt { .. });
        let recent_count = self.recent_files.len().min(5);
        let rail_w = self.left_rail_width_px(sf);
        let cw = ((460.0 * s).round() as u32).min(buf_w.saturating_sub(rail_w + 32));
        let mut ch = (210.0 * s).round() as u32;
        if has_restore {
            ch += (54.0 * s).round() as u32;
        }
        if recent_count > 0 {
            ch += (34.0 * s).round() as u32 + (recent_count as u32) * ((28.0 * s).round() as u32);
        }
        let avail_h = buf_h.saturating_sub(top_bars_h + status_bar_h);
        ch = ch.min(avail_h.saturating_sub(24).max(120));
        let cx = rail_w as i32 + (buf_w.saturating_sub(rail_w + cw) / 2) as i32;
        let cy = top_bars_h as i32 + ((avail_h.saturating_sub(ch)) / 2) as i32;

        let mut hits = Vec::new();
        let pad = (22.0 * s).round() as i32;
        let mut cur_y = cy + (132.0 * s).round() as i32;

        // Primary "Open PDF" + "Favorites" buttons
        let btn_w = (140.0 * s).round() as u32;
        let fav_w = (136.0 * s).round() as u32;
        let btn_gap = (10.0 * s).round() as i32;
        let total_bw = btn_w + fav_w + btn_gap as u32;
        let btn_h = (34.0 * s).round() as u32;
        let btn_x = cx + ((cw.saturating_sub(total_bw)) / 2) as i32;
        hits.push(BoxHit { x: btn_x, y: cur_y, w: btn_w, h: btn_h, hit: OverlayHit::WelcomeOpen });
        hits.push(BoxHit { x: btn_x + btn_w as i32 + btn_gap, y: cur_y, w: fav_w, h: btn_h, hit: OverlayHit::WelcomeFavorites });
        cur_y += btn_h as i32 + (18.0 * s).round() as i32;

        if has_restore {
            let bh = (38.0 * s).round() as u32;
            let bw = cw.saturating_sub((pad * 2) as u32);
            let r_w = (96.0 * s).round() as u32;
            let d_w = (68.0 * s).round() as u32;
            let rb_h = (24.0 * s).round() as u32;
            let rby = cur_y + ((bh.saturating_sub(rb_h)) / 2) as i32;
            let dx = cx + pad + bw as i32 - d_w as i32 - (8.0 * s).round() as i32;
            let rx = dx - r_w as i32 - (6.0 * s).round() as i32;
            hits.push(BoxHit { x: rx, y: rby, w: r_w, h: rb_h, hit: OverlayHit::WelcomeRestoreSession });
            hits.push(BoxHit { x: dx, y: rby, w: d_w, h: rb_h, hit: OverlayHit::WelcomeDismissSession });
            cur_y += bh as i32 + (14.0 * s).round() as i32;
        }

        if recent_count > 0 {
            cur_y += (24.0 * s).round() as i32;
            let row_h = (28.0 * s).round() as u32;
            for i in 0..recent_count {
                let ry = cur_y + (i as i32) * (row_h as i32);
                if ry + row_h as i32 <= cy + ch as i32 - (8.0 * s).round() as i32 {
                    hits.push(BoxHit {
                        x: cx + pad,
                        y: ry,
                        w: cw.saturating_sub((pad * 2) as u32),
                        h: row_h,
                        hit: OverlayHit::WelcomeRecent(i),
                    });
                }
            }
        }

        ((cx, cy, cw, ch), hits)
    }

    #[inline(never)]
    pub(super) fn draw_welcome_screen(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) {
        let theme = self.ui_theme();
        let s = sf as f32;
        let ((cx, cy, cw, ch), hits) = self.layout_welcome(buf_w, buf_h, top_bars_h, status_bar_h, sf);
        let rad = (12.0 * s).clamp(8.0, 18.0);

        draw_soft_shadow(buffer, buf_w, buf_h, cx, cy, cw, ch, rad, (12.0 * s).round() as i32, (4.0 * s).round() as i32, theme.shadow_rgb, theme.shadow_max_alpha);
        fill_rounded_rect(buffer, buf_w, buf_h, cx, cy, cw, ch, rad, theme.surface_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, cx, cy, cw, ch, rad, theme.border_subtle);

        let pad = (22.0 * s).round() as i32;
        let dz_h = (164.0 * s).round() as u32;
        draw_dashed_rect(buffer, buf_w, buf_h, cx + pad, cy + (18.0 * s).round() as i32, cw.saturating_sub((pad * 2) as u32), dz_h, 5, 5, theme.border_subtle);

        // Document icon centered at top of drop zone
        let ic_bg = (42.0 * s).round() as u32;
        let ic_x = cx + ((cw.saturating_sub(ic_bg)) / 2) as i32;
        let ic_y = cy + (32.0 * s).round() as i32;
        fill_rounded_rect(buffer, buf_w, buf_h, ic_x, ic_y, ic_bg, ic_bg, (10.0 * s).max(6.0), theme.accent_soft_bg);
        let ic_sz = (24.0 * s).round() as u32;
        draw_icon(buffer, buf_w, buf_h, UiIcon::Document, ic_x + ((ic_bg - ic_sz) / 2) as i32, ic_y + ((ic_bg - ic_sz) / 2) as i32, ic_sz, theme.accent);

        let title_sz = (16.0 * s).clamp(13.0, 34.0);
        let sub_sz = (12.0 * s).clamp(10.0, 26.0);
        let title = "Drop a document here to open";
        let tw = measure_text(title, title_sz, true);
        draw_text(buffer, buf_w, buf_h, cx + ((cw as f32 - tw) * 0.5).round() as i32, cy + (84.0 * s).round() as i32, title, title_sz, theme.text_primary, true);

        let sub = "Or open a file from disk — fast, local, and lightweight";
        let sw = measure_text(sub, sub_sz, false);
        draw_text(buffer, buf_w, buf_h, cx + ((cw as f32 - sw) * 0.5).round() as i32, cy + (107.0 * s).round() as i32, sub, sub_sz, theme.text_muted, false);

        // Open Documents & Favorites buttons
        if let Some(btn) = hits.iter().find(|h| h.hit == OverlayHit::WelcomeOpen) {
            let hov = self.hovered_widget == Some(UiHit::Overlay(OverlayHit::WelcomeOpen));
            fill_rounded_rect(buffer, buf_w, buf_h, btn.x, btn.y, btn.w, btn.h, (7.0 * s).max(4.0), if hov { theme.accent_hover } else { theme.accent });
            let lbl = "Open Documents  (O)";
            let lw = measure_text(lbl, sub_sz, true);
            draw_text_vcenter(buffer, buf_w, buf_h, btn.x + ((btn.w as f32 - lw) * 0.5).round() as i32, btn.y, btn.h, btn.x + btn.w as i32, lbl, sub_sz, theme.text_on_accent, true);
        }
        if let Some(btn) = hits.iter().find(|h| h.hit == OverlayHit::WelcomeFavorites) {
            let hov = self.hovered_widget == Some(UiHit::Overlay(OverlayHit::WelcomeFavorites));
            fill_rounded_rect(buffer, buf_w, buf_h, btn.x, btn.y, btn.w, btn.h, (7.0 * s).max(4.0), if hov { theme.hover_bg } else { theme.surface_elevated });
            stroke_rounded_rect(buffer, buf_w, buf_h, btn.x, btn.y, btn.w, btn.h, (7.0 * s).max(4.0), theme.border_subtle);
            let lbl = "Favorites  (Ctrl+D)";
            let lw = measure_text(lbl, sub_sz, false);
            draw_text_vcenter(buffer, buf_w, buf_h, btn.x + ((btn.w as f32 - lw) * 0.5).round() as i32, btn.y, btn.h, btn.x + btn.w as i32, lbl, sub_sz, theme.text_primary, false);
        }

        // Optional Restore Session banner
        if let InputMode::RestoreSessionPrompt { tab_count } = self.input_mode {
            if let (Some(rb), Some(db)) = (
                hits.iter().find(|h| h.hit == OverlayHit::WelcomeRestoreSession),
                hits.iter().find(|h| h.hit == OverlayHit::WelcomeDismissSession),
            ) {
                let by = rb.y - (7.0 * s).round() as i32;
                let bh = (38.0 * s).round() as u32;
                let bw = cw.saturating_sub((pad * 2) as u32);
                fill_rounded_rect(buffer, buf_w, buf_h, cx + pad, by, bw, bh, (7.0 * s).max(4.0), theme.accent_soft_bg);
                stroke_rounded_rect(buffer, buf_w, buf_h, cx + pad, by, bw, bh, (7.0 * s).max(4.0), theme.accent);
                let msg = format!("Restore {tab_count} previous tab(s)?");
                draw_text_vcenter(buffer, buf_w, buf_h, cx + pad + (10.0 * s).round() as i32, by, bh, rb.x - 6, &msg, sub_sz, theme.accent_soft_fg, true);

                let rhov = self.hovered_widget == Some(UiHit::Overlay(OverlayHit::WelcomeRestoreSession));
                fill_rounded_rect(buffer, buf_w, buf_h, rb.x, rb.y, rb.w, rb.h, (5.0 * s).max(3.0), if rhov { theme.accent_hover } else { theme.accent });
                let rlw = measure_text("Restore", (11.0 * s).max(9.5), true);
                draw_text_vcenter(buffer, buf_w, buf_h, rb.x + ((rb.w as f32 - rlw) * 0.5).round() as i32, rb.y, rb.h, rb.x + rb.w as i32, "Restore", (11.0 * s).max(9.5), theme.text_on_accent, true);

                let dhov = self.hovered_widget == Some(UiHit::Overlay(OverlayHit::WelcomeDismissSession));
                fill_rounded_rect(buffer, buf_w, buf_h, db.x, db.y, db.w, db.h, (5.0 * s).max(3.0), if dhov { theme.hover_bg } else { theme.surface_bg });
                stroke_rounded_rect(buffer, buf_w, buf_h, db.x, db.y, db.w, db.h, (5.0 * s).max(3.0), theme.border_subtle);
                let dlw = measure_text("Dismiss", (11.0 * s).max(9.5), false);
                draw_text_vcenter(buffer, buf_w, buf_h, db.x + ((db.w as f32 - dlw) * 0.5).round() as i32, db.y, db.h, db.x + db.w as i32, "Dismiss", (11.0 * s).max(9.5), theme.text_secondary, false);
            }
        }

        // Recent Files section
        let recent_hits: Vec<BoxHit> = hits.iter().copied().filter(|h| matches!(h.hit, OverlayHit::WelcomeRecent(_))).collect();
        if let Some(first) = recent_hits.first() {
            let hdr_y = first.y - (20.0 * s).round() as i32;
            draw_text(buffer, buf_w, buf_h, cx + pad, hdr_y, "Recent Files", (11.0 * s).max(9.5), theme.text_muted, true);
            for rh in recent_hits {
                let OverlayHit::WelcomeRecent(idx) = rh.hit else { continue };
                let Some(path) = self.recent_files.get(idx) else { continue };
                let hov = self.hovered_widget == Some(UiHit::Overlay(rh.hit));
                if hov {
                    fill_rounded_rect(buffer, buf_w, buf_h, rh.x, rh.y, rh.w, rh.h, (5.0 * s).max(3.0), theme.hover_bg);
                }
                let ic = (14.0 * s).round() as u32;
                draw_icon(buffer, buf_w, buf_h, UiIcon::Document, rh.x + (6.0 * s).round() as i32, rh.y + ((rh.h - ic) / 2) as i32, ic, theme.accent);
                let fname = path.file_name().and_then(|s| s.to_str()).unwrap_or("document.pdf");
                let text_x = rh.x + (26.0 * s).round() as i32;
                let max_w = (rh.x + rh.w as i32 - text_x - 8).max(20) as f32;
                let short = truncate_ellipsis(fname, max_w, sub_sz, false);
                draw_text_vcenter(buffer, buf_w, buf_h, text_x, rh.y, rh.h, rh.x + rh.w as i32 - 6, &short, sub_sz, theme.text_primary, false);
            }
        }
    }

    pub(super) fn hit_test_welcome(
        &self,
        mx: f64,
        my: f64,
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) -> Option<OverlayHit> {
        if !self.is_showing_landing_page() || self.should_show_quran_landing() {
            return None;
        }
        let (_, hits) = self.layout_welcome(buf_w, buf_h, top_bars_h, status_bar_h, sf);
        let ix = mx.round() as i32;
        let iy = my.round() as i32;
        hits.into_iter().find(|h| h.contains(ix, iy)).map(|h| h.hit)
    }

    /// Computes Floating Search Pill geometry anchored at the top-right of the page canvas.
    fn layout_floating_search(&self, buf_w: u32, top_bars_h: u32, sf: f64) -> ((i32, i32, u32, u32), Vec<BoxHit>) {
        let s = sf as f32;
        let pw = ((446.0 * s).round() as u32).min(buf_w.saturating_sub(24));
        let ph = (38.0 * s).round() as u32;
        let px = (buf_w as i32) - pw as i32 - (16.0 * s).round() as i32;
        let py = top_bars_h as i32 + (12.0 * s).round() as i32;

        let btn_sz = (24.0 * s).round() as u32;
        let aa_w = (28.0 * s).round() as u32;
        let ww_w = (26.0 * s).round() as u32;
        let gap = (4.0 * s).round() as i32;
        let by = py + ((ph.saturating_sub(btn_sz)) / 2) as i32;

        let close_x = px + pw as i32 - btn_sz as i32 - (7.0 * s).round() as i32;
        let next_x = close_x - btn_sz as i32 - gap;
        let prev_x = next_x - btn_sz as i32 - gap;
        let ww_x = prev_x - ww_w as i32 - gap - (2.0 * s).round() as i32;
        let aa_x = ww_x - aa_w as i32 - gap;
        let hits = vec![
            BoxHit { x: aa_x, y: by, w: aa_w, h: btn_sz, hit: OverlayHit::SearchCaseToggle },
            BoxHit { x: ww_x, y: by, w: ww_w, h: btn_sz, hit: OverlayHit::SearchWholeWordToggle },
            BoxHit { x: prev_x, y: by, w: btn_sz, h: btn_sz, hit: OverlayHit::SearchPrev },
            BoxHit { x: next_x, y: by, w: btn_sz, h: btn_sz, hit: OverlayHit::SearchNext },
            BoxHit { x: close_x, y: by, w: btn_sz, h: btn_sz, hit: OverlayHit::SearchClose },
        ];
        ((px, py, pw, ph), hits)
    }

    /// Draws the Floating Search Bar (`Ctrl/Cmd+F`) or interactive dialog card for `InputMode`.
    #[inline(never)]
    pub(super) fn draw_active_input_overlay(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        sf: f64,
    ) {
        if let Some(ref bm) = self.batch_optimize {
            self.draw_batch_optimize_modal(buffer, buf_w, buf_h, top_bars_h, sf, bm);
            return;
        }
        let theme = self.ui_theme();
        let s = sf as f32;
        match &self.input_mode {
            InputMode::Normal => {}
            InputMode::RestoreSessionPrompt { .. }
                if self.active_screen() == super::screen::ActiveScreen::ClassicLanding =>
            {
                // Rendered inline inside the Welcome card
            }
            InputMode::SearchText { .. } if self.uses_docubench_search_sidebar() => {
                // Docubench uses the Left Search Sidebar exclusively (never floating top-right bar)
            }
            InputMode::SearchText { query_input } => {
                let ((px, py, pw, ph), hits) = self.layout_floating_search(buf_w, top_bars_h, sf);
                let focused = self.search.bar_focused;
                let margin = (12.0 * s).ceil() as i32;
                let bx0 = (px - margin).max(0);
                let by0 = (py - margin).max(0);
                let bx1 = (px + pw as i32 + margin).min(buf_w as i32);
                let by1 = (py + ph as i32 + margin).min(buf_h as i32);
                let bw = (bx1 - bx0).max(0) as usize;
                let bh = (by1 - by0).max(0) as usize;
                let saved_bg = if !focused && bw > 0 && bh > 0 {
                    let mut bg = Vec::with_capacity(bw * bh);
                    for y in by0..by1 {
                        let row = y as usize * buf_w as usize;
                        bg.extend_from_slice(&buffer[row + bx0 as usize..row + bx1 as usize]);
                    }
                    Some(bg)
                } else {
                    None
                };

                let rad = (8.0 * s).clamp(5.0, 14.0);
                draw_soft_shadow(buffer, buf_w, buf_h, px, py, pw, ph, rad, (8.0 * s).round() as i32, (3.0 * s).round() as i32, theme.shadow_rgb, theme.shadow_max_alpha);
                fill_rounded_rect(buffer, buf_w, buf_h, px, py, pw, ph, rad, theme.surface_bg);
                stroke_rounded_rect(buffer, buf_w, buf_h, px, py, pw, ph, rad, if focused { theme.accent } else { theme.border_subtle });

                let ic = (14.0 * s).round() as u32;
                draw_icon(buffer, buf_w, buf_h, UiIcon::Search, px + (10.0 * s).round() as i32, py + ((ph - ic) / 2) as i32, ic, if focused { theme.accent } else { theme.text_secondary });

                let body_sz = (12.0 * s).clamp(10.0, 26.0);
                let small_sz = (10.5 * s).clamp(9.0, 22.0);
                let first_btn_x = hits[0].x;
                let total_matches = self.active_search_match_count();
                let count_str = if total_matches > 0 {
                    format!("{}/{}", self.search.current_match + 1, total_matches)
                } else {
                    String::new()
                };
                let count_w = if count_str.is_empty() {
                    0
                } else {
                    measure_text(&count_str, small_sz, false).ceil() as i32 + (8.0 * s).round() as i32
                };
                let input_x = px + (30.0 * s).round() as i32;
                let input_max_x = (first_btn_x - count_w - 6).max(input_x + 20);
                let display = if query_input.is_empty() {
                    if focused { "Find in the document... |" } else { "Find in the document..." }.to_string()
                } else if focused {
                    format!("{query_input}|")
                } else {
                    query_input.clone()
                };
                let fg = if query_input.is_empty() { theme.text_muted } else { theme.text_primary };
                draw_text_vcenter(buffer, buf_w, buf_h, input_x, py, ph, input_max_x, &display, body_sz, fg, false);

                if !count_str.is_empty() {
                    draw_text_vcenter(buffer, buf_w, buf_h, input_max_x + 2, py, ph, first_btn_x - 4, &count_str, small_sz, theme.text_muted, false);
                }

                for h in hits {
                    let hov = self.hovered_widget == Some(UiHit::Overlay(h.hit));
                    match h.hit {
                        OverlayHit::SearchCaseToggle => {
                            let active = self.search.case_sensitive;
                            let bg = if active {
                                theme.accent
                            } else if hov {
                                theme.hover_bg
                            } else {
                                theme.surface_elevated
                            };
                            fill_rounded_rect(buffer, buf_w, buf_h, h.x, h.y, h.w, h.h, 4.0, bg);
                            if !active {
                                stroke_rounded_rect(buffer, buf_w, buf_h, h.x, h.y, h.w, h.h, 4.0, theme.border_subtle);
                            }
                            let fg_c = if active { theme.text_on_accent } else { theme.text_secondary };
                            let tw = measure_text("Aa", small_sz, true);
                            draw_text_vcenter(buffer, buf_w, buf_h, h.x + ((h.w as f32 - tw) * 0.5).round() as i32, h.y, h.h, h.x + h.w as i32, "Aa", small_sz, fg_c, true);
                        }
                        OverlayHit::SearchWholeWordToggle => {
                            let active = self.search.whole_word;
                            let bg = if active {
                                theme.accent
                            } else if hov {
                                theme.hover_bg
                            } else {
                                theme.surface_elevated
                            };
                            fill_rounded_rect(buffer, buf_w, buf_h, h.x, h.y, h.w, h.h, 4.0, bg);
                            if !active {
                                stroke_rounded_rect(buffer, buf_w, buf_h, h.x, h.y, h.w, h.h, 4.0, theme.border_subtle);
                            }
                            let fg_c = if active { theme.text_on_accent } else { theme.text_secondary };
                            let tw = measure_text("W", small_sz, true);
                            draw_text_vcenter(buffer, buf_w, buf_h, h.x + ((h.w as f32 - tw) * 0.5).round() as i32, h.y, h.h, h.x + h.w as i32, "W", small_sz, fg_c, true);
                        }
                        OverlayHit::SearchPrev | OverlayHit::SearchNext | OverlayHit::SearchClose => {
                            if hov {
                                fill_rounded_rect(buffer, buf_w, buf_h, h.x, h.y, h.w, h.h, 4.0, theme.hover_bg);
                            }
                            let icon = match h.hit {
                                OverlayHit::SearchPrev => UiIcon::MoveUp,
                                OverlayHit::SearchNext => UiIcon::ChevronDown,
                                _ => UiIcon::Close,
                            };
                            let b_ic = (12.0 * s).round() as u32;
                            draw_icon(buffer, buf_w, buf_h, icon, h.x + ((h.w - b_ic) / 2) as i32, h.y + ((h.h - b_ic) / 2) as i32, b_ic, theme.text_secondary);
                        }
                        _ => {}
                    }
                }

                if let Some(bg) = saved_bg {
                    for row_i in 0..bh {
                        let y = by0 + row_i as i32;
                        let dst_off = y as usize * buf_w as usize + bx0 as usize;
                        let bg_off = row_i * bw;
                        for col_i in 0..bw {
                            let fg_px = buffer[dst_off + col_i];
                            let bg_px = bg[bg_off + col_i];
                            buffer[dst_off + col_i] = ((fg_px >> 1) & 0x007F_7F7F) + ((bg_px >> 1) & 0x007F_7F7F);
                        }
                    }
                }
            }
            InputMode::OptimizePrompt {
                preset,
                mode,
                clean_scans,
                scan_mode,
                grain_despeckle,
                strip_font_hinting,
                previewing,
            } => {
                self.draw_optimize_card(
                    buffer,
                    buf_w,
                    buf_h,
                    top_bars_h,
                    sf,
                    *preset,
                    *mode,
                    *clean_scans,
                    *scan_mode,
                    *grain_despeckle,
                    *strip_font_hinting,
                    *previewing,
                );
            }
            InputMode::PdfLayersModal {
                layers,
                selected_idx,
                scroll_offset,
            } => {
                self.draw_pdf_layers_card(
                    buffer,
                    buf_w,
                    buf_h,
                    top_bars_h,
                    sf,
                    layers,
                    *selected_idx,
                    *scroll_offset,
                );
            }
            _ => {
                self.draw_generic_prompt_card(buffer, buf_w, buf_h, top_bars_h, sf);
            }
        }
    }

    /// Opens the interactive PDF Layers (Optional Content Groups / OCG) dialog if the
    /// active PDF defines layers, or shows a friendly status notice otherwise.
    pub(super) fn open_pdf_layers_modal(&mut self) {
        if self.ui_skin.is_docubench() {
            self.open_left_sidebar_panel(super::left_rail::LeftSidebarPanel::Layers);
            return;
        }
        let Some(doc) = self.doc.as_ref() else {
            self.status_notice = Some("Open a PDF first to inspect PDF Layers".to_string());
            return;
        };
        let bytes = match doc.save_to_bytes() {
            Ok(b) => b,
            Err(e) => {
                self.status_notice = Some(format!("Could not read PDF layers: {e}"));
                return;
            }
        };
        let layers = crate::pdf_layers::list_pdf_layers(&bytes);
        if layers.is_empty() {
            self.status_notice = Some(
                "This PDF does not contain Optional Content Groups (Layers)".to_string(),
            );
            return;
        }
        self.input_mode = InputMode::PdfLayersModal {
            layers,
            selected_idx: 0,
            scroll_offset: 0,
        };
        self.update_title_bar();
        self.request_redraw();
    }

    /// Toggles a single PDF layer live, reloads PDFium preserving page/zoom/scroll, and supports Ctrl+Z undo.
    pub(super) fn toggle_pdf_layer_at(&mut self, idx: usize) {
        let (obj_id, layer_name, new_visible) = match &self.input_mode {
            InputMode::PdfLayersModal { layers, .. } => {
                let Some(layer) = layers.get(idx) else {
                    return;
                };
                (layer.obj_id, layer.name.clone(), !layer.visible)
            }
            _ => return,
        };
        self.push_undo_snapshot();
        let res = self
            .doc
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("No open PDF"))
            .and_then(|d| Ok(d.save_to_bytes()?))
            .and_then(|bytes| {
                crate::pdf_layers::set_pdf_layer_visibility_bytes(&bytes, obj_id, new_visible)
            })
            .and_then(|updated| self.engine.load_pdf_from_bytes_safe(updated));
        match res {
            Ok(new_doc) => {
                self.doc = Some(new_doc);
                self.history.has_unsaved_edits = true;
                self.invalidate_page_caches();
                self.grid.thumbnail_cache.clear();
                if let InputMode::PdfLayersModal {
                    layers,
                    selected_idx,
                    ..
                } = &mut self.input_mode
                {
                    if let Some(l) = layers.get_mut(idx) {
                        l.visible = new_visible;
                    }
                    *selected_idx = idx;
                }
                self.status_notice = Some(format!(
                    "Layer '{}' {} (Ctrl+Z to undo, S to save)",
                    layer_name,
                    if new_visible { "SHOWN" } else { "HIDDEN" }
                ));
            }
            Err(e) => {
                let _ = self.history.undo_stack.pop_back();
                self.status_notice = Some(format!("Layer toggle failed: {e}"));
            }
        }
        self.update_title_bar();
        self.request_redraw();
    }

    /// Shows or hides all PDF layers at once, reloading PDFium live with full Ctrl+Z undo.
    pub(super) fn set_all_pdf_layers_visible(&mut self, visible: bool) {
        if !matches!(self.input_mode, InputMode::PdfLayersModal { .. }) {
            return;
        }
        self.push_undo_snapshot();
        let res = self
            .doc
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("No open PDF"))
            .and_then(|d| Ok(d.save_to_bytes()?))
            .and_then(|bytes| {
                crate::pdf_layers::set_all_pdf_layers_visibility_bytes(&bytes, visible)
            })
            .and_then(|updated| self.engine.load_pdf_from_bytes_safe(updated));
        match res {
            Ok(new_doc) => {
                self.doc = Some(new_doc);
                self.history.has_unsaved_edits = true;
                self.invalidate_page_caches();
                self.grid.thumbnail_cache.clear();
                if let InputMode::PdfLayersModal { layers, .. } = &mut self.input_mode {
                    for l in layers.iter_mut() {
                        l.visible = visible;
                    }
                }
                self.status_notice = Some(format!(
                    "All PDF layers {} (Ctrl+Z to undo, S to save)",
                    if visible { "SHOWN" } else { "HIDDEN" }
                ));
            }
            Err(e) => {
                let _ = self.history.undo_stack.pop_back();
                self.status_notice = Some(format!("Update all layers failed: {e}"));
            }
        }
        self.update_title_bar();
        self.request_redraw();
    }

    pub(super) const PDF_LAYERS_MAX_VISIBLE_ROWS: usize = 8;

    fn layout_pdf_layers_card(
        &self,
        buf_w: u32,
        top_bars_h: u32,
        sf: f64,
        layer_count: usize,
        scroll_offset: usize,
    ) -> ((i32, i32, u32, u32), Vec<BoxHit>) {
        let s = sf as f32;
        let visible_rows = layer_count.clamp(1, Self::PDF_LAYERS_MAX_VISIBLE_ROWS);
        let row_h = (30.0 * s).round() as u32;
        let row_gap = (4.0 * s).round() as i32;
        let list_h = (visible_rows as u32) * row_h + ((visible_rows.saturating_sub(1)) as i32 * row_gap) as u32;
        let has_scroll = layer_count > Self::PDF_LAYERS_MAX_VISIBLE_ROWS;
        let scroll_bar_h = if has_scroll { (26.0 * s).round() as u32 } else { 0 };

        let cw = ((460.0 * s).round() as u32).min(buf_w.saturating_sub(24));
        let ch = (112.0 * s).round() as u32 + list_h + scroll_bar_h;
        let cx = (buf_w.saturating_sub(cw) / 2) as i32;
        let cy = top_bars_h as i32 + (18.0 * s).round() as i32;
        let pad = (16.0 * s).round() as i32;

        let mut hits = Vec::with_capacity(visible_rows + 5);
        let list_x = cx + pad;
        let list_w = cw.saturating_sub((pad * 2) as u32);
        let mut ry = cy + (56.0 * s).round() as i32;
        let end_idx = (scroll_offset + Self::PDF_LAYERS_MAX_VISIBLE_ROWS).min(layer_count);
        for idx in scroll_offset..end_idx {
            hits.push(BoxHit {
                x: list_x,
                y: ry,
                w: list_w,
                h: row_h,
                hit: OverlayHit::LayerToggle(idx),
            });
            ry += row_h as i32 + row_gap;
        }

        if has_scroll {
            let sy = ry + (2.0 * s).round() as i32;
            let sbtn_w = (76.0 * s).round() as u32;
            let sbtn_h = (22.0 * s).round() as u32;
            hits.push(BoxHit {
                x: list_x,
                y: sy,
                w: sbtn_w,
                h: sbtn_h,
                hit: OverlayHit::LayersScrollUp,
            });
            hits.push(BoxHit {
                x: list_x + sbtn_w as i32 + (6.0 * s).round() as i32,
                y: sy,
                w: sbtn_w,
                h: sbtn_h,
                hit: OverlayHit::LayersScrollDown,
            });
        }

        let btn_h = (28.0 * s).round() as u32;
        let by = cy + ch as i32 - (40.0 * s).round() as i32;
        let show_w = (96.0 * s).round() as u32;
        let hide_w = (92.0 * s).round() as u32;
        let done_w = (88.0 * s).round() as u32;
        hits.push(BoxHit {
            x: cx + pad,
            y: by,
            w: show_w,
            h: btn_h,
            hit: OverlayHit::LayersShowAll,
        });
        hits.push(BoxHit {
            x: cx + pad + show_w as i32 + (6.0 * s).round() as i32,
            y: by,
            w: hide_w,
            h: btn_h,
            hit: OverlayHit::LayersHideAll,
        });
        hits.push(BoxHit {
            x: cx + cw as i32 - pad - done_w as i32,
            y: by,
            w: done_w,
            h: btn_h,
            hit: OverlayHit::PromptCancel,
        });

        ((cx, cy, cw, ch), hits)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_pdf_layers_card(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        sf: f64,
        layers: &[crate::pdf_layers::PdfLayerInfo],
        selected_idx: usize,
        scroll_offset: usize,
    ) {
        let theme = self.ui_theme();
        let s = sf as f32;
        let ((cx, cy, cw, ch), hits) =
            self.layout_pdf_layers_card(buf_w, top_bars_h, sf, layers.len(), scroll_offset);
        let rad = (10.0 * s).clamp(6.0, 16.0);
        draw_soft_shadow(
            buffer,
            buf_w,
            buf_h,
            cx,
            cy,
            cw,
            ch,
            rad,
            (10.0 * s).round() as i32,
            (4.0 * s).round() as i32,
            theme.shadow_rgb,
            theme.shadow_max_alpha,
        );
        fill_rounded_rect(buffer, buf_w, buf_h, cx, cy, cw, ch, rad, theme.surface_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, cx, cy, cw, ch, rad, theme.border_subtle);

        let pad = (16.0 * s).round() as i32;
        let title_sz = (13.5 * s).clamp(11.0, 28.0);
        let hint_sz = (11.0 * s).clamp(9.5, 22.0);
        let body_sz = (12.0 * s).clamp(10.0, 24.0);

        let shown = layers.iter().filter(|l| l.visible).count();
        draw_text_clipped(
            buffer,
            buf_w,
            buf_h,
            cx + pad,
            cy + (12.0 * s).round() as i32,
            cx + cw as i32 - pad,
            "PDF Layers (Optional Content)",
            title_sz,
            theme.text_primary,
            true,
        );
        let sub = format!(
            "{shown} of {} visible  •  Click or Space/Enter to toggle",
            layers.len()
        );
        draw_text_clipped(
            buffer,
            buf_w,
            buf_h,
            cx + pad,
            cy + (32.0 * s).round() as i32,
            cx + cw as i32 - pad,
            &sub,
            hint_sz,
            theme.text_muted,
            false,
        );

        let cb_sz = (16.0 * s).round() as u32;
        for hb in &hits {
            match hb.hit {
                OverlayHit::LayerToggle(idx) => {
                    let Some(layer) = layers.get(idx) else {
                        continue;
                    };
                    let is_sel = idx == selected_idx;
                    let hov = self.hovered_widget == Some(UiHit::Overlay(hb.hit));
                    let row_bg = if is_sel {
                        theme.accent_soft_bg
                    } else if hov {
                        theme.hover_bg
                    } else {
                        theme.surface_elevated
                    };
                    let row_bd = if is_sel { theme.accent } else { theme.border_subtle };
                    fill_rounded_rect(
                        buffer,
                        buf_w,
                        buf_h,
                        hb.x,
                        hb.y,
                        hb.w,
                        hb.h,
                        (6.0 * s).max(4.0),
                        row_bg,
                    );
                    stroke_rounded_rect(
                        buffer,
                        buf_w,
                        buf_h,
                        hb.x,
                        hb.y,
                        hb.w,
                        hb.h,
                        (6.0 * s).max(4.0),
                        row_bd,
                    );

                    // Checkbox square
                    let cbx = hb.x + (9.0 * s).round() as i32;
                    let cby = hb.y + ((hb.h.saturating_sub(cb_sz)) / 2) as i32;
                    let cb_bg = if layer.visible {
                        theme.accent
                    } else {
                        theme.surface_bg
                    };
                    let cb_bd = if layer.visible {
                        theme.accent
                    } else {
                        theme.text_muted
                    };
                    fill_rounded_rect(buffer, buf_w, buf_h, cbx, cby, cb_sz, cb_sz, (3.5 * s).max(2.0), cb_bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, cbx, cby, cb_sz, cb_sz, (3.5 * s).max(2.0), cb_bd);
                    if layer.visible {
                        let chk_sz = (11.0 * s).clamp(9.0, 20.0);
                        let tw = measure_text("✓", chk_sz, true);
                        draw_text_vcenter(
                            buffer,
                            buf_w,
                            buf_h,
                            cbx + ((cb_sz as f32 - tw) * 0.5).round() as i32,
                            cby,
                            cb_sz,
                            cbx + cb_sz as i32,
                            "✓",
                            chk_sz,
                            theme.text_on_accent,
                            true,
                        );
                    }

                    // Layer name
                    let text_x = cbx + cb_sz as i32 + (10.0 * s).round() as i32;
                    let state_lbl = if layer.visible { "ON" } else { "OFF" };
                    let state_w = measure_text(state_lbl, hint_sz, true).ceil() as i32 + (12.0 * s).round() as i32;
                    let max_name_w = (hb.x + hb.w as i32 - state_w - text_x).max(40) as f32;
                    let clipped = truncate_ellipsis(&layer.name, max_name_w, body_sz, is_sel);
                    let fg = if layer.visible {
                        theme.text_primary
                    } else {
                        theme.text_muted
                    };
                    draw_text_vcenter(
                        buffer,
                        buf_w,
                        buf_h,
                        text_x,
                        hb.y,
                        hb.h,
                        hb.x + hb.w as i32 - state_w,
                        &clipped,
                        body_sz,
                        fg,
                        is_sel,
                    );
                    draw_text_vcenter(
                        buffer,
                        buf_w,
                        buf_h,
                        hb.x + hb.w as i32 - state_w + (4.0 * s).round() as i32,
                        hb.y,
                        hb.h,
                        hb.x + hb.w as i32 - (6.0 * s).round() as i32,
                        state_lbl,
                        hint_sz,
                        if layer.visible { theme.accent } else { theme.text_muted },
                        true,
                    );
                }
                OverlayHit::LayersScrollUp | OverlayHit::LayersScrollDown => {
                    let lbl = if hb.hit == OverlayHit::LayersScrollUp {
                        "▲ Up"
                    } else {
                        "▼ Down"
                    };
                    let hov = self.hovered_widget == Some(UiHit::Overlay(hb.hit));
                    let bg = if hov { theme.hover_bg } else { theme.surface_elevated };
                    fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, (5.0 * s).max(3.0), bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, (5.0 * s).max(3.0), theme.border_subtle);
                    let tw = measure_text(lbl, hint_sz, false);
                    draw_text_vcenter(
                        buffer,
                        buf_w,
                        buf_h,
                        hb.x + ((hb.w as f32 - tw) * 0.5).round() as i32,
                        hb.y,
                        hb.h,
                        hb.x + hb.w as i32,
                        lbl,
                        hint_sz,
                        theme.text_secondary,
                        false,
                    );
                }
                OverlayHit::LayersShowAll | OverlayHit::LayersHideAll => {
                    let lbl = if hb.hit == OverlayHit::LayersShowAll {
                        "Show All (A)"
                    } else {
                        "Hide All (H)"
                    };
                    let hov = self.hovered_widget == Some(UiHit::Overlay(hb.hit));
                    let bg = if hov { theme.hover_bg } else { theme.surface_elevated };
                    fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, (6.0 * s).max(4.0), bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, (6.0 * s).max(4.0), theme.border_subtle);
                    let tw = measure_text(lbl, hint_sz, false);
                    draw_text_vcenter(
                        buffer,
                        buf_w,
                        buf_h,
                        hb.x + ((hb.w as f32 - tw) * 0.5).round() as i32,
                        hb.y,
                        hb.h,
                        hb.x + hb.w as i32,
                        lbl,
                        hint_sz,
                        theme.text_primary,
                        false,
                    );
                }
                OverlayHit::PromptCancel => {
                    let hov = self.hovered_widget == Some(UiHit::Overlay(hb.hit));
                    let bg = if hov { theme.accent_hover } else { theme.accent };
                    fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, (6.0 * s).max(4.0), bg);
                    let lbl = "Done (Esc)";
                    let tw = measure_text(lbl, hint_sz, true);
                    draw_text_vcenter(
                        buffer,
                        buf_w,
                        buf_h,
                        hb.x + ((hb.w as f32 - tw) * 0.5).round() as i32,
                        hb.y,
                        hb.h,
                        hb.x + hb.w as i32,
                        lbl,
                        hint_sz,
                        theme.text_on_accent,
                        true,
                    );
                }
                _ => {}
            }
        }
    }

    fn layout_optimize_card(&self, buf_w: u32, top_bars_h: u32, sf: f64) -> ((i32, i32, u32, u32), Vec<BoxHit>) {
        let s = sf as f32;
        let cw = ((440.0 * s).round() as u32).min(buf_w.saturating_sub(24));
        let ch = (314.0 * s).round() as u32;
        let cx = (buf_w.saturating_sub(cw) / 2) as i32;
        let cy = top_bars_h as i32 + (18.0 * s).round() as i32;

        let pad = (16.0 * s).round() as i32;
        let iw = cw.saturating_sub((pad * 2) as u32);
        let gap = (6.0 * s).round() as i32;
        let row_h = (27.0 * s).round() as u32;
        let w3 = (iw.saturating_sub((gap * 2) as u32)) / 3;
        let w2 = (iw.saturating_sub(gap as u32)) / 2;
        let mut hits = Vec::new();

        // Row 1: Quality Preset (0..3)
        let y1 = cy + (54.0 * s).round() as i32;
        hits.push(BoxHit { x: cx + pad, y: y1, w: w3, h: row_h, hit: OverlayHit::OptimizePreset(0) });
        hits.push(BoxHit { x: cx + pad + w3 as i32 + gap, y: y1, w: w3, h: row_h, hit: OverlayHit::OptimizePreset(1) });
        hits.push(BoxHit { x: cx + pad + (w3 as i32 + gap) * 2, y: y1, w: iw.saturating_sub(w3 * 2 + (gap * 2) as u32), h: row_h, hit: OverlayHit::OptimizePreset(2) });

        // Row 2: Color Mode (3..6)
        let y2 = y1 + row_h as i32 + (22.0 * s).round() as i32;
        hits.push(BoxHit { x: cx + pad, y: y2, w: w3, h: row_h, hit: OverlayHit::OptimizeColor(0) });
        hits.push(BoxHit { x: cx + pad + w3 as i32 + gap, y: y2, w: w3, h: row_h, hit: OverlayHit::OptimizeColor(1) });
        hits.push(BoxHit { x: cx + pad + (w3 as i32 + gap) * 2, y: y2, w: iw.saturating_sub(w3 * 2 + (gap * 2) as u32), h: row_h, hit: OverlayHit::OptimizeColor(2) });

        // Row 3: Scan Mode (6..9)
        let y3 = y2 + row_h as i32 + (22.0 * s).round() as i32;
        hits.push(BoxHit { x: cx + pad, y: y3, w: w3, h: row_h, hit: OverlayHit::OptimizeScanMode(0) });
        hits.push(BoxHit { x: cx + pad + w3 as i32 + gap, y: y3, w: w3, h: row_h, hit: OverlayHit::OptimizeScanMode(1) });
        hits.push(BoxHit { x: cx + pad + (w3 as i32 + gap) * 2, y: y3, w: iw.saturating_sub(w3 * 2 + (gap * 2) as u32), h: row_h, hit: OverlayHit::OptimizeScanMode(2) });

        // Row 4: Grain Despeckle + Strip Font Hinting (9..11)
        let y4 = y3 + row_h as i32 + (10.0 * s).round() as i32;
        hits.push(BoxHit { x: cx + pad, y: y4, w: w2, h: row_h, hit: OverlayHit::OptimizeCycleGrain });
        hits.push(BoxHit { x: cx + pad + w2 as i32 + gap, y: y4, w: iw.saturating_sub(w2 + gap as u32), h: row_h, hit: OverlayHit::OptimizeToggleFonts });

        // Row 5: Clean Scans + Preview Page (11..13)
        let y5 = y4 + row_h as i32 + (8.0 * s).round() as i32;
        hits.push(BoxHit { x: cx + pad, y: y5, w: w2, h: row_h, hit: OverlayHit::OptimizeToggleClean });
        hits.push(BoxHit { x: cx + pad + w2 as i32 + gap, y: y5, w: iw.saturating_sub(w2 + gap as u32), h: row_h, hit: OverlayHit::OptimizeTogglePreview });

        // Row 6: Optimize + Cancel (13..15)
        let y6 = cy + ch as i32 - (40.0 * s).round() as i32;
        let btn_h = (28.0 * s).round() as u32;
        let cancel_w = (80.0 * s).round() as u32;
        let run_w = (128.0 * s).round() as u32;
        let cancel_x = cx + cw as i32 - pad - cancel_w as i32;
        let run_x = cancel_x - run_w as i32 - gap;
        hits.push(BoxHit { x: run_x, y: y6, w: run_w, h: btn_h, hit: OverlayHit::PromptSubmit });
        hits.push(BoxHit { x: cancel_x, y: y6, w: cancel_w, h: btn_h, hit: OverlayHit::PromptCancel });

        ((cx, cy, cw, ch), hits)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_optimize_card(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        sf: f64,
        preset: crate::optimize::OptimizePreset,
        mode: crate::optimize::ColorMode,
        clean_scans: bool,
        scan_mode: crate::optimize::ScanOptimizeMode,
        grain_despeckle: u8,
        strip_font_hinting: bool,
        previewing: bool,
    ) {
        let theme = self.ui_theme();
        let s = sf as f32;
        let ((cx, cy, cw, ch), hits) = self.layout_optimize_card(buf_w, top_bars_h, sf);
        let rad = (10.0 * s).clamp(6.0, 16.0);
        draw_soft_shadow(buffer, buf_w, buf_h, cx, cy, cw, ch, rad, (10.0 * s).round() as i32, (4.0 * s).round() as i32, theme.shadow_rgb, theme.shadow_max_alpha);
        fill_rounded_rect(buffer, buf_w, buf_h, cx, cy, cw, ch, rad, theme.surface_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, cx, cy, cw, ch, rad, theme.border_subtle);

        let pad = (16.0 * s).round() as i32;
        let title_sz = (14.0 * s).clamp(11.5, 30.0);
        let lbl_sz = (10.5 * s).clamp(9.0, 22.0);
        let body_sz = (11.5 * s).clamp(10.0, 24.0);

        draw_text(buffer, buf_w, buf_h, cx + pad, cy + (12.0 * s).round() as i32, "Optimize PDF (High-Fidelity)", title_sz, theme.text_primary, true);
        fill_rect_clipped(buffer, buf_w, buf_h, cx + 1, cy + (34.0 * s).round() as i32, cw.saturating_sub(2), 1, theme.divider);

        let draw_pill = |buf: &mut [u32], b: BoxHit, txt: &str, active: bool| {
            let hov = self.hovered_widget == Some(UiHit::Overlay(b.hit));
            let bg = if active { theme.accent_soft_bg } else if hov { theme.hover_bg } else { theme.surface_elevated };
            let fg = if active { theme.accent_soft_fg } else { theme.text_primary };
            let brd = if active { theme.accent } else { theme.border_subtle };
            fill_rounded_rect(buf, buf_w, buf_h, b.x, b.y, b.w, b.h, (5.0 * s).max(3.0), bg);
            stroke_rounded_rect(buf, buf_w, buf_h, b.x, b.y, b.w, b.h, (5.0 * s).max(3.0), brd);
            let tw = measure_text(txt, body_sz, active);
            draw_text_vcenter(buf, buf_w, buf_h, b.x + ((b.w as f32 - tw) * 0.5).round() as i32, b.y, b.h, b.x + b.w as i32 - 2, txt, body_sz, fg, active);
        };

        draw_text(buffer, buf_w, buf_h, cx + pad, hits[0].y - (15.0 * s).round() as i32, "Quality Preset (1 / 2 / 3)", lbl_sz, theme.text_muted, true);
        draw_pill(buffer, hits[0], "Smaller 150dpi", preset == crate::optimize::OptimizePreset::Smaller);
        draw_pill(buffer, hits[1], "Balanced 200dpi", preset == crate::optimize::OptimizePreset::Balanced);
        draw_pill(buffer, hits[2], "Print 300dpi", preset == crate::optimize::OptimizePreset::Print);

        let color_lbl = if mode == crate::optimize::ColorMode::BlackWhite {
            "Color Mode (B/W makes signatures jagged)"
        } else {
            "Color Mode (C / G / B)"
        };
        draw_text(buffer, buf_w, buf_h, cx + pad, hits[3].y - (15.0 * s).round() as i32, color_lbl, lbl_sz, if mode == crate::optimize::ColorMode::BlackWhite { theme.warning } else { theme.text_muted }, true);
        draw_pill(buffer, hits[3], "Color", mode == crate::optimize::ColorMode::Color);
        draw_pill(buffer, hits[4], "Grayscale", mode == crate::optimize::ColorMode::Gray);
        draw_pill(buffer, hits[5], "1-Bit B/W", mode == crate::optimize::ColorMode::BlackWhite);

        draw_text(buffer, buf_w, buf_h, cx + pad, hits[6].y - (15.0 * s).round() as i32, "Scan Mode (M) — 300dpi text + color stamps", lbl_sz, theme.text_muted, true);
        draw_pill(buffer, hits[6], "Smart MRC", scan_mode == crate::optimize::ScanOptimizeMode::AutoMrc);
        draw_pill(buffer, hits[7], "B&W Scan", scan_mode == crate::optimize::ScanOptimizeMode::BlackWhiteOnly);
        draw_pill(buffer, hits[8], "Photo / Off", scan_mode == crate::optimize::ScanOptimizeMode::Off);

        let grain_lbl = match grain_despeckle {
            0 => "Grain: Off (D)",
            1 => "Grain: Light (D)",
            2 => "Grain: Med (D)",
            _ => "Grain: Strong (D)",
        };
        draw_pill(buffer, hits[9], grain_lbl, grain_despeckle > 0);
        draw_pill(buffer, hits[10], if strip_font_hinting { "✓ Strip Fonts (F)" } else { "Keep Fonts (F)" }, strip_font_hinting);

        draw_pill(buffer, hits[11], if clean_scans { "✓ Clean Scans (S)" } else { "Clean Scans (S)" }, clean_scans);
        draw_pill(buffer, hits[12], if previewing { "✓ Preview Page (P)" } else { "Preview Page (P)" }, previewing);

        let run_b = hits[13];
        let run_hov = self.hovered_widget == Some(UiHit::Overlay(OverlayHit::PromptSubmit));
        fill_rounded_rect(buffer, buf_w, buf_h, run_b.x, run_b.y, run_b.w, run_b.h, (6.0 * s).max(4.0), if run_hov { theme.accent_hover } else { theme.accent });
        let rtw = measure_text("Optimize (Enter)", body_sz, true);
        draw_text_vcenter(buffer, buf_w, buf_h, run_b.x + ((run_b.w as f32 - rtw) * 0.5).round() as i32, run_b.y, run_b.h, run_b.x + run_b.w as i32, "Optimize (Enter)", body_sz, theme.text_on_accent, true);

        draw_pill(buffer, hits[14], "Cancel", false);
    }

    fn layout_batch_optimize_modal(&self, buf_w: u32, top_bars_h: u32, sf: f64) -> ((i32, i32, u32, u32), Vec<BoxHit>) {
        let s = sf as f32;
        let cw = ((520.0 * s).round() as u32).min(buf_w.saturating_sub(24));
        let ch = (388.0 * s).round() as u32;
        let cx = (buf_w.saturating_sub(cw) / 2) as i32;
        let cy = top_bars_h as i32 + (22.0 * s).round() as i32;

        let pad = (16.0 * s).round() as i32;
        let iw = cw.saturating_sub((pad * 2) as u32);
        let gap = (6.0 * s).round() as i32;
        let row_h = (28.0 * s).round() as u32;
        let w3 = (iw.saturating_sub((gap * 2) as u32)) / 3;
        let w2 = (iw.saturating_sub(gap as u32)) / 2;
        let pick_w = (96.0 * s).round() as u32;
        let mut hits = Vec::new();

        // 0: Input folder picker
        let y_in = cy + (54.0 * s).round() as i32;
        hits.push(BoxHit { x: cx + pad + iw as i32 - pick_w as i32, y: y_in, w: pick_w, h: row_h, hit: OverlayHit::BatchPickInput });

        // 1: Output folder picker
        let y_out = y_in + row_h as i32 + (22.0 * s).round() as i32;
        hits.push(BoxHit { x: cx + pad + iw as i32 - pick_w as i32, y: y_out, w: pick_w, h: row_h, hit: OverlayHit::BatchPickOutput });

        // 2..5: Preset
        let y_pr = y_out + row_h as i32 + (24.0 * s).round() as i32;
        hits.push(BoxHit { x: cx + pad, y: y_pr, w: w3, h: row_h, hit: OverlayHit::BatchPreset(0) });
        hits.push(BoxHit { x: cx + pad + w3 as i32 + gap, y: y_pr, w: w3, h: row_h, hit: OverlayHit::BatchPreset(1) });
        hits.push(BoxHit { x: cx + pad + (w3 as i32 + gap) * 2, y: y_pr, w: iw.saturating_sub(w3 * 2 + (gap * 2) as u32), h: row_h, hit: OverlayHit::BatchPreset(2) });

        // 5..8: Scan Mode
        let y_sm = y_pr + row_h as i32 + (22.0 * s).round() as i32;
        hits.push(BoxHit { x: cx + pad, y: y_sm, w: w3, h: row_h, hit: OverlayHit::BatchScanMode(0) });
        hits.push(BoxHit { x: cx + pad + w3 as i32 + gap, y: y_sm, w: w3, h: row_h, hit: OverlayHit::BatchScanMode(1) });
        hits.push(BoxHit { x: cx + pad + (w3 as i32 + gap) * 2, y: y_sm, w: iw.saturating_sub(w3 * 2 + (gap * 2) as u32), h: row_h, hit: OverlayHit::BatchScanMode(2) });

        // 8..10: Grain + Strip Fonts
        let y_o1 = y_sm + row_h as i32 + (10.0 * s).round() as i32;
        hits.push(BoxHit { x: cx + pad, y: y_o1, w: w2, h: row_h, hit: OverlayHit::BatchCycleGrain });
        hits.push(BoxHit { x: cx + pad + w2 as i32 + gap, y: y_o1, w: iw.saturating_sub(w2 + gap as u32), h: row_h, hit: OverlayHit::BatchToggleFonts });

        // 10..12: Skip Existing + Write CSV Report
        let y_o2 = y_o1 + row_h as i32 + (8.0 * s).round() as i32;
        hits.push(BoxHit { x: cx + pad, y: y_o2, w: w2, h: row_h, hit: OverlayHit::BatchToggleSkip });
        hits.push(BoxHit { x: cx + pad + w2 as i32 + gap, y: y_o2, w: iw.saturating_sub(w2 + gap as u32), h: row_h, hit: OverlayHit::BatchToggleCsv });

        // 12..14: Start + Close/Cancel
        let y_btn = cy + ch as i32 - (40.0 * s).round() as i32;
        let btn_h = (28.0 * s).round() as u32;
        let close_w = (96.0 * s).round() as u32;
        let start_w = (132.0 * s).round() as u32;
        let close_x = cx + cw as i32 - pad - close_w as i32;
        let start_x = close_x - start_w as i32 - gap;
        hits.push(BoxHit { x: start_x, y: y_btn, w: start_w, h: btn_h, hit: OverlayHit::BatchStart });
        hits.push(BoxHit { x: close_x, y: y_btn, w: close_w, h: btn_h, hit: OverlayHit::BatchClose });

        ((cx, cy, cw, ch), hits)
    }

    fn draw_batch_optimize_modal(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        sf: f64,
        bm: &BatchOptimizeModal,
    ) {
        let theme = self.ui_theme();
        let s = sf as f32;
        let ((cx, cy, cw, ch), hits) = self.layout_batch_optimize_modal(buf_w, top_bars_h, sf);
        let rad = (10.0 * s).clamp(6.0, 16.0);
        draw_soft_shadow(buffer, buf_w, buf_h, cx, cy, cw, ch, rad, (12.0 * s).round() as i32, (4.0 * s).round() as i32, theme.shadow_rgb, theme.shadow_max_alpha);
        fill_rounded_rect(buffer, buf_w, buf_h, cx, cy, cw, ch, rad, theme.surface_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, cx, cy, cw, ch, rad, theme.border_subtle);

        let pad = (16.0 * s).round() as i32;
        let title_sz = (14.5 * s).clamp(11.5, 30.0);
        let lbl_sz = (10.5 * s).clamp(9.0, 22.0);
        let body_sz = (11.5 * s).clamp(10.0, 24.0);

        draw_text(buffer, buf_w, buf_h, cx + pad, cy + (12.0 * s).round() as i32, "Batch Optimize Folder", title_sz, theme.text_primary, true);
        fill_rect_clipped(buffer, buf_w, buf_h, cx + 1, cy + (34.0 * s).round() as i32, cw.saturating_sub(2), 1, theme.divider);

        let draw_pill = |buf: &mut [u32], b: BoxHit, txt: &str, active: bool| {
            let hov = self.hovered_widget == Some(UiHit::Overlay(b.hit));
            let bg = if active { theme.accent_soft_bg } else if hov { theme.hover_bg } else { theme.surface_elevated };
            let fg = if active { theme.accent_soft_fg } else { theme.text_primary };
            let brd = if active { theme.accent } else { theme.border_subtle };
            fill_rounded_rect(buf, buf_w, buf_h, b.x, b.y, b.w, b.h, (5.0 * s).max(3.0), bg);
            stroke_rounded_rect(buf, buf_w, buf_h, b.x, b.y, b.w, b.h, (5.0 * s).max(3.0), brd);
            let tw = measure_text(txt, body_sz, active);
            draw_text_vcenter(buf, buf_w, buf_h, b.x + ((b.w as f32 - tw) * 0.5).round() as i32, b.y, b.h, b.x + b.w as i32 - 2, txt, body_sz, fg, active);
        };

        let draw_path_box = |buf: &mut [u32], btn: BoxHit, label: &str, path: Option<&std::path::PathBuf>| {
            draw_text(buf, buf_w, buf_h, cx + pad, btn.y - (15.0 * s).round() as i32, label, lbl_sz, theme.text_muted, true);
            let box_w = (btn.x - (cx + pad) - (6.0 * s).round() as i32).max(40) as u32;
            fill_rounded_rect(buf, buf_w, buf_h, cx + pad, btn.y, box_w, btn.h, (5.0 * s).max(3.0), theme.surface_elevated);
            stroke_rounded_rect(buf, buf_w, buf_h, cx + pad, btn.y, box_w, btn.h, (5.0 * s).max(3.0), theme.border_subtle);
            let txt = path.map(|p| p.to_string_lossy().to_string()).unwrap_or_else(|| "(Click Browse...)".to_string());
            let fg = if path.is_some() { theme.text_primary } else { theme.text_muted };
            draw_text_vcenter(buf, buf_w, buf_h, cx + pad + (8.0 * s).round() as i32, btn.y, btn.h, cx + pad + box_w as i32 - 6, &txt, body_sz, fg, false);
            draw_pill(buf, btn, "Browse...", false);
        };

        draw_path_box(buffer, hits[0], "Input Folder (scans subfolders recursively)", bm.input_dir.as_ref());
        draw_path_box(buffer, hits[1], "Output Folder (originals are never overwritten)", bm.output_dir.as_ref());

        draw_text(buffer, buf_w, buf_h, cx + pad, hits[2].y - (15.0 * s).round() as i32, "Quality Preset", lbl_sz, theme.text_muted, true);
        draw_pill(buffer, hits[2], "Smaller 150dpi", bm.preset == crate::optimize::OptimizePreset::Smaller);
        draw_pill(buffer, hits[3], "Balanced 200dpi", bm.preset == crate::optimize::OptimizePreset::Balanced);
        draw_pill(buffer, hits[4], "Print 300dpi", bm.preset == crate::optimize::OptimizePreset::Print);

        draw_text(buffer, buf_w, buf_h, cx + pad, hits[5].y - (15.0 * s).round() as i32, "Scan Mode", lbl_sz, theme.text_muted, true);
        draw_pill(buffer, hits[5], "Smart MRC", bm.scan_mode == crate::optimize::ScanOptimizeMode::AutoMrc);
        draw_pill(buffer, hits[6], "B&W Scan", bm.scan_mode == crate::optimize::ScanOptimizeMode::BlackWhiteOnly);
        draw_pill(buffer, hits[7], "Photo / Off", bm.scan_mode == crate::optimize::ScanOptimizeMode::Off);

        let grain_lbl = match bm.grain_despeckle {
            0 => "Grain: Off",
            1 => "Grain: Light",
            2 => "Grain: Med",
            _ => "Grain: Strong",
        };
        draw_pill(buffer, hits[8], grain_lbl, bm.grain_despeckle > 0);
        draw_pill(buffer, hits[9], if bm.strip_font_hinting { "✓ Strip Font Hinting" } else { "Keep Font Hinting" }, bm.strip_font_hinting);

        draw_pill(buffer, hits[10], if bm.skip_existing { "✓ Skip Existing Files" } else { "Overwrite Output" }, bm.skip_existing);
        draw_pill(buffer, hits[11], if bm.write_csv { "✓ Write CSV Report" } else { "No CSV Report" }, bm.write_csv);

        // Progress bar / summary strip
        let y_prog = hits[10].y + hits[10].h as i32 + (12.0 * s).round() as i32;
        let iw = cw.saturating_sub((pad * 2) as u32);
        if let Some(ref runner) = bm.runner {
            let total = runner.total_files().max(1);
            let done = runner.completed_files().min(total);
            let frac = (done as f32 / total as f32).clamp(0.0, 1.0);
            let bar_h = (8.0 * s).round().max(4.0) as u32;
            fill_rounded_rect(buffer, buf_w, buf_h, cx + pad, y_prog, iw, bar_h, (4.0 * s).max(2.0), theme.surface_elevated);
            let fill_w = ((iw as f32) * frac).round() as u32;
            if fill_w > 0 {
                fill_rounded_rect(buffer, buf_w, buf_h, cx + pad, y_prog, fill_w, bar_h, (4.0 * s).max(2.0), theme.accent);
            }
            let status_txt = format!("File {done} / {total}: {}", runner.current_file);
            draw_text(buffer, buf_w, buf_h, cx + pad, y_prog + bar_h as i32 + (5.0 * s).round() as i32, &status_txt, lbl_sz, theme.text_primary, false);
        } else if let Some(ref summary) = bm.last_summary {
            draw_text(buffer, buf_w, buf_h, cx + pad, y_prog + (2.0 * s).round() as i32, summary, lbl_sz, theme.accent, true);
        } else {
            draw_text(buffer, buf_w, buf_h, cx + pad, y_prog + (2.0 * s).round() as i32, "Signed PDFs are safely skipped; non-PDFs are copied unchanged.", lbl_sz, theme.text_muted, false);
        }

        let running = bm.runner.is_some();
        let can_start = !running && bm.input_dir.is_some() && bm.output_dir.is_some();
        let start_b = hits[12];
        let start_hov = can_start && self.hovered_widget == Some(UiHit::Overlay(OverlayHit::BatchStart));
        let start_bg = if !can_start { theme.surface_elevated } else if start_hov { theme.accent_hover } else { theme.accent };
        let start_fg = if !can_start { theme.text_muted } else { theme.text_on_accent };
        fill_rounded_rect(buffer, buf_w, buf_h, start_b.x, start_b.y, start_b.w, start_b.h, (6.0 * s).max(4.0), start_bg);
        let start_lbl = if running { "Running..." } else { "Start Batch" };
        let stw = measure_text(start_lbl, body_sz, true);
        draw_text_vcenter(buffer, buf_w, buf_h, start_b.x + ((start_b.w as f32 - stw) * 0.5).round() as i32, start_b.y, start_b.h, start_b.x + start_b.w as i32, start_lbl, body_sz, start_fg, true);

        draw_pill(buffer, hits[13], if running { "Cancel (Esc)" } else { "Close" }, false);
    }

    fn layout_generic_prompt_card(&self, buf_w: u32, top_bars_h: u32, sf: f64) -> ((i32, i32, u32, u32), Vec<BoxHit>) {
        let s = sf as f32;
        let is_speed = matches!(self.input_mode, InputMode::PageTurnSpeed { .. });
        let cw = ((if is_speed { 510.0 } else { 480.0 } * s).round() as u32).min(buf_w.saturating_sub(24));
        let ch = ((if is_speed { 164.0 } else { 128.0 }) * s).round() as u32;
        let cx = (buf_w.saturating_sub(cw) / 2) as i32;
        let cy = top_bars_h as i32 + (18.0 * s).round() as i32;
        let pad = (16.0 * s).round() as i32;
        let btn_h = (28.0 * s).round() as u32;
        let by = cy + ch as i32 - (38.0 * s).round() as i32;
        let cancel_w = (76.0 * s).round() as u32;
        let ok_w = (96.0 * s).round() as u32;
        let cancel_x = cx + cw as i32 - pad - cancel_w as i32;
        let ok_x = cancel_x - ok_w as i32 - (6.0 * s).round() as i32;
        let mut hits = vec![
            BoxHit { x: ok_x, y: by, w: ok_w, h: btn_h, hit: OverlayHit::PromptSubmit },
            BoxHit { x: cancel_x, y: by, w: cancel_w, h: btn_h, hit: OverlayHit::PromptCancel },
        ];
        if is_speed {
            let presets: [u16; 6] = [0, 220, 450, 700, 1000, 1400];
            let py = cy + (88.0 * s).round() as i32;
            let ph = (24.0 * s).round() as u32;
            let gap = (6.0 * s).round() as i32;
            let total_w = cw.saturating_sub((pad * 2) as u32) as i32;
            let pw = ((total_w - gap * (presets.len() as i32 - 1)) / presets.len() as i32).max(40) as u32;
            let mut px = cx + pad;
            for ms in presets {
                hits.push(BoxHit { x: px, y: py, w: pw, h: ph, hit: OverlayHit::PageTurnPreset(ms) });
                px += pw as i32 + gap;
            }
        }
        ((cx, cy, cw, ch), hits)
    }

    fn draw_generic_prompt_card(&self, buffer: &mut [u32], buf_w: u32, buf_h: u32, top_bars_h: u32, sf: f64) {
        let theme = self.ui_theme();
        let s = sf as f32;
        let ((cx, cy, cw, ch), hits) = self.layout_generic_prompt_card(buf_w, top_bars_h, sf);
        let rad = (10.0 * s).clamp(6.0, 16.0);
        draw_soft_shadow(buffer, buf_w, buf_h, cx, cy, cw, ch, rad, (10.0 * s).round() as i32, (4.0 * s).round() as i32, theme.shadow_rgb, theme.shadow_max_alpha);
        fill_rounded_rect(buffer, buf_w, buf_h, cx, cy, cw, ch, rad, theme.surface_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, cx, cy, cw, ch, rad, theme.border_subtle);

        let (title, hint, value, ok_lbl, is_confirm_only) = match &self.input_mode {
            InputMode::JumpToPage { input } => ("Jump to Page", "Logical '5', Roman 'ii', or Physical '#5'", input.clone(), "Jump", false),
            InputMode::PageTurnSpeed { input } => (
                "Magazine Page-Turn Animation Speed",
                "Enter duration in milliseconds (0 = Off, up to 3000 ms) or pick a preset:",
                input.clone(),
                "Apply",
                false,
            ),
            InputMode::PageNumbers { input } => ("Page Numbering", "Last Roman page # (e.g. '5' or '0' for all Arabic)", input.clone(), "Apply", false),
            InputMode::HeaderFooterRange { range_input } => ("Header / Footer (1 of 3)", "Page range (e.g. '1-5' or 'all')", range_input.clone(), "Next", false),
            InputMode::HeaderFooterPosition { pos_input, .. } => ("Header / Footer (2 of 3)", "Position: HL, HC, HR, FL, FC, or FR", pos_input.clone(), "Next", false),
            InputMode::HeaderFooterText { text_input, .. } => ("Header / Footer (3 of 3)", "Enter text (leave empty to erase existing)", text_input.clone(), "Apply", false),
            InputMode::ClearMargins { input } => ("Clear Margins", "'1' Footers/Page#, '2' Headers, '3' Both (optional range)", input.clone(), "Clear", false),
            InputMode::Watermark { input } => ("Add Watermark", "Type watermark text", input.clone(), "Apply", false),
            InputMode::SplitRange { input } => ("Split / Extract Pages", "Page range (e.g. '1-3' or '2,4,6')", input.clone(), "Extract", false),
            InputMode::AddBookmark { title_input } => ("Add Bookmark", "Bookmark title for current page", title_input.clone(), "Add", false),
            InputMode::EditBookmark { title_input, .. } => ("Edit Bookmark", "New bookmark title", title_input.clone(), "Save", false),
            InputMode::StickyNotePrompt { text_input, .. } => ("Add Sticky Note", "Type comment text to attach to this spot", text_input.clone(), "Attach", false),
            InputMode::EpubNotePrompt { text_input, .. } => ("Add Highlight Note", "Type note for the highlighted passage and press Enter", text_input.clone(), "Save Note", false),
            InputMode::FreeTextPrompt { text_input, .. } => ("Add Text Box", "Type text to place directly on this PDF page", text_input.clone(), "Place", false),
            InputMode::EditAnnotationText { label, text_input, .. } => (
                *label,
                "Edit annotation text and press Enter to save",
                text_input.clone(),
                "Update",
                false,
            ),
            InputMode::EditPageObjectText {
                text_input,
                font_idx,
                font_size_pt,
                color_idx,
                ..
            } => {
                let sub = format!(
                    "Font: {} (Tab)  •  Size: {:.0}pt (↑/↓)  •  Color: {} (F2)",
                    super::object_editor::object_text_font_label(*font_idx),
                    font_size_pt,
                    super::object_editor::object_text_color_label(*color_idx),
                );
                return self.draw_prompt_card_inner(
                    buffer,
                    buf_w,
                    buf_h,
                    cx,
                    cy,
                    cw,
                    ch,
                    &hits,
                    sf,
                    "Edit Text Object & Style",
                    &sub,
                    text_input,
                    "Replace",
                    false,
                );
            }
            InputMode::AddLinkPrompt { target_input, .. } => (
                "Add Clickable Link",
                "Enter a web URL (https://...) OR a page number (e.g. 5) to jump to",
                target_input.clone(),
                "Add Link",
                false,
            ),
            InputMode::EditFormField { field_name, value_input, .. } => {
                return self.draw_prompt_card_inner(
                    buffer, buf_w, buf_h, cx, cy, cw, ch, &hits, sf,
                    &format!("Fill Form Field: {field_name}"),
                    "Type field value and press Enter to apply (Ctrl+Z to undo)",
                    value_input,
                    "Apply",
                    false,
                );
            }
            InputMode::SelectFormChoice {
                field_name,
                options,
                selected_idx,
                ..
            } => {
                let cur = options.get(*selected_idx).map(String::as_str).unwrap_or("");
                let sub = format!(
                    "Option {} of {}  •  Use ↑/↓ or Tab to switch, Enter to apply",
                    selected_idx + 1,
                    options.len().max(1)
                );
                return self.draw_prompt_card_inner(
                    buffer, buf_w, buf_h, cx, cy, cw, ch, &hits, sf,
                    &format!("Select Dropdown: {field_name}"),
                    &sub,
                    cur,
                    "Select",
                    true,
                );
            }
            InputMode::AddFormFieldPrompt { kind, name_input, .. } => {
                let title = match kind {
                    crate::engine::NewFormFieldKind::Text => "Create Fillable Text Field",
                    crate::engine::NewFormFieldKind::Checkbox => "Create Fillable Checkbox",
                };
                (
                    title,
                    "Enter field name (or leave blank to auto-name) and press Enter",
                    name_input.clone(),
                    "Create",
                    false,
                )
            }
            InputMode::WhiteoutTypeOver { text_input, .. } => (
                "Whiteout & Type Over (Visual Cover-Up)",
                "Type replacement text (or leave blank for plain whiteout). Not cryptographic redaction.",
                text_input.clone(),
                "Apply",
                false,
            ),
            InputMode::EditMetadataPrompt { input } => (
                "Edit Document Metadata",
                "Format: Title | Author | Subject | Keywords (leave a slot empty to clear it)",
                input.clone(),
                "Save",
                false,
            ),
            InputMode::EncryptPdfPrompt {
                password_input,
                allow_print,
                allow_copy,
                allow_modify,
            } => {
                let masked: String = "*".repeat(password_input.chars().count());
                let sub = format!(
                    "AES-256 Open Password  •  F2 Print:{}  F3 Copy:{}  F4 Edit:{}",
                    if *allow_print { "ON" } else { "OFF" },
                    if *allow_copy { "ON" } else { "OFF" },
                    if *allow_modify { "ON" } else { "OFF" },
                );
                return self.draw_prompt_card_inner(
                    buffer, buf_w, buf_h, cx, cy, cw, ch, &hits, sf,
                    "Protect / Encrypt PDF (AES-256)",
                    &sub,
                    &masked,
                    "Encrypt & Save",
                    false,
                );
            }
            InputMode::SignPdfPassphrasePrompt {
                p12_path,
                passphrase_input,
            } => {
                let fname = p12_path.file_name().and_then(|s| s.to_str()).unwrap_or("certificate.p12");
                let masked: String = "*".repeat(passphrase_input.chars().count());
                return self.draw_prompt_card_inner(
                    buffer, buf_w, buf_h, cx, cy, cw, ch, &hits, sf,
                    &format!("Sign PDF ({fname})"),
                    "Enter PKCS#12 certificate passphrase (PKCS#7 detached SHA-256 signature)",
                    &masked,
                    "Sign & Save",
                    false,
                );
            }
            InputMode::PdfLayersModal { .. } => return,
            InputMode::ConfirmExternalUrl { url } => ("Open External Link?", "This will open in your default browser:", url.clone(), "Open", true),
            InputMode::PasswordPrompt { path, password_input, attempts_left, .. } => {
                let fname = path.file_name().and_then(|s| s.to_str()).unwrap_or("document.pdf");
                let masked: String = "*".repeat(password_input.chars().count());
                return self.draw_prompt_card_inner(
                    buffer, buf_w, buf_h, cx, cy, cw, ch, &hits, sf,
                    &format!("Password Required ({attempts_left} left)"),
                    fname,
                    &masked,
                    "Unlock",
                    false,
                );
            }
            InputMode::RestoreSessionPrompt { tab_count } => {
                return self.draw_prompt_card_inner(
                    buffer, buf_w, buf_h, cx, cy, cw, ch, &hits, sf,
                    "Restore Previous Session?",
                    &format!("{tab_count} saved tab(s) from your last session"),
                    "Press Enter / Y to restore, or Esc / N to start fresh",
                    "Restore",
                    true,
                );
            }
            _ => return,
        };
        self.draw_prompt_card_inner(buffer, buf_w, buf_h, cx, cy, cw, ch, &hits, sf, title, hint, &value, ok_lbl, is_confirm_only);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_prompt_card_inner(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        cx: i32,
        cy: i32,
        cw: u32,
        _ch: u32,
        hits: &[BoxHit],
        sf: f64,
        title: &str,
        hint: &str,
        value: &str,
        ok_lbl: &str,
        is_confirm_only: bool,
    ) {
        let theme = self.ui_theme();
        let s = sf as f32;
        let pad = (16.0 * s).round() as i32;
        let title_sz = (13.5 * s).clamp(11.0, 28.0);
        let hint_sz = (11.0 * s).clamp(9.5, 22.0);
        let body_sz = (12.0 * s).clamp(10.0, 24.0);

        draw_text_clipped(buffer, buf_w, buf_h, cx + pad, cy + (12.0 * s).round() as i32, cx + cw as i32 - pad, title, title_sz, theme.text_primary, true);
        draw_text_clipped(buffer, buf_w, buf_h, cx + pad, cy + (31.0 * s).round() as i32, cx + cw as i32 - pad, hint, hint_sz, theme.text_muted, false);

        let inp_y = cy + (52.0 * s).round() as i32;
        let inp_h = (28.0 * s).round() as u32;
        let inp_w = cw.saturating_sub((pad * 2) as u32);
        if is_confirm_only {
            fill_rounded_rect(buffer, buf_w, buf_h, cx + pad, inp_y, inp_w, inp_h, (6.0 * s).max(4.0), theme.surface_elevated);
            stroke_rounded_rect(buffer, buf_w, buf_h, cx + pad, inp_y, inp_w, inp_h, (6.0 * s).max(4.0), theme.border_subtle);
            let clipped = truncate_ellipsis(value, (inp_w as f32 - 16.0 * s).max(40.0), hint_sz, false);
            draw_text_vcenter(buffer, buf_w, buf_h, cx + pad + (8.0 * s).round() as i32, inp_y, inp_h, cx + pad + inp_w as i32 - 6, &clipped, hint_sz, theme.text_secondary, false);
        } else {
            fill_rounded_rect(buffer, buf_w, buf_h, cx + pad, inp_y, inp_w, inp_h, (6.0 * s).max(4.0), theme.input_bg);
            stroke_rounded_rect(buffer, buf_w, buf_h, cx + pad, inp_y, inp_w, inp_h, (6.0 * s).max(4.0), theme.input_focus_border);
            let txt = format!("{value}|");
            draw_text_vcenter(buffer, buf_w, buf_h, cx + pad + (8.0 * s).round() as i32, inp_y, inp_h, cx + pad + inp_w as i32 - 6, &txt, body_sz, theme.text_primary, false);
        }

        // Optional preset pills (used by Magazine Page-Turn Speed)
        let pill_sz = (10.5 * s).clamp(9.0, 18.0);
        for hb in hits.iter().skip(2) {
            if let OverlayHit::PageTurnPreset(ms) = hb.hit {
                let active = self.page_turn_anim_ms == ms as u64;
                let hov = self.hovered_widget == Some(UiHit::Overlay(hb.hit));
                let bg = if active {
                    theme.accent_soft_bg
                } else if hov {
                    theme.hover_bg
                } else {
                    theme.surface_elevated
                };
                let bd = if active { theme.accent } else { theme.border_subtle };
                let fg = if active { theme.accent_soft_fg } else { theme.text_primary };
                fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, (5.0 * s).max(3.0), bg);
                stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, (5.0 * s).max(3.0), bd);
                let lbl = if ms == 0 { "Off".to_string() } else { format!("{ms}ms") };
                let lw = measure_text(&lbl, pill_sz, active);
                draw_text_vcenter(buffer, buf_w, buf_h, hb.x + ((hb.w as f32 - lw) * 0.5).round() as i32, hb.y, hb.h, hb.x + hb.w as i32 - 2, &lbl, pill_sz, fg, active);
            }
        }

        let ok_b = hits[0];
        let ok_hov = self.hovered_widget == Some(UiHit::Overlay(OverlayHit::PromptSubmit));
        fill_rounded_rect(buffer, buf_w, buf_h, ok_b.x, ok_b.y, ok_b.w, ok_b.h, (6.0 * s).max(4.0), if ok_hov { theme.accent_hover } else { theme.accent });
        let otw = measure_text(ok_lbl, body_sz, true);
        draw_text_vcenter(buffer, buf_w, buf_h, ok_b.x + ((ok_b.w as f32 - otw) * 0.5).round() as i32, ok_b.y, ok_b.h, ok_b.x + ok_b.w as i32, ok_lbl, body_sz, theme.text_on_accent, true);

        let can_b = hits[1];
        let can_hov = self.hovered_widget == Some(UiHit::Overlay(OverlayHit::PromptCancel));
        fill_rounded_rect(buffer, buf_w, buf_h, can_b.x, can_b.y, can_b.w, can_b.h, (6.0 * s).max(4.0), if can_hov { theme.hover_bg } else { theme.surface_elevated });
        stroke_rounded_rect(buffer, buf_w, buf_h, can_b.x, can_b.y, can_b.w, can_b.h, (6.0 * s).max(4.0), theme.border_subtle);
        let ctw = measure_text("Cancel", body_sz, false);
        draw_text_vcenter(buffer, buf_w, buf_h, can_b.x + ((can_b.w as f32 - ctw) * 0.5).round() as i32, can_b.y, can_b.h, can_b.x + can_b.w as i32, "Cancel", body_sz, theme.text_primary, false);
    }

    pub(super) fn hit_test_active_input_overlay(
        &self,
        mx: f64,
        my: f64,
        buf_w: u32,
        top_bars_h: u32,
        sf: f64,
    ) -> Option<OverlayHit> {
        let ix = mx.round() as i32;
        let iy = my.round() as i32;
        if self.batch_optimize.is_some() {
            let ((cx, cy, cw, ch), hits) = self.layout_batch_optimize_modal(buf_w, top_bars_h, sf);
            if ix < cx || ix >= cx + cw as i32 || iy < cy || iy >= cy + ch as i32 {
                return None;
            }
            return hits
                .into_iter()
                .find(|h| h.contains(ix, iy))
                .map(|h| h.hit)
                .or(Some(OverlayHit::InsideModal));
        }
        match &self.input_mode {
            InputMode::Normal => None,
            InputMode::RestoreSessionPrompt { .. }
                if self.active_screen() == super::screen::ActiveScreen::ClassicLanding =>
            {
                None
            }
            InputMode::SearchText { .. } if self.uses_docubench_search_sidebar() => None,
            InputMode::SearchText { .. } => {
                let ((px, py, pw, ph), hits) = self.layout_floating_search(buf_w, top_bars_h, sf);
                if ix < px || ix >= px + pw as i32 || iy < py || iy >= py + ph as i32 {
                    return None;
                }
                hits.into_iter().find(|h| h.contains(ix, iy)).map(|h| h.hit).or(Some(OverlayHit::InsideModal))
            }
            InputMode::OptimizePrompt { .. } => {
                let ((cx, cy, cw, ch), hits) = self.layout_optimize_card(buf_w, top_bars_h, sf);
                if ix < cx || ix >= cx + cw as i32 || iy < cy || iy >= cy + ch as i32 {
                    return None;
                }
                hits.into_iter().find(|h| h.contains(ix, iy)).map(|h| h.hit).or(Some(OverlayHit::InsideModal))
            }
            InputMode::PdfLayersModal {
                layers,
                scroll_offset,
                ..
            } => {
                let ((cx, cy, cw, ch), hits) =
                    self.layout_pdf_layers_card(buf_w, top_bars_h, sf, layers.len(), *scroll_offset);
                if ix < cx || ix >= cx + cw as i32 || iy < cy || iy >= cy + ch as i32 {
                    return None;
                }
                hits.into_iter().find(|h| h.contains(ix, iy)).map(|h| h.hit).or(Some(OverlayHit::InsideModal))
            }
            _ => {
                let ((cx, cy, cw, ch), hits) = self.layout_generic_prompt_card(buf_w, top_bars_h, sf);
                if ix < cx || ix >= cx + cw as i32 || iy < cy || iy >= cy + ch as i32 {
                    return None;
                }
                hits.into_iter().find(|h| h.contains(ix, iy)).map(|h| h.hit).or(Some(OverlayHit::InsideModal))
            }
        }
    }

    /// Clean 2-column Help Overlay (`?` / `F1`) with styled keycaps.
    #[inline(never)]
    pub(super) fn draw_themed_help_overlay(&self, buffer: &mut [u32], buf_w: u32, buf_h: u32, sf: f64) {
        let theme = self.ui_theme();
        let s = sf as f32;
        blend_rect_rgba(buffer, buf_w, buf_h, 0, 0, buf_w, buf_h, theme.modal_scrim);

        let cw = ((900.0 * s).round() as u32).min(buf_w.saturating_sub(28));
        let ch = ((560.0 * s).round() as u32).min(buf_h.saturating_sub(28));
        let cx = (buf_w.saturating_sub(cw) / 2) as i32;
        let cy = (buf_h.saturating_sub(ch) / 2) as i32;
        let rad = (10.0 * s).clamp(6.0, 16.0);

        draw_soft_shadow(buffer, buf_w, buf_h, cx, cy, cw, ch, rad, (12.0 * s).round() as i32, (4.0 * s).round() as i32, theme.shadow_rgb, theme.shadow_max_alpha);
        fill_rounded_rect(buffer, buf_w, buf_h, cx, cy, cw, ch, rad, theme.surface_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, cx, cy, cw, ch, rad, theme.border_subtle);

        let pad = (18.0 * s).round() as i32;
        let title_sz = (15.0 * s).clamp(12.0, 32.0);
        let body_sz = (11.5 * s).clamp(10.0, 24.0);
        let key_sz = (10.5 * s).clamp(9.0, 22.0);

        draw_text(
            buffer,
            buf_w,
            buf_h,
            cx + pad,
            cy + (14.0 * s).round() as i32,
            concat!("Keyboard & Mouse Shortcuts — MicroPDF v", env!("CARGO_PKG_VERSION")),
            title_sz,
            theme.text_primary,
            true,
        );
        let close_hint = "Esc or Click to close";
        let chw = measure_text(close_hint, key_sz, false);
        draw_text(buffer, buf_w, buf_h, cx + cw as i32 - pad - chw.ceil() as i32, cy + (17.0 * s).round() as i32, close_hint, key_sz, theme.text_muted, false);
        fill_rect_clipped(buffer, buf_w, buf_h, cx + 1, cy + (42.0 * s).round() as i32, cw.saturating_sub(2), 1, theme.divider);

        let left_items: &[(&str, &str)] = &[
            ("1 - 4 / 5", "Fit Page/Width/Text/2-Pg & 5-Mode Page Flow Popover"),
            ("T", "Reflowable Text View (Tables + Export .md/.tex)"),
            ("Ctrl+Wheel", "Zoom 25%–800% (60%–300% Word/EPUB/MD/LaTeX; 0 resets)"),
            ("Tab", "Thumbnail Grid (Ctrl/Shift+Click multi-select)"),
            ("Ctrl+1..9", "Jump to Tab 1–9 (Ctrl+Tab / Ctrl+Shift+Tab)"),
            ("B / A / L", "Left Rail (Thumbs/Marks/Layers/Annots/Search) / Add / Import"),
            ("G", "Smart Jump to Page (5, iii, or #5; Works in Comic too)"),
            ("Alt+Arrows", "History Back/Fwd (or Move Line in .md/.tex Editor)"),
            ("F11 / F5", "Fullscreen / Presentation Mode (Esc cancels/closes)"),
            ("V / Aa", "Eye-Care Modes (V); Aa: Word/EPUB Margins, Spacing & Fonts"),
            ("Ctrl+F", "Left Search Sidebar (Docubench) / Find Bar across 5 formats"),
            ("Edit Objects", "Drag/Resize/Rotate, Ctrl+C/V/D, ], Shift+Click+L/C/R/T/M/B, E"),
            ("PDF Layers", "Tools -> Layers (Left Rail in Docubench): Space, A All, H Hide"),
            ("R/D/F/W/U", "Comic (.cbz): RTL (R), 2-Pg (D), Fit (F/W), Smart Upscale (U)"),
            ("U (PDF)", "Flatten Annotations & Unlock Restrictions (2x on signed PDFs)"),
        ];
        let right_items: &[(&str, &str)] = &[
            ("O / S / +Sh+S", "Open / Save (Ctrl+S) / Save As (Ctrl+Shift+S) / Watermark (W)"),
            ("Ctrl+D / ★", "Favorites Menu & Tab ★ Star / Close Tab (Ctrl+W)"),
            ("Ctrl+P", "Print Preview (PDF, Markdown, LaTeX & Word; Printer & Paper dropdowns)"),
            ("Ctrl+K / +Sh+P", "Command Palette: Commands, Data Scrape, Crash Recovery & Tabs"),
            ("Ctrl+Z / Y", "Undo (Ctrl+Z) / Redo (Ctrl+Y or Ctrl+Shift+Z)"),
            ("Ctrl+B/I/D", "Editor: Bold / Italic / Dup (Shift+D) / Comment (/)"),
            ("Pop Out ↗", "Detach .md/.tex Editor Window (Dock Back restores Split)"),
            ("Drag Text", "Highlight/Underline/Select/Data Scrape; Shapes; Whiteout"),
            ("Arrows/Pg", "Quran: ← Today toggle, Scroll Card, L/R Ayah, [T/L/R] Swap"),
            ("Shift+M / X", "Combine PDFs / Split & Extract Pages"),
            ("N / H / P", "Page # (Modal) / Header & Footer (Modal) / Stamps Inspector"),
            ("Ctrl+Shift+O", "Optimize PDF / Tools -> Data Scrape (Recipe Book to Excel)"),
            ("Ctrl+R / Shift+Del", "Rotate 90° (Ctrl+R) / Delete Page (Shift+Delete)"),
            ("Ctrl+Shift+I/K", "Insert Blank Page (Ctrl+Shift+I) / Page B&W (Ctrl+Shift+K)"),
            ("≡ / UI 100%", "App Menu, Preferences, 3-Way Skin (Docubench/Distinct/Classic)"),
        ];

        let col_w = (cw.saturating_sub((pad * 3) as u32)) / 2;
        let row_h = (31.0 * s).round() as i32;
        let start_y = cy + (54.0 * s).round() as i32;
        let key_w = (124.0 * s).round().min((col_w as f32 * 0.36).round()) as u32;
        let key_h = (22.0 * s).round() as u32;
        let desc_gap = (10.0 * s).round() as i32;

        for (col_idx, list) in [left_items, right_items].iter().enumerate() {
            let col_x = cx + pad + (col_idx as i32) * (col_w as i32 + pad);
            let desc_max_w = (col_w as i32 - key_w as i32 - desc_gap).max(20) as f32;
            for (i, &(k, desc)) in list.iter().enumerate() {
                let ry = start_y + (i as i32) * row_h;
                if ry + key_h as i32 > cy + ch as i32 - (12.0 * s).round() as i32 {
                    break;
                }
                fill_rounded_rect(buffer, buf_w, buf_h, col_x, ry, key_w, key_h, (5.0 * s).max(3.0), theme.surface_elevated);
                stroke_rounded_rect(buffer, buf_w, buf_h, col_x, ry, key_w, key_h, (5.0 * s).max(3.0), theme.border_subtle);
                let key_fit = truncate_ellipsis(k, (key_w as f32 - 6.0 * s).max(16.0), key_sz, true);
                let kw = measure_text(&key_fit, key_sz, true);
                draw_text_vcenter(buffer, buf_w, buf_h, col_x + ((key_w as f32 - kw) * 0.5).max(2.0).round() as i32, ry, key_h, col_x + key_w as i32 - 2, &key_fit, key_sz, theme.accent_soft_fg, true);
                let desc_fit = truncate_ellipsis(desc, desc_max_w, body_sz, false);
                draw_text_vcenter(buffer, buf_w, buf_h, col_x + key_w as i32 + desc_gap, ry, key_h, col_x + col_w as i32, &desc_fit, body_sz, theme.text_primary, false);
            }
        }
    }

    /// Clean `Help -> About MicroPDF` modal card.
    #[inline(never)]
    pub(super) fn draw_about_overlay(&self, buffer: &mut [u32], buf_w: u32, buf_h: u32, sf: f64) {
        let theme = self.ui_theme();
        let s = sf as f32;
        blend_rect_rgba(buffer, buf_w, buf_h, 0, 0, buf_w, buf_h, theme.modal_scrim);

        let cw = ((460.0 * s).round() as u32).min(buf_w.saturating_sub(28));
        let ch = ((260.0 * s).round() as u32).min(buf_h.saturating_sub(28));
        let cx = (buf_w.saturating_sub(cw) / 2) as i32;
        let cy = (buf_h.saturating_sub(ch) / 2) as i32;
        let rad = (10.0 * s).clamp(6.0, 16.0);

        draw_soft_shadow(buffer, buf_w, buf_h, cx, cy, cw, ch, rad, (12.0 * s).round() as i32, (4.0 * s).round() as i32, theme.shadow_rgb, theme.shadow_max_alpha);
        fill_rounded_rect(buffer, buf_w, buf_h, cx, cy, cw, ch, rad, theme.surface_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, cx, cy, cw, ch, rad, theme.border_subtle);

        let ic_bg = (40.0 * s).round() as u32;
        let ic_x = cx + ((cw.saturating_sub(ic_bg)) / 2) as i32;
        let ic_y = cy + (20.0 * s).round() as i32;
        fill_rounded_rect(buffer, buf_w, buf_h, ic_x, ic_y, ic_bg, ic_bg, (10.0 * s).max(6.0), theme.accent_soft_bg);
        let ic_sz = (22.0 * s).round() as u32;
        draw_icon(buffer, buf_w, buf_h, UiIcon::Document, ic_x + ((ic_bg - ic_sz) / 2) as i32, ic_y + ((ic_bg - ic_sz) / 2) as i32, ic_sz, theme.accent);

        let title_sz = (16.0 * s).clamp(13.0, 34.0);
        let body_sz = (12.0 * s).clamp(10.0, 24.0);
        let sub_sz = (11.0 * s).clamp(9.5, 22.0);
        let max_line_w = (cw as f32 - 24.0 * s).max(40.0);
        let center_text = |buf: &mut [u32], y: i32, txt: &str, sz: f32, col: u32, bold: bool| {
            let fit = truncate_ellipsis(txt, max_line_w, sz, bold);
            let tw = measure_text(&fit, sz, bold);
            draw_text(buf, buf_w, buf_h, cx + ((cw as f32 - tw) * 0.5).max(8.0).round() as i32, y, &fit, sz, col, bold);
        };

        center_text(buffer, cy + (68.0 * s).round() as i32, "MicroPDF", title_sz, theme.text_primary, true);
        center_text(
            buffer,
            cy + (91.0 * s).round() as i32,
            concat!("v", env!("CARGO_PKG_VERSION"), " — Portable PDF, Word, Comic, EPUB, MD & LaTeX"),
            body_sz,
            theme.text_secondary,
            false,
        );
        center_text(buffer, cy + (111.0 * s).round() as i32, "Created by azam", body_sz, theme.text_primary, true);
        let ram = get_current_rss_mb().unwrap_or(0.0);
        center_text(buffer, cy + (135.0 * s).round() as i32, &format!("CPU-Rendered (Zero GPU) · Current RAM: {ram:.1} MB"), sub_sz, theme.text_muted, false);
        center_text(buffer, cy + (155.0 * s).round() as i32, "Powered by PDFium, Tesseract OCR, winit, softbuffer, lopdf & ab_glyph", sub_sz, theme.text_muted, false);
        center_text(buffer, cy + (175.0 * s).round() as i32, "MIT License · Fonts: Liberation Sans (SIL OFL) · Press ? for Shortcuts", sub_sz, theme.text_muted, false);

        let btn_w = (88.0 * s).round() as u32;
        let btn_h = (28.0 * s).round() as u32;
        let bx = cx + ((cw.saturating_sub(btn_w)) / 2) as i32;
        let by = cy + ch as i32 - (44.0 * s).round() as i32;
        fill_rounded_rect(buffer, buf_w, buf_h, bx, by, btn_w, btn_h, (6.0 * s).max(4.0), theme.accent);
        let lw = measure_text("Close", body_sz, true);
        draw_text_vcenter(buffer, buf_w, buf_h, bx + ((btn_w as f32 - lw) * 0.5).round() as i32, by, btn_h, bx + btn_w as i32, "Close", body_sz, theme.text_on_accent, true);
    }

    pub(super) fn handle_overlay_click(&mut self, hit: OverlayHit) {
        match hit {
            OverlayHit::WelcomeOpen => {
                if matches!(self.input_mode, InputMode::RestoreSessionPrompt { .. }) {
                    self.input_mode = InputMode::Normal;
                    self.pending_restore_tabs.clear();
                }
                self.pending_dialog = Some(PendingDialog::Open);
                self.request_redraw();
            }
            OverlayHit::WelcomeFavorites => {
                self.open_favorites_modal();
                self.request_redraw();
            }
            OverlayHit::WelcomeRecent(idx) => {
                if matches!(self.input_mode, InputMode::RestoreSessionPrompt { .. }) {
                    self.input_mode = InputMode::Normal;
                    self.pending_restore_tabs.clear();
                }
                if let Some(path) = self.recent_files.get(idx).cloned() {
                    let fname = path.file_name().and_then(|s| s.to_str()).unwrap_or("document.pdf").to_string();
                    if let Err(e) = self.load_document(path) {
                        self.status_notice = Some(format!("Failed to open '{fname}': {e}"));
                    }
                }
                self.request_redraw();
            }
            OverlayHit::WelcomeRestoreSession => {
                self.input_mode = InputMode::Normal;
                self.restore_pending_session();
            }
            OverlayHit::WelcomeDismissSession => {
                self.input_mode = InputMode::Normal;
                self.pending_restore_tabs.clear();
            }
            OverlayHit::SearchPrev => {
                if let InputMode::SearchText { ref query_input } = self.input_mode {
                    if !query_input.is_empty() && query_input.trim() != self.search.query {
                        let q = query_input.clone();
                        self.execute_text_search(&q);
                        return;
                    }
                }
                self.jump_to_prev_search_match();
            }
            OverlayHit::SearchNext => {
                if let InputMode::SearchText { ref query_input } = self.input_mode {
                    if !query_input.is_empty() && query_input.trim() != self.search.query {
                        let q = query_input.clone();
                        self.execute_text_search(&q);
                        return;
                    }
                }
                self.jump_to_next_search_match();
            }
            OverlayHit::SearchCaseToggle => {
                self.search.case_sensitive = !self.search.case_sensitive;
                let active_q = match &self.input_mode {
                    InputMode::SearchText { query_input } if !query_input.trim().is_empty() => {
                        Some(query_input.clone())
                    }
                    _ if !self.search.query.is_empty() => Some(self.search.query.clone()),
                    _ => None,
                };
                if let Some(q) = active_q {
                    self.execute_text_search(&q);
                } else {
                    self.status_notice = Some(format!(
                        "Search Match Case (Aa): {}",
                        if self.search.case_sensitive { "ON" } else { "OFF" }
                    ));
                }
            }
            OverlayHit::SearchWholeWordToggle => {
                self.search.whole_word = !self.search.whole_word;
                let active_q = match &self.input_mode {
                    InputMode::SearchText { query_input } if !query_input.trim().is_empty() => {
                        Some(query_input.clone())
                    }
                    _ if !self.search.query.is_empty() => Some(self.search.query.clone()),
                    _ => None,
                };
                if let Some(q) = active_q {
                    self.execute_text_search(&q);
                } else {
                    self.status_notice = Some(format!(
                        "Search Whole Word (W): {}",
                        if self.search.whole_word { "ON" } else { "OFF" }
                    ));
                }
            }
            OverlayHit::SearchClose => {
                self.input_mode = InputMode::Normal;
                self.search.bar_focused = false;
                self.cancel_incremental_search();
                self.search.matches.clear();
                self.md_search_matches.clear();
                self.search.query.clear();
            }
            OverlayHit::OptimizePreset(p) => {
                let mut preview_args = None;
                if let InputMode::OptimizePrompt {
                    preset,
                    mode,
                    clean_scans,
                    scan_mode,
                    grain_despeckle,
                    strip_font_hinting,
                    previewing,
                } = &mut self.input_mode
                {
                    *preset = match p {
                        0 => crate::optimize::OptimizePreset::Smaller,
                        2 => crate::optimize::OptimizePreset::Print,
                        _ => crate::optimize::OptimizePreset::Balanced,
                    };
                    if *previewing {
                        preview_args = Some((*preset, *mode, *clean_scans, *scan_mode, *grain_despeckle, *strip_font_hinting));
                    }
                }
                if let Some((pr, md, cs, sm, gd, sfh)) = preview_args {
                    self.render_optimize_preview_current_page(pr, md, cs, sm, gd, sfh);
                }
            }
            OverlayHit::OptimizeColor(c) => {
                let mut preview_args = None;
                if let InputMode::OptimizePrompt {
                    preset,
                    mode,
                    clean_scans,
                    scan_mode,
                    grain_despeckle,
                    strip_font_hinting,
                    previewing,
                } = &mut self.input_mode
                {
                    *mode = match c {
                        1 => crate::optimize::ColorMode::Gray,
                        2 => crate::optimize::ColorMode::BlackWhite,
                        _ => crate::optimize::ColorMode::Color,
                    };
                    if *previewing {
                        preview_args = Some((*preset, *mode, *clean_scans, *scan_mode, *grain_despeckle, *strip_font_hinting));
                    }
                }
                if let Some((pr, md, cs, sm, gd, sfh)) = preview_args {
                    self.render_optimize_preview_current_page(pr, md, cs, sm, gd, sfh);
                }
            }
            OverlayHit::OptimizeScanMode(m) => {
                let mut preview_args = None;
                if let InputMode::OptimizePrompt {
                    preset,
                    mode,
                    clean_scans,
                    scan_mode,
                    grain_despeckle,
                    strip_font_hinting,
                    previewing,
                } = &mut self.input_mode
                {
                    *scan_mode = match m {
                        1 => crate::optimize::ScanOptimizeMode::BlackWhiteOnly,
                        2 => crate::optimize::ScanOptimizeMode::Off,
                        _ => crate::optimize::ScanOptimizeMode::AutoMrc,
                    };
                    if *previewing {
                        preview_args = Some((*preset, *mode, *clean_scans, *scan_mode, *grain_despeckle, *strip_font_hinting));
                    }
                }
                if let Some((pr, md, cs, sm, gd, sfh)) = preview_args {
                    self.render_optimize_preview_current_page(pr, md, cs, sm, gd, sfh);
                }
            }
            OverlayHit::OptimizeCycleGrain => {
                let mut preview_args = None;
                if let InputMode::OptimizePrompt {
                    preset,
                    mode,
                    clean_scans,
                    scan_mode,
                    grain_despeckle,
                    strip_font_hinting,
                    previewing,
                } = &mut self.input_mode
                {
                    *grain_despeckle = (*grain_despeckle + 1) % 4;
                    if *previewing {
                        preview_args = Some((*preset, *mode, *clean_scans, *scan_mode, *grain_despeckle, *strip_font_hinting));
                    }
                }
                if let Some((pr, md, cs, sm, gd, sfh)) = preview_args {
                    self.render_optimize_preview_current_page(pr, md, cs, sm, gd, sfh);
                }
            }
            OverlayHit::OptimizeToggleFonts => {
                let mut preview_args = None;
                if let InputMode::OptimizePrompt {
                    preset,
                    mode,
                    clean_scans,
                    scan_mode,
                    grain_despeckle,
                    strip_font_hinting,
                    previewing,
                } = &mut self.input_mode
                {
                    *strip_font_hinting = !*strip_font_hinting;
                    if *previewing {
                        preview_args = Some((*preset, *mode, *clean_scans, *scan_mode, *grain_despeckle, *strip_font_hinting));
                    }
                }
                if let Some((pr, md, cs, sm, gd, sfh)) = preview_args {
                    self.render_optimize_preview_current_page(pr, md, cs, sm, gd, sfh);
                }
            }
            OverlayHit::OptimizeToggleClean => {
                let mut preview_args = None;
                if let InputMode::OptimizePrompt {
                    preset,
                    mode,
                    clean_scans,
                    scan_mode,
                    grain_despeckle,
                    strip_font_hinting,
                    previewing,
                } = &mut self.input_mode
                {
                    *clean_scans = !*clean_scans;
                    if *previewing {
                        preview_args = Some((*preset, *mode, *clean_scans, *scan_mode, *grain_despeckle, *strip_font_hinting));
                    }
                }
                if let Some((pr, md, cs, sm, gd, sfh)) = preview_args {
                    self.render_optimize_preview_current_page(pr, md, cs, sm, gd, sfh);
                }
            }
            OverlayHit::OptimizeTogglePreview => {
                let mut preview_action = None;
                if let InputMode::OptimizePrompt {
                    preset,
                    mode,
                    clean_scans,
                    scan_mode,
                    grain_despeckle,
                    strip_font_hinting,
                    previewing,
                } = &mut self.input_mode
                {
                    *previewing = !*previewing;
                    preview_action = Some(if *previewing {
                        Some((*preset, *mode, *clean_scans, *scan_mode, *grain_despeckle, *strip_font_hinting))
                    } else {
                        None
                    });
                }
                if let Some(act) = preview_action {
                    match act {
                        Some((pr, md, cs, sm, gd, sfh)) => {
                            self.render_optimize_preview_current_page(pr, md, cs, sm, gd, sfh)
                        }
                        None => self.invalidate_page_caches(),
                    }
                }
            }
            OverlayHit::BatchPickInput => {
                if let Some(ref mut bm) = self.batch_optimize {
                    if bm.runner.is_none() {
                        if let Some(dir) = rfd::FileDialog::new()
                            .set_title("Select Input Folder of PDFs to Optimize")
                            .pick_folder()
                        {
                            if bm.output_dir.is_none() {
                                let name = dir
                                    .file_name()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or("pdfs");
                                let suggested = dir
                                    .parent()
                                    .unwrap_or(&dir)
                                    .join(format!("{name}_optimized"));
                                bm.output_dir = Some(suggested);
                            }
                            bm.input_dir = Some(dir);
                            bm.last_summary = None;
                        }
                    }
                }
            }
            OverlayHit::BatchPickOutput => {
                if let Some(ref mut bm) = self.batch_optimize {
                    if bm.runner.is_none() {
                        if let Some(dir) = rfd::FileDialog::new()
                            .set_title("Select Output Folder for Optimized PDFs")
                            .pick_folder()
                        {
                            bm.output_dir = Some(dir);
                            bm.last_summary = None;
                        }
                    }
                }
            }
            OverlayHit::BatchPreset(p) => {
                if let Some(ref mut bm) = self.batch_optimize {
                    if bm.runner.is_none() {
                        bm.preset = match p {
                            0 => crate::optimize::OptimizePreset::Smaller,
                            2 => crate::optimize::OptimizePreset::Print,
                            _ => crate::optimize::OptimizePreset::Balanced,
                        };
                    }
                }
            }
            OverlayHit::BatchScanMode(m) => {
                if let Some(ref mut bm) = self.batch_optimize {
                    if bm.runner.is_none() {
                        bm.scan_mode = match m {
                            1 => crate::optimize::ScanOptimizeMode::BlackWhiteOnly,
                            2 => crate::optimize::ScanOptimizeMode::Off,
                            _ => crate::optimize::ScanOptimizeMode::AutoMrc,
                        };
                    }
                }
            }
            OverlayHit::BatchCycleGrain => {
                if let Some(ref mut bm) = self.batch_optimize {
                    if bm.runner.is_none() {
                        bm.grain_despeckle = (bm.grain_despeckle + 1) % 4;
                    }
                }
            }
            OverlayHit::BatchToggleFonts => {
                if let Some(ref mut bm) = self.batch_optimize {
                    if bm.runner.is_none() {
                        bm.strip_font_hinting = !bm.strip_font_hinting;
                    }
                }
            }
            OverlayHit::BatchToggleSkip => {
                if let Some(ref mut bm) = self.batch_optimize {
                    if bm.runner.is_none() {
                        bm.skip_existing = !bm.skip_existing;
                    }
                }
            }
            OverlayHit::BatchToggleCsv => {
                if let Some(ref mut bm) = self.batch_optimize {
                    if bm.runner.is_none() {
                        bm.write_csv = !bm.write_csv;
                    }
                }
            }
            OverlayHit::BatchStart => {
                self.start_batch_optimize_run();
            }
            OverlayHit::BatchClose => {
                self.cancel_or_close_batch_optimize();
            }
            OverlayHit::PageTurnPreset(ms) => {
                if let InputMode::PageTurnSpeed { input } = &mut self.input_mode {
                    *input = ms.to_string();
                }
                self.set_page_turn_anim_ms(ms as u64);
                self.input_mode = InputMode::Normal;
                return;
            }
            OverlayHit::LayerToggle(idx) => {
                self.toggle_pdf_layer_at(idx);
                return;
            }
            OverlayHit::LayersShowAll => {
                self.set_all_pdf_layers_visible(true);
                return;
            }
            OverlayHit::LayersHideAll => {
                self.set_all_pdf_layers_visible(false);
                return;
            }
            OverlayHit::LayersScrollUp => {
                if let InputMode::PdfLayersModal { scroll_offset, .. } = &mut self.input_mode {
                    *scroll_offset = scroll_offset.saturating_sub(1);
                }
            }
            OverlayHit::LayersScrollDown => {
                if let InputMode::PdfLayersModal {
                    layers,
                    scroll_offset,
                    ..
                } = &mut self.input_mode
                {
                    let max_off = layers.len().saturating_sub(Self::PDF_LAYERS_MAX_VISIBLE_ROWS);
                    if *scroll_offset < max_off {
                        *scroll_offset += 1;
                    }
                }
            }
            OverlayHit::PromptSubmit => {
                self.handle_prompt_submission();
                return;
            }
            OverlayHit::PromptCancel => {
                let was_layers = matches!(self.input_mode, InputMode::PdfLayersModal { .. });
                if let InputMode::OptimizePrompt { previewing: true, .. } = self.input_mode {
                    self.invalidate_page_caches();
                }
                self.input_mode = InputMode::Normal;
                self.pending_restore_tabs.clear();
                self.status_notice = Some(if was_layers {
                    "Closed PDF Layers".to_string()
                } else {
                    "Cancelled".to_string()
                });
            }
            OverlayHit::InsideModal => {}
        }
        self.update_title_bar();
        self.request_redraw();
    }

    /// Computes layout for the `Help -> Bookmark Import Format (.txt)` modal card.
    /// Returns `(card_rect, save_sample_btn_rect, close_btn_rect)`.
    fn bookmark_format_overlay_layout(
        &self,
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) -> ((i32, i32, u32, u32), (i32, i32, u32, u32), (i32, i32, u32, u32)) {
        let s = sf as f32;
        let cw = ((660.0 * s).round() as u32).min(buf_w.saturating_sub(28));
        let ch = ((485.0 * s).round() as u32).min(buf_h.saturating_sub(28));
        let cx = (buf_w.saturating_sub(cw) / 2) as i32;
        let cy = (buf_h.saturating_sub(ch) / 2) as i32;
        let pad = (18.0 * s).round() as i32;
        let btn_h = (30.0 * s).round() as u32;
        let by = cy + ch as i32 - btn_h as i32 - (14.0 * s).round() as i32;
        let close_w = (88.0 * s).round() as u32;
        let sample_w = (168.0 * s).round() as u32;
        let close_x = cx + cw as i32 - pad - close_w as i32;
        let sample_x = close_x - sample_w as i32 - (10.0 * s).round() as i32;
        (
            (cx, cy, cw, ch),
            (sample_x, by, sample_w, btn_h),
            (close_x, by, close_w, btn_h),
        )
    }

    /// Clean `Help -> Bookmark Import Format (.txt)` documentation card with live example
    /// and a one-click `Save Sample .txt...` button.
    #[inline(never)]
    pub(super) fn draw_bookmark_format_overlay(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) {
        let theme = self.ui_theme();
        let s = sf as f32;
        blend_rect_rgba(buffer, buf_w, buf_h, 0, 0, buf_w, buf_h, theme.modal_scrim);

        let ((cx, cy, cw, ch), (sx, sy, sw, sh), (kx, ky, kw, kh)) =
            self.bookmark_format_overlay_layout(buf_w, buf_h, sf);
        let rad = (10.0 * s).clamp(6.0, 16.0);
        let pad = (18.0 * s).round() as i32;
        let title_sz = (15.0 * s).clamp(12.0, 32.0);
        let head_sz = (11.5 * s).clamp(10.0, 22.0);
        let body_sz = (11.5 * s).clamp(10.0, 22.0);
        let code_sz = (11.0 * s).clamp(9.5, 21.0);
        let hint_sz = (10.5 * s).clamp(9.0, 20.0);

        draw_soft_shadow(
            buffer, buf_w, buf_h, cx, cy, cw, ch, rad,
            (12.0 * s).round() as i32, (4.0 * s).round() as i32,
            theme.shadow_rgb, theme.shadow_max_alpha,
        );
        fill_rounded_rect(buffer, buf_w, buf_h, cx, cy, cw, ch, rad, theme.surface_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, cx, cy, cw, ch, rad, theme.border_subtle);

        draw_text(
            buffer, buf_w, buf_h, cx + pad, cy + (14.0 * s).round() as i32,
            "Bookmark Import Format (.txt) — File -> Import Bookmarks (L)",
            title_sz, theme.text_primary, true,
        );
        let esc_hint = "Esc to close";
        let ehw = measure_text(esc_hint, hint_sz, false);
        draw_text(
            buffer, buf_w, buf_h, cx + cw as i32 - pad - ehw.ceil() as i32, cy + (17.0 * s).round() as i32,
            esc_hint, hint_sz, theme.text_muted, false,
        );
        fill_rect_clipped(buffer, buf_w, buf_h, cx + 1, cy + (42.0 * s).round() as i32, cw.saturating_sub(2), 1, theme.divider);

        let max_x = cx + cw as i32 - pad;
        let mut y = cy + (54.0 * s).round() as i32;
        let line_h = (20.0 * s).round() as i32;

        draw_text(buffer, buf_w, buf_h, cx + pad, y, "Line Syntax (recommended — double-hyphen separated):", head_sz, theme.accent, true);
        y += line_h;

        let syn_h = (26.0 * s).round() as u32;
        fill_rounded_rect(buffer, buf_w, buf_h, cx + pad, y, cw.saturating_sub((pad * 2) as u32), syn_h, (6.0 * s).max(4.0), theme.accent_soft_bg);
        draw_text_vcenter(
            buffer, buf_w, buf_h, cx + pad + (10.0 * s).round() as i32, y, syn_h, max_x - 8,
            "Serial -- Bookmark Title -- Page", body_sz, theme.accent_soft_fg, true,
        );
        y += syn_h as i32 + (12.0 * s).round() as i32;

        let rules: &[(&str, &str)] = &[
            ("Hierarchy:", "Serial starting with a digit (1, 2, 3) = Top-Level Chapter; starting with a letter (a, b, c) = Nested Sub-Section."),
            ("Page Numbers:", "Supports Roman (i, ii, iii), logical Arabic (1, 2, 15 — auto-offset after Roman pages), or exact physical (#5)."),
            ("Comments:", "Blank lines and lines starting with // are ignored."),
            ("Titles with '--':", "Extra '--' inside the title are preserved; first token is Serial and last token is Page."),
            ("Legacy Tab Format:", "Also supports 1-based physical page + TAB + Title (e.g. 5<TAB>Chapter One)."),
        ];
        let key_w = (128.0 * s).round() as i32;
        for &(label, desc) in rules {
            draw_text_clipped(buffer, buf_w, buf_h, cx + pad, y, cx + pad + key_w, label, body_sz, theme.text_primary, true);
            draw_text_clipped(buffer, buf_w, buf_h, cx + pad + key_w + (6.0 * s).round() as i32, y, max_x, desc, hint_sz, theme.text_secondary, false);
            y += line_h;
        }

        y += (8.0 * s).round() as i32;
        draw_text(buffer, buf_w, buf_h, cx + pad, y, "Example bookmarks.txt:", head_sz, theme.text_primary, true);
        y += (18.0 * s).round() as i32;

        let code_lines = [
            "// Front matter (Roman numerals when PDF uses Roman labels)",
            "1 -- Preface -- i",
            "2 -- Table of Contents -- iii",
            "3 -- Chapter 1: Introduction -- 1",
            "a -- 1.1 Overview -- 1",
            "b -- 1.2 Architecture -- 4",
            "4 -- Chapter 2: Results -- 12",
            "5 -- Appendix (exact physical sheet #25) -- #25",
        ];
        let code_line_h = (18.0 * s).round() as i32;
        let box_h = ((code_lines.len() as i32) * code_line_h + (14.0 * s).round() as i32).max(40) as u32;
        let max_box_h = (sy - y - (12.0 * s).round() as i32).max(40) as u32;
        let box_h = box_h.min(max_box_h);
        fill_rounded_rect(buffer, buf_w, buf_h, cx + pad, y, cw.saturating_sub((pad * 2) as u32), box_h, (7.0 * s).max(4.0), theme.surface_elevated);
        stroke_rounded_rect(buffer, buf_w, buf_h, cx + pad, y, cw.saturating_sub((pad * 2) as u32), box_h, (7.0 * s).max(4.0), theme.border_subtle);

        let mut cy_code = y + (7.0 * s).round() as i32;
        for line in code_lines {
            if cy_code + code_line_h > y + box_h as i32 {
                break;
            }
            let fg = if line.starts_with("//") {
                theme.text_muted
            } else if line.starts_with('a') || line.starts_with('b') {
                theme.text_secondary
            } else {
                theme.text_primary
            };
            let indent = if line.starts_with('a') || line.starts_with('b') {
                (22.0 * s).round() as i32
            } else {
                (10.0 * s).round() as i32
            };
            draw_text_clipped(buffer, buf_w, buf_h, cx + pad + indent, cy_code, max_x - 8, line, code_sz, fg, false);
            cy_code += code_line_h;
        }

        // Bottom note on left + action buttons on right
        draw_text_clipped(
            buffer, buf_w, buf_h, cx + pad, sy + (8.0 * s).round() as i32, sx - 8,
            "Tip: Press L or use File -> Import Bookmarks .txt to load your file.",
            hint_sz, theme.text_muted, false,
        );

        let s_hov = self.hovered_widget == Some(UiHit::BookmarkFormatSaveSample);
        fill_rounded_rect(buffer, buf_w, buf_h, sx, sy, sw, sh, (6.0 * s).max(4.0), if s_hov { theme.accent_soft_bg } else { theme.surface_elevated });
        stroke_rounded_rect(buffer, buf_w, buf_h, sx, sy, sw, sh, (6.0 * s).max(4.0), if s_hov { theme.accent } else { theme.border_subtle });
        let slbl = "Save Sample .txt...";
        let slw = measure_text(slbl, body_sz, true);
        draw_text_vcenter(buffer, buf_w, buf_h, sx + ((sw as f32 - slw) * 0.5).round() as i32, sy, sh, sx + sw as i32 - 2, slbl, body_sz, if s_hov { theme.accent_soft_fg } else { theme.text_primary }, true);

        let k_hov = self.hovered_widget == Some(UiHit::BookmarkFormatClose);
        fill_rounded_rect(buffer, buf_w, buf_h, kx, ky, kw, kh, (6.0 * s).max(4.0), if k_hov { theme.accent_hover } else { theme.accent });
        let klw = measure_text("Close", body_sz, true);
        draw_text_vcenter(buffer, buf_w, buf_h, kx + ((kw as f32 - klw) * 0.5).round() as i32, ky, kh, kx + kw as i32, "Close", body_sz, theme.text_on_accent, true);
    }

    /// Hit-tests `Help -> Bookmark Import Format (.txt)` overlay.
    /// Returns `Some(true)` for `Save Sample .txt...`, `Some(false)` for `Close` or outside click,
    /// `None` if clicked inside the card body (non-button area).
    pub(super) fn hit_test_bookmark_format_overlay(
        &self,
        mx: f64,
        my: f64,
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) -> Option<UiHit> {
        if !self.show_bookmark_format_overlay {
            return None;
        }
        let ((cx, cy, cw, ch), (sx, sy, sw, sh), (kx, ky, kw, kh)) =
            self.bookmark_format_overlay_layout(buf_w, buf_h, sf);
        let ix = mx.round() as i32;
        let iy = my.round() as i32;
        if ix >= sx && ix < sx + sw as i32 && iy >= sy && iy < sy + sh as i32 {
            return Some(UiHit::BookmarkFormatSaveSample);
        }
        if ix >= kx && ix < kx + kw as i32 && iy >= ky && iy < ky + kh as i32 {
            return Some(UiHit::BookmarkFormatClose);
        }
        if ix < cx || ix >= cx + cw as i32 || iy < cy || iy >= cy + ch as i32 {
            return Some(UiHit::BookmarkFormatClose);
        }
        None
    }
}

/// Ready-to-edit template written by `Help -> Bookmark Import Format (.txt) -> Save Sample .txt...`.
pub(super) const BOOKMARK_SAMPLE_TXT: &str = "\
// MicroPDF Bookmark Import File
// Format: Serial -- Bookmark Title -- Page
//
// Rules:
// - Serial starting with a digit (1, 2, 3...) creates a Top-Level Chapter bookmark.
// - Serial starting with a letter (a, b, c...) creates a Nested Sub-Section bookmark.
// - Page can be Roman (i, ii, iii), logical Arabic (1, 2, 15), or exact physical (#5).
// - Lines starting with // and blank lines are ignored.
// - Legacy fallback also supported: <1-based physical page><TAB><Title>

1 -- Preface -- i
2 -- Table of Contents -- iii
3 -- Chapter 1: Introduction -- 1
a -- 1.1 Overview -- 1
b -- 1.2 Architecture -- 4
4 -- Chapter 2: Results -- 12
a -- 2.1 Summary Table -- 13
5 -- Appendix (exact physical page #25) -- #25
";

