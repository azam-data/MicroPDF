//! Docubench Power Start Hub (`ActiveScreen::ClassicLanding` when `ui_skin == UiSkin::Docubench`).
//!
//! Layout is designed for zero scroll at `1366×768` (`1.0x` scale):
//! - Hero Dropzone Bar (`~86px`) with `Open Document (O)`, **two separate** starter authoring buttons
//!   (`New Markdown (.md)` and `New LaTeX (.tex)`), `Favorites`, and optional dismissible
//!   `Restore N tabs ×` chip.
//! - `Quick Workflows` (`2×4` cards jumping straight into workspaces or opening files).
//! - `Recent Documents` (`2-column × up to 4 rows = 8` files with clickable `★` Favorites pin).
//!
//! Zero idle RAM: layout geometry is computed on demand during draw / hit-test and dropped immediately.

use super::inspector::{
    ExportEngine, InspectorPanel, OptimizeInspectorState, SecurityInspectorState,
};
use super::render::fill_rect_clipped;
use super::state::{InputMode, PdfViewerApp, PdfWorkspaceMode, PendingDialog, UiHit};
use super::theme::{DocKind, UiThemeMode};
use super::ui_draw::*;
use std::path::Path;
use std::time::SystemTime;

const MAX_HUB_RECENTS: usize = 8;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum StartHubHit {
    OpenFile,
    NewMarkdown,
    NewLatex,
    Favorites,
    RestoreTabs,
    DismissRestore,
    Workflow(usize),
    RecentOpen(usize),
    RecentPin(usize),
}

#[derive(Copy, Clone, Debug)]
pub(super) struct HubRect {
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) w: u32,
    pub(super) h: u32,
    pub(super) hit: StartHubHit,
}

impl HubRect {
    fn contains(self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.w as i32 && py >= self.y && py < self.y + self.h as i32
    }
}

pub(super) struct StartHubLayout {
    pub(super) hero: (i32, i32, u32, u32),
    pub(super) hero_split_x: i32,
    pub(super) badge: (i32, i32, u32, u32),
    pub(super) hero_text_x: i32,
    pub(super) hero_text_y: i32,
    pub(super) hero_text_right: i32,
    pub(super) restore_chip: Option<(i32, i32, u32, u32)>,
    pub(super) wf_hdr_y: i32,
    pub(super) wf_cards: Vec<HubRect>,
    pub(super) rec_hdr_y: i32,
    pub(super) rec_rows: Vec<(HubRect, HubRect, usize)>,
    pub(super) content_x: i32,
    pub(super) content_w: u32,
    #[cfg(test)]
    pub(super) content_bottom: i32,
    pub(super) hits: Vec<HubRect>,
}

struct WorkflowSpec {
    title: &'static str,
    desc: &'static str,
}

const WORKFLOWS: [WorkflowSpec; 8] = [
    WorkflowSpec {
        title: "OCR & Table Extract",
        desc: "Make scans searchable or extract tables (eng + ben).",
    },
    WorkflowSpec {
        title: "Smart MRC Optimize",
        desc: "Compress scanned PDFs cleanly with 3-layer MRC.",
    },
    WorkflowSpec {
        title: "Export Excel / Word",
        desc: "Hybrid Lattice/Stream Excel, DOCX, MD, TEX, PNG.",
    },
    WorkflowSpec {
        title: "Edit, Redact & Forms",
        desc: "Edit PDF text inline, whiteout, redact & forms.",
    },
    WorkflowSpec {
        title: "Combine & Split",
        desc: "Rotate, deskew, split ranges or merge PDFs.",
    },
    WorkflowSpec {
        title: "Sign & Protect",
        desc: "Pure-Rust .pfx/.p12 signing & AES-256 encryption.",
    },
    WorkflowSpec {
        title: "Markdown & LaTeX",
        desc: "Instant Split-view authoring with live preview.",
    },
    WorkflowSpec {
        title: "EPUB & Comic Reader",
        desc: "Warm paper books, TOC & RTL manga spreads.",
    },
];

fn dock_badge_colors(kind: DocKind, mode: UiThemeMode) -> (u32, u32, &'static str) {
    match (mode, kind) {
        (UiThemeMode::Light, DocKind::Pdf) => (0x00DBEAFE, 0x001E40AF, "PDF"),
        (UiThemeMode::Dark, DocKind::Pdf) => (0x001E3A5F, 0x0093C5FD, "PDF"),
        (UiThemeMode::Light, DocKind::Markdown) => (0x00E0E7FF, 0x003730A3, "MD"),
        (UiThemeMode::Dark, DocKind::Markdown) => (0x00312E81, 0x00A5B4FC, "MD"),
        (UiThemeMode::Light, DocKind::LaTeX) => (0x00DCFCE7, 0x00166534, "TEX"),
        (UiThemeMode::Dark, DocKind::LaTeX) => (0x0014532D, 0x0086EFAC, "TEX"),
        (UiThemeMode::Light, DocKind::Epub) => (0x00FEF3C7, 0x0092400E, "EPUB"),
        (UiThemeMode::Dark, DocKind::Epub) => (0x00451A03, 0x00FCD34D, "EPUB"),
        (UiThemeMode::Light, DocKind::Word) => (0x00CCFBF1, 0x00115E59, "DOCX"),
        (UiThemeMode::Dark, DocKind::Word) => (0x00134E4A, 0x005EEAD4, "DOCX"),
        (UiThemeMode::Light, DocKind::Comic) => (0x00FCE7F3, 0x009D174D, "CBZ"),
        (UiThemeMode::Dark, DocKind::Comic) => (0x00500724, 0x00F9A8D4, "CBZ"),
    }
}

fn format_file_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{} KB", (bytes + 512) / 1024)
    } else {
        format!("{bytes} B")
    }
}

fn format_recent_meta(path: &Path) -> String {
    let Ok(meta) = std::fs::metadata(path) else {
        return "Local file".to_string();
    };
    let size = format_file_size(meta.len());
    let age = meta
        .modified()
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .map(|d| {
            let secs = d.as_secs();
            if secs < 60 {
                "just now".to_string()
            } else if secs < 3600 {
                format!("{}m ago", secs / 60)
            } else if secs < 86_400 {
                format!("{}h ago", secs / 3600)
            } else {
                format!("{}d ago", secs / 86_400)
            }
        });
    match age {
        Some(a) => format!("{size} · {a}"),
        None => size,
    }
}

fn restore_tab_count(app: &PdfViewerApp<'_>) -> Option<usize> {
    if !app.pending_restore_tabs.is_empty() {
        Some(app.pending_restore_tabs.len())
    } else if let InputMode::RestoreSessionPrompt { tab_count } = app.input_mode {
        if tab_count > 0 { Some(tab_count) } else { None }
    } else {
        None
    }
}

impl<'a> PdfViewerApp<'a> {
    pub(super) fn compute_start_hub_layout(
        &self,
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) -> StartHubLayout {
        let s = sf as f32;
        let pad_outer_x = (28.0 * s).round().max(12.0) as i32;
        let pad_outer_y = (20.0 * s).round().max(10.0) as i32;
        let max_cw = (1260.0 * s).round() as u32;
        let content_w = buf_w.saturating_sub((pad_outer_x * 2) as u32).min(max_cw).max(320);
        let content_x = ((buf_w.saturating_sub(content_w)) / 2) as i32;
        let mut y = top_bars_h as i32 + pad_outer_y;
        let mut hits = Vec::with_capacity(32);

        // Hero Dropzone Bar: 60% dropzone (left) | 40% action buttons (right), height from Preferences (default 2.5x)
        let hero_h = (self.start_hub_hero_size.logical_height() * s).round().max(80.0) as u32;
        let hero = (content_x, y, content_w, hero_h);
        let left_w = ((content_w as f32) * 0.60).round() as u32;
        let hero_split_x = content_x + left_w as i32;
        let right_w = content_w.saturating_sub(left_w);

        let h_pad_x = (18.0 * s).round() as i32;
        let badge_sz = match self.start_hub_hero_size {
            super::state::StartHubHeroSize::Tall => (52.0 * s).round().max(38.0) as u32,
            super::state::StartHubHeroSize::Standard => (46.0 * s).round().max(34.0) as u32,
            super::state::StartHubHeroSize::Compact => (42.0 * s).round().max(32.0) as u32,
        };
        let badge_y = y + ((hero_h.saturating_sub(badge_sz)) / 2) as i32;
        let badge = (content_x + h_pad_x, badge_y, badge_sz, badge_sz);
        let hero_text_x = badge.0 + badge.2 as i32 + (14.0 * s).round() as i32;
        let hero_text_y = y + ((hero_h as i32 - (40.0 * s).round() as i32) / 2);
        let hero_text_right = hero_split_x - (14.0 * s).round() as i32;

        // Right 40% panel: 2x2 large buttons filling the space (+ optional Restore chip row below)
        let restore_cnt = restore_tab_count(self);
        let r_pad_x = (16.0 * s).round() as i32;
        let r_pad_y = match self.start_hub_hero_size {
            super::state::StartHubHeroSize::Compact => (10.0 * s).round() as i32,
            _ => (14.0 * s).round() as i32,
        };
        let btn_gap = (8.0 * s).round() as i32;
        let r_inner_x = hero_split_x + r_pad_x;
        let r_inner_w = right_w.saturating_sub((r_pad_x * 2) as u32).max(120);
        let r_inner_y = y + r_pad_y;
        let r_inner_h = hero_h.saturating_sub((r_pad_y * 2) as u32).max(48);

        let restore_h = if restore_cnt.is_some() {
            match self.start_hub_hero_size {
                super::state::StartHubHeroSize::Compact => (20.0 * s).round().max(18.0) as u32,
                _ => (28.0 * s).round().max(22.0) as u32,
            }
        } else {
            0
        };
        let grid_h = if restore_cnt.is_some() {
            r_inner_h.saturating_sub(restore_h + btn_gap as u32)
        } else {
            r_inner_h
        };
        let row_h = (grid_h.saturating_sub(btn_gap as u32)) / 2;
        let row1_h = grid_h.saturating_sub(row_h + btn_gap as u32);
        let col_w = (r_inner_w.saturating_sub(btn_gap as u32)) / 2;
        let col1_w = r_inner_w.saturating_sub(col_w + btn_gap as u32);

        let open_r = HubRect { x: r_inner_x, y: r_inner_y, w: col_w, h: row_h, hit: StartHubHit::OpenFile };
        let fav_r = HubRect { x: r_inner_x + col_w as i32 + btn_gap, y: r_inner_y, w: col1_w, h: row_h, hit: StartHubHit::Favorites };
        let md_r = HubRect { x: r_inner_x, y: r_inner_y + row_h as i32 + btn_gap, w: col_w, h: row1_h, hit: StartHubHit::NewMarkdown };
        let tex_r = HubRect { x: r_inner_x + col_w as i32 + btn_gap, y: r_inner_y + row_h as i32 + btn_gap, w: col1_w, h: row1_h, hit: StartHubHit::NewLatex };
        hits.push(open_r);
        hits.push(fav_r);
        hits.push(md_r);
        hits.push(tex_r);

        let restore_chip = if restore_cnt.is_some() {
            let cy = r_inner_y + grid_h as i32 + btn_gap;
            let dismiss_w = (26.0 * s).round().max(20.0) as u32;
            let chip_r = (r_inner_x, cy, r_inner_w, restore_h);
            hits.push(HubRect {
                x: r_inner_x,
                y: cy,
                w: r_inner_w.saturating_sub(dismiss_w),
                h: restore_h,
                hit: StartHubHit::RestoreTabs,
            });
            hits.push(HubRect {
                x: r_inner_x + r_inner_w as i32 - dismiss_w as i32,
                y: cy,
                w: dismiss_w,
                h: restore_h,
                hit: StartHubHit::DismissRestore,
            });
            Some(chip_r)
        } else {
            None
        };

        y += hero_h as i32 + (16.0 * s).round() as i32;

        // Quick Workflows (2x4 grid)
        let wf_hdr_y = y;
        y += (18.0 * s).round() as i32;
        let wf_gap = (10.0 * s).round() as i32;
        let wf_cols = 4i32;
        let wf_w = (content_w.saturating_sub((wf_gap * (wf_cols - 1)) as u32)) / wf_cols as u32;
        let wf_h = (68.0 * s).round() as u32;
        let mut wf_cards = Vec::with_capacity(WORKFLOWS.len());
        for i in 0..WORKFLOWS.len() {
            let col = (i as i32) % wf_cols;
            let row = (i as i32) / wf_cols;
            let cw = if col == wf_cols - 1 {
                content_w.saturating_sub((wf_w + wf_gap as u32) * (wf_cols as u32 - 1))
            } else {
                wf_w
            };
            let hr = HubRect {
                x: content_x + col * (wf_w as i32 + wf_gap),
                y: y + row * (wf_h as i32 + wf_gap),
                w: cw,
                h: wf_h,
                hit: StartHubHit::Workflow(i),
            };
            wf_cards.push(hr);
            hits.push(hr);
        }
        y += 2 * (wf_h as i32) + wf_gap + (16.0 * s).round() as i32;

        // Recent Documents (2-col grid, up to 8 files)
        let rec_hdr_y = y;
        y += (18.0 * s).round() as i32;
        let rec_gap_x = (10.0 * s).round() as i32;
        let rec_gap_y = (8.0 * s).round() as i32;
        let rec_cols = 2i32;
        let rec_w = (content_w.saturating_sub(rec_gap_x as u32)) / 2;
        let rec_h = (50.0 * s).round() as u32;
        let pin_sz = (28.0 * s).round().max(24.0) as u32;
        let avail_rec_h = (buf_h.saturating_sub(status_bar_h) as i32 - y - pad_outer_y / 2).max(rec_h as i32);
        let max_vis_rows = (((avail_rec_h + rec_gap_y) / (rec_h as i32 + rec_gap_y)).max(1) as usize).min(4);
        let rec_count = self.recent_files.len().min(MAX_HUB_RECENTS).min(max_vis_rows * 2);
        let mut rec_rows = Vec::with_capacity(rec_count);
        for i in 0..rec_count {
            let col = (i as i32) % rec_cols;
            let row = (i as i32) / rec_cols;
            let rx = content_x + col * (rec_w as i32 + rec_gap_x);
            let ry = y + row * (rec_h as i32 + rec_gap_y);
            let rw = if col == 1 {
                content_w.saturating_sub(rec_w + rec_gap_x as u32)
            } else {
                rec_w
            };
            let pin_r = HubRect {
                x: rx + rw as i32 - pin_sz as i32 - (8.0 * s).round() as i32,
                y: ry + ((rec_h.saturating_sub(pin_sz)) / 2) as i32,
                w: pin_sz,
                h: pin_sz,
                hit: StartHubHit::RecentPin(i),
            };
            let open_r = HubRect {
                x: rx,
                y: ry,
                w: rw,
                h: rec_h,
                hit: StartHubHit::RecentOpen(i),
            };
            rec_rows.push((open_r, pin_r, i));
            // Push open first and pin last so hit-test prefers pin button over row open.
            hits.push(open_r);
            hits.push(pin_r);
        }
        let rec_rows_count = rec_count.max(1).div_ceil(2) as i32;
        let content_bottom_raw =
            y + rec_rows_count * (rec_h as i32) + (rec_rows_count - 1).max(0) * rec_gap_y;
        let mut content_bottom = content_bottom_raw + pad_outer_y;

        let mut layout = StartHubLayout {
            hero,
            hero_split_x,
            badge,
            hero_text_x,
            hero_text_y,
            hero_text_right,
            restore_chip,
            wf_hdr_y,
            wf_cards,
            rec_hdr_y,
            rec_rows,
            content_x,
            content_w,
            #[cfg(test)]
            content_bottom,
            hits,
        };

        if self.start_hub_valign == super::state::StartHubVAlign::Center {
            let viewport_top = top_bars_h as i32;
            let viewport_bottom = buf_h.saturating_sub(status_bar_h) as i32;
            let avail_h = (viewport_bottom - viewport_top).max(0);
            let content_h = (content_bottom_raw - layout.hero.1).max(0);
            let target_top = viewport_top + ((avail_h - content_h) / 2).max(pad_outer_y);
            let dy = (target_top - layout.hero.1).max(0);
            if dy > 0 {
                layout.hero.1 += dy;
                layout.badge.1 += dy;
                layout.hero_text_y += dy;
                if let Some(ref mut rc) = layout.restore_chip {
                    rc.1 += dy;
                }
                layout.wf_hdr_y += dy;
                for r in &mut layout.wf_cards {
                    r.y += dy;
                }
                layout.rec_hdr_y += dy;
                for (open_r, pin_r, _) in &mut layout.rec_rows {
                    open_r.y += dy;
                    pin_r.y += dy;
                }
                for h in &mut layout.hits {
                    h.y += dy;
                }
                content_bottom += dy;
                #[cfg(test)]
                {
                    layout.content_bottom = content_bottom;
                }
            }
        }
        let _ = content_bottom;
        layout
    }

    #[inline(never)]
    pub(super) fn draw_start_hub(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) {
        let theme = self.ui_theme();
        let mode = self.ui_theme_mode;
        let s = sf as f32;
        let canvas_h = buf_h.saturating_sub(top_bars_h + status_bar_h);
        fill_rect_clipped(buffer, buf_w, buf_h, 0, top_bars_h as i32, buf_w, canvas_h, theme.canvas_bg);

        let lay = self.compute_start_hub_layout(buf_w, buf_h, top_bars_h, status_bar_h, sf);
        let rad = (8.0 * s).clamp(5.0, 12.0);
        let sm_rad = (6.0 * s).clamp(4.0, 9.0);
        let btn_rad = (6.0 * s).clamp(4.0, 9.0);
        let h1_sz = (15.0 * s).clamp(12.0, 26.0);
        let sub_sz = (11.0 * s).clamp(9.0, 18.0);
        let sec_sz = (11.0 * s).clamp(9.5, 19.0);
        let card_t_sz = (11.6 * s).clamp(10.0, 20.0);
        let card_d_sz = (10.0 * s).clamp(8.5, 17.0);
        let badge_sz = (9.5 * s).clamp(8.0, 15.0);
        let btn_sz = match self.start_hub_hero_size {
            super::state::StartHubHeroSize::Tall => (12.5 * s).clamp(10.0, 20.0),
            super::state::StartHubHeroSize::Standard => (11.5 * s).clamp(9.5, 18.0),
            super::state::StartHubHeroSize::Compact => (10.5 * s).clamp(9.0, 17.0),
        };
        let restore_sz = (10.5 * s).clamp(9.0, 16.0);
        let is_hov = |h: StartHubHit| self.hovered_widget == Some(UiHit::StartHub(h));

        // 1. Hero Dropzone Bar (60% dropzone | 40% action buttons)
        let (hx, hy, hw, hh) = lay.hero;
        fill_rounded_rect(buffer, buf_w, buf_h, hx, hy, hw, hh, rad, theme.surface_bg);
        draw_dashed_rect(buffer, buf_w, buf_h, hx, hy, hw, hh, 5, 4, theme.border_subtle);
        let div_pad = (14.0 * s).round() as i32;
        fill_rect_clipped(
            buffer,
            buf_w,
            buf_h,
            lay.hero_split_x,
            hy + div_pad,
            1,
            hh.saturating_sub((div_pad * 2) as u32),
            theme.divider,
        );

        let (bx, by, bw, bh) = lay.badge;
        fill_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, rad, theme.accent_soft_bg);
        let mp_sz = (16.0 * s).clamp(12.5, 26.0);
        let mp_w = measure_text("µP", mp_sz, true);
        draw_text_vcenter(
            buffer, buf_w, buf_h,
            bx + ((bw as f32 - mp_w) * 0.5).round() as i32,
            by, bh, bx + bw as i32, "µP", mp_sz, theme.accent, true,
        );

        let hl = "Drop PDF, EPUB, Word, Comic, Markdown, or LaTeX files here";
        draw_text_clipped(
            buffer, buf_w, buf_h, lay.hero_text_x, lay.hero_text_y, lay.hero_text_right,
            hl, h1_sz, theme.text_primary, true,
        );
        let sub = "100% offline CPU-rendered Rust engine · Zero GPU · Docubench Workspace";
        draw_text_clipped(
            buffer, buf_w, buf_h, lay.hero_text_x, lay.hero_text_y + (23.0 * s).round() as i32,
            lay.hero_text_right, sub, sub_sz, theme.text_muted, false,
        );

        // Hero action buttons (2x2 filling right 40%)
        let draw_btn = |buf: &mut [u32], r: &HubRect, label: &str, primary: bool, hov: bool| {
            let bg = if primary {
                if hov { theme.accent_hover } else { theme.accent }
            } else if hov {
                theme.hover_bg
            } else {
                theme.surface_elevated
            };
            let bd = if primary { theme.accent } else { theme.border_subtle };
            let fg = if primary { theme.text_on_accent } else { theme.text_primary };
            fill_rounded_rect(buf, buf_w, buf_h, r.x, r.y, r.w, r.h, btn_rad, bg);
            stroke_rounded_rect(buf, buf_w, buf_h, r.x, r.y, r.w, r.h, btn_rad, bd);
            let max_lw = (r.w as f32 - 12.0 * s).max(20.0);
            let clipped = truncate_ellipsis(label, max_lw, btn_sz, primary);
            let tw = measure_text(&clipped, btn_sz, primary);
            draw_text_vcenter(
                buf, buf_w, buf_h,
                r.x + ((r.w as f32 - tw) * 0.5).max(6.0).round() as i32,
                r.y, r.h, r.x + r.w as i32 - 4, &clipped, btn_sz, fg, primary,
            );
        };
        for hr in &lay.hits {
            match hr.hit {
                StartHubHit::OpenFile => draw_btn(buffer, hr, "Open Document (O)", true, is_hov(hr.hit)),
                StartHubHit::NewMarkdown => draw_btn(buffer, hr, "New Markdown (.md)", false, is_hov(hr.hit)),
                StartHubHit::NewLatex => draw_btn(buffer, hr, "New LaTeX (.tex)", false, is_hov(hr.hit)),
                StartHubHit::Favorites => draw_btn(buffer, hr, "Favorites", false, is_hov(hr.hit)),
                _ => {}
            }
        }
        if let (Some((cx, cy, cw, ch)), Some(n)) = (lay.restore_chip, restore_tab_count(self)) {
            fill_rounded_rect(buffer, buf_w, buf_h, cx, cy, cw, ch, btn_rad, theme.accent_soft_bg);
            stroke_rounded_rect(buffer, buf_w, buf_h, cx, cy, cw, ch, btn_rad, theme.accent);
            let lbl = format!("Restore {n} tab{}", if n == 1 { "" } else { "s" });
            if let Some(rr) = lay.hits.iter().find(|h| h.hit == StartHubHit::RestoreTabs) {
                let lw = measure_text(&lbl, restore_sz, true);
                draw_text_vcenter(
                    buffer, buf_w, buf_h,
                    rr.x + ((rr.w as f32 - lw) * 0.5).max(4.0).round() as i32,
                    rr.y, rr.h, rr.x + rr.w as i32, &lbl, restore_sz, theme.accent_soft_fg, true,
                );
            }
            if let Some(dr) = lay.hits.iter().find(|h| h.hit == StartHubHit::DismissRestore) {
                let xw = measure_text("×", restore_sz, true);
                let col = if is_hov(StartHubHit::DismissRestore) { theme.danger } else { theme.accent_soft_fg };
                draw_text_vcenter(
                    buffer, buf_w, buf_h,
                    dr.x + ((dr.w as f32 - xw) * 0.5).round() as i32,
                    dr.y, dr.h, dr.x + dr.w as i32, "×", restore_sz, col, true,
                );
            }
        }

        // 2. Quick Workflows (2x4, clean cards without pill badges)
        draw_text_clipped(
            buffer, buf_w, buf_h, lay.content_x, lay.wf_hdr_y, lay.content_x + lay.content_w as i32,
            "QUICK WORKFLOWS", sec_sz, theme.text_muted, true,
        );
        let hint_right = "Jump directly into a document-processing workspace";
        let hrw = measure_text(hint_right, card_d_sz, false);
        draw_text_clipped(
            buffer, buf_w, buf_h,
            (lay.content_x + lay.content_w as i32 - hrw.ceil() as i32).max(lay.content_x + 140),
            lay.wf_hdr_y, lay.content_x + lay.content_w as i32, hint_right, card_d_sz, theme.text_muted, false,
        );

        for (i, hr) in lay.wf_cards.iter().enumerate() {
            let wf = &WORKFLOWS[i];
            let hov = is_hov(hr.hit);
            fill_rounded_rect(buffer, buf_w, buf_h, hr.x, hr.y, hr.w, hr.h, sm_rad, if hov { theme.hover_bg } else { theme.surface_bg });
            stroke_rounded_rect(buffer, buf_w, buf_h, hr.x, hr.y, hr.w, hr.h, sm_rad, if hov { theme.accent } else { theme.border_subtle });

            let pad = (11.0 * s).round() as i32;
            let ty = hr.y + (11.0 * s).round() as i32;
            draw_text_clipped(buffer, buf_w, buf_h, hr.x + pad, ty, hr.x + hr.w as i32 - pad, wf.title, card_t_sz, theme.text_primary, true);
            draw_text_wrapped_2(
                buffer, buf_w, buf_h, hr.x + pad, ty + (21.0 * s).round() as i32,
                hr.w.saturating_sub((pad * 2) as u32) as f32, wf.desc, card_d_sz, theme.text_muted, s,
            );
        }

        // 3. Recent Documents (2-col)
        draw_text_clipped(
            buffer, buf_w, buf_h, lay.content_x, lay.rec_hdr_y, lay.content_x + lay.content_w as i32,
            "RECENT DOCUMENTS", sec_sz, theme.text_muted, true,
        );
        let rec_hint = format!("{} local file(s) · Click ★ to pin", lay.rec_rows.len());
        let rhw = measure_text(&rec_hint, card_d_sz, false);
        draw_text_clipped(
            buffer, buf_w, buf_h,
            (lay.content_x + lay.content_w as i32 - rhw.ceil() as i32).max(lay.content_x + 150),
            lay.rec_hdr_y, lay.content_x + lay.content_w as i32, &rec_hint, card_d_sz, theme.text_muted, false,
        );

        if lay.rec_rows.is_empty() {
            let ey = lay.rec_hdr_y + (26.0 * s).round() as i32;
            let eh = (52.0 * s).round() as u32;
            fill_rounded_rect(buffer, buf_w, buf_h, lay.content_x, ey, lay.content_w, eh, sm_rad, theme.surface_bg);
            stroke_rounded_rect(buffer, buf_w, buf_h, lay.content_x, ey, lay.content_w, eh, sm_rad, theme.border_subtle);
            let msg = "No recent files yet — click Open Document (O), New Markdown (.md), or New LaTeX (.tex).";
            let mw = measure_text(msg, sub_sz, false);
            draw_text_vcenter(
                buffer, buf_w, buf_h,
                lay.content_x + ((lay.content_w as f32 - mw) * 0.5).max(12.0).round() as i32,
                ey, eh, lay.content_x + lay.content_w as i32 - 12, msg, sub_sz, theme.text_muted, false,
            );
        } else {
            for (open_r, pin_r, idx) in &lay.rec_rows {
                let Some(path) = self.recent_files.get(*idx) else {
                    continue;
                };
                let row_hov = is_hov(open_r.hit);
                let pin_hov = is_hov(pin_r.hit);
                fill_rounded_rect(buffer, buf_w, buf_h, open_r.x, open_r.y, open_r.w, open_r.h, sm_rad, if row_hov { theme.hover_bg } else { theme.surface_bg });
                stroke_rounded_rect(buffer, buf_w, buf_h, open_r.x, open_r.y, open_r.w, open_r.h, sm_rad, if row_hov { theme.accent } else { theme.border_subtle });

                let kind = DocKind::from_path(path);
                let (bbg, bfg, b_lbl) = dock_badge_colors(kind, mode);
                let pad_x = (10.0 * s).round() as i32;
                let badge_w = (36.0 * s).round().max(30.0) as u32;
                let badge_h = (22.0 * s).round().max(18.0) as u32;
                let bx = open_r.x + pad_x;
                let by = open_r.y + ((open_r.h.saturating_sub(badge_h)) / 2) as i32;
                fill_rounded_rect(buffer, buf_w, buf_h, bx, by, badge_w, badge_h, 4.0 * s, bbg);
                let blw = measure_text(b_lbl, badge_sz, true);
                draw_text_vcenter(buffer, buf_w, buf_h, bx + ((badge_w as f32 - blw) * 0.5).round() as i32, by, badge_h, bx + badge_w as i32, b_lbl, badge_sz, bfg, true);

                let tx = bx + badge_w as i32 + (10.0 * s).round() as i32;
                let tr = pin_r.x - (6.0 * s).round() as i32;
                let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("Document");
                let clipped = truncate_ellipsis(fname, (tr - tx).max(40) as f32, card_t_sz, true);
                draw_text_clipped(buffer, buf_w, buf_h, tx, open_r.y + (10.0 * s).round() as i32, tr, &clipped, card_t_sz, theme.text_primary, true);
                let meta = format_recent_meta(path);
                draw_text_clipped(buffer, buf_w, buf_h, tx, open_r.y + (28.0 * s).round() as i32, tr, &meta, card_d_sz, theme.text_muted, false);

                if pin_hov {
                    fill_rounded_rect(buffer, buf_w, buf_h, pin_r.x, pin_r.y, pin_r.w, pin_r.h, 4.0 * s, theme.surface_elevated);
                    stroke_rounded_rect(buffer, buf_w, buf_h, pin_r.x, pin_r.y, pin_r.w, pin_r.h, 4.0 * s, theme.border_subtle);
                }
                let starred = self.favorites.is_starred(path);
                let star = if starred { "★" } else { "☆" };
                let star_col = if starred { 0x00F5_9E0B } else { theme.text_muted };
                let star_sz = (13.0 * s).clamp(11.0, 22.0);
                let sw = measure_text(star, star_sz, false);
                draw_text_vcenter(buffer, buf_w, buf_h, pin_r.x + ((pin_r.w as f32 - sw) * 0.5).round() as i32, pin_r.y, pin_r.h, pin_r.x + pin_r.w as i32, star, star_sz, star_col, false);
            }
        }
    }

    pub(super) fn hit_test_start_hub(
        &self,
        mx: f64,
        my: f64,
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) -> Option<StartHubHit> {
        let lay = self.compute_start_hub_layout(buf_w, buf_h, top_bars_h, status_bar_h, sf);
        let ix = mx.round() as i32;
        let iy = my.round() as i32;
        lay.hits.iter().rev().find(|h| h.contains(ix, iy)).map(|h| h.hit)
    }

    pub(super) fn handle_start_hub_click(&mut self, hit: StartHubHit) {
        match hit {
            StartHubHit::OpenFile => {
                self.pending_dialog = Some(PendingDialog::Open);
            }
            StartHubHit::NewMarkdown => {
                self.pending_dialog = Some(PendingDialog::NewMarkdownFile);
            }
            StartHubHit::NewLatex => {
                self.pending_dialog = Some(PendingDialog::NewLatexFile);
            }
            StartHubHit::Favorites => {
                self.open_favorites_modal();
            }
            StartHubHit::RestoreTabs => {
                if matches!(self.input_mode, InputMode::RestoreSessionPrompt { .. }) {
                    self.input_mode = InputMode::Normal;
                }
                self.restore_pending_session();
            }
            StartHubHit::DismissRestore => {
                self.pending_restore_tabs.clear();
                if matches!(self.input_mode, InputMode::RestoreSessionPrompt { .. }) {
                    self.input_mode = InputMode::Normal;
                }
                self.status_notice = Some("Dismissed saved session restore".to_string());
                self.request_redraw();
            }
            StartHubHit::Workflow(idx) => self.run_start_hub_workflow(idx),
            StartHubHit::RecentOpen(idx) => {
                if let Some(path) = self.recent_files.get(idx).cloned() {
                    if let Err(e) = self.open_document_in_new_tab(path) {
                        self.status_notice = Some(format!("Could not open file: {e}"));
                    }
                    self.update_title_bar();
                    self.request_redraw();
                }
            }
            StartHubHit::RecentPin(idx) => {
                if let Some(path) = self.recent_files.get(idx).cloned() {
                    let title = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("Document")
                        .to_string();
                    if self.favorites.is_starred(&path) {
                        self.favorites.remove_by_path(&path);
                        self.status_notice = Some(format!("Removed '{title}' from Favorites"));
                    } else {
                        self.favorites.add_doc(None, title.clone(), path);
                        self.status_notice = Some(format!("Pinned '{title}' to Favorites"));
                    }
                    self.save_session_to_ini();
                    self.request_redraw();
                }
            }
        }
    }

    fn run_start_hub_workflow(&mut self, idx: usize) {
        let open_pdf_tab_idx = self.tabs.iter().position(|t| {
            !Self::is_doc_reader_path(&t.file_path) && !Self::is_comic_path(&t.file_path)
        });
        match idx {
            0 => {
                if let Some(ti) = open_pdf_tab_idx {
                    self.switch_to_tab(ti);
                    self.pdf_mode = PdfWorkspaceMode::Tools;
                    self.open_ocr_modal();
                } else {
                    self.status_notice = Some("Open a PDF to run Offline OCR & Table Extraction".to_string());
                    self.pending_dialog = Some(PendingDialog::Open);
                }
            }
            1 => {
                if let Some(ti) = open_pdf_tab_idx {
                    self.switch_to_tab(ti);
                    self.pdf_mode = PdfWorkspaceMode::Tools;
                    self.open_inspector_panel(InspectorPanel::Optimize(OptimizeInspectorState::default()));
                } else {
                    self.status_notice = Some("Open a PDF to optimize with Smart MRC".to_string());
                    self.pending_dialog = Some(PendingDialog::Open);
                }
            }
            2 => {
                if let Some(ti) = open_pdf_tab_idx {
                    self.switch_to_tab(ti);
                    self.open_export_inspector(ExportEngine::Excel);
                } else {
                    self.status_notice = Some("Open a PDF to export to Word, Excel, MD, LaTeX, Images, or EPUB".to_string());
                    self.pending_dialog = Some(PendingDialog::Open);
                }
            }
            3 => {
                if let Some(ti) = open_pdf_tab_idx {
                    self.switch_to_tab(ti);
                    self.enter_edit_objects_from_row2();
                } else {
                    self.status_notice = Some("Open a PDF to edit text, whiteout, redact, or add forms".to_string());
                    self.pending_dialog = Some(PendingDialog::Open);
                }
            }
            4 => {
                self.open_combine_modal();
            }
            5 => {
                if let Some(ti) = open_pdf_tab_idx {
                    self.switch_to_tab(ti);
                    self.pdf_mode = PdfWorkspaceMode::Tools;
                    self.open_inspector_panel(InspectorPanel::Security(SecurityInspectorState::default()));
                } else {
                    self.status_notice = Some("Open a PDF to AES-256 protect or inspect signatures".to_string());
                    self.pending_dialog = Some(PendingDialog::Open);
                }
            }
            6 => {
                self.pending_dialog = Some(PendingDialog::NewMarkdownFile);
            }
            7 => {
                let reader_idx = self.tabs.iter().position(|t| {
                    matches!(DocKind::from_path(&t.file_path), DocKind::Epub | DocKind::Comic)
                });
                if let Some(ti) = reader_idx {
                    self.switch_to_tab(ti);
                } else {
                    self.status_notice = Some("Open an EPUB book or CBZ comic archive".to_string());
                    self.pending_dialog = Some(PendingDialog::Open);
                }
            }
            _ => {}
        }
        self.request_redraw();
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_text_wrapped_2(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    x: i32,
    y: i32,
    max_w: f32,
    text: &str,
    font_sz: f32,
    color: u32,
    s: f32,
) {
    let mut cur = String::new();
    let mut line_i = 0i32;
    let line_h = (14.0 * s).round().max(12.0) as i32;
    for w in text.split_whitespace() {
        let cand = if cur.is_empty() { w.to_string() } else { format!("{cur} {w}") };
        if !cur.is_empty() && measure_text(&cand, font_sz, false) > max_w.max(40.0) {
            draw_text_clipped(buffer, buf_w, buf_h, x, y + line_i * line_h, x + max_w.ceil() as i32, &cur, font_sz, color, false);
            line_i += 1;
            if line_i >= 2 {
                return;
            }
            cur = w.to_string();
        } else {
            cur = cand;
        }
    }
    if !cur.is_empty() && line_i < 2 {
        draw_text_clipped(buffer, buf_w, buf_h, x, y + line_i * line_h, x + max_w.ceil() as i32, &cur, font_sz, color, false);
    }
}
