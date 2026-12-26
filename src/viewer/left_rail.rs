//! Docubench `34px` Left Navigation Rail and `248px` 5-panel Left Sidebar (`Phase 3`):
//! - PDF (5): `Thumbnails` (lazy 1-col strip reusing `grid.thumbnail_cache`), `Bookmarks`,
//!   `Layers` (OCG checkboxes), `Annotations` (grouped list + filter chips + `.md` summary export),
//!   and `Search` (opened directly by `Ctrl+F` with `Aa`, `W`, prev/next, clickable snippets).
//! - EPUB (3): `Contents (TOC)`, `Notes & Highlights`, `Bookmarks` (delegates to `book_ui.rs`).
//! - Markdown / LaTeX / Word (1): `Outline` (delegates to `book_ui.rs`).
//! - Comic (1): `Thumbnails` (delegates to `comic_view.rs`).
//!
//! Zero idle RAM: `left_layers_cache` and `left_annots_cache` are `Option<...>` and drop to `None`
//! when closed or switched away; `grid.thumbnail_cache` is cleared when collapsed outside Grid view.

use super::book_ui::BookSidebarTab;
use super::render::fill_rect_clipped;
use super::screen::ActiveScreen;
use super::state::{
    InputMode, PdfViewerApp, UiHit, ViewMode, MAX_THUMB_CACHE_ENTRIES, THUMB_H, THUMB_W,
};
use super::theme::DocKind;
use super::ui_draw::*;
use crate::engine::{DocumentAnnotationSummaryItem, PdfEngine};
use crate::pdf_layers::PdfLayerInfo;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub(super) enum LeftSidebarPanel {
    #[default]
    Thumbnails,
    Bookmarks,
    Layers,
    Annotations,
    Search,
    EpubContents,
    EpubAnnotations,
    EpubBookmarks,
    Outline,
}

impl LeftSidebarPanel {
    pub(super) fn rail_panels_for_doc_kind(kind: DocKind) -> &'static [Self] {
        match kind {
            DocKind::Pdf => &[
                Self::Thumbnails,
                Self::Bookmarks,
                Self::Layers,
                Self::Annotations,
                Self::Search,
            ],
            DocKind::Epub => &[
                Self::EpubContents,
                Self::EpubAnnotations,
                Self::EpubBookmarks,
            ],
            DocKind::Markdown | DocKind::LaTeX | DocKind::Word => &[Self::Outline],
            DocKind::Comic => &[Self::Thumbnails],
        }
    }

    pub(super) fn icon(self) -> UiIcon {
        match self {
            Self::Thumbnails => UiIcon::Grid,
            Self::Bookmarks | Self::EpubBookmarks => UiIcon::Bookmark,
            Self::Layers => UiIcon::Layers,
            Self::Annotations | Self::EpubAnnotations => UiIcon::Annotation,
            Self::Search => UiIcon::Search,
            Self::EpubContents | Self::Outline => UiIcon::Sidebar,
        }
    }

    pub(super) fn tooltip(self) -> &'static str {
        match self {
            Self::Thumbnails => "Page Thumbnails",
            Self::Bookmarks => "Bookmarks",
            Self::Layers => "PDF Layers (OCG)",
            Self::Annotations => "Annotations",
            Self::Search => "Search (Ctrl+F)",
            Self::EpubContents => "Contents (TOC)",
            Self::EpubAnnotations => "Notes & Highlights",
            Self::EpubBookmarks => "Bookmarks",
            Self::Outline => "Outline",
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub(super) enum AnnotFilterChip {
    #[default]
    All,
    Markup,
    Notes,
    Drawings,
}

impl AnnotFilterChip {
    pub(super) const ALL: [Self; 4] = [Self::All, Self::Markup, Self::Notes, Self::Drawings];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Markup => "Markup",
            Self::Notes => "Notes",
            Self::Drawings => "Draw",
        }
    }

    pub(super) fn matches(self, item_label: &str) -> bool {
        match self {
            Self::All => true,
            Self::Markup => matches!(item_label, "Highlight" | "Underline" | "Strikethrough"),
            Self::Notes => matches!(item_label, "Sticky Note" | "Text Box"),
            Self::Drawings => matches!(
                item_label,
                "Ink Pen" | "Rectangle" | "Arrow" | "Circle" | "Line" | "Stamp"
            ),
        }
    }
}

pub(super) struct LeftLayersPanelState {
    pub(super) layers: Vec<PdfLayerInfo>,
    pub(super) scroll: usize,
}

pub(super) struct LeftAnnotsPanelState {
    pub(super) items: Vec<DocumentAnnotationSummaryItem>,
    pub(super) filter: AnnotFilterChip,
    pub(super) scroll: usize,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum LeftSidebarHit {
    ClosePanel,
    ThumbPage(u16),
    LayerShowAll,
    LayerHideAll,
    LayerRefresh,
    LayerToggle(usize),
    AnnotFilter(AnnotFilterChip),
    AnnotRefresh,
    AnnotJump(u16),
    AnnotExportMd,
    SearchInput,
    SearchClear,
    SearchCaseToggle,
    SearchWholeWordToggle,
    SearchPrev,
    SearchNext,
    SearchMatchRow(usize),
}

#[inline]
fn pt_in(x: i32, y: i32, r: (i32, i32, u32, u32)) -> bool {
    x >= r.0 && x < r.0 + r.2 as i32 && y >= r.1 && y < r.1 + r.3 as i32
}

fn draw_panel_header(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    panel_x: i32,
    top_y: i32,
    panel_w: u32,
    hdr_h: u32,
    title: &str,
    right_badge: Option<&str>,
    close_hov: bool,
    theme: super::theme::UiTheme,
    sf: f64,
) -> (i32, i32, u32, u32) {
    let s = sf as f32;
    let pad = (10.0 * s).round() as i32;
    let btn_sz = (20.0 * s).round().max(18.0) as u32;
    let close_r = (
        panel_x + panel_w as i32 - pad - btn_sz as i32,
        top_y + ((hdr_h.saturating_sub(btn_sz)) / 2) as i32,
        btn_sz,
        btn_sz,
    );
    fill_rect_clipped(buffer, buf_w, buf_h, panel_x, top_y, panel_w.saturating_sub(1), hdr_h, theme.sidebar_header_bg);
    fill_rect_clipped(buffer, buf_w, buf_h, panel_x, top_y + hdr_h as i32 - 1, panel_w.saturating_sub(1), 1, theme.divider);

    let mut max_title_x = close_r.0 - (6.0 * s).round() as i32;
    if let Some(b) = right_badge {
        let b_sz = (9.8 * s).clamp(8.5, 14.0);
        let bw = measure_text(b, b_sz, false).ceil() as i32;
        let bx = max_title_x - bw;
        draw_text_vcenter(buffer, buf_w, buf_h, bx, top_y, hdr_h, max_title_x, b, b_sz, theme.text_muted, false);
        max_title_x = bx - (6.0 * s).round() as i32;
    }

    let t_sz = (11.5 * s).clamp(10.0, 17.0);
    let clipped = truncate_ellipsis(title, (max_title_x - (panel_x + pad)).max(20) as f32, t_sz, true);
    draw_text_vcenter(buffer, buf_w, buf_h, panel_x + pad, top_y, hdr_h, max_title_x, &clipped, t_sz, theme.text_primary, true);

    if close_hov {
        fill_rounded_rect(buffer, buf_w, buf_h, close_r.0, close_r.1, close_r.2, close_r.3, 4.0, theme.hover_bg);
    }
    let ic = (10.0 * s).round().max(8.0) as u32;
    draw_icon(
        buffer,
        buf_w,
        buf_h,
        UiIcon::Close,
        close_r.0 + ((close_r.2.saturating_sub(ic)) / 2) as i32,
        close_r.1 + ((close_r.3.saturating_sub(ic)) / 2) as i32,
        ic,
        if close_hov { theme.text_primary } else { theme.text_secondary },
    );
    close_r
}

impl<'a> PdfViewerApp<'a> {
    pub(super) fn effective_left_panel(&self) -> LeftSidebarPanel {
        if self.left_sidebar_panel == LeftSidebarPanel::Search && self.uses_docubench_search_sidebar() {
            return LeftSidebarPanel::Search;
        }
        let panels = LeftSidebarPanel::rail_panels_for_doc_kind(self.active_doc_kind());
        if panels.contains(&self.left_sidebar_panel) {
            self.left_sidebar_panel
        } else {
            panels[0]
        }
    }

    pub(super) fn uses_custom_left_sidebar_panel(&self) -> bool {
        if !self.ui_skin.is_docubench() || self.active_screen() != ActiveScreen::Document {
            return false;
        }
        match self.effective_left_panel() {
            LeftSidebarPanel::Layers | LeftSidebarPanel::Annotations | LeftSidebarPanel::Search => true,
            LeftSidebarPanel::Thumbnails => self.active_doc_kind() == DocKind::Pdf,
            _ => false,
        }
    }

    pub(super) fn release_left_sidebar_panel_caches(&mut self) {
        self.left_layers_cache = None;
        self.left_annots_cache = None;
        if self.view.view_mode != ViewMode::ThumbnailGrid
            && (!self.show_bookmarks || self.effective_left_panel() != LeftSidebarPanel::Thumbnails)
        {
            self.grid.thumbnail_cache.clear();
        }
    }

    pub(super) fn open_left_sidebar_panel(&mut self, panel: LeftSidebarPanel) {
        let prev = self.effective_left_panel();
        self.show_bookmarks = true;
        self.left_sidebar_panel = panel;
        if prev != panel {
            if panel != LeftSidebarPanel::Layers {
                self.left_layers_cache = None;
            }
            if panel != LeftSidebarPanel::Annotations {
                self.left_annots_cache = None;
            }
            if panel != LeftSidebarPanel::Thumbnails && self.view.view_mode != ViewMode::ThumbnailGrid {
                self.grid.thumbnail_cache.clear();
            }
        }
        match panel {
            LeftSidebarPanel::EpubContents => self.book_sidebar_tab = BookSidebarTab::Contents,
            LeftSidebarPanel::EpubAnnotations => self.book_sidebar_tab = BookSidebarTab::Annotations,
            LeftSidebarPanel::EpubBookmarks => self.book_sidebar_tab = BookSidebarTab::Bookmarks,
            LeftSidebarPanel::Layers => self.refresh_left_layers_cache(),
            LeftSidebarPanel::Annotations => self.refresh_left_annots_cache(),
            LeftSidebarPanel::Search => {
                if self.doc.is_some() || self.is_markdown_tab() {
                    self.input_mode = InputMode::SearchText {
                        query_input: self.search.query.clone(),
                    };
                    self.search.bar_focused = true;
                    self.left_search_scroll = 0;
                }
            }
            _ => {}
        }
        self.invalidate_page_caches();
        self.request_redraw();
    }

    pub(super) fn close_docubench_search_session(&mut self) {
        self.search.bar_focused = false;
        self.search.incremental = None;
        self.search.matches.clear();
        self.search.current_match = 0;
        self.md_search_matches.clear();
        if matches!(self.input_mode, InputMode::SearchText { .. }) {
            self.input_mode = InputMode::Normal;
        }
    }

    pub(super) fn toggle_or_switch_left_rail_panel(&mut self, panel: LeftSidebarPanel) {
        if self.show_bookmarks && self.effective_left_panel() == panel {
            self.show_bookmarks = false;
            if panel == LeftSidebarPanel::Search {
                self.close_docubench_search_session();
            }
            self.release_left_sidebar_panel_caches();
            self.invalidate_page_caches();
            self.request_redraw();
        } else {
            self.open_left_sidebar_panel(panel);
        }
    }

    // -------------------------------------------------------------------------
    // 34px Left Navigation Rail
    // -------------------------------------------------------------------------

    pub(super) fn left_rail_button_rect(
        &self,
        panel: LeftSidebarPanel,
        top_bars_h: u32,
        sf: f64,
    ) -> Option<(i32, i32, u32, u32)> {
        let rail_w = self.docubench_nav_rail_width_px(sf);
        if rail_w == 0 {
            return None;
        }
        let panels = LeftSidebarPanel::rail_panels_for_doc_kind(self.active_doc_kind());
        let idx = panels.iter().position(|&p| p == panel)?;
        let s = sf as f32;
        let btn_sz = (26.0 * s).round().clamp(20.0, rail_w.saturating_sub(4) as f32) as u32;
        let gap = (6.0 * s).round().max(4.0) as i32;
        let bx = ((rail_w.saturating_sub(btn_sz)) / 2) as i32;
        let by = top_bars_h as i32 + (8.0 * s).round() as i32 + (idx as i32) * (btn_sz as i32 + gap);
        Some((bx, by, btn_sz, btn_sz))
    }

    #[inline(never)]
    pub(super) fn draw_docubench_left_rail(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        content_bot: u32,
        sf: f64,
    ) {
        let rail_w = self.docubench_nav_rail_width_px(sf);
        if rail_w == 0 || content_bot <= top_bars_h {
            return;
        }
        let theme = self.ui_theme();
        let s = sf as f32;
        let h = content_bot.saturating_sub(top_bars_h);
        fill_rect_clipped(buffer, buf_w, buf_h, 0, top_bars_h as i32, rail_w, h, theme.sidebar_header_bg);
        fill_rect_clipped(buffer, buf_w, buf_h, rail_w.saturating_sub(1) as i32, top_bars_h as i32, 1, h, theme.divider);

        let panels = LeftSidebarPanel::rail_panels_for_doc_kind(self.active_doc_kind());
        let active_panel = self.effective_left_panel();
        let ic_sz = (15.0 * s).round().clamp(12.0, 22.0) as u32;
        let rad = (5.0 * s).clamp(3.0, 8.0);

        for &panel in panels {
            let Some((bx, by, bw, bh)) = self.left_rail_button_rect(panel, top_bars_h, sf) else {
                continue;
            };
            if by + bh as i32 > content_bot as i32 {
                break;
            }
            let active = self.show_bookmarks && active_panel == panel;
            let hov = self.hovered_widget == Some(UiHit::LeftRail(panel));
            if active {
                fill_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, rad, theme.accent_soft_bg);
                fill_rect_clipped(buffer, buf_w, buf_h, 0, by + 3, (2.5 * s).round().max(2.0) as u32, bh.saturating_sub(6), theme.accent);
            } else if hov {
                fill_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, rad, theme.hover_bg);
            }
            let fg = if active {
                theme.accent_soft_fg
            } else if hov {
                theme.text_primary
            } else {
                theme.text_secondary
            };
            draw_icon(
                buffer,
                buf_w,
                buf_h,
                panel.icon(),
                bx + ((bw.saturating_sub(ic_sz)) / 2) as i32,
                by + ((bh.saturating_sub(ic_sz)) / 2) as i32,
                ic_sz,
                fg,
            );
        }
    }

    pub(super) fn hit_test_docubench_left_rail(
        &self,
        mx: f64,
        my: f64,
        top_bars_h: u32,
        content_bot: u32,
        sf: f64,
    ) -> Option<LeftSidebarPanel> {
        let rail_w = self.docubench_nav_rail_width_px(sf);
        if rail_w == 0 {
            return None;
        }
        let ix = mx.round() as i32;
        let iy = my.round() as i32;
        if ix < 0 || ix >= rail_w as i32 || iy < top_bars_h as i32 || iy >= content_bot as i32 {
            return None;
        }
        let panels = LeftSidebarPanel::rail_panels_for_doc_kind(self.active_doc_kind());
        for &panel in panels {
            if let Some(r) = self.left_rail_button_rect(panel, top_bars_h, sf) {
                if iy >= r.1 - 2 && iy < r.1 + r.3 as i32 + 2 {
                    return Some(panel);
                }
            }
        }
        None
    }

    // -------------------------------------------------------------------------
    // Lazy PDF Thumbnails Strip (reusing bounded `grid.thumbnail_cache`)
    // -------------------------------------------------------------------------

    pub(super) fn update_left_sidebar_thumbnails(
        &mut self,
        viewport_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) {
        if !self.ui_skin.is_docubench()
            || !self.show_bookmarks
            || self.active_screen() != ActiveScreen::Document
            || self.active_doc_kind() != DocKind::Pdf
            || self.effective_left_panel() != LeftSidebarPanel::Thumbnails
        {
            return;
        }
        let total = self.total_pages();
        if total == 0 {
            self.grid.thumbnail_cache.clear();
            return;
        }
        let s = sf as f32;
        let hdr_h = (32.0 * s).round() as i32;
        let row_h = (212.0 * s).round().max(120.0);
        let vis_h = viewport_h.saturating_sub(top_bars_h + status_bar_h + hdr_h as u32).max(1) as f32;
        let max_scroll = ((total as f32) * row_h + 12.0 - vis_h).max(0.0);
        self.left_thumbs_scroll = self.left_thumbs_scroll.clamp(0.0, max_scroll);

        let first_vis = (self.left_thumbs_scroll / row_h).floor().max(0.0) as i32;
        let last_vis = (((self.left_thumbs_scroll + vis_h) / row_h).ceil() as i32).min(total as i32 - 1);
        let load_min = (first_vis - 2).max(0) as u16;
        let load_max = (last_vis + 2).min(total as i32 - 1) as u16;

        let span = ((vis_h / row_h).ceil() as i32).max(4);
        let keep_min = (first_vis - span).max(0) as u16;
        let keep_max = (last_vis + span).min(total as i32 - 1) as u16;

        let evict: Vec<u16> = self
            .grid
            .thumbnail_cache
            .keys()
            .copied()
            .filter(|&k| k < keep_min || k > keep_max)
            .collect();
        for k in evict {
            self.grid.thumbnail_cache.remove(&k);
        }

        for idx in load_min..=load_max {
            if !self.grid.thumbnail_cache.contains_key(&idx) {
                let _ = self.ensure_thumbnail_rendered(idx);
            }
        }
        while self.grid.thumbnail_cache.len() > MAX_THUMB_CACHE_ENTRIES {
            let center = self.view.current_page_index as i32;
            if let Some(&farthest) = self
                .grid
                .thumbnail_cache
                .keys()
                .max_by_key(|&&k| (k as i32 - center).abs())
            {
                self.grid.thumbnail_cache.remove(&farthest);
            } else {
                break;
            }
        }
    }

    fn draw_left_thumbs_sidebar(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        content_bot: u32,
        panel_x: i32,
        panel_w: u32,
        top_bars_h: u32,
        sf: f64,
    ) {
        let theme = self.ui_theme();
        let s = sf as f32;
        let top_y = top_bars_h as i32;
        let total_h = content_bot.saturating_sub(top_bars_h);
        let hdr_h = (32.0 * s).round() as u32;
        let total = self.total_pages();
        let badge = format!("{total}p");

        fill_rect_clipped(buffer, buf_w, content_bot, panel_x, top_y, panel_w, total_h, theme.sidebar_bg);
        fill_rect_clipped(buffer, buf_w, content_bot, panel_x + panel_w as i32 - 1, top_y, 1, total_h, theme.divider);
        draw_panel_header(
            buffer,
            buf_w,
            content_bot,
            panel_x,
            top_y,
            panel_w,
            hdr_h,
            "Thumbnails",
            Some(&badge),
            self.hovered_widget == Some(UiHit::LeftSidebar(LeftSidebarHit::ClosePanel)),
            theme,
            sf,
        );

        let list_top = top_y + hdr_h as i32;
        let row_h = (212.0 * s).round().max(120.0);
        let card_w = ((THUMB_W as f32 + 4.0) * s).round().min((panel_w.saturating_sub(28)) as f32).max(60.0) as u32;
        let card_h = ((THUMB_H as f32) * (card_w as f32 / (THUMB_W as f32 + 4.0))).round().max(80.0) as u32;
        let card_x = panel_x + ((panel_w.saturating_sub(card_w)) / 2) as i32;
        let lbl_sz = (10.5 * s).clamp(9.0, 15.0);

        for idx in 0..total {
            let cy = list_top + (10.0 * s).round() as i32 + ((idx as f32) * row_h - self.left_thumbs_scroll).round() as i32;
            if (cy + row_h as i32) < list_top || cy >= content_bot as i32 {
                continue;
            }
            let active = idx == self.view.current_page_index;
            let hov = self.hovered_widget == Some(UiHit::LeftSidebar(LeftSidebarHit::ThumbPage(idx)));
            let frame_pad = 2i32;
            let fx = card_x - frame_pad;
            let fy = cy - frame_pad;
            let fw = card_w + (frame_pad * 2) as u32;
            let fh = card_h + (frame_pad * 2) as u32;
            fill_rect_clipped(buffer, buf_w, content_bot, card_x, cy.max(list_top), card_w, (cy + card_h as i32 - cy.max(list_top)).max(0) as u32, theme.surface_bg);
            if let Some(entry) = self.grid.thumbnail_cache.get(&idx) {
                if entry.width > 0 && entry.height > 0 {
                    let scale = (card_w as f32 / entry.width as f32).min(card_h as f32 / entry.height as f32);
                    let dw = ((entry.width as f32 * scale).round() as u32).max(1);
                    let dh = ((entry.height as f32 * scale).round() as u32).max(1);
                    let ox = card_x + ((card_w.saturating_sub(dw)) / 2) as i32;
                    let oy = cy + ((card_h.saturating_sub(dh)) / 2) as i32;
                    let rf = self.reading_filter;
                    for dy in 0..dh {
                        let py = oy + dy as i32;
                        if py < list_top || py >= content_bot as i32 {
                            continue;
                        }
                        let sy = ((dy * entry.height) / dh).min(entry.height - 1) as usize;
                        let dst_row = py as usize * buf_w as usize;
                        let src_row = sy * entry.width as usize;
                        for dx in 0..dw {
                            let px = ox + dx as i32;
                            if px < panel_x || px >= panel_x + panel_w as i32 - 1 || px >= buf_w as i32 {
                                continue;
                            }
                            let sx = ((dx * entry.width) / dw).min(entry.width - 1) as usize;
                            let rgb = Self::apply_reading_filter_pixel(entry.pixels[src_row + sx], rf);
                            buffer[dst_row + px as usize] = rgb;
                        }
                    }
                }
            }
            if active || hov {
                let bcol = if active { theme.accent } else { theme.border_subtle };
                if fy >= list_top && fy + fh as i32 <= content_bot as i32 {
                    stroke_rounded_rect(buffer, buf_w, content_bot, fx, fy, fw, fh, 3.0, bcol);
                    if active {
                        stroke_rounded_rect(buffer, buf_w, content_bot, fx - 1, fy - 1, fw + 2, fh + 2, 4.0, bcol);
                    }
                }
            } else if cy >= list_top && cy + card_h as i32 <= content_bot as i32 {
                stroke_rounded_rect(buffer, buf_w, content_bot, card_x, cy, card_w, card_h, 2.0, theme.border_subtle);
            }
            let lbl_y = cy + card_h as i32 + (3.0 * s).round() as i32;
            if lbl_y >= list_top && lbl_y + 14 <= content_bot as i32 {
                let lbl = format!("{}", idx + 1);
                let tw = measure_text(&lbl, lbl_sz, active);
                draw_text(
                    buffer,
                    buf_w,
                    content_bot,
                    card_x + ((card_w as f32 - tw) * 0.5).round() as i32,
                    lbl_y,
                    &lbl,
                    lbl_sz,
                    if active { theme.accent_soft_fg } else { theme.text_muted },
                    active,
                );
            }
        }
    }

    // -------------------------------------------------------------------------
    // PDF Layers (OCG) Sidebar
    // -------------------------------------------------------------------------

    pub(super) fn refresh_left_layers_cache(&mut self) {
        let layers = self
            .doc
            .as_ref()
            .and_then(|d| d.save_to_bytes().ok())
            .map(|b| crate::pdf_layers::list_pdf_layers(&b))
            .unwrap_or_default();
        let prev_scroll = self.left_layers_cache.as_ref().map(|c| c.scroll).unwrap_or(0);
        self.left_layers_cache = Some(LeftLayersPanelState {
            scroll: prev_scroll.min(layers.len().saturating_sub(1)),
            layers,
        });
    }

    fn toggle_left_sidebar_layer(&mut self, idx: usize) {
        let (obj_id, layer_name, new_visible) = {
            let Some(ref st) = self.left_layers_cache else {
                return;
            };
            let Some(layer) = st.layers.get(idx) else {
                return;
            };
            (layer.obj_id, layer.name.clone(), !layer.visible)
        };
        self.push_undo_snapshot();
        let res = self
            .doc
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("No open PDF"))
            .and_then(|d| Ok(d.save_to_bytes()?))
            .and_then(|bytes| crate::pdf_layers::set_pdf_layer_visibility_bytes(&bytes, obj_id, new_visible))
            .and_then(|updated| self.engine.load_pdf_from_bytes_safe(updated));
        match res {
            Ok(new_doc) => {
                self.doc = Some(new_doc);
                self.history.has_unsaved_edits = true;
                self.invalidate_page_caches();
                self.grid.thumbnail_cache.clear();
                if let Some(ref mut st) = self.left_layers_cache {
                    if let Some(l) = st.layers.get_mut(idx) {
                        l.visible = new_visible;
                    }
                }
                self.status_notice = Some(format!(
                    "Layer '{}' {}",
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

    fn set_all_left_sidebar_layers(&mut self, visible: bool) {
        if self.left_layers_cache.as_ref().map(|c| c.layers.is_empty()).unwrap_or(true) {
            return;
        }
        self.push_undo_snapshot();
        let res = self
            .doc
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("No open PDF"))
            .and_then(|d| Ok(d.save_to_bytes()?))
            .and_then(|bytes| crate::pdf_layers::set_all_pdf_layers_visibility_bytes(&bytes, visible))
            .and_then(|updated| self.engine.load_pdf_from_bytes_safe(updated));
        match res {
            Ok(new_doc) => {
                self.doc = Some(new_doc);
                self.history.has_unsaved_edits = true;
                self.invalidate_page_caches();
                self.grid.thumbnail_cache.clear();
                if let Some(ref mut st) = self.left_layers_cache {
                    for l in &mut st.layers {
                        l.visible = visible;
                    }
                }
                self.status_notice = Some(format!(
                    "All PDF layers {}",
                    if visible { "SHOWN" } else { "HIDDEN" }
                ));
            }
            Err(e) => {
                let _ = self.history.undo_stack.pop_back();
                self.status_notice = Some(format!("Update layers failed: {e}"));
            }
        }
        self.update_title_bar();
        self.request_redraw();
    }

    fn draw_left_layers_sidebar(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        content_bot: u32,
        panel_x: i32,
        panel_w: u32,
        top_bars_h: u32,
        sf: f64,
    ) {
        let theme = self.ui_theme();
        let s = sf as f32;
        let top_y = top_bars_h as i32;
        let total_h = content_bot.saturating_sub(top_bars_h);
        let hdr_h = (32.0 * s).round() as u32;
        let act_h = (28.0 * s).round() as u32;
        let row_h = (30.0 * s).round() as u32;
        let pad = (10.0 * s).round() as i32;
        let btn_sz = (10.2 * s).clamp(8.5, 14.5);

        fill_rect_clipped(buffer, buf_w, content_bot, panel_x, top_y, panel_w, total_h, theme.sidebar_bg);
        fill_rect_clipped(buffer, buf_w, content_bot, panel_x + panel_w as i32 - 1, top_y, 1, total_h, theme.divider);
        draw_panel_header(
            buffer,
            buf_w,
            content_bot,
            panel_x,
            top_y,
            panel_w,
            hdr_h,
            "Layers (OCG)",
            None,
            self.hovered_widget == Some(UiHit::LeftSidebar(LeftSidebarHit::ClosePanel)),
            theme,
            sf,
        );

        let act_y = top_y + hdr_h as i32;
        fill_rect_clipped(buffer, buf_w, content_bot, panel_x, act_y + act_h as i32 - 1, panel_w.saturating_sub(1), 1, theme.divider);
        let gap = (4.0 * s).round() as i32;
        let bw = (panel_w.saturating_sub((pad * 2 + gap * 2) as u32) / 3).max(40);
        let bh = act_h.saturating_sub(8).max(18);
        let by = act_y + ((act_h.saturating_sub(bh)) / 2) as i32;
        for (i, (hit, lbl)) in [
            (LeftSidebarHit::LayerShowAll, "Show All"),
            (LeftSidebarHit::LayerHideAll, "Hide All"),
            (LeftSidebarHit::LayerRefresh, "Refresh"),
        ]
        .iter()
        .enumerate()
        {
            let bx = panel_x + pad + (i as i32) * (bw as i32 + gap);
            let hov = self.hovered_widget == Some(UiHit::LeftSidebar(*hit));
            fill_rounded_rect(buffer, buf_w, content_bot, bx, by, bw, bh, 4.0, if hov { theme.hover_bg } else { theme.surface_elevated });
            stroke_rounded_rect(buffer, buf_w, content_bot, bx, by, bw, bh, 4.0, theme.border_subtle);
            let tw = measure_text(lbl, btn_sz, false);
            draw_text_vcenter(buffer, buf_w, content_bot, bx + ((bw as f32 - tw) * 0.5).round() as i32, by, bh, bx + bw as i32, lbl, btn_sz, theme.text_primary, false);
        }

        let list_top = act_y + act_h as i32;
        let empty = self.left_layers_cache.as_ref().map(|c| c.layers.is_empty()).unwrap_or(true);
        if empty {
            let msg = if self.doc.is_none() {
                "Open a PDF to inspect layers."
            } else {
                "No Optional Content Groups found."
            };
            let t_sz = (11.0 * s).clamp(9.5, 15.0);
            let clipped = truncate_ellipsis(msg, (panel_w.saturating_sub(24)) as f32, t_sz, false);
            draw_text(buffer, buf_w, content_bot, panel_x + pad, list_top + (16.0 * s).round() as i32, &clipped, t_sz, theme.text_muted, false);
            return;
        }
        let st = self.left_layers_cache.as_ref().unwrap();
        let txt_sz = (11.0 * s).clamp(9.5, 15.0);
        let chk_sz = (14.0 * s).round().max(12.0) as u32;
        for (vis_i, (idx, layer)) in st.layers.iter().enumerate().skip(st.scroll).enumerate() {
            let ry = list_top + (vis_i as i32) * row_h as i32;
            if ry + row_h as i32 > content_bot as i32 {
                break;
            }
            let hov = self.hovered_widget == Some(UiHit::LeftSidebar(LeftSidebarHit::LayerToggle(idx)));
            if hov {
                fill_rounded_rect(buffer, buf_w, content_bot, panel_x + 4, ry + 2, panel_w.saturating_sub(9), row_h.saturating_sub(4), 4.0, theme.hover_bg);
            }
            let cx = panel_x + pad;
            let cy = ry + ((row_h.saturating_sub(chk_sz)) / 2) as i32;
            fill_rounded_rect(buffer, buf_w, content_bot, cx, cy, chk_sz, chk_sz, 3.0, if layer.visible { theme.accent } else { theme.input_bg });
            stroke_rounded_rect(buffer, buf_w, content_bot, cx, cy, chk_sz, chk_sz, 3.0, if layer.visible { theme.accent } else { theme.input_border });
            if layer.visible {
                let ic = (10.0 * s).round().max(8.0) as u32;
                draw_icon(buffer, buf_w, content_bot, UiIcon::Check, cx + ((chk_sz.saturating_sub(ic)) / 2) as i32, cy + ((chk_sz.saturating_sub(ic)) / 2) as i32, ic, theme.text_on_accent);
            }
            let tx = cx + chk_sz as i32 + (8.0 * s).round() as i32;
            let max_tx = panel_x + panel_w as i32 - pad;
            let name = truncate_ellipsis(&layer.name, (max_tx - tx).max(20) as f32, txt_sz, layer.visible);
            draw_text_vcenter(buffer, buf_w, content_bot, tx, ry, row_h, max_tx, &name, txt_sz, if layer.visible { theme.text_primary } else { theme.text_muted }, false);
        }
    }

    // -------------------------------------------------------------------------
    // PDF Annotations Sidebar (grouped cards + filter chips + .md summary export)
    // -------------------------------------------------------------------------

    pub(super) fn refresh_left_annots_cache(&mut self) {
        let items = self
            .doc
            .as_ref()
            .map(PdfEngine::list_all_annotations)
            .unwrap_or_default();
        let filter = self.left_annots_cache.as_ref().map(|c| c.filter).unwrap_or_default();
        self.left_annots_cache = Some(LeftAnnotsPanelState {
            items,
            filter,
            scroll: 0,
        });
    }

    pub(super) fn export_annotations_summary_dialog(&mut self) {
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let title = self
            .file_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Document.pdf");
        let md = PdfEngine::export_annotations_markdown(doc, title);
        let default_name = format!(
            "{}_annotations.md",
            self.file_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("document")
        );
        if let Some(out_path) = rfd::FileDialog::new()
            .set_file_name(&default_name)
            .add_filter("Markdown", &["md"])
            .save_file()
        {
            match PdfEngine::write_atomic(&out_path, md.as_bytes()) {
                Ok(()) => {
                    self.status_notice = Some(format!(
                        "Exported Annotations Summary to '{}'",
                        out_path.display()
                    ));
                }
                Err(e) => {
                    self.status_notice = Some(format!("Export summary error: {e}"));
                }
            }
        }
    }

    fn draw_left_annots_sidebar(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        content_bot: u32,
        panel_x: i32,
        panel_w: u32,
        top_bars_h: u32,
        sf: f64,
    ) {
        let theme = self.ui_theme();
        let s = sf as f32;
        let top_y = top_bars_h as i32;
        let total_h = content_bot.saturating_sub(top_bars_h);
        let hdr_h = (32.0 * s).round() as u32;
        let chip_h = (28.0 * s).round() as u32;
        let foot_h = (34.0 * s).round() as u32;
        let card_h = (44.0 * s).round() as u32;
        let pad = (10.0 * s).round() as i32;

        let total_count = self.left_annots_cache.as_ref().map(|c| c.items.len()).unwrap_or(0);
        let hdr_title = format!("Annotations ({total_count})");

        fill_rect_clipped(buffer, buf_w, content_bot, panel_x, top_y, panel_w, total_h, theme.sidebar_bg);
        fill_rect_clipped(buffer, buf_w, content_bot, panel_x + panel_w as i32 - 1, top_y, 1, total_h, theme.divider);
        draw_panel_header(
            buffer,
            buf_w,
            content_bot,
            panel_x,
            top_y,
            panel_w,
            hdr_h,
            &hdr_title,
            Some("↻"),
            self.hovered_widget == Some(UiHit::LeftSidebar(LeftSidebarHit::ClosePanel)),
            theme,
            sf,
        );

        let cur_filter = self.left_annots_cache.as_ref().map(|c| c.filter).unwrap_or_default();
        let chip_y = top_y + hdr_h as i32;
        fill_rect_clipped(buffer, buf_w, content_bot, panel_x, chip_y + chip_h as i32 - 1, panel_w.saturating_sub(1), 1, theme.divider);
        let gap = (4.0 * s).round() as i32;
        let cw = (panel_w.saturating_sub((pad * 2 + gap * 3) as u32) / 4).max(32);
        let ch = chip_h.saturating_sub(8).max(18);
        let cy = chip_y + ((chip_h.saturating_sub(ch)) / 2) as i32;
        let c_sz = (10.0 * s).clamp(8.5, 14.0);
        for (i, &chip) in AnnotFilterChip::ALL.iter().enumerate() {
            let cx = panel_x + pad + (i as i32) * (cw as i32 + gap);
            let act = cur_filter == chip;
            let hov = self.hovered_widget == Some(UiHit::LeftSidebar(LeftSidebarHit::AnnotFilter(chip)));
            fill_rounded_rect(buffer, buf_w, content_bot, cx, cy, cw, ch, 4.0, if act { theme.accent_soft_bg } else if hov { theme.hover_bg } else { theme.surface_elevated });
            stroke_rounded_rect(buffer, buf_w, content_bot, cx, cy, cw, ch, 4.0, if act { theme.accent } else { theme.border_subtle });
            let tw = measure_text(chip.label(), c_sz, act);
            draw_text_vcenter(buffer, buf_w, content_bot, cx + ((cw as f32 - tw) * 0.5).round() as i32, cy, ch, cx + cw as i32, chip.label(), c_sz, if act { theme.accent_soft_fg } else { theme.text_secondary }, act);
        }

        let list_top = chip_y + chip_h as i32;
        let list_bot = content_bot.saturating_sub(foot_h) as i32;
        let filtered: Vec<&DocumentAnnotationSummaryItem> = self
            .left_annots_cache
            .as_ref()
            .map(|c| c.items.iter().filter(|it| c.filter.matches(&it.label)).collect())
            .unwrap_or_default();
        let scroll = self.left_annots_cache.as_ref().map(|c| c.scroll).unwrap_or(0);

        if filtered.is_empty() {
            let t_sz = (10.8 * s).clamp(9.0, 15.0);
            let msg = if self.doc.is_none() {
                "Open a PDF to view annotations."
            } else {
                "No matching annotations."
            };
            let clipped = truncate_ellipsis(msg, (panel_w.saturating_sub(24)) as f32, t_sz, false);
            draw_text(buffer, buf_w, content_bot, panel_x + pad, list_top + (16.0 * s).round() as i32, &clipped, t_sz, theme.text_muted, false);
        } else {
            let t_sz = (10.8 * s).clamp(9.0, 14.5);
            let sub_sz = (9.8 * s).clamp(8.5, 13.5);
            for (vis_i, item) in filtered.iter().skip(scroll).enumerate() {
                let ry = list_top + (4.0 * s).round() as i32 + (vis_i as i32) * (card_h as i32 + 3);
                if ry + card_h as i32 > list_bot {
                    break;
                }
                let rx = panel_x + pad - 2;
                let rw = panel_w.saturating_sub((pad * 2 - 4) as u32);
                let hov = self.hovered_widget == Some(UiHit::LeftSidebar(LeftSidebarHit::AnnotJump(item.page_idx)));
                fill_rounded_rect(buffer, buf_w, content_bot, rx, ry, rw, card_h, 5.0, if hov { theme.hover_bg } else { theme.surface_elevated });
                stroke_rounded_rect(buffer, buf_w, content_bot, rx, ry, rw, card_h, 5.0, theme.border_subtle);
                let pg_txt = format!("P.{}", item.page_idx + 1);
                let pg_w = measure_text(&pg_txt, sub_sz, true).ceil() as i32 + 8;
                let px_b = rx + rw as i32 - pg_w - 6;
                fill_rounded_rect(buffer, buf_w, content_bot, px_b, ry + 5, pg_w as u32, (16.0 * s).round() as u32, 3.0, theme.accent_soft_bg);
                draw_text_vcenter(buffer, buf_w, content_bot, px_b + 4, ry + 5, (16.0 * s).round() as u32, px_b + pg_w, &pg_txt, sub_sz, theme.accent_soft_fg, true);
                let title = truncate_ellipsis(&item.label, (px_b - rx - 12).max(20) as f32, t_sz, true);
                draw_text(buffer, buf_w, content_bot, rx + 8, ry + 6, &title, t_sz, theme.text_primary, true);
                let body = if item.contents.is_empty() { "(No comment text)" } else { item.contents.as_str() };
                let body_s = truncate_ellipsis(body, (rw.saturating_sub(16)) as f32, sub_sz, false);
                draw_text(buffer, buf_w, content_bot, rx + 8, ry + (23.0 * s).round() as i32, &body_s, sub_sz, theme.text_muted, false);
            }
        }

        // Pinned footer: Export Summary (.md)
        fill_rect_clipped(buffer, buf_w, content_bot, panel_x, list_bot, panel_w.saturating_sub(1), foot_h, theme.sidebar_header_bg);
        fill_rect_clipped(buffer, buf_w, content_bot, panel_x, list_bot, panel_w.saturating_sub(1), 1, theme.divider);
        let fb_h = foot_h.saturating_sub(10).max(20);
        let fb_r = (panel_x + pad, list_bot + ((foot_h.saturating_sub(fb_h)) / 2) as i32, panel_w.saturating_sub((pad * 2) as u32), fb_h);
        let exp_hov = self.hovered_widget == Some(UiHit::LeftSidebar(LeftSidebarHit::AnnotExportMd));
        fill_rounded_rect(buffer, buf_w, content_bot, fb_r.0, fb_r.1, fb_r.2, fb_r.3, 5.0, if exp_hov { theme.accent } else { theme.surface_elevated });
        stroke_rounded_rect(buffer, buf_w, content_bot, fb_r.0, fb_r.1, fb_r.2, fb_r.3, 5.0, if exp_hov { theme.accent } else { theme.border_subtle });
        let f_lbl = "Export Summary (.md)";
        let f_sz = (10.5 * s).clamp(9.0, 14.5);
        let tw = measure_text(f_lbl, f_sz, true);
        draw_text_vcenter(buffer, buf_w, content_bot, fb_r.0 + ((fb_r.2 as f32 - tw) * 0.5).round() as i32, fb_r.1, fb_r.3, fb_r.0 + fb_r.2 as i32, f_lbl, f_sz, if exp_hov { theme.text_on_accent } else { theme.text_primary }, true);
    }

    // -------------------------------------------------------------------------
    // Document Search Sidebar (`Ctrl+F` in Docubench)
    // -------------------------------------------------------------------------

    fn jump_to_pdf_search_match_index(&mut self, idx: usize) {
        if let Some(m) = self.search.matches.get(idx) {
            self.search.current_match = idx;
            let target_page = m.page_index;
            if target_page != self.view.current_page_index {
                self.view.current_page_index = target_page;
                self.view.scroll_y = 0.0;
                self.invalidate_page_caches();
            }
            self.status_notice = Some(format!(
                "Match {}/{} for '{}' on Page {}",
                idx + 1,
                self.search.matches.len(),
                self.search.query,
                target_page + 1
            ));
            self.update_title_bar();
            self.request_redraw();
        }
    }

    fn draw_left_search_sidebar(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        content_bot: u32,
        panel_x: i32,
        panel_w: u32,
        top_bars_h: u32,
        sf: f64,
    ) {
        let theme = self.ui_theme();
        let s = sf as f32;
        let top_y = top_bars_h as i32;
        let total_h = content_bot.saturating_sub(top_bars_h);
        let hdr_h = (32.0 * s).round() as u32;
        let inp_h = (30.0 * s).round() as u32;
        let ctl_h = (28.0 * s).round() as u32;
        let card_h = (44.0 * s).round() as u32;
        let pad = (10.0 * s).round() as i32;

        fill_rect_clipped(buffer, buf_w, content_bot, panel_x, top_y, panel_w, total_h, theme.sidebar_bg);
        fill_rect_clipped(buffer, buf_w, content_bot, panel_x + panel_w as i32 - 1, top_y, 1, total_h, theme.divider);
        draw_panel_header(
            buffer,
            buf_w,
            content_bot,
            panel_x,
            top_y,
            panel_w,
            hdr_h,
            "Search",
            None,
            self.hovered_widget == Some(UiHit::LeftSidebar(LeftSidebarHit::ClosePanel)),
            theme,
            sf,
        );

        let inp_y = top_y + hdr_h as i32 + (6.0 * s).round() as i32;
        let inp_r = (panel_x + pad, inp_y, panel_w.saturating_sub((pad * 2) as u32), inp_h);
        let query_text = match &self.input_mode {
            InputMode::SearchText { query_input } => query_input.as_str(),
            _ => self.search.query.as_str(),
        };
        let focused = matches!(self.input_mode, InputMode::SearchText { .. }) && self.search.bar_focused;
        fill_rounded_rect(buffer, buf_w, content_bot, inp_r.0, inp_r.1, inp_r.2, inp_r.3, 5.0, theme.input_bg);
        stroke_rounded_rect(buffer, buf_w, content_bot, inp_r.0, inp_r.1, inp_r.2, inp_r.3, 5.0, if focused { theme.accent } else { theme.input_border });

        let q_sz = (11.0 * s).clamp(9.5, 15.0);
        let clr_sz = (16.0 * s).round() as i32;
        let text_max = inp_r.0 + inp_r.2 as i32 - if query_text.is_empty() { 8 } else { clr_sz + 8 };
        let disp = if query_text.is_empty() {
            if focused { "Type to search... |" } else { "Type to search..." }.to_string()
        } else if focused {
            format!("{query_text}|")
        } else {
            query_text.to_string()
        };
        let clipped_q = truncate_ellipsis(&disp, (text_max - (inp_r.0 + 8)).max(20) as f32, q_sz, false);
        draw_text_vcenter(buffer, buf_w, content_bot, inp_r.0 + 8, inp_r.1, inp_r.3, text_max, &clipped_q, q_sz, if query_text.is_empty() { theme.text_muted } else { theme.text_primary }, false);
        if !query_text.is_empty() {
            let ic = (10.0 * s).round().max(8.0) as u32;
            draw_icon(buffer, buf_w, content_bot, UiIcon::Close, inp_r.0 + inp_r.2 as i32 - ic as i32 - 6, inp_r.1 + ((inp_r.3.saturating_sub(ic)) / 2) as i32, ic, theme.text_muted);
        }

        // Control row: Aa | W | match count | < | >
        let ctl_y = inp_y + inp_h as i32 + (4.0 * s).round() as i32;
        let bh = ctl_h.saturating_sub(6).max(20);
        let by = ctl_y + ((ctl_h.saturating_sub(bh)) / 2) as i32;
        let small_sz = (10.2 * s).clamp(8.5, 14.0);
        let mut bx = panel_x + pad;
        for (hit, lbl, active, w_mul) in [
            (LeftSidebarHit::SearchCaseToggle, "Aa", self.search.case_sensitive, 28.0),
            (LeftSidebarHit::SearchWholeWordToggle, "W", self.search.whole_word, 24.0),
        ] {
            let bw = (w_mul * s).round() as u32;
            let hov = self.hovered_widget == Some(UiHit::LeftSidebar(hit));
            fill_rounded_rect(buffer, buf_w, content_bot, bx, by, bw, bh, 4.0, if active { theme.accent } else if hov { theme.hover_bg } else { theme.surface_elevated });
            if !active {
                stroke_rounded_rect(buffer, buf_w, content_bot, bx, by, bw, bh, 4.0, theme.border_subtle);
            }
            let tw = measure_text(lbl, small_sz, true);
            draw_text_vcenter(buffer, buf_w, content_bot, bx + ((bw as f32 - tw) * 0.5).round() as i32, by, bh, bx + bw as i32, lbl, small_sz, if active { theme.text_on_accent } else { theme.text_secondary }, true);
            bx += bw as i32 + 4;
        }
        let nav_w = (22.0 * s).round() as u32;
        let next_x = panel_x + panel_w as i32 - pad - nav_w as i32;
        let prev_x = next_x - nav_w as i32 - 3;
        for (nx, hit, ic) in [
            (prev_x, LeftSidebarHit::SearchPrev, UiIcon::ChevronLeft),
            (next_x, LeftSidebarHit::SearchNext, UiIcon::ChevronRight),
        ] {
            let hov = self.hovered_widget == Some(UiHit::LeftSidebar(hit));
            fill_rounded_rect(buffer, buf_w, content_bot, nx, by, nav_w, bh, 4.0, if hov { theme.hover_bg } else { theme.surface_elevated });
            stroke_rounded_rect(buffer, buf_w, content_bot, nx, by, nav_w, bh, 4.0, theme.border_subtle);
            let ic_s = (11.0 * s).round().max(9.0) as u32;
            draw_icon(buffer, buf_w, content_bot, ic, nx + ((nav_w.saturating_sub(ic_s)) / 2) as i32, by + ((bh.saturating_sub(ic_s)) / 2) as i32, ic_s, theme.text_secondary);
        }

        let total_matches = if self.is_markdown_tab() {
            self.md_search_matches.len()
        } else {
            self.search.matches.len()
        };
        let count_txt = if self.search.incremental.is_some() {
            format!("{total_matches}…")
        } else if total_matches > 0 {
            format!("{} / {}", self.search.current_match + 1, total_matches)
        } else if !self.search.query.is_empty() {
            "0".to_string()
        } else {
            String::new()
        };
        if !count_txt.is_empty() {
            let cw = measure_text(&count_txt, small_sz, false).ceil() as i32;
            draw_text_vcenter(buffer, buf_w, content_bot, (prev_x - cw - 6).max(bx + 2), by, bh, prev_x - 4, &count_txt, small_sz, theme.text_muted, false);
        }

        let list_top = ctl_y + ctl_h as i32 + 4;
        fill_rect_clipped(buffer, buf_w, content_bot, panel_x, list_top - 1, panel_w.saturating_sub(1), 1, theme.divider);

        if total_matches == 0 {
            let hint = if self.search.query.is_empty() {
                "Type query & press Enter."
            } else {
                "No matches found."
            };
            let t_sz = (10.5 * s).clamp(9.0, 14.5);
            draw_text(buffer, buf_w, content_bot, panel_x + pad, list_top + (14.0 * s).round() as i32, hint, t_sz, theme.text_muted, false);
            return;
        }

        let t_sz = (10.5 * s).clamp(9.0, 14.5);
        let sub_sz = (9.8 * s).clamp(8.5, 13.5);
        for (vis_i, idx) in (self.left_search_scroll..total_matches).enumerate() {
            let ry = list_top + (5.0 * s).round() as i32 + (vis_i as i32) * (card_h as i32 + 3);
            if ry + card_h as i32 > content_bot as i32 {
                break;
            }
            let rx = panel_x + pad - 2;
            let rw = panel_w.saturating_sub((pad * 2 - 4) as u32);
            let act = idx == self.search.current_match;
            let hov = self.hovered_widget == Some(UiHit::LeftSidebar(LeftSidebarHit::SearchMatchRow(idx)));
            fill_rounded_rect(buffer, buf_w, content_bot, rx, ry, rw, card_h, 5.0, if act { theme.accent_soft_bg } else if hov { theme.hover_bg } else { theme.surface_elevated });
            stroke_rounded_rect(buffer, buf_w, content_bot, rx, ry, rw, card_h, 5.0, if act { theme.accent } else { theme.border_subtle });

            let (hdr, snip) = if self.is_markdown_tab() {
                let m = &self.md_search_matches[idx];
                (format!("Match #{}", idx + 1), m.snippet.as_str())
            } else {
                let m = &self.search.matches[idx];
                (format!("Page {}", m.page_index + 1), m.snippet.as_str())
            };
            draw_text(buffer, buf_w, content_bot, rx + 8, ry + 6, &hdr, t_sz, if act { theme.accent_soft_fg } else { theme.text_primary }, true);
            let clipped_s = truncate_ellipsis(snip, (rw.saturating_sub(16)) as f32, sub_sz, false);
            draw_text(buffer, buf_w, content_bot, rx + 8, ry + (23.0 * s).round() as i32, &clipped_s, sub_sz, theme.text_muted, false);
        }
    }

    // -------------------------------------------------------------------------
    // Unified Docubench Left Sidebar Dispatcher (Draw, Hit Test, Action, Wheel)
    // -------------------------------------------------------------------------

    #[inline(never)]
    pub(super) fn draw_docubench_left_sidebar(
        &mut self,
        buffer: &mut [u32],
        buf_w: u32,
        content_bot: u32,
        sidebar_w: u32,
        top_bars_h: u32,
        sf: f64,
    ) {
        let rail_w = self.left_rail_width_px(sf);
        let panel_w = sidebar_w.saturating_sub(rail_w);
        if panel_w < 48 || content_bot <= top_bars_h {
            return;
        }
        let panel_x = rail_w as i32;
        match self.effective_left_panel() {
            LeftSidebarPanel::Thumbnails if self.active_doc_kind() == DocKind::Pdf => {
                self.draw_left_thumbs_sidebar(buffer, buf_w, content_bot, panel_x, panel_w, top_bars_h, sf);
            }
            LeftSidebarPanel::Layers => {
                if self.left_layers_cache.is_none() {
                    self.refresh_left_layers_cache();
                }
                self.draw_left_layers_sidebar(buffer, buf_w, content_bot, panel_x, panel_w, top_bars_h, sf);
            }
            LeftSidebarPanel::Annotations => {
                if self.left_annots_cache.is_none() {
                    self.refresh_left_annots_cache();
                }
                self.draw_left_annots_sidebar(buffer, buf_w, content_bot, panel_x, panel_w, top_bars_h, sf);
            }
            LeftSidebarPanel::Search => {
                self.draw_left_search_sidebar(buffer, buf_w, content_bot, panel_x, panel_w, top_bars_h, sf);
            }
            LeftSidebarPanel::EpubContents
            | LeftSidebarPanel::EpubAnnotations
            | LeftSidebarPanel::EpubBookmarks => {
                self.draw_distinct_epub_sidebar(buffer, buf_w, content_bot, sidebar_w, top_bars_h, sf);
            }
            LeftSidebarPanel::Thumbnails => {
                self.draw_distinct_comic_sidebar(buffer, buf_w, content_bot, sidebar_w, top_bars_h, sf);
            }
            LeftSidebarPanel::Outline => {
                if self.is_distinct_word_mode() {
                    self.draw_distinct_word_sidebar(buffer, buf_w, content_bot, sidebar_w, top_bars_h, sf);
                } else {
                    self.draw_distinct_outline_sidebar(buffer, buf_w, content_bot, sidebar_w, top_bars_h, sf);
                }
            }
            LeftSidebarPanel::Bookmarks => {
                self.draw_bookmark_sidebar(buffer, buf_w, content_bot, sidebar_w, top_bars_h, sf);
            }
        }
    }

    pub(super) fn hit_test_docubench_left_sidebar(
        &self,
        mx: f64,
        my: f64,
        sidebar_w: u32,
        content_bot: u32,
        top_bars_h: u32,
        sf: f64,
    ) -> Option<LeftSidebarHit> {
        if !self.uses_custom_left_sidebar_panel() {
            return None;
        }
        let rail_w = self.left_rail_width_px(sf);
        let panel_w = sidebar_w.saturating_sub(rail_w);
        let panel_x = rail_w as i32;
        let ix = mx.round() as i32;
        let iy = my.round() as i32;
        if ix < panel_x || ix >= sidebar_w as i32 || iy < top_bars_h as i32 || iy >= content_bot as i32 {
            return None;
        }
        let s = sf as f32;
        let top_y = top_bars_h as i32;
        let hdr_h = (32.0 * s).round() as u32;
        let pad = (10.0 * s).round() as i32;
        let btn_sz = (20.0 * s).round().max(18.0) as u32;
        let close_r = (
            panel_x + panel_w as i32 - pad - btn_sz as i32,
            top_y + ((hdr_h.saturating_sub(btn_sz)) / 2) as i32,
            btn_sz,
            btn_sz,
        );
        if pt_in(ix, iy, close_r) {
            return Some(LeftSidebarHit::ClosePanel);
        }

        match self.effective_left_panel() {
            LeftSidebarPanel::Thumbnails if self.active_doc_kind() == DocKind::Pdf => {
                let list_top = top_y + hdr_h as i32;
                if iy >= list_top {
                    let row_h = (212.0 * s).round().max(120.0);
                    let rel = (iy - list_top - (10.0 * s).round() as i32) as f32 + self.left_thumbs_scroll;
                    if rel >= 0.0 {
                        let idx = (rel / row_h) as u16;
                        if idx < self.total_pages() {
                            return Some(LeftSidebarHit::ThumbPage(idx));
                        }
                    }
                }
            }
            LeftSidebarPanel::Layers => {
                let act_h = (28.0 * s).round() as u32;
                let act_y = top_y + hdr_h as i32;
                if iy >= act_y && iy < act_y + act_h as i32 {
                    let gap = (4.0 * s).round() as i32;
                    let bw = (panel_w.saturating_sub((pad * 2 + gap * 2) as u32) / 3).max(40);
                    for (i, hit) in [
                        LeftSidebarHit::LayerShowAll,
                        LeftSidebarHit::LayerHideAll,
                        LeftSidebarHit::LayerRefresh,
                    ]
                    .iter()
                    .enumerate()
                    {
                        let bx = panel_x + pad + (i as i32) * (bw as i32 + gap);
                        if ix >= bx && ix < bx + bw as i32 {
                            return Some(*hit);
                        }
                    }
                    return None;
                }
                let list_top = act_y + act_h as i32;
                if iy >= list_top {
                    if let Some(ref st) = self.left_layers_cache {
                        let row_h = (30.0 * s).round() as u32;
                        let vis_i = ((iy - list_top) / row_h as i32) as usize;
                        let idx = st.scroll + vis_i;
                        if idx < st.layers.len() {
                            return Some(LeftSidebarHit::LayerToggle(idx));
                        }
                    }
                }
            }
            LeftSidebarPanel::Annotations => {
                if iy < top_y + hdr_h as i32 && ix >= close_r.0 - (24.0 * s).round() as i32 {
                    return Some(LeftSidebarHit::AnnotRefresh);
                }
                let chip_h = (28.0 * s).round() as u32;
                let foot_h = (34.0 * s).round() as u32;
                let chip_y = top_y + hdr_h as i32;
                if iy >= chip_y && iy < chip_y + chip_h as i32 {
                    let gap = (4.0 * s).round() as i32;
                    let cw = (panel_w.saturating_sub((pad * 2 + gap * 3) as u32) / 4).max(32);
                    for (i, &chip) in AnnotFilterChip::ALL.iter().enumerate() {
                        let cx = panel_x + pad + (i as i32) * (cw as i32 + gap);
                        if ix >= cx && ix < cx + cw as i32 {
                            return Some(LeftSidebarHit::AnnotFilter(chip));
                        }
                    }
                    return None;
                }
                let list_bot = content_bot.saturating_sub(foot_h) as i32;
                if iy >= list_bot {
                    return Some(LeftSidebarHit::AnnotExportMd);
                }
                let list_top = chip_y + chip_h as i32 + (4.0 * s).round() as i32;
                if iy >= list_top {
                    if let Some(ref st) = self.left_annots_cache {
                        let card_h = (44.0 * s).round() as i32 + 3;
                        let vis_i = ((iy - list_top) / card_h) as usize;
                        let item = st
                            .items
                            .iter()
                            .filter(|it| st.filter.matches(&it.label))
                            .nth(st.scroll + vis_i);
                        if let Some(it) = item {
                            return Some(LeftSidebarHit::AnnotJump(it.page_idx));
                        }
                    }
                }
            }
            LeftSidebarPanel::Search => {
                let inp_h = (30.0 * s).round() as u32;
                let ctl_h = (28.0 * s).round() as u32;
                let inp_y = top_y + hdr_h as i32 + (6.0 * s).round() as i32;
                let inp_r = (panel_x + pad, inp_y, panel_w.saturating_sub((pad * 2) as u32), inp_h);
                if pt_in(ix, iy, inp_r) {
                    let has_q = match &self.input_mode {
                        InputMode::SearchText { query_input } => !query_input.is_empty(),
                        _ => !self.search.query.is_empty(),
                    };
                    if has_q && ix >= inp_r.0 + inp_r.2 as i32 - (22.0 * s).round() as i32 {
                        return Some(LeftSidebarHit::SearchClear);
                    }
                    return Some(LeftSidebarHit::SearchInput);
                }
                let ctl_y = inp_y + inp_h as i32 + (4.0 * s).round() as i32;
                if iy >= ctl_y && iy < ctl_y + ctl_h as i32 {
                    let x0 = panel_x + pad;
                    let w_aa = (28.0 * s).round() as i32;
                    let w_w = (24.0 * s).round() as i32;
                    if ix >= x0 && ix < x0 + w_aa {
                        return Some(LeftSidebarHit::SearchCaseToggle);
                    }
                    if ix >= x0 + w_aa + 4 && ix < x0 + w_aa + 4 + w_w {
                        return Some(LeftSidebarHit::SearchWholeWordToggle);
                    }
                    let nav_w = (22.0 * s).round() as i32;
                    let next_x = panel_x + panel_w as i32 - pad - nav_w;
                    let prev_x = next_x - nav_w - 3;
                    if ix >= prev_x && ix < prev_x + nav_w {
                        return Some(LeftSidebarHit::SearchPrev);
                    }
                    if ix >= next_x && ix < next_x + nav_w {
                        return Some(LeftSidebarHit::SearchNext);
                    }
                    return None;
                }
                let list_top = ctl_y + ctl_h as i32 + 4 + (5.0 * s).round() as i32;
                if iy >= list_top {
                    let card_h = (44.0 * s).round() as i32 + 3;
                    let idx = self.left_search_scroll + ((iy - list_top) / card_h) as usize;
                    let total = if self.is_markdown_tab() {
                        self.md_search_matches.len()
                    } else {
                        self.search.matches.len()
                    };
                    if idx < total {
                        return Some(LeftSidebarHit::SearchMatchRow(idx));
                    }
                }
            }
            _ => {}
        }
        None
    }

    pub(super) fn execute_left_sidebar_hit(&mut self, hit: LeftSidebarHit) {
        match hit {
            LeftSidebarHit::ClosePanel => {
                let was_search = self.effective_left_panel() == LeftSidebarPanel::Search;
                self.show_bookmarks = false;
                if was_search {
                    self.close_docubench_search_session();
                }
                self.release_left_sidebar_panel_caches();
                self.invalidate_page_caches();
                self.request_redraw();
            }
            LeftSidebarHit::ThumbPage(idx) => {
                if idx < self.total_pages() && idx != self.view.current_page_index {
                    self.push_nav_history();
                    self.view.current_page_index = idx;
                    self.view.scroll_y = 0.0;
                    self.invalidate_page_caches();
                    self.update_title_bar();
                    self.request_redraw();
                }
            }
            LeftSidebarHit::LayerShowAll => self.set_all_left_sidebar_layers(true),
            LeftSidebarHit::LayerHideAll => self.set_all_left_sidebar_layers(false),
            LeftSidebarHit::LayerRefresh => {
                self.refresh_left_layers_cache();
                self.request_redraw();
            }
            LeftSidebarHit::LayerToggle(idx) => self.toggle_left_sidebar_layer(idx),
            LeftSidebarHit::AnnotFilter(f) => {
                if let Some(ref mut st) = self.left_annots_cache {
                    st.filter = f;
                    st.scroll = 0;
                }
                self.request_redraw();
            }
            LeftSidebarHit::AnnotRefresh => {
                self.refresh_left_annots_cache();
                self.request_redraw();
            }
            LeftSidebarHit::AnnotJump(page_idx) => {
                if page_idx < self.total_pages() {
                    self.push_nav_history();
                    self.view.current_page_index = page_idx;
                    self.view.scroll_y = 0.0;
                    self.invalidate_page_caches();
                    self.update_title_bar();
                    self.request_redraw();
                }
            }
            LeftSidebarHit::AnnotExportMd => self.export_annotations_summary_dialog(),
            LeftSidebarHit::SearchInput => {
                if self.doc.is_some() || self.is_markdown_tab() {
                    if !matches!(self.input_mode, InputMode::SearchText { .. }) {
                        self.input_mode = InputMode::SearchText {
                            query_input: self.search.query.clone(),
                        };
                    }
                    self.search.bar_focused = true;
                    self.request_redraw();
                }
            }
            LeftSidebarHit::SearchClear => {
                self.search.query.clear();
                self.search.matches.clear();
                self.md_search_matches.clear();
                self.search.current_match = 0;
                self.search.incremental = None;
                self.left_search_scroll = 0;
                self.input_mode = InputMode::SearchText {
                    query_input: String::new(),
                };
                self.search.bar_focused = true;
                self.update_title_bar();
                self.request_redraw();
            }
            LeftSidebarHit::SearchCaseToggle => {
                self.search.case_sensitive = !self.search.case_sensitive;
                let q = match &self.input_mode {
                    InputMode::SearchText { query_input } => query_input.clone(),
                    _ => self.search.query.clone(),
                };
                if !q.trim().is_empty() {
                    self.execute_text_search(&q);
                }
                self.request_redraw();
            }
            LeftSidebarHit::SearchWholeWordToggle => {
                self.search.whole_word = !self.search.whole_word;
                let q = match &self.input_mode {
                    InputMode::SearchText { query_input } => query_input.clone(),
                    _ => self.search.query.clone(),
                };
                if !q.trim().is_empty() {
                    self.execute_text_search(&q);
                }
                self.request_redraw();
            }
            LeftSidebarHit::SearchPrev => self.jump_to_prev_search_match(),
            LeftSidebarHit::SearchNext => self.jump_to_next_search_match(),
            LeftSidebarHit::SearchMatchRow(idx) => {
                if self.is_markdown_tab() {
                    if idx < self.md_search_matches.len() {
                        self.search.current_match = idx;
                        self.jump_to_md_search_match(idx);
                        self.request_redraw();
                    }
                } else {
                    self.jump_to_pdf_search_match_index(idx);
                }
            }
        }
    }

    pub(super) fn scroll_docubench_left_sidebar(
        &mut self,
        dy: f64,
        buf_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) -> bool {
        if !self.uses_custom_left_sidebar_panel() {
            return false;
        }
        let s = sf as f32;
        match self.effective_left_panel() {
            LeftSidebarPanel::Thumbnails if self.active_doc_kind() == DocKind::Pdf => {
                let vis_h = buf_h.saturating_sub(top_bars_h + status_bar_h + (32.0 * s).round() as u32) as f32;
                let row_h = (212.0 * s).round().max(120.0);
                let max_s = ((self.total_pages() as f32) * row_h + 12.0 - vis_h).max(0.0);
                self.left_thumbs_scroll = (self.left_thumbs_scroll - dy as f32).clamp(0.0, max_s);
                self.request_redraw();
                true
            }
            LeftSidebarPanel::Layers => {
                if let Some(ref mut st) = self.left_layers_cache {
                    if dy < -4.0 && st.scroll + 1 < st.layers.len() {
                        st.scroll += 1;
                        self.request_redraw();
                    } else if dy > 4.0 && st.scroll > 0 {
                        st.scroll -= 1;
                        self.request_redraw();
                    }
                }
                true
            }
            LeftSidebarPanel::Annotations => {
                if let Some(ref mut st) = self.left_annots_cache {
                    let count = st.items.iter().filter(|it| st.filter.matches(&it.label)).count();
                    if dy < -4.0 && st.scroll + 1 < count {
                        st.scroll += 1;
                        self.request_redraw();
                    } else if dy > 4.0 && st.scroll > 0 {
                        st.scroll -= 1;
                        self.request_redraw();
                    }
                }
                true
            }
            LeftSidebarPanel::Search => {
                let count = if self.is_markdown_tab() {
                    self.md_search_matches.len()
                } else {
                    self.search.matches.len()
                };
                if dy < -4.0 && self.left_search_scroll + 1 < count {
                    self.left_search_scroll += 1;
                    self.request_redraw();
                } else if dy > 4.0 && self.left_search_scroll > 0 {
                    self.left_search_scroll -= 1;
                    self.request_redraw();
                }
                true
            }
            _ => false,
        }
    }
}
