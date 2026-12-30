//! Pointer, wheel, and drag-and-drop window event handlers extracted from `input.rs` (A1-a).

use crate::engine::PdfEngine;
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use winit::dpi::PhysicalPosition;
use winit::event::{ElementState, MouseButton, MouseScrollDelta};
use winit::window::CursorIcon;

use super::input::epub_word_pos_at;
use super::state::*;

#[derive(Copy, Clone, Debug)]
struct MouseInputCtx {
    win_w: u32,
    win_h: u32,
    scale_factor: f64,
    sidebar_w: u32,
    menu_bar_h: u32,
    tab_bar_h: u32,
    top_bars_h: u32,
    status_bar_h: u32,
}

impl<'a> PdfViewerApp<'a> {
    pub(super) fn handle_window_dropped_file(&mut self, dropped_path: PathBuf) {
        let ext = dropped_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("");
        if self.create_pdf_images_modal.is_some() {
            if Self::is_supported_image_path(&dropped_path) {
                self.add_images_to_create_modal(vec![dropped_path]);
            }
            return;
        }
        if self.combine_modal.is_some() {
            if ext.eq_ignore_ascii_case("pdf") {
                self.add_files_to_combine_modal(vec![dropped_path]);
            }
            return;
        }
        if self.has_blocking_modal() {
            return;
        }
        self.close_all_popovers();
        if ext.eq_ignore_ascii_case("txt") {
            self.import_bookmarks_from_path(&dropped_path);
            return;
        }
        if ext.eq_ignore_ascii_case("png")
            || ext.eq_ignore_ascii_case("jpg")
            || ext.eq_ignore_ascii_case("jpeg")
        {
            if let Ok(buf) = PdfEngine::load_stamp_image(&dropped_path) {
                self.pending_stamp_image = Some(buf);
                self.mouse_mode = MouseMode::StampImage;
                self.status_notice = Some(
                    "Loaded dropped image — Click or Drag on page to stamp!".to_string(),
                );
                self.update_title_bar();
                self.request_redraw();
            }
            return;
        }
        if Self::is_doc_reader_path(&dropped_path) || Self::is_comic_path(&dropped_path) {
            let fname = dropped_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("document")
                .to_string();
            let kind_lbl = super::theme::DocKind::from_path(&dropped_path).label();
            match self.open_document_with_outcome(dropped_path, true) {
                Ok(OpenOutcome::Opened) => {
                    self.status_notice = Some(format!("Opened {kind_lbl} '{fname}'"));
                }
                Ok(OpenOutcome::LoadingInBackground) => {
                    self.status_notice = Some(format!("Opening {kind_lbl} '{fname}'..."));
                }
                Err(e) => {
                    self.status_notice = Some(format!("Error opening '{fname}': {e}"));
                }
            }
            self.update_title_bar();
            self.request_redraw();
            return;
        }
        if !ext.eq_ignore_ascii_case("pdf") {
            self.status_notice = Some(format!(
                "Dropped file {:?} is not a .pdf, .docx, .cbz, .epub, .md, .tex, .txt, or .png/.jpg",
                dropped_path
            ));
            self.update_title_bar();
            self.request_redraw();
            return;
        }

        let fname = dropped_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("dropped.pdf")
            .to_string();

        // In Page View (or Text View, or when holding Shift, or when no document is loaded):
        // Open the dropped PDF in a new tab!
        if self.view.view_mode.is_page_view()
            || self.view.view_mode == ViewMode::TextView
            || self.shift_pressed
            || !self.has_any_document()
        {
            match self.open_document_in_new_tab(dropped_path) {
                Ok(()) => {
                    self.status_notice = Some(format!(
                        "Opened '{fname}' in Tab {} ({} pages)",
                        self.active_tab + 1,
                        self.total_pages()
                    ));
                }
                Err(e) => {
                    self.status_notice = Some(format!("ERROR opening '{fname}': {e}"));
                }
            }
            self.update_title_bar();
            self.request_redraw();
            return;
        }

        // In Thumbnail Grid View (`Tab`): insert all pages of the dropped PDF right before target thumbnail
        let (win_w, sidebar_w, top_bars_h) = if let Some(w) = self.window.as_ref() {
            let sz = w.inner_size();
            let sf = self.effective_scale_factor(w.scale_factor());
            (
                sz.width.max(1),
                self.sidebar_width_px(sf).min(sz.width.saturating_sub(64)),
                self.top_bars_height_px(sf).min(sz.height.saturating_sub(32)),
            )
        } else {
            (1024, 0, MENU_BAR_HEIGHT_LOGICAL + TAB_BAR_HEIGHT_LOGICAL)
        };

        let canvas_right = self.canvas_right_px(
            win_w,
            self.window
                .as_ref()
                .map(|w| self.effective_scale_factor(w.scale_factor()))
                .unwrap_or(1.0),
        );
        let target_idx = self.grid_drop_target_index(
            self.cursor_pos.0,
            self.cursor_pos.1,
            canvas_right,
            sidebar_w,
            top_bars_h,
        );

        self.push_undo_snapshot();
        if let Some(doc) = self.doc.as_mut() {
            match self
                .engine
                .insert_external_pdf_at_index(doc, &dropped_path, target_idx)
            {
                Ok(inserted_count) => {
                    PdfEngine::remap_bookmarks_after_insert(
                        &mut self.outline.bookmarks,
                        target_idx as usize,
                        inserted_count as usize,
                        self.outline.skip_pages,
                        self.outline.roman_end,
                    );
                    if !self.outline.bookmarks.is_empty() {
                        self.outline.bookmarks_dirty = true;
                    }
                    let next_bw: HashSet<u16> = self
                        .history
                        .bw_pages
                        .iter()
                        .map(|&p| {
                            if p >= target_idx {
                                p.saturating_add(inserted_count)
                            } else {
                                p
                            }
                        })
                        .collect();
                    self.history.bw_pages = next_bw;
                    self.search.matches.clear();
                    self.search.current_match = 0;
                    self.history.has_unsaved_edits = true;
                    self.view.current_page_index = target_idx;
                    self.invalidate_page_caches();
                    self.grid.thumbnail_cache.clear();
                    self.status_notice = Some(format!(
                        "Inserted {inserted_count} page(s) from '{fname}' before Page {}",
                        target_idx + 1
                    ));
                    self.update_title_bar();
                    self.request_redraw();
                }
                Err(e) => {
                    let _ = self.history.undo_stack.pop_back();
                    self.status_notice = Some(format!("Drop insert failed: {e}"));
                    self.update_title_bar();
                }
            }
        }
    }

    pub(super) fn handle_window_mouse_wheel(&mut self, delta: MouseScrollDelta) {
        let (dx, dy) = match delta {
            MouseScrollDelta::LineDelta(x, y) => ((x as f64) * 36.0, (y as f64) * 36.0),
            MouseScrollDelta::PixelDelta(pos) => (pos.x, pos.y),
        };
        if let Some(ref mut fav_m) = self.favorites_modal {
            fav_m.scroll_y = (fav_m.scroll_y - dy as f32).max(0.0);
            self.request_redraw();
            return;
        }
        if let Some(ref mut st) = self.create_pdf_images_modal {
            if dy.abs() > 0.1 && !st.entries.is_empty() {
                let max_off = st.entries.len().saturating_sub(1);
                if dy < 0.0 {
                    st.scroll_offset = (st.scroll_offset + 1).min(max_off);
                } else {
                    st.scroll_offset = st.scroll_offset.saturating_sub(1);
                }
                self.request_redraw();
            }
            return;
        }
        if self.user_guide_modal.is_some() {
            self.scroll_user_guide((-dy) as f32);
            return;
        }
        if let Some(ref mut m) = self.header_footer_modal {
            if m.font_dropdown.open {
                if dy.abs() > 0.1 {
                    m.font_dropdown.scroll_by(if dy < 0.0 { 2 } else { -2 });
                    self.request_redraw();
                }
                return;
            }
        }
        if let Some(ref mut m) = self.page_number_modal {
            if m.font_dropdown.open {
                if dy.abs() > 0.1 {
                    m.font_dropdown.scroll_by(if dy < 0.0 { 2 } else { -2 });
                    self.request_redraw();
                }
                return;
            }
        }
        if let Some(ref mut m) = self.watermark_modal {
            if m.font_dropdown.open {
                if dy.abs() > 0.1 {
                    m.font_dropdown.scroll_by(if dy < 0.0 { 2 } else { -2 });
                    self.request_redraw();
                }
                return;
            }
        }
        if self.show_aa_popover && self.epub_font_dropdown.open {
            if dy.abs() > 0.1 {
                self.epub_font_dropdown.scroll_by_len(
                    if dy < 0.0 { 2 } else { -2 },
                    super::book_ui::curated_os_book_fonts().len(),
                );
                self.request_redraw();
            }
            return;
        }
        if self.handle_command_palette_wheel(dy as f32) {
            return;
        }
        if self.has_blocking_modal() {
            return;
        }
        if self.dispatch_screen_wheel(dy as f32) {
            return;
        }
        if false
            || self.open_menu.is_some()
            || self.active_row2_popover.is_some()
            || self.tab_context_menu.is_some()
            || self.grid.context_menu.is_some()
            || self.show_reading_mode_popover
            || self.show_scroll_mode_popover
            || self.show_notifications
        {
            return;
        }

        // Scroll inside the `▾` All-Tabs overflow dropdown popover if open and hovered
        if self.show_tab_list_popover {
            if let Some(w) = self.window.as_ref() {
                let sz = w.inner_size();
                let sf = self.effective_scale_factor(w.scale_factor());
                let top_bars_h = self.top_bars_height_px(sf).min(sz.height.saturating_sub(32));
                if self
                    .hit_test_tab_list_popover(
                        self.cursor_pos.0,
                        self.cursor_pos.1,
                        sz.width.max(1),
                        sz.height.max(1),
                        top_bars_h,
                        sf,
                    )
                    .is_some()
                {
                    if dy < -4.0 && self.tab_list_scroll + 1 < self.tabs.len() {
                        self.tab_list_scroll += 1;
                        self.request_redraw();
                    } else if dy > 4.0 && self.tab_list_scroll > 0 {
                        self.tab_list_scroll -= 1;
                        self.request_redraw();
                    }
                    return;
                }
            }
        }

        // Scroll horizontal tab strip when wheeling directly over the Tab Bar
        if let Some(w) = self.window.as_ref() {
            let sz = w.inner_size();
            let sf = self.effective_scale_factor(w.scale_factor());
            let mb_h = self.menu_bar_height_px(sf).min(sz.height.saturating_sub(48));
            let tb_h = self.tab_bar_height_px(sf).min(sz.height.saturating_sub(mb_h + 24));
            let cy = self.cursor_pos.1 as i32;
            let on_tab_strip = if self.ui_skin.is_docubench() {
                cy >= 0 && cy < mb_h as i32
            } else {
                cy >= mb_h as i32 && cy < (mb_h + tb_h) as i32
            };
            if on_tab_strip {
                let dir = if dy.abs() >= dx.abs() { dy } else { dx };
                if dir < -4.0 {
                    self.scroll_tab_strip(1);
                } else if dir > 4.0 {
                    self.scroll_tab_strip(-1);
                }
                return;
            }
        }

        if self.is_markdown_tab() {
            if self.cmd_or_ctrl_pressed {
                if dy.abs() > 0.1 {
                    let factor = if dy > 0.0 { 1.1 } else { 1.0 / 1.1 };
                    self.view.zoom_level = (self.view.zoom_level * factor).clamp(0.6, 3.0);
                    let pct = (self.view.zoom_level * 100.0).round() as u32;
                    self.status_notice = Some(format!("Markdown Zoom: {pct}%"));
                    self.update_title_bar();
                    self.request_redraw();
                }
            } else if let Some(w) = self.window.as_ref() {
                let sz = w.inner_size();
                let sf = self.effective_scale_factor(w.scale_factor());
                let top_bars_h = self.top_bars_height_px(sf);
                let status_bar_h = self.status_bar_height_px(sf);
                let sidebar_w = self.sidebar_width_px(sf).min(sz.width.saturating_sub(64));
                let cx = self.cursor_pos.0.round() as i32;
                let cy = self.cursor_pos.1.round() as i32;
                let rail_w = self.left_rail_width_px(sf);
                if self.ui_skin.is_docubench()
                    && self.show_bookmarks
                    && cx >= rail_w as i32
                    && (cx as u32) < sidebar_w
                    && cy >= top_bars_h as i32
                    && cy < sz.height.saturating_sub(status_bar_h) as i32
                    && self.scroll_docubench_left_sidebar(dy, sz.height, top_bars_h, status_bar_h, sf)
                {
                    return;
                }
                if self.is_distinct_epub_mode()
                    && self.show_bookmarks
                    && cx >= 0
                    && (cx as u32) < sidebar_w
                    && cy >= top_bars_h as i32
                    && cy < sz.height.saturating_sub(status_bar_h) as i32
                {
                    let (_, _, _, total_items, visible_items) = self.epub_sidebar_list_metrics(
                        sz.height.saturating_sub(status_bar_h),
                        top_bars_h,
                        sf,
                    );
                    let max_scroll = total_items.saturating_sub(visible_items);
                    if max_scroll > 0 && dy.abs() > 0.5 {
                        if dy < 0.0 {
                            self.outline.bookmark_scroll_y = (self.outline.bookmark_scroll_y + 2).min(max_scroll);
                        } else {
                            self.outline.bookmark_scroll_y = self.outline.bookmark_scroll_y.saturating_sub(2);
                        }
                        self.request_redraw();
                    }
                    return;
                }
                if (self.is_distinct_word_mode() || self.is_distinct_outline_mode())
                    && self.show_bookmarks
                    && cx >= 0
                    && (cx as u32) < sidebar_w
                    && cy >= top_bars_h as i32
                    && cy < sz.height.saturating_sub(status_bar_h) as i32
                {
                    if dy < -0.5 && self.outline.bookmark_scroll_y + 1 < self.outline.bookmarks.len() {
                        self.outline.bookmark_scroll_y += 1;
                        self.request_redraw();
                    } else if dy > 0.5 && self.outline.bookmark_scroll_y > 0 {
                        self.outline.bookmark_scroll_y -= 1;
                        self.request_redraw();
                    }
                    return;
                }
                if let Some((ex, ey, ew, eh)) = self.md_editor_rect(sidebar_w, top_bars_h, sz.width, sz.height, status_bar_h, sf) {
                    if cx >= ex && cx < ex + ew as i32 && cy >= ey && cy < ey + eh as i32 {
                        let zoom = self.view.zoom_level;
                        if let Some(ref mut ed) = self.md_editor {
                            let max_s = ed.max_scroll_y(ew, eh as f32, sf, zoom);
                            ed.scroll_y = (ed.scroll_y - dy as f32).clamp(0.0, max_s);
                            self.request_redraw();
                        }
                        return;
                    }
                }
                let canvas_h = sz.height.saturating_sub(top_bars_h + status_bar_h);
                if (self.effective_scroll_mode() == ScrollMode::MagazineBook
                    || (self.is_distinct_epub_mode() && self.epub_prefs.two_page_spread))
                    && self.md_editor_mode == super::text_editor::MdEditorMode::Preview
                {
                    if dy.abs() > 4.0 {
                        let now = Instant::now();
                        let ok = self
                            .last_wheel_turn
                            .map_or(true, |t| now.duration_since(t) >= Duration::from_millis(180));
                        if ok {
                            self.last_wheel_turn = Some(now);
                            let dir = if dy < 0.0 { 1 } else { -1 };
                            self.step_md_magazine_spread(dir, sz.width, canvas_h, sf);
                        }
                    }
                } else {
                    let max_s = self.md_max_scroll_y(canvas_h, sf);
                    self.view.scroll_y = (self.view.scroll_y - dy as f32).clamp(0.0, max_s);
                    self.request_redraw();
                }
            }
            return;
        }

        if self.is_comic_tab() && self.cmd_or_ctrl_pressed {
            if dy.abs() > 0.1 {
                let factor = if dy > 0.0 { 1.15 } else { 1.0 / 1.15 };
                self.zoom_by_step(factor);
            }
            return;
        }

        // Ctrl/Cmd + MouseWheel zooms around the cursor position (25%..=800%)
        if self.cmd_or_ctrl_pressed && (self.view.view_mode.is_page_view() || self.compare_mode.is_some()) {
            if dy.abs() > 0.1 {
                let factor = if dy > 0.0 { 1.15 } else { 1.0 / 1.15 };
                if self.compare_mode.is_some() {
                    self.view.zoom_level = (self.view.zoom_level * factor).clamp(MIN_ZOOM_LEVEL, 4.0);
                    if let Some(ref mut cmp) = self.compare_mode {
                        cmp.invalidate_caches();
                    }
                    self.update_title_bar();
                    self.request_redraw();
                } else {
                    let target = (self.view.zoom_level * factor).clamp(MIN_ZOOM_LEVEL, MAX_ZOOM_LEVEL);
                    let (cx, cy) = self.cursor_pos;
                    self.set_zoom_around_cursor(target, cx, cy);
                }
            }
            return;
        }

        // Synchronized vertical/horizontal scrolling in Compare Mode
        if self.compare_mode.is_some() {
            let (pan_dx, scroll_dy) = if self.shift_pressed && dx.abs() < 0.5 {
                ((-dy) as f32, 0.0)
            } else {
                ((-dx) as f32, (-dy) as f32)
            };
            if self.scroll_compare_synced(pan_dx, scroll_dy) {
                return;
            }
        }

        // If cursor is over the Bookmark / Comic / Docubench Sidebar, scroll it
        if let Some(w) = self.window.as_ref() {
            let sz = w.inner_size();
            let sf = self.effective_scale_factor(w.scale_factor());
            let sidebar_w = self.sidebar_width_px(sf);
            let rail_w = self.left_rail_width_px(sf);
            if self.show_bookmarks && (self.cursor_pos.0 as u32) >= rail_w && (self.cursor_pos.0 as u32) < sidebar_w {
                let top_bars_h = self.top_bars_height_px(sf);
                let status_bar_h = self.status_bar_height_px(sf);
                if self.ui_skin.is_docubench()
                    && self.scroll_docubench_left_sidebar(dy, sz.height, top_bars_h, status_bar_h, sf)
                {
                    return;
                }
                if self.is_distinct_comic_mode() {
                    let total = self.total_pages() as usize;
                    if dy < -4.0 && self.comic.sidebar_scroll + 1 < total {
                        self.comic.sidebar_scroll += 1;
                        self.request_redraw();
                    } else if dy > 4.0 && self.comic.sidebar_scroll > 0 {
                        self.comic.sidebar_scroll -= 1;
                        self.request_redraw();
                    }
                    return;
                }
                if dy < -4.0 && self.outline.bookmark_scroll_y + 1 < self.outline.bookmarks.len() {
                    self.outline.bookmark_scroll_y += 1;
                    self.request_redraw();
                } else if dy > 4.0 && self.outline.bookmark_scroll_y > 0 {
                    self.outline.bookmark_scroll_y -= 1;
                    self.request_redraw();
                }
                return;
            }
            let canvas_right = self.canvas_right_px(sz.width, sf);
            let top_bars_h = self.top_bars_height_px(sf);
            let status_bar_h = self.status_bar_height_px(sf);
            let content_bot = sz.height.saturating_sub(status_bar_h);
            if self.inspector_width_px(sf) > 0
                && (self.cursor_pos.0 as u32) >= canvas_right
                && (self.cursor_pos.1 as i32) >= top_bars_h as i32
                && (self.cursor_pos.1 as i32) < content_bot as i32
                && self.scroll_docubench_right_inspector(dy, sz.width, sz.height, top_bars_h, status_bar_h, sf)
            {
                return;
            }
        }

        if self.view.view_mode == ViewMode::ThumbnailGrid {
            // Scroll thumbnail grid vertically
            self.grid.scroll_y = (self.grid.scroll_y - dy as f32).max(0.0);
            self.request_redraw();
            return;
        }

        let mut panned_h = false;
        if dx.abs() > 0.5 {
            panned_h = self.pan_horizontal((-dx) as f32);
        }
        if panned_h && dy.abs() < 0.5 {
            return;
        }

        // Smoothly scroll vertically (or horizontally in Book mode) when zoomed or in continuous / FitWidth / FitTextWidth
        if dy.abs() > 0.1 && self.scroll_or_turn_page_vertical((-dy) as f32) {
            return;
        }

        // Otherwise turn page(s) cleanly with 120ms debounce
        let now = Instant::now();
        if let Some(last) = self.last_wheel_turn {
            if now.duration_since(last) < Duration::from_millis(120) {
                return;
            }
        }
        self.wheel_accum_y += dy;
        if self.wheel_accum_y <= -18.0 {
            self.wheel_accum_y = 0.0;
            self.last_wheel_turn = Some(now);
            self.step_pages_forward();
        } else if self.wheel_accum_y >= 18.0 {
            self.wheel_accum_y = 0.0;
            self.last_wheel_turn = Some(now);
            self.step_pages_backward();
        }
    }

    pub(super) fn handle_window_cursor_moved(&mut self, position: PhysicalPosition<f64>) {
        self.cursor_pos = (position.x, position.y);
        let (win_w, win_h, sf, sidebar_w, menu_bar_h, tab_bar_h, top_bars_h, status_bar_h) =
            if let Some(w) = self.window.as_ref() {
                let sz = w.inner_size();
                let sf = self.effective_scale_factor(w.scale_factor());
                let mb_h = self.menu_bar_height_px(sf).min(sz.height.saturating_sub(48));
                let tb_h = self.tab_bar_height_px(sf).min(sz.height.saturating_sub(mb_h + 24));
                let st_h = self.status_bar_height_px(sf).min(sz.height.saturating_sub(mb_h + tb_h + 16));
                (
                    sz.width.max(1),
                    sz.height.max(1),
                    sf,
                    self.sidebar_width_px(sf).min(sz.width.saturating_sub(64)),
                    mb_h,
                    tb_h,
                    mb_h + tb_h,
                    st_h,
                )
            } else {
                (1024, 1080, 1.0, 0, MENU_BAR_HEIGHT_LOGICAL, TAB_BAR_HEIGHT_LOGICAL, MENU_BAR_HEIGHT_LOGICAL + TAB_BAR_HEIGHT_LOGICAL, STATUS_BAR_HEIGHT_LOGICAL)
            };

        if self.screen_capture.as_ref().is_some_and(|c| c.drag_start.is_some()) {
            if let Some(cap) = self.screen_capture.as_mut() {
                cap.drag_cur = Some((position.x, position.y));
            }
            self.request_redraw();
            return;
        }
        if self.screen_capture.is_some() {
            if let Some(hit) = self.hit_test_screen_capture_pill(position.x, position.y, win_w, win_h, sf) {
                let target = Some(UiHit::ScreenCapturePill(hit));
                if self.hovered_widget != target {
                    self.hovered_widget = target;
                    self.request_redraw();
                }
                return;
            }
        }
        if self.scrollbar_drag {
            self.scroll_to_scrollbar_y(position.y, win_w, win_h, top_bars_h, status_bar_h, sf);
            return;
        }
        if self.hscrollbar_drag {
            self.scroll_to_hscrollbar_x(position.x, win_w, win_h, status_bar_h, sf);
            return;
        }
        if let Some(part) = self.epub_margin_slider_drag {
            let (tx0, tx1) = self.aa_4side_slider_track_x(win_w, win_h, status_bar_h, sf);
            let norm = ((position.x as f32 - tx0 as f32) / ((tx1 - tx0).max(1) as f32)).clamp(0.0, 1.0);
            self.epub_prefs.set_margin_part_norm(part, norm);
            self.md_layout = None;
            self.request_redraw();
            return;
        }
        if self.epub_scrubber_drag {
            if let Some((tx0, tx1)) = self.epub_scrubber_track_x(win_w, sf) {
                let ratio = ((position.x as f32 - tx0 as f32) / ((tx1 - tx0).max(1) as f32)).clamp(0.0, 1.0);
                self.jump_epub_to_progress_ratio(ratio, win_w, win_h, sf);
                self.page_turn_anim = None;
                self.request_redraw();
            }
            return;
        }
        if self.comic.scrubber_drag {
            if let Some((tx0, tx1)) = self.comic_scrubber_track_x(win_w, status_bar_h, sf) {
                let ratio = ((position.x as f32 - tx0 as f32) / ((tx1 - tx0).max(1) as f32)).clamp(0.0, 1.0);
                self.jump_comic_to_progress_ratio(ratio, win_w, win_h, sf);
            }
            return;
        }
        if self.epub_sidebar_scrollbar_drag {
            let (list_top_y, list_bot_y, _, total_items, visible_items) =
                self.epub_sidebar_list_metrics(win_h.saturating_sub(status_bar_h), top_bars_h, sf);
            let ratio = ((position.y as f32 - list_top_y as f32) / (list_bot_y - list_top_y).max(1) as f32).clamp(0.0, 1.0);
            let max_scroll = total_items.saturating_sub(visible_items);
            self.outline.bookmark_scroll_y = ((max_scroll as f32) * ratio).round() as usize;
            self.request_redraw();
            return;
        }
        if self.md_split_drag {
            let canvas_w = win_w.saturating_sub(sidebar_w).max(1) as f32;
            let rel = (position.x as f32 - sidebar_w as f32) / canvas_w;
            self.md_split_ratio = Self::clamp_md_split_ratio(rel);
            self.md_layout = None;
            self.request_redraw();
            return;
        }
        if self.command_palette.is_some() {
            if let Some(super::command_palette::PaletteHit::Row(f_idx)) =
                self.hit_test_command_palette(
                    position.x,
                    position.y,
                    win_w,
                    win_h,
                    top_bars_h,
                    sf,
                )
            {
                if let Some(ref mut st) = self.command_palette {
                    if st.selected != f_idx {
                        st.selected = f_idx;
                        self.request_redraw();
                    }
                }
            }
            return;
        }
        if self.dispatch_screen_drag(
            position.x,
            position.y,
            win_w,
            win_h,
            top_bars_h,
            status_bar_h,
            sf,
        ) {
            return;
        }
        if self.md_editor.as_ref().is_some_and(|e| e.scrollbar_drag) {
            if let Some((ex, ey, ew, eh)) = self.md_editor_rect(sidebar_w, top_bars_h, win_w, win_h, status_bar_h, sf) {
                let zoom = self.view.zoom_level;
                if let Some(ref mut ed) = self.md_editor {
                    ed.scroll_to_scrollbar_y(position.y, ex, ey, ew, eh, sf, zoom);
                    self.request_redraw();
                }
            }
            return;
        }
        if self.md_editor.as_ref().is_some_and(|e| e.dragging) {
            if let Some((ex, ey, ew, _)) = self.md_editor_rect(sidebar_w, top_bars_h, win_w, win_h, status_bar_h, sf) {
                let zoom = self.view.zoom_level;
                if let Some(ref mut ed) = self.md_editor {
                    ed.cursor = ed.hit_pos(position.x.round() as i32, position.y.round() as i32, ex, ey, ew, sf, zoom);
                    self.request_redraw();
                }
            }
            return;
        }
        if let Some((lx, ly)) = self.hand_pan_drag_last {
            if self.is_comic_tab() {
                let drag_dx = (position.x - lx) as f32;
                let scroll_dy = (ly - position.y) as f32;
                self.hand_pan_drag_last = Some((position.x, position.y));
                let mut changed = false;
                if drag_dx.abs() > 0.25 {
                    self.view.pan_x += drag_dx;
                    changed = true;
                }
                if scroll_dy.abs() > 0.25 {
                    let canvas_w = win_w.saturating_sub(sidebar_w).max(1);
                    let canvas_h = win_h.saturating_sub(top_bars_h + status_bar_h).max(1);
                    let max_s = if self.comic.prefs.layout_mode == ComicLayoutMode::VerticalStrip {
                        self.comic_max_scroll_y(canvas_w, canvas_h, sf)
                    } else {
                        let bmp_h = self.page_draw_rect.3;
                        bmp_h.saturating_sub(canvas_h) as f32
                    };
                    self.view.scroll_y = (self.view.scroll_y + scroll_dy).clamp(0.0, max_s.max(0.0));
                    changed = true;
                }
                if changed {
                    self.request_redraw();
                }
                return;
            }
            let dx = (lx - position.x) as f32;
            let dy = (ly - position.y) as f32;
            self.hand_pan_drag_last = Some((position.x, position.y));
            let mut changed = false;
            if dx.abs() > 0.25 {
                changed |= self.pan_horizontal(dx);
            }
            if dy.abs() > 0.25 {
                if self.effective_scroll_mode() == ScrollMode::ContinuousVertical {
                    self.view.scroll_y += dy;
                    changed = true;
                } else {
                    let content_h = win_h.saturating_sub(top_bars_h + status_bar_h);
                    let bmp_h = self.page_draw_rect.3;
                    if bmp_h > content_h {
                        let max_s = (bmp_h - content_h) as f32;
                        let next_y = (self.view.scroll_y + dy).clamp(0.0, max_s);
                        if (next_y - self.view.scroll_y).abs() > 0.25 {
                            self.view.scroll_y = next_y;
                            changed = true;
                        }
                    }
                }
            }
            if changed {
                self.request_redraw();
            }
            return;
        }
        if self.deskew_bar.as_ref().is_some_and(|d| d.dragging_slider) {
            self.update_deskew_slider_from_x(position.x, win_w, sidebar_w, top_bars_h, sf);
            return;
        }
        if self.stamp_manager_modal.as_ref().is_some_and(|s| s.pad_drawing) {
            self.append_signature_pad_point(position.x, position.y, win_w, win_h, sf, false);
            return;
        }
        if let Some(last) = self.compare_mode.as_ref().and_then(|c| c.pan_drag_last) {
            let dx = (last.0 - position.x) as f32;
            let dy = (last.1 - position.y) as f32;
            if let Some(ref mut cmp) = self.compare_mode {
                cmp.pan_drag_last = Some((position.x, position.y));
            }
            self.scroll_compare_synced(dx, dy);
            return;
        }

        // Compute unified hover widget and only redraw when hover actually changes
        let mut new_hover: Option<UiHit> = None;
        let mut menu_switched = false;

        if self.unsaved_changes_modal.is_some() {
            if let Some(h) = self.hit_test_unsaved_modal(position.x, position.y, win_w, win_h, sf) {
                if h != super::doc_props_modal::UnsavedChangesHit::InsideModal {
                    new_hover = Some(UiHit::UnsavedChanges(h));
                }
            }
        } else if self.manual_duplex_wait.is_some() {
            if let Some(h) = self.hit_test_manual_duplex_modal(position.x, position.y, win_w, win_h, sf) {
                if h != super::print_preview::ManualDuplexHit::InsideModal {
                    new_hover = Some(UiHit::ManualDuplex(h));
                }
            }
        } else if self.print_preview.is_some() {
            if let Some(h) = self.hit_test_print_preview(position.x, position.y, win_w, win_h, sf) {
                if h != super::print_preview::PrintPreviewHit::InsideModal {
                    new_hover = Some(UiHit::PrintPreview(h));
                }
            }
        } else if self.doc_props_modal.is_some() {
            if let Some(h) = self.hit_test_doc_props_modal(position.x, position.y, win_w, win_h, sf) {
                if h != super::doc_props_modal::DocPropsHit::InsideModal {
                    new_hover = Some(UiHit::DocProps(h));
                }
            }
        } else if self.create_pdf_images_modal.is_some() {
            if let Some(h) = self.hit_test_create_pdf_images_modal(position.x, position.y, win_w, win_h, sf) {
                if h != super::image_tools_modal::CreatePdfImagesHit::InsideModal {
                    new_hover = Some(UiHit::CreatePdfImages(h));
                }
            }
        } else if self.export_images_modal.is_some() {
            if let Some(h) = self.hit_test_export_images_modal(position.x, position.y, win_w, win_h, sf) {
                if h != super::image_tools_modal::ExportImagesHit::InsideModal {
                    new_hover = Some(UiHit::ExportImages(h));
                }
            }
        } else if self.excel_export_modal.is_some() {
            if let Some(h) = self.hit_test_excel_export_modal(position.x, position.y, win_w, win_h, sf) {
                if h != super::excel_export_modal::ExcelExportHit::InsideModal {
                    new_hover = Some(UiHit::ExcelExport(h));
                }
            }
        } else if self.markdown_export_modal.is_some() {
            if let Some(h) = self.hit_test_markdown_export_modal(
                position.x.round() as i32,
                position.y.round() as i32,
                win_w,
                win_h,
                sf,
            ) {
                if h != super::markdown_export_modal::MarkdownExportHit::InsideModal {
                    new_hover = Some(UiHit::MarkdownExport(h));
                }
            }
        } else if self.split_pages_modal.is_some() {
            if let Some(h) = self.hit_test_split_pages_modal(position.x, position.y, win_w, win_h, sf) {
                if h != super::split_pages_modal::SplitPagesHit::InsideModal {
                    new_hover = Some(UiHit::SplitPages(h));
                }
            }
        } else if self.ocr_modal.is_some() {
            if let Some(h) = self.hit_test_ocr_modal(position.x, position.y, win_w, win_h, sf) {
                if h != super::ocr_modal::OcrHit::InsideModal {
                    new_hover = Some(UiHit::Ocr(h));
                }
            }
        } else if self.watermark_modal.is_some() {
            if let Some(h) = self.hit_test_watermark_modal(position.x, position.y, win_w, win_h, sf) {
                if let Some(m) = self.watermark_modal.as_mut() {
                    m.font_dropdown.hover_idx = match h {
                        super::watermark_modal::WatermarkHit::FontDropdownPopup(
                            super::font_dropdown::FontDropdownHit::Row(idx),
                        ) => Some(idx),
                        _ => None,
                    };
                }
                if h != super::watermark_modal::WatermarkHit::InsideModal {
                    new_hover = Some(UiHit::Watermark(h));
                }
            }
        } else if self.stamp_manager_modal.is_some() {
            if let Some(h) = self.hit_test_stamp_manager_modal(position.x, position.y, win_w, win_h, sf) {
                if h != super::stamp_manager_modal::StampManagerHit::InsideModal {
                    new_hover = Some(UiHit::StampManager(h));
                }
            }
        } else if self.combine_modal.is_some() {
            if let Some(h) = self.hit_test_combine_modal(position.x, position.y, win_w, win_h, sf) {
                if h != super::combine_modal::CombineHit::InsideModal {
                    new_hover = Some(UiHit::Combine(h));
                }
            }
        } else if self.header_footer_modal.is_some() {
            if let Some(h) = self.hit_test_header_footer_modal(
                position.x.round() as i32,
                position.y.round() as i32,
                win_w,
                win_h,
                sf,
            ) {
                if let Some(m) = self.header_footer_modal.as_mut() {
                    m.font_dropdown.hover_idx = match h {
                        super::doc_tools_modal::HeaderFooterHit::FontDropdownPopup(
                            super::font_dropdown::FontDropdownHit::Row(idx),
                        ) => Some(idx),
                        _ => None,
                    };
                }
                if h != super::doc_tools_modal::HeaderFooterHit::InsideModal {
                    new_hover = Some(UiHit::HeaderFooter(h));
                }
            }
        } else if self.page_number_modal.is_some() {
            if let Some(h) = self.hit_test_page_number_modal(
                position.x.round() as i32,
                position.y.round() as i32,
                win_w,
                win_h,
                sf,
            ) {
                if let Some(m) = self.page_number_modal.as_mut() {
                    m.font_dropdown.hover_idx = match h {
                        super::doc_tools_modal::PageNumberHit::FontDropdownPopup(
                            super::font_dropdown::FontDropdownHit::Row(idx),
                        ) => Some(idx),
                        _ => None,
                    };
                }
                if h != super::doc_tools_modal::PageNumberHit::InsideModal {
                    new_hover = Some(UiHit::PageNumber(h));
                }
            }
        } else if self.user_guide_modal.is_some() {
            if let Some(h) = self.hit_test_user_guide_modal(position.x, position.y, win_w, win_h, sf) {
                if h != super::user_guide::UserGuideHit::InsideModal {
                    new_hover = Some(UiHit::UserGuide(h));
                }
            }
        } else if self.show_bookmark_format_overlay {
            if let Some(h) = self.hit_test_bookmark_format_overlay(position.x, position.y, win_w, win_h, sf) {
                new_hover = Some(h);
            }
        } else if self.show_preferences_modal {
            if let Some(h) = self.hit_test_preferences_modal(position.x, position.y, win_w, win_h, sf) {
                if h != super::docubench_chrome::PreferencesHit::InsideModal {
                    new_hover = Some(UiHit::PreferencesModal(h));
                }
            }
        } else if self.show_customize_toolbar {
            if let Some(h) = self.hit_test_customize_toolbar_modal(position.x, position.y, win_w, win_h, sf) {
                if h != super::toolbar::CustomizeHit::InsideModal {
                    new_hover = Some(UiHit::Customize(h));
                }
            }
        } else if self.app_menu_open {
            if let Some(h) = self.hit_test_docubench_app_menu(position.x, position.y, win_w, win_h, menu_bar_h, sf) {
                if let super::docubench_chrome::AppMenuHit::Category(cat) = h {
                    if self.app_menu_category != cat {
                        self.app_menu_category = cat;
                        menu_switched = true;
                    }
                }
                if h != super::docubench_chrome::AppMenuHit::InsideMenu {
                    new_hover = Some(UiHit::AppMenu(h));
                }
            }
        } else if self.show_ui_scale_popover {
            if let Some(h) = self.hit_test_ui_scale_popover(position.x, position.y, win_w, menu_bar_h, sf) {
                if h != super::docubench_chrome::UiScalePopoverHit::InsidePopover {
                    new_hover = Some(UiHit::UiScalePopover(h));
                }
            }
        } else if self.active_row2_popover.is_some() {
            if let Some(Some(item)) = self.hit_test_docubench_row2_popover(
                position.x,
                position.y,
                win_w,
                win_h,
                menu_bar_h,
                tab_bar_h,
                sf,
            ) {
                new_hover = Some(UiHit::Row2PopoverItem(item));
            }
        } else if self.open_menu.is_some() {
            if let Some(hovered_cat) = self.hit_test_menu_bar_header(position.x, position.y, menu_bar_h, sf) {
                if self.open_menu != Some(hovered_cat) {
                    self.open_menu = Some(hovered_cat);
                    menu_switched = true;
                }
                new_hover = Some(UiHit::MenuHeader(hovered_cat));
            } else if let Some((_, idx)) = self.hit_test_open_menu_dropdown(position.x, position.y, win_w, menu_bar_h, sf) {
                new_hover = Some(UiHit::MenuItem(idx));
            }
        } else if self.tab_context_menu.is_some() {
            if let Some(h) = self.hit_test_tab_context_menu(position.x, position.y, win_w, win_h, sf) {
                new_hover = Some(UiHit::TabContext(h));
            }
        } else if self.show_tab_list_popover {
            if let Some(h) = self.hit_test_tab_list_popover(position.x, position.y, win_w, win_h, top_bars_h, sf) {
                if h != TabListHit::InsidePopover {
                    new_hover = Some(UiHit::TabList(h));
                }
            }
        } else if self.grid.context_menu.is_some() && self.view.view_mode == ViewMode::ThumbnailGrid {
            if let Some(h) = self.hit_test_thumb_context_menu(position.x, position.y, win_w, win_h, sf) {
                if h != ThumbContextHit::InsideMenu {
                    new_hover = Some(UiHit::ThumbContext(h));
                }
            }
        } else if self.annot_context_menu.is_some() {
            if let Some(h) = self.hit_test_annot_context_menu(position.x, position.y, win_w, win_h, sf) {
                if h != super::doc_props_modal::AnnotContextHit::InsideMenu {
                    new_hover = Some(UiHit::AnnotContext(h));
                }
            }
        } else {
            if self.active_note_popover.is_some() {
                if let Some(h) = self.hit_test_note_popover(position.x, position.y, win_w, win_h, sf) {
                    if h != super::doc_props_modal::NotePopoverHit::InsidePopover {
                        new_hover = Some(UiHit::NotePopover(h));
                    }
                }
            }
            if new_hover.is_none() && self.view.view_mode == ViewMode::ThumbnailGrid && self.grid.selected_thumbs.len() >= 2 {
                if let Some(h) = self.hit_test_thumb_batch_bar(position.x, position.y, win_w, win_h, sidebar_w, status_bar_h, sf) {
                    if h != ThumbBatchHit::InsideBar {
                        new_hover = Some(UiHit::ThumbBatch(h));
                    }
                }
            }
            if new_hover.is_none() && self.show_reading_mode_popover {
                if let Some(Some(mode)) = self.hit_test_reading_mode_popover(
                    position.x,
                    position.y,
                    win_w,
                    win_h,
                    status_bar_h,
                    sf,
                ) {
                    new_hover = Some(UiHit::ReadingModeOption(mode));
                }
            }
            if new_hover.is_none() && self.show_scroll_mode_popover {
                if let Some(Some(choice)) = self.hit_test_scroll_mode_popover(
                    position.x,
                    position.y,
                    win_w,
                    win_h,
                    status_bar_h,
                    sf,
                ) {
                    new_hover = Some(match choice {
                        super::bottom_bar::PageFlowChoice::Scroll(mode) => UiHit::ScrollModeOption(mode),
                        super::bottom_bar::PageFlowChoice::TwoPageSpread => UiHit::ScrollModeSpreadOption,
                    });
                }
            }
            if new_hover.is_none() && self.show_notifications {
                if let Some(on_clear) = self.hit_test_notification_board(position.x, position.y, win_w, win_h, status_bar_h, sf) {
                    if on_clear {
                        new_hover = Some(UiHit::NotificationClear);
                    }
                }
            }
            if new_hover.is_none() && self.is_distinct_epub_mode() && self.show_aa_popover {
                if let Some(ah) = self.hit_test_aa_popover(position.x, position.y, win_w, win_h, status_bar_h, sf) {
                    if self.epub_font_dropdown.open {
                        let new_dd_hov = match ah {
                            super::book_ui::AaPopoverHit::FontDropdownRow(idx) => Some(idx),
                            _ => None,
                        };
                        if self.epub_font_dropdown.hover_idx != new_dd_hov {
                            self.epub_font_dropdown.hover_idx = new_dd_hov;
                            self.request_redraw();
                        }
                    }
                    if ah != super::book_ui::AaPopoverHit::InsidePopover {
                        new_hover = Some(UiHit::AaPopover(ah));
                    }
                } else if self.epub_font_dropdown.open && self.epub_font_dropdown.hover_idx.is_some() {
                    self.epub_font_dropdown.hover_idx = None;
                    self.request_redraw();
                }
            }
            if new_hover.is_none() && self.is_distinct_epub_mode() && self.book_info_popover {
                if let Some(bh) = self.hit_test_book_info_popover(position.x, position.y, sidebar_w, top_bars_h, win_w, win_h, sf) {
                    if bh != super::book_ui::BookInfoPopoverHit::Inside {
                        new_hover = Some(UiHit::BookInfoPopover(bh));
                    }
                }
            }
            if new_hover.is_none() && self.is_distinct_epub_mode() && self.epub_selection_pill_rect.is_some() {
                if let Some(ph) = self.hit_test_epub_selection_pill(position.x, position.y, sf) {
                    if ph != super::book_ui::BookSelectionPillHit::InsidePill {
                        new_hover = Some(UiHit::BookSelectionPill(ph));
                    }
                }
            }
            if new_hover.is_none() && (self.input_mode != InputMode::Normal || self.batch_optimize.is_some()) {
                if let Some(h) = self.hit_test_active_input_overlay(position.x, position.y, win_w, top_bars_h, sf) {
                    if h != super::overlays::OverlayHit::InsideModal {
                        new_hover = Some(UiHit::Overlay(h));
                    }
                }
            }
            if new_hover.is_none() && self.compare_mode.is_some() {
                if let Some(h) = self.hit_test_compare_bar(position.x, position.y, win_w, sidebar_w, top_bars_h, sf) {
                    if h != super::compare_mode::CompareHit::InsideBar {
                        new_hover = Some(UiHit::Compare(h));
                    }
                }
            }
            if new_hover.is_none() && self.compare_mode.is_none() && self.deskew_bar.is_some() && self.view.view_mode.is_page_view() {
                if let Some(h) = self.hit_test_deskew_bar(position.x, position.y, win_w, sidebar_w, top_bars_h, sf) {
                    if h != super::deskew::DeskewHit::InsideBar {
                        new_hover = Some(UiHit::Deskew(h));
                    }
                }
            }
            if new_hover.is_none() && self.compare_mode.is_none() && self.mouse_mode == MouseMode::Measure && self.view.view_mode.is_page_view() {
                if let Some(h) = self.hit_test_measure_bar(position.x, position.y, win_w, sidebar_w, top_bars_h, sf) {
                    if h != super::measure::MeasureBarHit::InsideBar {
                        new_hover = Some(UiHit::MeasureBar(h));
                    }
                }
            }
            if new_hover.is_none() && (position.y as i32) < menu_bar_h as i32 {
                if let Some(wc) = self.hit_test_window_control(position.x, position.y, win_w, menu_bar_h, sf) {
                    new_hover = Some(UiHit::WindowControl(wc));
                } else if self.ui_skin.is_docubench() {
                    if let Some(rh) = self.hit_test_docubench_row1(position.x, position.y, win_w, menu_bar_h, sf) {
                        new_hover = Some(UiHit::DocubenchRow1(rh));
                    }
                } else if self.hit_test_app_logo(position.x, position.y, menu_bar_h, sf) {
                    new_hover = Some(UiHit::AppLogo);
                } else if let Some(cat) = self.hit_test_menu_bar_header(position.x, position.y, menu_bar_h, sf) {
                    new_hover = Some(UiHit::MenuHeader(cat));
                } else {
                    let tb_x = self.toolbar_start_x(sf);
                    if let Some(act) = self.hit_test_inline_toolbar(position.x, position.y, tb_x, win_w, menu_bar_h, sf) {
                        new_hover = Some(UiHit::Toolbar(act));
                    }
                }
            } else if new_hover.is_none() && (position.y as i32) < top_bars_h as i32 {
                if self.ui_skin.is_docubench() {
                    if let Some(act) = self.hit_test_docubench_row2(position.x, position.y, win_w, menu_bar_h, tab_bar_h, sf) {
                        new_hover = Some(UiHit::Row2(act));
                    }
                } else if let Some(th) = self.hit_test_tab_bar(position.x, position.y, win_w, menu_bar_h, tab_bar_h, sf) {
                    new_hover = Some(match th {
                        TabBarHit::TodayTab => UiHit::TodayTab,
                        TabBarHit::QuranTab => UiHit::DocubenchRow1(super::docubench_chrome::DocubenchRow1Hit::QuranTab),
                        TabBarHit::ScrollLeft => UiHit::TabScrollLeft,
                        TabBarHit::ScrollRight => UiHit::TabScrollRight,
                        TabBarHit::SwitchTab(i) => UiHit::Tab(i),
                        TabBarHit::FavoriteTab(i) => UiHit::TabFavorite(i),
                        TabBarHit::CloseTab(i) => UiHit::TabClose(i),
                        TabBarHit::NewTab => UiHit::TabNew,
                        TabBarHit::TabListToggle => UiHit::TabListToggle,
                    });
                }
            } else if new_hover.is_none()
                && status_bar_h > 0
                && (position.y as i32) >= win_h.saturating_sub(status_bar_h) as i32
            {
                if self.is_distinct_epub_mode() {
                    if let Some(eb) = self.hit_test_distinct_epub_bottom_bar(position.x, position.y, win_w, win_h, status_bar_h, sf) {
                        new_hover = Some(UiHit::EpubBottom(eb));
                    }
                } else if self.is_distinct_comic_mode() {
                    if let Some(cb) = self.hit_test_distinct_comic_bottom_bar(position.x, position.y, win_w, win_h, status_bar_h, sf) {
                        new_hover = Some(UiHit::ComicBottom(cb));
                    }
                } else if let Some(act) = self.hit_test_bottom_bar(position.x, position.y, win_w, win_h, status_bar_h, sf) {
                    new_hover = Some(UiHit::BottomBar(act));
                }
            } else if new_hover.is_none()
                && self.left_rail_width_px(sf) > 0
                && (position.x as u32) < self.left_rail_width_px(sf)
                && (position.y as i32) >= top_bars_h as i32
                && (position.y as i32) < win_h.saturating_sub(status_bar_h) as i32
            {
                if self.ui_skin.is_docubench() {
                    if let Some(panel) = self.hit_test_docubench_left_rail(
                        position.x,
                        position.y,
                        top_bars_h,
                        win_h.saturating_sub(status_bar_h),
                        sf,
                    ) {
                        new_hover = Some(UiHit::LeftRail(panel));
                    }
                } else if let Some(filter) = self.hit_test_format_drawer_rail(
                    position.x,
                    position.y,
                    win_h.saturating_sub(status_bar_h),
                    top_bars_h,
                    sf,
                ) {
                    new_hover = Some(UiHit::FormatDrawer(filter));
                }
            } else if new_hover.is_none()
                && self.show_bookmarks
                && (position.x as u32) >= self.left_rail_width_px(sf)
                && (position.x as u32) < sidebar_w
            {
                if self.uses_custom_left_sidebar_panel() {
                    if let Some(lh) = self.hit_test_docubench_left_sidebar(
                        position.x,
                        position.y,
                        sidebar_w,
                        win_h.saturating_sub(status_bar_h),
                        top_bars_h,
                        sf,
                    ) {
                        new_hover = Some(UiHit::LeftSidebar(lh));
                    }
                } else if self.is_distinct_epub_mode() {
                    if let Some(bh) = self.hit_test_distinct_epub_sidebar(position.x, position.y, sidebar_w, win_h.saturating_sub(status_bar_h), top_bars_h, sf) {
                        new_hover = Some(UiHit::BookSidebar(bh));
                    }
                } else if self.is_distinct_comic_mode() {
                    if let Some(ch) = self.hit_test_distinct_comic_sidebar(position.x, position.y, sidebar_w, win_h.saturating_sub(status_bar_h), top_bars_h, sf) {
                        new_hover = Some(UiHit::ComicSidebar(ch));
                    }
                } else if self.is_distinct_word_mode() {
                    if let Some(SidebarHit::BookmarkRow { index, .. }) = self.hit_test_distinct_word_sidebar(position.x, position.y, sidebar_w, top_bars_h, sf) {
                        new_hover = Some(UiHit::SidebarRow(index));
                    }
                } else if self.is_distinct_outline_mode() {
                    if let Some(SidebarHit::BookmarkRow { index, .. }) = self.hit_test_distinct_outline_sidebar(position.x, position.y, sidebar_w, top_bars_h, sf) {
                        new_hover = Some(UiHit::SidebarRow(index));
                    }
                } else if let Some(sh) = self.hit_test_bookmark_sidebar(position.x, position.y, sidebar_w, top_bars_h, sf) {
                    new_hover = Some(match sh {
                        SidebarHit::AddBookmarkButton => UiHit::SidebarAdd,
                        SidebarHit::ImportTxtButton => UiHit::SidebarImport,
                        SidebarHit::ExportTxtButton => UiHit::SidebarExport,
                        SidebarHit::AutoDetectButton => UiHit::SidebarAuto,
                        SidebarHit::MoveUpButton => UiHit::SidebarMoveUp,
                        SidebarHit::MoveDownButton => UiHit::SidebarMoveDown,
                        SidebarHit::OutdentButton => UiHit::SidebarOutdent,
                        SidebarHit::IndentButton => UiHit::SidebarIndent,
                        SidebarHit::BookmarkRow { index, on_delete: true } => UiHit::SidebarDelete(index),
                        SidebarHit::BookmarkRow { index, on_delete: false } => UiHit::SidebarRow(index),
                    });
                }
            } else if new_hover.is_none()
                && self.inspector_width_px(sf) > 0
                && (position.x as u32) >= self.canvas_right_px(win_w, sf)
                && (position.y as i32) >= top_bars_h as i32
                && (position.y as i32) < win_h.saturating_sub(status_bar_h) as i32
            {
                if let Some(ih) = self.hit_test_docubench_right_inspector(
                    position.x,
                    position.y,
                    win_w,
                    win_h,
                    top_bars_h,
                    status_bar_h,
                    sf,
                ) {
                    if ih != super::inspector::InspectorHit::Inside {
                        new_hover = Some(UiHit::Inspector(ih));
                    }
                }
            } else if new_hover.is_none() && self.active_screen() == super::screen::ActiveScreen::Today {
                if let Some(hh) = self.hit_test_today_page(position.x, position.y, win_w, win_h, top_bars_h, status_bar_h, sf) {
                    new_hover = Some(UiHit::Home(hh));
                }
            } else if new_hover.is_none() && self.active_screen() == super::screen::ActiveScreen::QuranLanding {
                self.update_quran_active_pane_hover(position.x, position.y, win_w, win_h, top_bars_h, status_bar_h, sf);
                new_hover = self.hit_test_quran_landing(position.x, position.y, win_w, win_h, top_bars_h, status_bar_h, sf);
            } else if new_hover.is_none() && self.active_screen() == super::screen::ActiveScreen::ClassicLanding {
                if self.ui_skin.is_docubench() {
                    if let Some(sh) = self.hit_test_start_hub(position.x, position.y, win_w, win_h, top_bars_h, status_bar_h, sf) {
                        new_hover = Some(UiHit::StartHub(sh));
                    }
                } else if let Some(oh) = self.hit_test_welcome(position.x, position.y, win_w, win_h, top_bars_h, status_bar_h, sf) {
                    new_hover = Some(UiHit::Overlay(oh));
                }
            } else if new_hover.is_none() && self.is_markdown_tab() {
                if let Some((hx, hy, hw, hh)) = self.md_editor_header_rect(sidebar_w, top_bars_h, win_w, win_h, status_bar_h, sf) {
                    if let Some(act) = super::text_editor::hit_test_editor_header(
                        position.x,
                        position.y,
                        hx,
                        hy,
                        hw,
                        hh,
                        self.active_editor_syntax(),
                        self.md_editor_mode,
                        false,
                        sf,
                    ) {
                        new_hover = Some(UiHit::MdEditorBar(act));
                    }
                }
                if new_hover.is_none() {
                    if let Some(div_x) = self.md_split_divider_x(sidebar_w, win_w) {
                        let ix = position.x.round() as i32;
                        let iy = position.y.round() as i32;
                        if (ix - div_x).abs() <= 4 && iy >= top_bars_h as i32 && iy < (win_h.saturating_sub(status_bar_h)) as i32 {
                            new_hover = Some(UiHit::MdSplitDivider);
                        }
                    }
                }
                if new_hover.is_none() {
                    if let Some(mh) = self.hit_test_markdown_view(position.x, position.y) {
                        new_hover = Some(UiHit::MarkdownView(mh));
                    }
                }
            } else if new_hover.is_none() && self.view.view_mode == ViewMode::TextView {
                if let Some(th) = self.hit_test_text_view(position.x, position.y, sidebar_w, top_bars_h, win_w, sf) {
                    new_hover = Some(UiHit::TextView(th));
                }
            } else if new_hover.is_none() {
                let ix = position.x.round() as i32;
                let iy = position.y.round() as i32;
                if let Some((tx, ty, tw, th, _, _)) = self.horizontal_scrollbar_geometry(win_w, win_h, status_bar_h, sf) {
                    if ix >= tx && ix < tx + tw as i32 && iy >= ty - 4 && iy <= ty + th as i32 + 4 {
                        new_hover = Some(UiHit::HScrollbar);
                    }
                }
                if new_hover.is_none() {
                    if let Some((tx, ty, tw, th, _, _)) = self.vertical_scrollbar_geometry(win_w, win_h, top_bars_h, status_bar_h, sf) {
                        if ix >= tx - 4 && ix <= tx + tw as i32 + 4 && iy >= ty && iy < ty + th as i32 {
                            new_hover = Some(UiHit::Scrollbar);
                        }
                    }
                }
            }
        }

        let hover_changed = new_hover != self.hovered_widget;
        if hover_changed {
            self.hovered_widget = new_hover;
        }
        if hover_changed || menu_switched {
            if let Some(w) = self.window.as_ref() {
                let passive_home = matches!(
                    new_hover,
                    Some(UiHit::Home(
                        HomeHit::PageScrollArea
                            | HomeHit::BooksScrollArea
                            | HomeHit::TodoScrollArea
                    ))
                );
                let pointer = (new_hover.is_some() && !passive_home)
                    || self.hovered_link.is_some()
                    || self.hovered_form_field.is_some();
                let grab = !pointer
                    && (self.mouse_mode == MouseMode::Hand
                        || self.compare_mode.as_ref().is_some_and(|c| c.max_pan_x > 1.0 || c.max_scroll_y > 1.0));
                w.set_cursor(if new_hover == Some(UiHit::MdSplitDivider)
                    || matches!(
                        new_hover,
                        Some(UiHit::Quran(QuranHit::DragSplitter(
                            QuranSplitter::Sidebar | QuranSplitter::PanesHorizontal
                        )))
                            | Some(UiHit::Home(HomeHit::ResizeCol(_)))
                    )
                {
                    CursorIcon::ColResize
                } else if matches!(
                    new_hover,
                    Some(UiHit::Quran(QuranHit::DragSplitter(QuranSplitter::ArabicVertical)))
                        | Some(UiHit::Home(HomeHit::ResizeCard(_)))
                ) {
                    CursorIcon::RowResize
                } else if pointer {
                    CursorIcon::Pointer
                } else if grab {
                    CursorIcon::Grab
                } else {
                    CursorIcon::Default
                });
            }
            self.request_redraw();
        }
        if let Some(dir) = self.window_resize_direction_at_edge(position.x, position.y, win_w, win_h, sf) {
            if let Some(w) = self.window.as_ref() {
                use winit::window::ResizeDirection;
                w.set_cursor(match dir {
                    ResizeDirection::North | ResizeDirection::South => CursorIcon::NsResize,
                    ResizeDirection::East | ResizeDirection::West => CursorIcon::EwResize,
                    ResizeDirection::NorthWest | ResizeDirection::SouthEast => CursorIcon::NwseResize,
                    ResizeDirection::NorthEast | ResizeDirection::SouthWest => CursorIcon::NeswResize,
                });
            }
            return;
        }

        if self.has_blocking_modal() || self.has_open_popover() {
            return;
        }

        if self.dragging_annotation.is_some() {
            self.request_redraw();
            return;
        }

        if self.mouse_mode == MouseMode::EditObject && self.view.view_mode.is_page_view() {
            let over_inspector = self.inspector_width_px(sf) > 0
                && (position.x as u32) >= self.canvas_right_px(win_w, sf)
                && (position.y as i32) >= top_bars_h as i32
                && (position.y as i32) < win_h.saturating_sub(status_bar_h) as i32;
            let dragging_obj = self.object_editor.as_ref().is_some_and(|oe| oe.drag.is_some());
            if (dragging_obj || !over_inspector) && self.handle_object_editor_move(position.x, position.y) {
                self.request_redraw();
            }
            return;
        }

        if self.drag_start.is_some() || self.grid.drag_page.is_some() {
            if let Some((sx1, sy1)) = self.drag_start {
                if self.is_distinct_epub_mode() {
                    if let Some(end_pos) = epub_word_pos_at(&self.epub_word_rects, position.x, position.y) {
                        let anchor = self.epub_selection_drag.map(|(a, _)| a).unwrap_or(end_pos);
                        self.epub_selection_drag = Some((anchor, end_pos));
                    }
                } else if self.mouse_mode == MouseMode::InkPen && self.view.view_mode.is_page_view() {
                    let px = position.x as f32;
                    let py = position.y as f32;
                    let should_push = self.ink_stroke_screen_pts.last().map_or(true, |&(lx, ly)| {
                        (px - lx).hypot(py - ly) >= 2.5
                    });
                    if should_push {
                        self.ink_stroke_screen_pts.push((px, py));
                    }
                } else if matches!(
                    self.mouse_mode,
                    MouseMode::Select
                        | MouseMode::Highlight
                        | MouseMode::Underline
                        | MouseMode::Strikethrough
                ) && self.view.view_mode.is_page_view()
                {
                    if let Some((page_idx, (x1, y1), (x2, y2))) = self
                        .screen_drag_to_pdf_endpoints(sx1, sy1, position.x, position.y)
                    {
                        self.select_text_between_points(page_idx, x1, y1, x2, y2);
                    }
                }
            }
            self.request_redraw();
        } else if self.compare_mode.is_none()
            && self.view.view_mode.is_page_view()
            && new_hover.is_none()
            && (self.deskew_bar.as_ref().is_some_and(|d| d.draw_guideline)
                || self.mouse_mode == MouseMode::OcrSnip)
        {
            if let Some(w) = self.window.as_ref() {
                w.set_cursor(CursorIcon::Crosshair);
            }
            if self.deskew_bar.as_ref().is_some_and(|d| d.guide_start.is_some() && d.guide_end.is_none()) {
                self.request_redraw();
            }
        } else if self.inspector_width_px(sf) > 0
            && (position.x as u32) >= self.canvas_right_px(win_w, sf)
            && (position.y as i32) >= top_bars_h as i32
            && (position.y as i32) < win_h.saturating_sub(status_bar_h) as i32
        {
            // Keep cursor inside the docked right inspector free from canvas hover effects.
            if self.grid.hovered_thumb.is_some() {
                self.grid.hovered_thumb = None;
                self.request_redraw();
            }
        } else if self.active_screen() == super::screen::ActiveScreen::Document
            && !self.is_markdown_tab()
            && !self.is_comic_tab()
            && self.compare_mode.is_none()
            && self.view.view_mode.is_page_view()
            && new_hover.is_none()
        {
            let dx_p = position.x - self.last_hover_probe_pos.0;
            let dy_p = position.y - self.last_hover_probe_pos.1;
            if dx_p * dx_p + dy_p * dy_p >= 16.0 {
                self.last_hover_probe_pos = (position.x, position.y);
                let new_link = self.resolve_link_at_screen_pos(position.x, position.y);
                let new_form = if new_link.is_none() && self.mouse_mode == MouseMode::Select {
                    self.screen_point_to_pdf_point(position.x, position.y).and_then(|(page_idx, pt_x, pt_y)| {
                        let doc = self.doc.as_ref()?;
                        let page = doc.pages().get(page_idx).ok()?;
                        PdfEngine::find_form_field_at_point(&page, pt_x.value, pt_y.value)
                            .map(|f| (page_idx, f.bounds))
                    })
                } else {
                    None
                };
                let form_changed = new_form != self.hovered_form_field;
                let link_changed = new_link != self.hovered_link;
                if link_changed || form_changed {
                    let is_interactive = new_link.is_some() || new_form.is_some();
                    self.hovered_link = new_link;
                    self.hovered_form_field = new_form;
                    if let Some(w) = self.window.as_ref() {
                        w.set_cursor(if is_interactive {
                            CursorIcon::Pointer
                        } else if self.mouse_mode == MouseMode::Hand {
                            CursorIcon::Grab
                        } else {
                            CursorIcon::Default
                        });
                    }
                    if form_changed {
                        self.request_redraw();
                    }
                }
            }
        } else if self.view.view_mode == ViewMode::ThumbnailGrid {
            let new_hover_thumb = self
                .hit_test_thumbnail(position.x, position.y, self.canvas_right_px(win_w, sf), sidebar_w, top_bars_h)
                .map(|(idx, _)| idx);
            if new_hover_thumb != self.grid.hovered_thumb {
                self.grid.hovered_thumb = new_hover_thumb;
                self.request_redraw();
            }
        }
    }

    pub(super) fn handle_window_mouse_input(&mut self, state: ElementState, button: MouseButton) {
        if self.handle_mouse_drag_releases(state, button) {
            return;
        }

        let (win_w, win_h, scale_factor, sidebar_w, menu_bar_h, tab_bar_h, top_bars_h, status_bar_h) =
            if let Some(w) = self.window.as_ref() {
                let sz = w.inner_size();
                let sf = self.effective_scale_factor(w.scale_factor());
                let mb_h = self.menu_bar_height_px(sf).min(sz.height.saturating_sub(48));
                let tb_h = self
                    .tab_bar_height_px(sf)
                    .min(sz.height.saturating_sub(mb_h + 24));
                let st_h = self
                    .status_bar_height_px(sf)
                    .min(sz.height.saturating_sub(mb_h + tb_h + 16));
                (
                    sz.width.max(1),
                    sz.height.max(1),
                    sf,
                    self.sidebar_width_px(sf).min(sz.width.saturating_sub(64)),
                    mb_h,
                    tb_h,
                    mb_h + tb_h,
                    st_h,
                )
            } else {
                (
                    1024,
                    1080,
                    1.0,
                    0,
                    MENU_BAR_HEIGHT_LOGICAL,
                    TAB_BAR_HEIGHT_LOGICAL,
                    MENU_BAR_HEIGHT_LOGICAL + TAB_BAR_HEIGHT_LOGICAL,
                    STATUS_BAR_HEIGHT_LOGICAL,
                )
            };

        // Borderless window outer-edge resize (Windows/Linux, non-maximized)
        if state == ElementState::Pressed && button == MouseButton::Left {
            if let Some(dir) = self.window_resize_direction_at_edge(
                self.cursor_pos.0,
                self.cursor_pos.1,
                win_w,
                win_h,
                scale_factor,
            ) {
                if let Some(w) = self.window.as_ref() {
                    let _ = w.drag_resize_window(dir);
                }
                return;
            }
        }


        // Screen Capture: finalize drag on Left release, or handle floating pill / new drag on Left press
        if button == MouseButton::Left && self.screen_capture.is_some() {
            if state == ElementState::Released {
                if let Some(cap) = self.screen_capture.as_mut() {
                    if cap.drag_start.is_some() {
                        let r = cap.active_drag_rect(win_w, win_h);
                        cap.drag_start = None;
                        cap.drag_cur = None;
                        if let Some((rx, ry, rw, rh)) = r {
                            if rw >= 6 && rh >= 6 {
                                cap.rect = Some((rx, ry, rw, rh));
                                cap.pending_grab = true;
                            } else {
                                cap.rect = None;
                            }
                        }
                        self.request_redraw();
                        return;
                    }
                }
            } else if state == ElementState::Pressed {
                let (mx, my) = self.cursor_pos;
                if let Some(hit) =
                    self.hit_test_screen_capture_pill(mx, my, win_w, win_h, scale_factor)
                {
                    self.execute_screen_capture_pill_hit(hit);
                    return;
                }
                let in_canvas = my >= top_bars_h as f64
                    && my < win_h.saturating_sub(status_bar_h) as f64;
                if self.mouse_mode == MouseMode::ScreenCapture && in_canvas {
                    if let Some(cap) = self.screen_capture.as_mut() {
                        cap.drag_start = Some((mx, my));
                        cap.drag_cur = Some((mx, my));
                        cap.rect = None;
                        cap.pixels.clear();
                        cap.pending_grab = false;
                    }
                    self.request_redraw();
                    return;
                }
            }
        }

        let ctx = MouseInputCtx {
            win_w,
            win_h,
            scale_factor,
            sidebar_w,
            menu_bar_h,
            tab_bar_h,
            top_bars_h,
            status_bar_h,
        };

        if self.handle_mouse_blocking_modals(state, button, ctx)
            || self.handle_mouse_popovers_and_menus(state, button, ctx)
            || self.handle_mouse_window_chrome(state, button, ctx)
            || self.handle_mouse_right_inspector(state, button, ctx)
            || self.handle_mouse_scrollbars_and_modes(state, button, ctx)
            || self.handle_mouse_left_sidebar(state, button, ctx)
            || self.handle_mouse_grid_and_comic(state, button, ctx)
        {
            return;
        }

        self.handle_mouse_pdf_canvas(state, button, ctx);
    }

    fn handle_mouse_right_inspector(&mut self, state: ElementState, button: MouseButton, ctx: MouseInputCtx) -> bool {
        let MouseInputCtx {
            win_w,
            win_h,
            scale_factor,
            top_bars_h,
            status_bar_h,
            ..
        } = ctx;
        if self.inspector_width_px(scale_factor) == 0 {
            return false;
        }
        let canvas_right = self.canvas_right_px(win_w, scale_factor);
        let content_bot = win_h.saturating_sub(status_bar_h);
        let inside = (self.cursor_pos.0 as u32) >= canvas_right
            && (self.cursor_pos.1 as i32) >= top_bars_h as i32
            && (self.cursor_pos.1 as i32) < content_bot as i32;
        if !inside {
            if state == ElementState::Pressed && self.is_inspector_text_focused() {
                self.blur_inspector_text_focus();
                self.request_redraw();
            }
            return false;
        }
        if state == ElementState::Pressed && button == MouseButton::Left {
            if let Some(hit) = self.hit_test_docubench_right_inspector(
                self.cursor_pos.0,
                self.cursor_pos.1,
                win_w,
                win_h,
                top_bars_h,
                status_bar_h,
                scale_factor,
            ) {
                self.execute_inspector_hit(hit);
            }
        }
        true
    }

    fn handle_mouse_drag_releases(&mut self, state: ElementState, button: MouseButton) -> bool {
        if state == ElementState::Released && self.is_distinct_epub_mode() && button == MouseButton::Left {
            if let Some((sx, sy)) = self.drag_start.take() {
                let dist = ((self.cursor_pos.0 - sx).powi(2) + (self.cursor_pos.1 - sy).powi(2)).sqrt();
                if dist < 4.0 && self.epub_selection_drag.is_some_and(|(a, b)| a == b) {
                    self.epub_selection_drag = None;
                    self.epub_selection_pill_rect = None;
                }
                self.request_redraw();
                return true;
            }
        }
        if state == ElementState::Released && self.scrollbar_drag {
            self.scrollbar_drag = false;
            self.request_redraw();
            return true;
        }
        if state == ElementState::Released && self.hscrollbar_drag {
            self.hscrollbar_drag = false;
            self.request_redraw();
            return true;
        }
        if state == ElementState::Released && self.epub_margin_slider_drag.is_some() {
            self.epub_margin_slider_drag = None;
            self.save_session_to_ini();
            self.request_redraw();
            return true;
        }
        if state == ElementState::Released && self.epub_scrubber_drag {
            self.epub_scrubber_drag = false;
            self.request_redraw();
            return true;
        }
        if state == ElementState::Released && self.comic.scrubber_drag {
            self.comic.scrubber_drag = false;
            self.request_redraw();
            return true;
        }
        if state == ElementState::Released && self.epub_sidebar_scrollbar_drag {
            self.epub_sidebar_scrollbar_drag = false;
            self.request_redraw();
            return true;
        }
        if state == ElementState::Released && self.md_split_drag {
            self.md_split_drag = false;
            self.request_redraw();
            return true;
        }
        if state == ElementState::Released && self.release_screen_drags() {
            return true;
        }
        if state == ElementState::Released && self.md_editor.as_ref().is_some_and(|e| e.dragging || e.scrollbar_drag) {
            if let Some(ref mut ed) = self.md_editor {
                ed.dragging = false;
                ed.scrollbar_drag = false;
            }
            self.request_redraw();
            return true;
        }
        if state == ElementState::Released && self.hand_pan_drag_last.is_some() {
            let comic_tap = self.is_comic_tab()
                && button == MouseButton::Left
                && self.comic.prefs.layout_mode != ComicLayoutMode::VerticalStrip
                && self
                    .drag_start
                    .as_ref()
                    .is_some_and(|&(sx, sy)| (self.cursor_pos.0 - sx).hypot(self.cursor_pos.1 - sy) < 6.0);
            self.hand_pan_drag_last = None;
            if let Some(w) = self.window.as_ref() {
                w.set_cursor(if self.mouse_mode == MouseMode::Hand {
                    CursorIcon::Grab
                } else {
                    CursorIcon::Default
                });
            }
            if !comic_tap {
                self.drag_start = None;
                self.request_redraw();
                return true;
            }
        }
        if state == ElementState::Released && self.deskew_bar.as_ref().is_some_and(|d| d.dragging_slider) {
            if let Some(ref mut d) = self.deskew_bar {
                d.dragging_slider = false;
            }
            self.request_redraw();
            return true;
        }

        false
    }

    fn handle_mouse_blocking_modals(&mut self, state: ElementState, button: MouseButton, ctx: MouseInputCtx) -> bool {
        let MouseInputCtx {
            win_w,
            win_h,
            scale_factor,
            sidebar_w,
            menu_bar_h,
            tab_bar_h,
            top_bars_h,
            status_bar_h,
        } = ctx;
        let _ = (win_w, win_h, scale_factor, sidebar_w, menu_bar_h, tab_bar_h, top_bars_h, status_bar_h);
        // Highest-priority modal: Unsaved Changes Confirmation Dialog
        if self.unsaved_changes_modal.is_some() {
            if state == ElementState::Pressed && button == MouseButton::Left {
                if let Some(hit) = self.hit_test_unsaved_modal(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    win_h,
                    scale_factor,
                ) {
                    self.handle_unsaved_modal_click(hit);
                }
            }
            return true;
        }

        // Top-priority modal: Guided Manual Duplex Pass 2 Confirmation
        if self.manual_duplex_wait.is_some() {
            if state == ElementState::Pressed && button == MouseButton::Left {
                if let Some(hit) = self.hit_test_manual_duplex_modal(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    win_h,
                    scale_factor,
                ) {
                    self.handle_manual_duplex_click(hit);
                }
            }
            return true;
        }

        // Document Properties & Privacy Scrubber modal
        if self.doc_props_modal.is_some() {
            if state == ElementState::Pressed && button == MouseButton::Left {
                match self.hit_test_doc_props_modal(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    win_h,
                    scale_factor,
                ) {
                    Some(hit) => self.handle_doc_props_click(hit),
                    None => {
                        self.doc_props_modal = None;
                        self.request_redraw();
                    }
                }
            }
            return true;
        }

        // Create PDF from Images modal
        if self.create_pdf_images_modal.is_some() {
            if state == ElementState::Pressed && button == MouseButton::Left {
                if let Some(hit) = self.hit_test_create_pdf_images_modal(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    win_h,
                    scale_factor,
                ) {
                    self.handle_create_pdf_images_click(hit);
                }
            }
            return true;
        }

        // Export Pages as Images modal
        if self.export_images_modal.is_some() {
            if state == ElementState::Pressed && button == MouseButton::Left {
                if let Some(hit) = self.hit_test_export_images_modal(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    win_h,
                    scale_factor,
                ) {
                    self.handle_export_images_click(hit);
                }
            }
            return true;
        }

        // Export PDF to Excel options modal
        if self.excel_export_modal.is_some() {
            if state == ElementState::Pressed && button == MouseButton::Left {
                match self.hit_test_excel_export_modal(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    win_h,
                    scale_factor,
                ) {
                    Some(hit) => self.handle_excel_export_click(hit),
                    None => {
                        self.excel_export_modal = None;
                        self.request_redraw();
                    }
                }
            }
            return true;
        }

        // Export Markdown modal
        if self.markdown_export_modal.is_some() {
            if state == ElementState::Pressed && button == MouseButton::Left {
                match self.hit_test_markdown_export_modal(
                    self.cursor_pos.0.round() as i32,
                    self.cursor_pos.1.round() as i32,
                    win_w,
                    win_h,
                    scale_factor,
                ) {
                    Some(hit) => self.handle_markdown_export_click(hit),
                    None => {
                        self.markdown_export_modal = None;
                        self.request_redraw();
                    }
                }
            }
            return true;
        }

        // Split to Single-Page PDFs modal
        if self.split_pages_modal.is_some() {
            if state == ElementState::Pressed && button == MouseButton::Left {
                match self.hit_test_split_pages_modal(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    win_h,
                    scale_factor,
                ) {
                    Some(hit) => self.handle_split_pages_click(hit),
                    None => {
                        self.split_pages_modal = None;
                        self.request_redraw();
                    }
                }
            }
            return true;
        }

        // Portable Sidecar OCR modal
        if self.ocr_modal.is_some() {
            if state == ElementState::Pressed && button == MouseButton::Left {
                match self.hit_test_ocr_modal(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    win_h,
                    scale_factor,
                ) {
                    Some(hit) => self.handle_ocr_click(hit),
                    None => {
                        if self.ocr_job.is_none() {
                            self.ocr_modal = None;
                            self.request_redraw();
                        }
                    }
                }
            }
            return true;
        }

        // Detailed Watermark modal
        if self.watermark_modal.is_some() {
            if state == ElementState::Pressed && button == MouseButton::Left {
                match self.hit_test_watermark_modal(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    win_h,
                    scale_factor,
                ) {
                    Some(hit) => self.handle_watermark_click(hit),
                    None => {
                        self.watermark_modal = None;
                        self.request_redraw();
                    }
                }
            }
            return true;
        }

        // Portable Stamp & Signature Manager modal (with Freehand Signature Pad drawing)
        if self.stamp_manager_modal.is_some() {
            if state == ElementState::Released && button == MouseButton::Left {
                if let Some(ref mut st) = self.stamp_manager_modal {
                    st.pad_drawing = false;
                }
                return true;
            }
            if state == ElementState::Pressed && button == MouseButton::Left {
                match self.hit_test_stamp_manager_modal(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    win_h,
                    scale_factor,
                ) {
                    Some(super::stamp_manager_modal::StampManagerHit::DrawPad) => {
                        self.append_signature_pad_point(
                            self.cursor_pos.0,
                            self.cursor_pos.1,
                            win_w,
                            win_h,
                            scale_factor,
                            true,
                        );
                    }
                    Some(hit) => self.handle_stamp_manager_click(hit),
                    None => {
                        self.stamp_manager_modal = None;
                        self.request_redraw();
                    }
                }
            }
            return true;
        }

        // Print Preview modal
        if self.print_preview.is_some() {
            if state == ElementState::Pressed && button == MouseButton::Left {
                match self.hit_test_print_preview(self.cursor_pos.0, self.cursor_pos.1, win_w, win_h, scale_factor) {
                    Some(hit) => self.handle_print_preview_click(hit),
                    None => self.close_print_preview(),
                }
            }
            return true;
        }

        // Combine Multiple PDFs modal
        if self.combine_modal.is_some() {
            if state == ElementState::Pressed && button == MouseButton::Left {
                if let Some(hit) = self.hit_test_combine_modal(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    win_h,
                    scale_factor,
                ) {
                    self.handle_combine_click(hit);
                }
            }
            return true;
        }

        // Header & Footer visual modal
        if self.header_footer_modal.is_some() {
            if state == ElementState::Pressed && button == MouseButton::Left {
                if let Some(hit) = self.hit_test_header_footer_modal(
                    self.cursor_pos.0.round() as i32,
                    self.cursor_pos.1.round() as i32,
                    win_w,
                    win_h,
                    scale_factor,
                ) {
                    self.handle_header_footer_click(hit);
                }
            }
            return true;
        }

        // Page Numbering visual modal
        if self.page_number_modal.is_some() {
            if state == ElementState::Pressed && button == MouseButton::Left {
                if let Some(hit) = self.hit_test_page_number_modal(
                    self.cursor_pos.0.round() as i32,
                    self.cursor_pos.1.round() as i32,
                    win_w,
                    win_h,
                    scale_factor,
                ) {
                    self.handle_page_number_click(hit);
                }
            }
            return true;
        }

        // Favorites Library modal (`File -> Favorites Library... (Ctrl+D)`)
        if self.favorites_modal.is_some() {
            if state == ElementState::Pressed && button == MouseButton::Left {
                self.handle_favorites_click(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    win_h,
                    scale_factor,
                );
            }
            return true;
        }

        // Built-in Step-by-Step User Guide modal (`Help -> User Guide (How to Use)`)
        if self.user_guide_modal.is_some() {
            if state == ElementState::Pressed && button == MouseButton::Left {
                match self.hit_test_user_guide_modal(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    win_h,
                    scale_factor,
                ) {
                    Some(hit) => self.handle_user_guide_click(hit),
                    None => self.close_user_guide_modal(),
                }
            }
            return true;
        }

        if self.dispatch_screen_modal_click(state, button, win_w, win_h, top_bars_h, scale_factor) {
            return true;
        }

        // Bookmark Import Format Guide modal (`Help -> Bookmark Import Format (.txt)`)
        if self.show_bookmark_format_overlay {
            if state == ElementState::Pressed && button == MouseButton::Left {
                match self.hit_test_bookmark_format_overlay(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    win_h,
                    scale_factor,
                ) {
                    Some(UiHit::BookmarkFormatSaveSample) => {
                        self.pending_dialog = Some(PendingDialog::SaveBookmarkSampleTxt);
                    }
                    Some(UiHit::BookmarkFormatClose) => {
                        self.show_bookmark_format_overlay = false;
                        self.request_redraw();
                    }
                    _ => {}
                }
            }
            return true;
        }

        // Help & About modals
        if self.show_help_overlay || self.show_about_overlay {
            if state == ElementState::Pressed {
                self.show_help_overlay = false;
                self.show_about_overlay = false;
                self.request_redraw();
            }
            return true;
        }

        // Preferences modal (Docubench)
        if self.show_preferences_modal {
            if state == ElementState::Pressed && button == MouseButton::Left {
                match self.hit_test_preferences_modal(self.cursor_pos.0, self.cursor_pos.1, win_w, win_h, scale_factor) {
                    Some(hit) => self.execute_preferences_hit(hit),
                    None => {
                        self.show_preferences_modal = false;
                        self.prefs_skin_dropdown_open = false;
                        self.prefs_scale_dropdown_open = false;
                        self.prefs_menubar_dropdown_open = false;
                        self.prefs_startup_dropdown_open = false;
                        self.request_redraw();
                    }
                }
            }
            return true;
        }

        // Customize Toolbar modal
        if self.show_customize_toolbar {
            if state == ElementState::Pressed && button == MouseButton::Left {
                match self.hit_test_customize_toolbar_modal(self.cursor_pos.0, self.cursor_pos.1, win_w, win_h, scale_factor) {
                    Some(hit) => self.handle_customize_toolbar_click(hit),
                    None => {
                        self.show_customize_toolbar = false;
                        self.request_redraw();
                    }
                }
            }
            return true;
        }

        false
    }

    fn handle_mouse_popovers_and_menus(&mut self, state: ElementState, button: MouseButton, ctx: MouseInputCtx) -> bool {
        let MouseInputCtx {
            win_w,
            win_h,
            scale_factor,
            sidebar_w,
            menu_bar_h,
            tab_bar_h,
            top_bars_h,
            status_bar_h,
        } = ctx;
        let _ = (win_w, win_h, scale_factor, sidebar_w, menu_bar_h, tab_bar_h, top_bars_h, status_bar_h);
        // 0a-appmenu. Docubench cascading `≡` App Menu popover
        if self.app_menu_open {
            if state == ElementState::Pressed && button == MouseButton::Left {
                if let Some(hit) = self.hit_test_docubench_app_menu(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    win_h,
                    menu_bar_h,
                    scale_factor,
                ) {
                    self.execute_app_menu_hit(hit);
                    return true;
                }
                self.app_menu_open = false;
                self.request_redraw();
                return true;
            }
            return true;
        }
        // 0a-uiscale. Docubench `UI 100%` popover (Scale + 3-way Skin dropdown)
        if self.show_ui_scale_popover {
            if state == ElementState::Pressed && button == MouseButton::Left {
                if let Some(hit) = self.hit_test_ui_scale_popover(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    menu_bar_h,
                    scale_factor,
                ) {
                    self.execute_ui_scale_popover_hit(hit);
                    return true;
                }
                self.show_ui_scale_popover = false;
                self.ui_scale_skin_dropdown_open = false;
                self.request_redraw();
                return true;
            }
            return true;
        }
        // 0a-row2pop. Docubench Row 2 anchored popover menus
        if self.active_row2_popover.is_some() {
            if state == ElementState::Pressed && button == MouseButton::Left {
                if let Some(opt_item) = self.hit_test_docubench_row2_popover(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    win_h,
                    menu_bar_h,
                    tab_bar_h,
                    scale_factor,
                ) {
                    if let Some(item) = opt_item {
                        self.execute_row2_popover_item(item, scale_factor);
                    }
                    return true;
                }
                let prev_pop = self.active_row2_popover;
                self.active_row2_popover = None;
                self.request_redraw();
                // Allow clicking directly on a Row 2 button to toggle/switch popovers cleanly
                if (self.cursor_pos.1 as i32) >= menu_bar_h as i32
                    && (self.cursor_pos.1 as i32) < top_bars_h as i32
                    && self.ui_skin.is_docubench()
                {
                    if let Some(act) = self.hit_test_docubench_row2(
                        self.cursor_pos.0,
                        self.cursor_pos.1,
                        win_w,
                        menu_bar_h,
                        tab_bar_h,
                        scale_factor,
                    ) {
                        if prev_pop.map(super::docubench_row2::popover_trigger_action) != Some(act) {
                            self.execute_docubench_row2_action(act, scale_factor);
                        }
                    }
                }
                return true;
            }
            return true;
        }
        // 0a. If a Top Menu dropdown is open, check if the user clicked an item or header
        if self.open_menu.is_some() {
            if state == ElementState::Pressed && button == MouseButton::Left {
                if let Some((cat, item_idx)) = self.hit_test_open_menu_dropdown(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    menu_bar_h,
                    scale_factor,
                ) {
                    self.execute_menu_item(cat, item_idx);
                    return true;
                }
                if let Some(clicked_cat) = self.hit_test_menu_bar_header(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    menu_bar_h,
                    scale_factor,
                ) {
                    if self.open_menu == Some(clicked_cat) {
                        self.open_menu = None;
                    } else {
                        self.open_menu = Some(clicked_cat);
                    }
                    self.request_redraw();
                    return true;
                }
                self.open_menu = None;
                self.request_redraw();
            }
            return true;
        }

        // 0a-tabctx. Right-click Tab Context Menu
        if self.tab_context_menu.is_some() {
            if state == ElementState::Pressed {
                if button == MouseButton::Left {
                    if let Some(hit) = self.hit_test_tab_context_menu(
                        self.cursor_pos.0,
                        self.cursor_pos.1,
                        win_w,
                        win_h,
                        scale_factor,
                    ) {
                        self.execute_tab_context_action(hit);
                    } else {
                        self.tab_context_menu = None;
                        self.request_redraw();
                    }
                    return true;
                } else if button == MouseButton::Right {
                    self.tab_context_menu = None;
                    self.request_redraw();
                }
            } else {
                return true;
            }
        }

        // 0a-annotctx. Right-click Annotation Inspector Context Menu
        if self.annot_context_menu.is_some() {
            if state == ElementState::Pressed {
                if button == MouseButton::Left {
                    if let Some(hit) = self.hit_test_annot_context_menu(
                        self.cursor_pos.0,
                        self.cursor_pos.1,
                        win_w,
                        win_h,
                        scale_factor,
                    ) {
                        self.handle_annot_context_click(hit);
                    } else {
                        self.annot_context_menu = None;
                        self.request_redraw();
                    }
                    return true;
                } else if button == MouseButton::Right {
                    self.annot_context_menu = None;
                    self.request_redraw();
                }
            } else {
                return true;
            }
        }

        // 0a-notepop. Multi-line Sticky Note Reader Popover (Edit / Delete / Close)
        if self.active_note_popover.is_some() && state == ElementState::Pressed && button == MouseButton::Left {
            if let Some(hit) = self.hit_test_note_popover(
                self.cursor_pos.0,
                self.cursor_pos.1,
                win_w,
                win_h,
                scale_factor,
            ) {
                self.handle_note_popover_click(hit);
                return true;
            }
        }

        // 0a-tablist. All-Tabs Overflow Dropdown Popover (`▾`)
        if self.show_tab_list_popover && state == ElementState::Pressed && button == MouseButton::Left {
            if let Some(hit) = self.hit_test_tab_list_popover(
                self.cursor_pos.0,
                self.cursor_pos.1,
                win_w,
                win_h,
                top_bars_h,
                scale_factor,
            ) {
                match hit {
                    TabListHit::SwitchTab(idx) => {
                        self.switch_to_tab(idx);
                    }
                    TabListHit::CloseTab(idx) => {
                        let _ = self.request_close_action(
                            super::doc_props_modal::PendingCloseAction::CloseTab(idx),
                        );
                    }
                    TabListHit::CloseOthers => {
                        let _ = self.request_close_action(
                            super::doc_props_modal::PendingCloseAction::CloseOtherTabs(
                                self.active_tab,
                            ),
                        );
                    }
                    TabListHit::CloseAll => {
                        let _ = self.request_close_action(
                            super::doc_props_modal::PendingCloseAction::CloseAllTabs,
                        );
                    }
                    TabListHit::InsidePopover => {}
                }
                return true;
            }
            let clicking_toggle = if self.ui_skin.is_docubench() {
                (self.cursor_pos.1 as i32) < menu_bar_h as i32
                    && self.hit_test_docubench_row1(
                        self.cursor_pos.0,
                        self.cursor_pos.1,
                        win_w,
                        menu_bar_h,
                        scale_factor,
                    ) == Some(super::docubench_chrome::DocubenchRow1Hit::TabListToggle)
            } else {
                (self.cursor_pos.1 as i32) >= menu_bar_h as i32
                    && (self.cursor_pos.1 as i32) < top_bars_h as i32
                    && self.hit_test_tab_bar(
                        self.cursor_pos.0,
                        self.cursor_pos.1,
                        win_w,
                        menu_bar_h,
                        tab_bar_h,
                        scale_factor,
                    ) == Some(TabBarHit::TabListToggle)
            };
            if !clicking_toggle {
                self.show_tab_list_popover = false;
                self.request_redraw();
                return true;
            }
        }

        // 0a-thumbctx. Thumbnail Grid Right-Click Context Menu
        if self.grid.context_menu.is_some() && self.view.view_mode == ViewMode::ThumbnailGrid {
            if state == ElementState::Pressed {
                if button == MouseButton::Left {
                    if let Some(hit) = self.hit_test_thumb_context_menu(
                        self.cursor_pos.0,
                        self.cursor_pos.1,
                        win_w,
                        win_h,
                        scale_factor,
                    ) {
                        self.handle_thumb_context_click(hit);
                    } else {
                        self.grid.context_menu = None;
                        self.request_redraw();
                    }
                    return true;
                } else if button == MouseButton::Right {
                    self.grid.context_menu = None;
                    self.request_redraw();
                }
            } else {
                return true;
            }
        }

        // 0a0. Reading Mode picker popover clicks
        if self.show_reading_mode_popover && state == ElementState::Pressed && button == MouseButton::Left {
            if let Some(opt_mode) = self.hit_test_reading_mode_popover(
                self.cursor_pos.0,
                self.cursor_pos.1,
                win_w,
                win_h,
                status_bar_h,
                scale_factor,
            ) {
                if let Some(mode) = opt_mode {
                    self.show_reading_mode_popover = false;
                    self.set_reading_filter(mode);
                }
                return true;
            }
            let clicking_toggle = status_bar_h > 0
                && (self.cursor_pos.1 as i32) >= win_h.saturating_sub(status_bar_h) as i32
                && self.hit_test_bottom_bar(self.cursor_pos.0, self.cursor_pos.1, win_w, win_h, status_bar_h, scale_factor)
                    == Some(super::bottom_bar::BottomBarAction::ReadingFilter);
            if !clicking_toggle {
                self.show_reading_mode_popover = false;
                self.request_redraw();
            }
        }

        // 0a0b. Scroll Mode picker popover clicks
        if self.show_scroll_mode_popover && state == ElementState::Pressed && button == MouseButton::Left {
            if let Some(opt_mode) = self.hit_test_scroll_mode_popover(
                self.cursor_pos.0,
                self.cursor_pos.1,
                win_w,
                win_h,
                status_bar_h,
                scale_factor,
            ) {
                if let Some(choice) = opt_mode {
                    self.apply_page_flow_choice(choice);
                }
                return true;
            }
            let clicking_toggle = status_bar_h > 0
                && (self.cursor_pos.1 as i32) >= win_h.saturating_sub(status_bar_h) as i32
                && self.hit_test_bottom_bar(self.cursor_pos.0, self.cursor_pos.1, win_w, win_h, status_bar_h, scale_factor)
                    == Some(super::bottom_bar::BottomBarAction::Continuous);
            if !clicking_toggle {
                self.show_scroll_mode_popover = false;
                self.request_redraw();
            }
        }

        // 0a0c. Distinct EPUB/MD/LaTeX Aa Typography popover, Book Info popover & Selection pill clicks
        if self.is_markdown_tab() && state == ElementState::Pressed && button == MouseButton::Left {
            if self.show_aa_popover {
                if let Some(hit) = self.hit_test_aa_popover(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    win_h,
                    status_bar_h,
                    scale_factor,
                ) {
                    if let super::book_ui::AaPopoverHit::MarginPartSlider(part, _) = hit {
                        self.epub_margin_slider_drag = Some(part);
                    }
                    self.handle_aa_popover_click(hit);
                    return true;
                }
                let clicking_aa = status_bar_h > 0
                    && (self.cursor_pos.1 as i32) >= win_h.saturating_sub(status_bar_h) as i32
                    && (if self.is_distinct_epub_mode() {
                        self.hit_test_distinct_epub_bottom_bar(
                            self.cursor_pos.0,
                            self.cursor_pos.1,
                            win_w,
                            win_h,
                            status_bar_h,
                            scale_factor,
                        ) == Some(super::book_ui::EpubBottomHit::ToggleAa)
                    } else {
                        self.hit_test_bottom_bar(
                            self.cursor_pos.0,
                            self.cursor_pos.1,
                            win_w,
                            win_h,
                            status_bar_h,
                            scale_factor,
                        ) == Some(super::bottom_bar::BottomBarAction::AaTypography)
                    });
                let clicking_aa_row2 = self.ui_skin.is_docubench()
                    && matches!(
                        self.hit_test_docubench_row2(
                            self.cursor_pos.0,
                            self.cursor_pos.1,
                            win_w,
                            menu_bar_h,
                            tab_bar_h,
                            scale_factor,
                        ),
                        Some(super::docubench_row2::Row2Action::EpubAa | super::docubench_row2::Row2Action::WordAa)
                    );
                if !clicking_aa && !clicking_aa_row2 {
                    self.show_aa_popover = false;
                    self.epub_font_dropdown.close();
                    self.aa_margins_submenu = false;
                    self.request_redraw();
                }
            }
            if self.is_distinct_epub_mode() && self.book_info_popover {
                if let Some(hit) = self.hit_test_book_info_popover(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    sidebar_w,
                    top_bars_h,
                    win_w,
                    win_h,
                    scale_factor,
                ) {
                    if hit == super::book_ui::BookInfoPopoverHit::Close {
                        self.book_info_popover = false;
                        self.request_redraw();
                    }
                    return true;
                }
                self.book_info_popover = false;
                self.request_redraw();
            }
            if self.is_distinct_epub_mode() && self.epub_selection_pill_rect.is_some() {
                if let Some(hit) = self.hit_test_epub_selection_pill(self.cursor_pos.0, self.cursor_pos.1, scale_factor) {
                    self.handle_epub_selection_pill_click(hit);
                    return true;
                }
            }
        }

        // 0a1. Session Notification Board popover clicks
        if self.show_notifications && state == ElementState::Pressed && button == MouseButton::Left {
            if let Some(on_clear) = self.hit_test_notification_board(
                self.cursor_pos.0,
                self.cursor_pos.1,
                win_w,
                win_h,
                status_bar_h,
                scale_factor,
            ) {
                if on_clear {
                    self.notifications.clear();
                    self.last_recorded_notice = None;
                    self.status_notice = None;
                    self.request_redraw();
                }
                return true;
            }
            // Clicking outside closes the notification board unless clicking its toggle button itself
            let clicking_toggle = status_bar_h > 0
                && (self.cursor_pos.1 as i32) >= win_h.saturating_sub(status_bar_h) as i32
                && self.hit_test_bottom_bar(self.cursor_pos.0, self.cursor_pos.1, win_w, win_h, status_bar_h, scale_factor)
                    == Some(super::bottom_bar::BottomBarAction::NotificationBoard);
            if !clicking_toggle {
                self.show_notifications = false;
                self.request_redraw();
            }
        }

        // 0a2. Active input overlay card / Batch Optimize modal / Floating Search pill clicks
        let is_inline_welcome_restore =
            matches!(self.input_mode, InputMode::RestoreSessionPrompt { .. })
                && self.active_screen() == super::screen::ActiveScreen::ClassicLanding;
        if (self.input_mode != InputMode::Normal && !is_inline_welcome_restore)
            || self.batch_optimize.is_some()
        {
            if state == ElementState::Pressed && button == MouseButton::Left {
                if let Some(oh) = self.hit_test_active_input_overlay(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    top_bars_h,
                    scale_factor,
                ) {
                    if matches!(self.input_mode, InputMode::SearchText { .. })
                        && oh == super::overlays::OverlayHit::InsideModal
                    {
                        self.search.bar_focused = true;
                        self.request_redraw();
                        return true;
                    }
                    self.handle_overlay_click(oh);
                    return true;
                } else if matches!(self.input_mode, InputMode::SearchText { .. }) {
                    let in_search_sidebar = self.uses_docubench_search_sidebar()
                        && self.show_bookmarks
                        && self.left_sidebar_panel == super::left_rail::LeftSidebarPanel::Search
                        && (self.cursor_pos.0 as u32) >= self.left_rail_width_px(scale_factor)
                        && (self.cursor_pos.0 as u32) < sidebar_w
                        && (self.cursor_pos.1 as i32) >= top_bars_h as i32
                        && (self.cursor_pos.1 as i32) < win_h.saturating_sub(status_bar_h) as i32;
                    if !in_search_sidebar && self.search.bar_focused {
                        self.search.bar_focused = false;
                        self.request_redraw();
                    }
                } else if self
                    .hit_test_window_control(
                        self.cursor_pos.0,
                        self.cursor_pos.1,
                        win_w,
                        menu_bar_h,
                        scale_factor,
                    )
                    .is_none()
                {
                    // Blocking prompt card (Jump, ConfirmExternalUrl, Optimize, etc.):
                    // never leak clicks outside the card to menus, tabs, or canvas,
                    // while still allowing Minimize / Maximize / Close titlebar buttons.
                    return true;
                }
            } else if state == ElementState::Pressed
                && (!matches!(self.input_mode, InputMode::SearchText { .. })
                    || self.batch_optimize.is_some())
            {
                // Consume Right / Middle clicks so they never leak to tab context menus or canvas.
                return true;
            }
        }

        // Always release active chrome/canvas drags on Left button release, even if the cursor
        // moved onto the top bar, tab bar, or status bar before releasing.
        if state == ElementState::Released && button == MouseButton::Left {
            let had_drag = self.scrollbar_drag
                || self.hscrollbar_drag
                || self.hand_pan_drag_last.is_some();
            if had_drag && ((self.cursor_pos.1 as i32) < menu_bar_h as i32 || (self.cursor_pos.1 as i32) >= win_h.saturating_sub(status_bar_h) as i32) {
                self.scrollbar_drag = false;
                self.hscrollbar_drag = false;
                self.hand_pan_drag_last = None;
                self.request_redraw();
                return true;
            }
        }

        false
    }

    fn handle_mouse_window_chrome(&mut self, state: ElementState, button: MouseButton, ctx: MouseInputCtx) -> bool {
        let MouseInputCtx {
            win_w,
            win_h,
            scale_factor,
            sidebar_w,
            menu_bar_h,
            tab_bar_h,
            top_bars_h,
            status_bar_h,
        } = ctx;
        let _ = (win_w, win_h, scale_factor, sidebar_w, menu_bar_h, tab_bar_h, top_bars_h, status_bar_h);
        // 0b. Unified Top Bar clicks (Brand + Menus + Inline Toolbar + Window Controls + Drag)
        if (self.cursor_pos.1 as i32) < menu_bar_h as i32 {
            if state == ElementState::Pressed && button == MouseButton::Left {
                if let Some(wc) = self.hit_test_window_control(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    menu_bar_h,
                    scale_factor,
                ) {
                    match wc {
                        WindowControlAction::Minimize => {
                            if let Some(w) = self.window.as_ref() {
                                w.set_minimized(true);
                            }
                        }
                        WindowControlAction::MaximizeRestore => {
                            if let Some(w) = self.window.as_ref() {
                                w.set_maximized(!w.is_maximized());
                            }
                            self.invalidate_page_caches();
                            self.request_redraw();
                        }
                        WindowControlAction::Close => {
                            if self.request_close_action(
                                super::doc_props_modal::PendingCloseAction::ExitApp,
                            ) {
                                self.pending_app_exit = true;
                            }
                        }
                    }
                    return true;
                }
                if self.ui_skin.is_docubench() {
                    if let Some(rh) = self.hit_test_docubench_row1(
                        self.cursor_pos.0,
                        self.cursor_pos.1,
                        win_w,
                        menu_bar_h,
                        scale_factor,
                    ) {
                        self.handle_docubench_row1_click(rh);
                        return true;
                    }
                    // Empty Row 1 space: double-click maximizes; single drag moves window
                    let now = std::time::Instant::now();
                    let is_double = self
                        .last_titlebar_click
                        .is_some_and(|prev| now.duration_since(prev).as_millis() <= 400);
                    if is_double {
                        self.last_titlebar_click = None;
                        if let Some(w) = self.window.as_ref() {
                            w.set_maximized(!w.is_maximized());
                        }
                        self.invalidate_page_caches();
                        self.request_redraw();
                    } else {
                        self.last_titlebar_click = Some(now);
                        if let Some(w) = self.window.as_ref() {
                            let _ = w.drag_window();
                        }
                    }
                    return true;
                }
                if self.hit_test_app_logo(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    menu_bar_h,
                    scale_factor,
                ) {
                    self.open_menu = None;
                    self.showing_today_tab = false;
                    self.showing_quran_tab = false;
                    self.showing_landing_tab = true;
                    if self.should_show_quran_landing() {
                        self.ensure_quran_loaded();
                    }
                    self.update_title_bar();
                    self.request_redraw();
                    return true;
                }
                if let Some(cat) = self.hit_test_menu_bar_header(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    menu_bar_h,
                    scale_factor,
                ) {
                    self.open_menu = Some(cat);
                    self.request_redraw();
                    return true;
                }
                let tb_x = self.toolbar_start_x(scale_factor);
                if let Some(action) = self.hit_test_inline_toolbar(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    tb_x,
                    win_w,
                    menu_bar_h,
                    scale_factor,
                ) {
                    self.execute_toolbar_action(action);
                    return true;
                }
                // Empty titlebar space: double-click toggles maximize; single drag moves window
                let now = std::time::Instant::now();
                let is_double = self
                    .last_titlebar_click
                    .is_some_and(|prev| now.duration_since(prev).as_millis() <= 400);
                if is_double {
                    self.last_titlebar_click = None;
                    if let Some(w) = self.window.as_ref() {
                        w.set_maximized(!w.is_maximized());
                    }
                    self.invalidate_page_caches();
                    self.request_redraw();
                } else {
                    self.last_titlebar_click = Some(now);
                    if let Some(w) = self.window.as_ref() {
                        let _ = w.drag_window();
                    }
                }
            } else if state == ElementState::Pressed
                && button == MouseButton::Right
                && self.ui_skin.is_docubench()
                && !self.tabs.is_empty()
            {
                if let Some(
                    super::docubench_chrome::DocubenchRow1Hit::Tab(idx)
                    | super::docubench_chrome::DocubenchRow1Hit::TabFavorite(idx)
                    | super::docubench_chrome::DocubenchRow1Hit::TabClose(idx),
                ) = self.hit_test_docubench_row1(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    menu_bar_h,
                    scale_factor,
                ) {
                    self.show_tab_list_popover = false;
                    self.tab_context_menu = Some((
                        idx,
                        self.cursor_pos.0.round() as i32,
                        self.cursor_pos.1.round() as i32,
                    ));
                    self.request_redraw();
                }
            }
            return true;
        }

        // 0c. Multi-Tab Bar (Classic/Distinct) or Contextual Row 2 (Docubench) (`menu_bar_h .. top_bars_h`)
        if (self.cursor_pos.1 as i32) < top_bars_h as i32 {
            if self.ui_skin.is_docubench() {
                if state == ElementState::Pressed && button == MouseButton::Left {
                    if let Some(action) = self.hit_test_docubench_row2(
                        self.cursor_pos.0,
                        self.cursor_pos.1,
                        win_w,
                        menu_bar_h,
                        tab_bar_h,
                        scale_factor,
                    ) {
                        self.execute_docubench_row2_action(action, scale_factor);
                    }
                }
                return true;
            }
            if state == ElementState::Pressed && button == MouseButton::Left {
                if let Some(hit) = self.hit_test_tab_bar(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    menu_bar_h,
                    tab_bar_h,
                    scale_factor,
                ) {
                    match hit {
                        TabBarHit::TodayTab => {
                            self.showing_today_tab = true;
                            self.showing_quran_tab = false;
                            self.showing_landing_tab = false;
                            self.drop_quran_if_unused();
                            self.show_tab_list_popover = false;
                            self.tab_context_menu = None;
                            self.request_redraw();
                        }
                        TabBarHit::QuranTab => {
                            self.showing_today_tab = false;
                            self.showing_quran_tab = true;
                            self.showing_landing_tab = false;
                            self.ensure_quran_loaded();
                            self.show_tab_list_popover = false;
                            self.tab_context_menu = None;
                            self.request_redraw();
                        }
                        TabBarHit::ScrollLeft => {
                            self.scroll_tab_strip(-1);
                        }
                        TabBarHit::ScrollRight => {
                            self.scroll_tab_strip(1);
                        }
                        TabBarHit::SwitchTab(idx) => {
                            self.switch_to_tab(idx);
                        }
                        TabBarHit::FavoriteTab(idx) => {
                            if idx != self.active_tab && idx < self.tabs.len() {
                                self.switch_to_tab(idx);
                            }
                            self.open_favorites_modal();
                        }
                        TabBarHit::CloseTab(idx) => {
                            if !self.tabs.is_empty() {
                                let _ = self.request_close_action(
                                    super::doc_props_modal::PendingCloseAction::CloseTab(idx),
                                );
                            }
                        }
                        TabBarHit::NewTab => {
                            self.showing_today_tab = false;
                            self.showing_quran_tab = false;
                            self.showing_landing_tab = true;
                            if self.should_show_quran_landing() {
                                self.ensure_quran_loaded();
                            }
                            self.show_tab_list_popover = false;
                            self.tab_context_menu = None;
                            self.request_redraw();
                        }
                        TabBarHit::TabListToggle => {
                            self.show_tab_list_popover = !self.show_tab_list_popover;
                            self.tab_list_scroll = 0;
                            self.tab_context_menu = None;
                            self.request_redraw();
                        }
                    }
                }
            } else if state == ElementState::Pressed && button == MouseButton::Right {
                if !self.tabs.is_empty() {
                    if let Some(TabBarHit::SwitchTab(idx) | TabBarHit::FavoriteTab(idx) | TabBarHit::CloseTab(idx)) =
                        self.hit_test_tab_bar(
                            self.cursor_pos.0,
                            self.cursor_pos.1,
                            win_w,
                            menu_bar_h,
                            tab_bar_h,
                            scale_factor,
                        )
                    {
                        self.show_tab_list_popover = false;
                        self.tab_context_menu = Some((
                            idx,
                            self.cursor_pos.0.round() as i32,
                            self.cursor_pos.1.round() as i32,
                        ));
                        self.request_redraw();
                    }
                }
            }
            return true;
        }

        // 0c2. Bottom View Bar clicks (`win_h - status_bar_h .. win_h`)
        if status_bar_h > 0
            && (self.cursor_pos.1 as i32) >= win_h.saturating_sub(status_bar_h) as i32
        {
            if state == ElementState::Pressed && button == MouseButton::Left {
                if self.is_distinct_epub_mode() {
                    if let Some(hit) = self.hit_test_distinct_epub_bottom_bar(
                        self.cursor_pos.0,
                        self.cursor_pos.1,
                        win_w,
                        win_h,
                        status_bar_h,
                        scale_factor,
                    ) {
                        if matches!(hit, super::book_ui::EpubBottomHit::Scrubber(_)) {
                            self.epub_scrubber_drag = true;
                            self.handle_distinct_epub_bottom_click(hit, win_w, win_h, scale_factor);
                            self.page_turn_anim = None;
                        } else {
                            self.handle_distinct_epub_bottom_click(hit, win_w, win_h, scale_factor);
                        }
                    }
                } else if self.is_distinct_comic_mode() {
                    if let Some(hit) = self.hit_test_distinct_comic_bottom_bar(
                        self.cursor_pos.0,
                        self.cursor_pos.1,
                        win_w,
                        win_h,
                        status_bar_h,
                        scale_factor,
                    ) {
                        if matches!(hit, ComicBottomHit::Scrubber(_)) {
                            self.comic.scrubber_drag = true;
                        }
                        self.handle_distinct_comic_bottom_click(hit, win_w, win_h, scale_factor);
                    }
                } else if let Some(action) = self.hit_test_bottom_bar(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    win_h,
                    status_bar_h,
                    scale_factor,
                ) {
                    self.execute_bottom_bar_action(action);
                }
            }
            return true;
        }

        // 0d. Leftmost Format Drawer Rail (Classic/Distinct) or 34px Nav Rail (Docubench) clicks
        let rail_w = self.left_rail_width_px(scale_factor);
        let content_bot = win_h.saturating_sub(status_bar_h);
        if rail_w > 0
            && (self.cursor_pos.0 as u32) < rail_w
            && (self.cursor_pos.1 as i32) >= top_bars_h as i32
            && (self.cursor_pos.1 as i32) < content_bot as i32
        {
            if state == ElementState::Pressed && button == MouseButton::Left {
                if self.ui_skin.is_docubench() {
                    if let Some(panel) = self.hit_test_docubench_left_rail(
                        self.cursor_pos.0,
                        self.cursor_pos.1,
                        top_bars_h,
                        content_bot,
                        scale_factor,
                    ) {
                        self.toggle_or_switch_left_rail_panel(panel);
                    }
                } else if let Some(filter) = self.hit_test_format_drawer_rail(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    content_bot,
                    top_bars_h,
                    scale_factor,
                ) {
                    self.set_tab_format_filter(filter);
                }
            }
            return true;
        }

        // 0d0. Pinned Today Tab or Welcome / Quran Landing Screen clicks
        if self.dispatch_screen_click(
            state,
            button,
            win_w,
            win_h,
            top_bars_h,
            status_bar_h,
            scale_factor,
        ) {
            return true;
        }

        false
    }

    fn handle_mouse_scrollbars_and_modes(&mut self, state: ElementState, button: MouseButton, ctx: MouseInputCtx) -> bool {
        let MouseInputCtx {
            win_w,
            win_h,
            scale_factor,
            sidebar_w,
            menu_bar_h,
            tab_bar_h,
            top_bars_h,
            status_bar_h,
        } = ctx;
        let _ = (win_w, win_h, scale_factor, sidebar_w, menu_bar_h, tab_bar_h, top_bars_h, status_bar_h);
        // 0d0b. Thin overlay Horizontal & Vertical Scrollbars (work in both Normal Window & Compare Window)
        if state == ElementState::Pressed && button == MouseButton::Left {
            let ix = self.cursor_pos.0.round() as i32;
            let iy = self.cursor_pos.1.round() as i32;
            if let Some((tx, ty, tw, th, _, _)) = self.horizontal_scrollbar_geometry(
                win_w,
                win_h,
                status_bar_h,
                scale_factor,
            ) {
                if ix >= tx && ix < tx + tw as i32 && iy >= ty - 4 && iy <= ty + th as i32 + 4 {
                    self.hscrollbar_drag = true;
                    self.scroll_to_hscrollbar_x(
                        self.cursor_pos.0,
                        win_w,
                        win_h,
                        status_bar_h,
                        scale_factor,
                    );
                    return true;
                }
            }
            if let Some((tx, ty, tw, th, _, _)) = self.vertical_scrollbar_geometry(
                win_w,
                win_h,
                top_bars_h,
                status_bar_h,
                scale_factor,
            ) {
                if ix >= tx - 4 && ix <= tx + tw as i32 + 4 && iy >= ty && iy < ty + th as i32 {
                    self.scrollbar_drag = true;
                    self.scroll_to_scrollbar_y(
                        self.cursor_pos.1,
                        win_w,
                        win_h,
                        top_bars_h,
                        status_bar_h,
                        scale_factor,
                    );
                    return true;
                }
            }
        }

        // 0d1. Side-by-Side Compare Mode top control bar + synced drag-to-pan
        if self.compare_mode.is_some() {
            if state == ElementState::Released && button == MouseButton::Left {
                if let Some(ref mut cmp) = self.compare_mode {
                    cmp.pan_drag_last = None;
                }
                if let Some(w) = self.window.as_ref() {
                    let grab = self.mouse_mode == MouseMode::Hand
                        || self.compare_mode.as_ref().is_some_and(|c| c.max_pan_x > 1.0 || c.max_scroll_y > 1.0);
                    w.set_cursor(if grab { CursorIcon::Grab } else { CursorIcon::Default });
                }
                return true;
            }
            if state == ElementState::Pressed && button == MouseButton::Left {
                if let Some(hit) = self.hit_test_compare_bar(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    sidebar_w,
                    top_bars_h,
                    scale_factor,
                ) {
                    self.handle_compare_bar_click(hit);
                    return true;
                }
                if !(self.show_bookmarks && (self.cursor_pos.0 as u32) < sidebar_w) {
                    if let Some(ref mut cmp) = self.compare_mode {
                        cmp.pan_drag_last = Some(self.cursor_pos);
                    }
                    if let Some(w) = self.window.as_ref() {
                        w.set_cursor(CursorIcon::Grabbing);
                    }
                    return true;
                }
            }
            // Allow clicking Bookmark Sidebar during Compare Mode, otherwise ignore canvas clicks
            if !(self.show_bookmarks && (self.cursor_pos.0 as u32) < sidebar_w) {
                return true;
            }
        }

        // 0d1a. Lightweight Matrix Page Deskew bar + Draw Guideline canvas interaction
        if self.deskew_bar.is_some() && self.view.view_mode.is_page_view() {
            if state == ElementState::Pressed && button == MouseButton::Left {
                if let Some(hit) = self.hit_test_deskew_bar(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    sidebar_w,
                    top_bars_h,
                    scale_factor,
                ) {
                    self.handle_deskew_bar_click(
                        hit,
                        self.cursor_pos.0,
                        win_w,
                        sidebar_w,
                        top_bars_h,
                        scale_factor,
                    );
                    return true;
                }
            }
            let on_canvas = self.cursor_pos.0 >= sidebar_w as f64
                && self.cursor_pos.0 < self.canvas_right_px(win_w, scale_factor) as f64
                && self.cursor_pos.1 >= (top_bars_h + self.deskew_bar_height_px(scale_factor)) as f64
                && self.cursor_pos.1 < win_h.saturating_sub(status_bar_h) as f64;
            if button == MouseButton::Left
                && on_canvas
                && self.deskew_bar.as_ref().is_some_and(|d| d.draw_guideline)
            {
                match state {
                    ElementState::Pressed => {
                        let second_click_p1 = self.deskew_bar.as_ref().and_then(|d| {
                            if !d.guide_dragging && d.guide_end.is_none() {
                                d.guide_start
                            } else {
                                None
                            }
                        });
                        if let Some(p1) = second_click_p1 {
                            self.commit_deskew_guideline(p1, self.cursor_pos);
                        } else if let Some(ref mut d) = self.deskew_bar {
                            d.focus = super::deskew::DeskewTextFocus::None;
                            d.guide_start = Some(self.cursor_pos);
                            d.guide_end = None;
                            d.guide_dragging = true;
                            self.request_redraw();
                        }
                        return true;
                    }
                    ElementState::Released => {
                        let drag_p1 = self.deskew_bar.as_ref().and_then(|d| {
                            if d.guide_dragging { d.guide_start } else { None }
                        });
                        if let Some(p1) = drag_p1 {
                            let dist = (self.cursor_pos.0 - p1.0).hypot(self.cursor_pos.1 - p1.1);
                            if dist >= 6.0 {
                                self.commit_deskew_guideline(p1, self.cursor_pos);
                            } else if let Some(ref mut d) = self.deskew_bar {
                                // Stay waiting for second click in two-click mode
                                d.guide_dragging = false;
                                self.request_redraw();
                            }
                            return true;
                        }
                    }
                }
            }
        }

        // 0d1b. Quick Measure / Ruler floating bar clicks
        if self.mouse_mode == MouseMode::Measure && self.view.view_mode.is_page_view() {
            if state == ElementState::Pressed && button == MouseButton::Left {
                if let Some(hit) = self.hit_test_measure_bar(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    sidebar_w,
                    top_bars_h,
                    scale_factor,
                ) {
                    self.handle_measure_bar_click(hit);
                    return true;
                }
            }
        }

        // 0d2. Markdown Reader View controls, links & live editor clicks
        if self.is_markdown_tab() {
            if state == ElementState::Pressed && button == MouseButton::Left {
                if let Some((hx, hy, hw, hh)) = self.md_editor_header_rect(sidebar_w, top_bars_h, win_w, win_h, status_bar_h, scale_factor) {
                    if let Some(act) = super::text_editor::hit_test_editor_header(
                        self.cursor_pos.0,
                        self.cursor_pos.1,
                        hx,
                        hy,
                        hw,
                        hh,
                        self.active_editor_syntax(),
                        self.md_editor_mode,
                        false,
                        scale_factor,
                    ) {
                        let (ew, eh) = self
                            .md_editor_rect(sidebar_w, top_bars_h, win_w, win_h, status_bar_h, scale_factor)
                            .map(|(_, _, w_px, h_px)| (w_px, h_px as f32))
                            .unwrap_or((hw, 400.0));
                        self.handle_editor_bar_action(act, ew, eh, scale_factor);
                        return true;
                    }
                }
                if let Some(div_x) = self.md_split_divider_x(sidebar_w, win_w) {
                    let px = self.cursor_pos.0.round() as i32;
                    let py = self.cursor_pos.1.round() as i32;
                    if (px - div_x).abs() <= 4 && py >= top_bars_h as i32 && py < (win_h.saturating_sub(status_bar_h)) as i32 {
                        let now = Instant::now();
                        if self.md_split_last_click.is_some_and(|t| now.duration_since(t) <= Duration::from_millis(350)) {
                            self.md_split_ratio = 0.50;
                            self.md_split_last_click = None;
                            self.md_split_drag = false;
                            self.md_layout = None;
                            self.request_redraw();
                        } else {
                            self.md_split_last_click = Some(now);
                            self.md_split_drag = true;
                        }
                        return true;
                    }
                }
                if let Some(hit) = self.hit_test_markdown_view(self.cursor_pos.0, self.cursor_pos.1) {
                    self.handle_markdown_click(hit);
                    return true;
                }
                if let Some((ex, ey, ew, eh)) = self.md_editor_rect(sidebar_w, top_bars_h, win_w, win_h, status_bar_h, scale_factor) {
                    let px = self.cursor_pos.0.round() as i32;
                    let py = self.cursor_pos.1.round() as i32;
                    if px >= ex && px < ex + ew as i32 && py >= ey && py < ey + eh as i32 {
                        self.ensure_md_editor_initialized();
                        let shift = self.shift_pressed;
                        let zoom = self.view.zoom_level;
                        let py_f = self.cursor_pos.1;
                        if let Some(ref mut ed) = self.md_editor {
                            if ed.hit_scrollbar(px, py, ex, ey, ew, eh, scale_factor, zoom) {
                                ed.scrollbar_drag = true;
                                ed.scroll_to_scrollbar_y(py_f, ex, ey, ew, eh, scale_factor, zoom);
                            } else {
                                let old = ed.cursor;
                                let pos = ed.hit_pos(px, py, ex, ey, ew, scale_factor, zoom);
                                ed.cursor = pos;
                                ed.sel_anchor = if shift { ed.sel_anchor.or(Some(old)) } else { Some(pos) };
                                ed.dragging = true;
                            }
                        }
                        self.request_redraw();
                        return true;
                    }
                }
                if self.is_distinct_epub_mode()
                    && !(self.show_bookmarks && (self.cursor_pos.0 as u32) < sidebar_w)
                {
                    self.drag_start = Some(self.cursor_pos);
                    if let Some(pos) = epub_word_pos_at(&self.epub_word_rects, self.cursor_pos.0, self.cursor_pos.1) {
                        self.epub_selection_drag = Some((pos, pos));
                    } else {
                        self.epub_selection_drag = None;
                    }
                    self.epub_selection_pill_rect = None;
                    self.request_redraw();
                    return true;
                }
            }
        }

        // 0d2. Reflowable Text View header controls
        if self.view.view_mode == ViewMode::TextView {
            if state == ElementState::Pressed && button == MouseButton::Left {
                if let Some(hit) = self.hit_test_text_view(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    sidebar_w,
                    top_bars_h,
                    win_w,
                    scale_factor,
                ) {
                    self.handle_text_view_click(hit);
                    return true;
                }
            }
        }

        // 0e. Thin right-edge overlay vertical scrollbar click/drag
        if state == ElementState::Pressed && button == MouseButton::Left {
            if let Some((tx, ty, tw, th, _, _)) = self.vertical_scrollbar_geometry(
                win_w,
                win_h,
                top_bars_h,
                status_bar_h,
                scale_factor,
            ) {
                let ix = self.cursor_pos.0.round() as i32;
                let iy = self.cursor_pos.1.round() as i32;
                if ix >= tx - 4 && ix <= tx + tw as i32 + 4 && iy >= ty && iy < ty + th as i32 {
                    self.scrollbar_drag = true;
                    self.scroll_to_scrollbar_y(
                        self.cursor_pos.1,
                        win_w,
                        win_h,
                        top_bars_h,
                        status_bar_h,
                        scale_factor,
                    );
                    return true;
                }
            }
        }

        false
    }

    fn handle_mouse_left_sidebar(&mut self, state: ElementState, button: MouseButton, ctx: MouseInputCtx) -> bool {
        let MouseInputCtx {
            win_w,
            win_h,
            scale_factor,
            sidebar_w,
            menu_bar_h,
            tab_bar_h,
            top_bars_h,
            status_bar_h,
        } = ctx;
        let _ = (win_w, win_h, scale_factor, sidebar_w, menu_bar_h, tab_bar_h, top_bars_h, status_bar_h);
        // 1. Check Left Bookmark / Outline / Docubench 5-Panel Sidebar interactions
        let rail_w_sb = self.left_rail_width_px(scale_factor);
        if self.show_bookmarks
            && (self.cursor_pos.0 as u32) >= rail_w_sb
            && (self.cursor_pos.0 as u32) < sidebar_w
        {
            if self.uses_custom_left_sidebar_panel() {
                if state == ElementState::Pressed && button == MouseButton::Left {
                    let content_bot = win_h.saturating_sub(status_bar_h);
                    if let Some(hit) = self.hit_test_docubench_left_sidebar(
                        self.cursor_pos.0,
                        self.cursor_pos.1,
                        sidebar_w,
                        content_bot,
                        top_bars_h,
                        scale_factor,
                    ) {
                        self.execute_left_sidebar_hit(hit);
                    }
                }
                return true;
            }
            if self.is_distinct_epub_mode() {
                if state == ElementState::Pressed && button == MouseButton::Left {
                    let content_bot = win_h.saturating_sub(status_bar_h);
                    if let Some(hit) = self.hit_test_distinct_epub_sidebar(
                        self.cursor_pos.0,
                        self.cursor_pos.1,
                        sidebar_w,
                        content_bot,
                        top_bars_h,
                        scale_factor,
                    ) {
                        if matches!(hit, super::book_ui::BookSidebarHit::ScrollbarTrack(_)) {
                            self.epub_sidebar_scrollbar_drag = true;
                        }
                        self.handle_distinct_epub_sidebar_click(hit, content_bot, top_bars_h, scale_factor);
                    }
                }
                return true;
            }
            if self.is_distinct_comic_mode() {
                if state == ElementState::Pressed && button == MouseButton::Left {
                    let content_bot = win_h.saturating_sub(status_bar_h);
                    if let Some(ComicSidebarHit::PageThumb(idx)) =
                        self.hit_test_distinct_comic_sidebar(
                            self.cursor_pos.0,
                            self.cursor_pos.1,
                            sidebar_w,
                            content_bot,
                            top_bars_h,
                            scale_factor,
                        )
                    {
                        let total = self.total_pages() as usize;
                        if total > 0 && idx < total {
                            self.view.current_page_index = idx.min(u16::MAX as usize) as u16;
                            self.view.pan_x = 0.0;
                            if self.comic.prefs.layout_mode == ComicLayoutMode::VerticalStrip {
                                let canvas_w = win_w.saturating_sub(sidebar_w).max(1);
                                let canvas_h = win_h.saturating_sub(top_bars_h + status_bar_h).max(1);
                                let max_s = self.comic_max_scroll_y(canvas_w, canvas_h, scale_factor);
                                let norm = if total <= 1 {
                                    0.0
                                } else {
                                    idx as f32 / (total - 1) as f32
                                };
                                self.view.scroll_y = max_s * norm;
                            } else {
                                self.view.scroll_y = 0.0;
                            }
                            self.update_title_bar();
                            self.request_redraw();
                        }
                    }
                }
                return true;
            }
            if state == ElementState::Pressed {
                let sidebar_hit = if self.is_distinct_word_mode() {
                    self.hit_test_distinct_word_sidebar(
                        self.cursor_pos.0,
                        self.cursor_pos.1,
                        sidebar_w,
                        top_bars_h,
                        scale_factor,
                    )
                } else if self.is_distinct_outline_mode() {
                    self.hit_test_distinct_outline_sidebar(
                        self.cursor_pos.0,
                        self.cursor_pos.1,
                        sidebar_w,
                        top_bars_h,
                        scale_factor,
                    )
                } else {
                    self.hit_test_bookmark_sidebar(
                        self.cursor_pos.0,
                        self.cursor_pos.1,
                        sidebar_w,
                        top_bars_h,
                        scale_factor,
                    )
                };
                if let Some(hit) = sidebar_hit {
                    match hit {
                        SidebarHit::AddBookmarkButton => {
                            if button == MouseButton::Left {
                                self.input_mode = InputMode::AddBookmark {
                                    title_input: String::new(),
                                };
                                self.update_title_bar();
                                self.request_redraw();
                            }
                        }
                        SidebarHit::ImportTxtButton => {
                            if button == MouseButton::Left {
                                self.pending_dialog =
                                    Some(PendingDialog::ImportBookmarksTxt);
                            }
                        }
                        SidebarHit::ExportTxtButton => {
                            if button == MouseButton::Left {
                                self.pending_dialog =
                                    Some(PendingDialog::ExportBookmarksTxt);
                            }
                        }
                        SidebarHit::AutoDetectButton => {
                            if button == MouseButton::Left {
                                self.auto_detect_bookmarks_from_headings();
                            }
                        }
                        SidebarHit::MoveUpButton => {
                            if button == MouseButton::Left {
                                self.move_selected_bookmark(-1);
                            }
                        }
                        SidebarHit::MoveDownButton => {
                            if button == MouseButton::Left {
                                self.move_selected_bookmark(1);
                            }
                        }
                        SidebarHit::OutdentButton => {
                            if button == MouseButton::Left {
                                self.adjust_selected_bookmark_level(-1);
                            }
                        }
                        SidebarHit::IndentButton => {
                            if button == MouseButton::Left {
                                self.adjust_selected_bookmark_level(1);
                            }
                        }
                        SidebarHit::BookmarkRow {
                            index: bm_idx,
                            on_delete,
                        } => match button {
                            MouseButton::Left => {
                                if on_delete {
                                    if self.outline.bookmarks_truncated {
                                        self.status_notice = Some(
                                            "Bookmark changes cannot be saved in this file (outline exceeds 4,000 entries)."
                                                .to_string(),
                                        );
                                        self.request_redraw();
                                    } else {
                                        self.push_metadata_undo_snapshot();
                                        let removed = self.outline.bookmarks.remove(bm_idx);
                                        if self.outline.bookmarks.is_empty() {
                                            self.outline.selected_bookmark = None;
                                        } else if bm_idx >= self.outline.bookmarks.len() {
                                            self.outline.selected_bookmark =
                                                Some(self.outline.bookmarks.len() - 1);
                                        }
                                        self.persist_bookmarks();
                                        self.status_notice = Some(format!(
                                            "Deleted bookmark '{}' (Ctrl+Z to undo, S to save)",
                                            removed.title
                                        ));
                                        self.update_title_bar();
                                        self.request_redraw();
                                    }
                                } else if self.is_markdown_tab() {
                                    self.outline.selected_bookmark = Some(bm_idx);
                                    let block_idx = self.outline.bookmarks[bm_idx].page_index;
                                    self.scroll_to_md_heading(block_idx);
                                } else {
                                    self.outline.selected_bookmark = Some(bm_idx);
                                    if let Some(uri) = self.outline.bookmarks[bm_idx].uri.clone() {
                                        match Self::open_external_url_in_browser(&uri) {
                                            Ok(()) => {
                                                self.status_notice =
                                                    Some(format!("Opened link '{uri}'"));
                                            }
                                            Err(e) => {
                                                self.status_notice =
                                                    Some(format!("Could not open link: {e}"));
                                            }
                                        }
                                        self.request_redraw();
                                    } else if self.outline.bookmarks[bm_idx].page_index != usize::MAX
                                    {
                                        let target_page =
                                            self.outline.bookmarks[bm_idx].page_index as u16;
                                        self.push_nav_history();
                                        self.view.current_page_index = target_page
                                            .min(self.total_pages().saturating_sub(1));
                                        self.view.scroll_y = 0.0;
                                        self.invalidate_page_caches();
                                        self.update_title_bar();
                                        self.request_redraw();
                                    } else {
                                        self.request_redraw();
                                    }
                                }
                            }
                            MouseButton::Right => {
                                // Right-click bookmark row to Edit Bookmark Title
                                self.outline.selected_bookmark = Some(bm_idx);
                                self.input_mode = InputMode::EditBookmark {
                                    bookmark_idx: bm_idx,
                                    title_input: self.outline.bookmarks[bm_idx].title.clone(),
                                };
                                self.update_title_bar();
                                self.request_redraw();
                            }
                            MouseButton::Middle => {
                                // Middle-click bookmark row to Delete Bookmark
                                if self.outline.bookmarks_truncated {
                                    self.status_notice = Some(
                                        "Bookmark changes cannot be saved in this file (outline exceeds 4,000 entries)."
                                            .to_string(),
                                    );
                                    self.request_redraw();
                                } else {
                                    self.push_metadata_undo_snapshot();
                                    let removed = self.outline.bookmarks.remove(bm_idx);
                                    if self.outline.bookmarks.is_empty() {
                                        self.outline.selected_bookmark = None;
                                    } else if bm_idx >= self.outline.bookmarks.len() {
                                        self.outline.selected_bookmark =
                                            Some(self.outline.bookmarks.len() - 1);
                                    }
                                    self.persist_bookmarks();
                                    self.status_notice =
                                        Some(format!("Deleted bookmark '{}' (Ctrl+Z to undo)", removed.title));
                                    self.update_title_bar();
                                    self.request_redraw();
                                }
                            }
                            _ => {}
                        },
                    }
                }
            }
            return true;
        }

        false
    }

    fn handle_mouse_grid_and_comic(&mut self, state: ElementState, button: MouseButton, ctx: MouseInputCtx) -> bool {
        let MouseInputCtx {
            win_w,
            win_h,
            scale_factor,
            sidebar_w,
            menu_bar_h,
            tab_bar_h,
            top_bars_h,
            status_bar_h,
        } = ctx;
        let _ = (win_w, win_h, scale_factor, sidebar_w, menu_bar_h, tab_bar_h, top_bars_h, status_bar_h);
        // 2. Thumbnail Grid View mouse interactions
        if self.view.view_mode == ViewMode::ThumbnailGrid {
            if button == MouseButton::Left {
                match state {
                    ElementState::Pressed => {
                        // First check floating multi-select Batch Action Bar
                        if self.grid.selected_thumbs.len() >= 2 {
                            if let Some(hit) = self.hit_test_thumb_batch_bar(
                                self.cursor_pos.0,
                                self.cursor_pos.1,
                                win_w,
                                win_h,
                                sidebar_w,
                                status_bar_h,
                                scale_factor,
                            ) {
                                self.handle_thumb_batch_click(hit);
                                return true;
                            }
                        }
                        if let Some((clicked_idx, badge_hit)) = self.hit_test_thumbnail(
                            self.cursor_pos.0,
                            self.cursor_pos.1,
                            self.canvas_right_px(win_w, scale_factor),
                            sidebar_w,
                            top_bars_h,
                        ) {
                            match badge_hit {
                                ThumbBadgeHit::BwConvert => {
                                    self.convert_page_to_bw_in_place(clicked_idx);
                                    return true;
                                }
                                ThumbBadgeHit::Rotate => {
                                    self.rotate_page_clockwise(clicked_idx);
                                    return true;
                                }
                                ThumbBadgeHit::None => {}
                            }

                            // Ctrl/Cmd+Click or Shift+Click multi-select
                            if self.cmd_or_ctrl_pressed || self.shift_pressed {
                                self.select_thumbnail_with_modifiers(
                                    clicked_idx,
                                    self.cmd_or_ctrl_pressed,
                                    self.shift_pressed,
                                );
                                self.grid.last_thumb_click = None;
                                self.grid.drag_page = None;
                                let sel_n = self.grid.selected_thumbs.len();
                                if sel_n > 1 {
                                    self.status_notice = Some(format!(
                                        "{sel_n} pages selected — use the bottom bar or right-click for batch actions"
                                    ));
                                }
                                self.update_title_bar();
                                self.request_redraw();
                                return true;
                            }

                            // Check for double-click to jump into Page View
                            let now = Instant::now();
                            if let Some((last_idx, last_time)) = self.grid.last_thumb_click {
                                if last_idx == clicked_idx
                                    && now.duration_since(last_time)
                                        < Duration::from_millis(350)
                                {
                                    self.grid.selected_thumbs.clear();
                                    self.view.current_page_index = clicked_idx;
                                    self.grid.last_thumb_click = None;
                                    self.toggle_view_mode();
                                    return true;
                                }
                            }
                            self.select_thumbnail_with_modifiers(clicked_idx, false, false);
                            self.grid.last_thumb_click = Some((clicked_idx, now));
                            self.grid.drag_page = Some((
                                clicked_idx,
                                self.cursor_pos.0,
                                self.cursor_pos.1,
                            ));
                            self.update_title_bar();
                            self.request_redraw();
                        }
                    }
                    ElementState::Released => {
                        if let Some((src_idx, sx, sy)) = self.grid.drag_page.take() {
                            let (cx, cy) = self.cursor_pos;
                            let dist = ((cx - sx).powi(2) + (cy - sy).powi(2)).sqrt();
                            if dist > 10.0 {
                                let dst_idx = self.grid_drop_target_index(
                                    cx, cy, self.canvas_right_px(win_w, scale_factor), sidebar_w, top_bars_h,
                                );
                                if dst_idx != src_idx {
                                    self.push_page_move_undo(src_idx, dst_idx);
                                    if let Some(doc) = self.doc.as_mut() {
                                        match self.engine.move_page_in_doc(
                                            doc, src_idx, dst_idx,
                                        ) {
                                            Ok(()) => {
                                                PdfEngine::remap_bookmarks_after_move(
                                                    &mut self.outline.bookmarks,
                                                    src_idx as usize,
                                                    dst_idx as usize,
                                                    self.outline.skip_pages,
                                                    self.outline.roman_end,
                                                );
                                                if !self.outline.bookmarks.is_empty() {
                                                    self.outline.bookmarks_dirty = true;
                                                }
                                                let next_bw: HashSet<u16> = self
                                                    .history
                                                    .bw_pages
                                                    .iter()
                                                    .map(|&p| {
                                                        if p == src_idx {
                                                            dst_idx
                                                        } else if src_idx < dst_idx
                                                            && p > src_idx
                                                            && p <= dst_idx
                                                        {
                                                            p - 1
                                                        } else if dst_idx < src_idx
                                                            && p >= dst_idx
                                                            && p < src_idx
                                                        {
                                                            p + 1
                                                        } else {
                                                            p
                                                        }
                                                    })
                                                    .collect();
                                                self.history.bw_pages = next_bw;
                                                self.search.matches.clear();
                                                self.search.current_match = 0;
                                                self.history.has_unsaved_edits = true;
                                                self.view.current_page_index = dst_idx;
                                                self.invalidate_page_caches();
                                                self.grid.thumbnail_cache.clear();
                                                self.status_notice = Some(format!(
                                                    "Moved Page {} to Page {}",
                                                    src_idx + 1,
                                                    dst_idx + 1
                                                ));
                                            }
                                            Err(e) => {
                                                let _ = self.history.undo_stack.pop_back();
                                                self.status_notice = Some(format!(
                                                    "Move page failed: {e}"
                                                ));
                                            }
                                        }
                                    }
                                }
                            }
                            self.update_title_bar();
                            self.request_redraw();
                        }
                    }
                }
            } else if button == MouseButton::Right && state == ElementState::Pressed {
                if let Some((clicked_idx, _)) = self.hit_test_thumbnail(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    self.canvas_right_px(win_w, scale_factor),
                    sidebar_w,
                    top_bars_h,
                ) {
                    self.view.current_page_index = clicked_idx;
                    self.grid.context_menu = Some(ThumbContextMenuState {
                        page_idx: clicked_idx,
                        x: self.cursor_pos.0.round() as i32,
                        y: self.cursor_pos.1.round() as i32,
                        blank_count: 1,
                    });
                    self.update_title_bar();
                    self.request_redraw();
                }
            }
            return true;
        }

        // In Presentation Mode (F5), Left-Click advances a page and Right-Click goes back
        if self.is_presentation {
            if state == ElementState::Pressed {
                match button {
                    MouseButton::Left => {
                        self.step_pages_forward();
                    }
                    MouseButton::Right => {
                        self.step_pages_backward();
                    }
                    _ => {}
                }
            }
            return true;
        }

        if self.view.view_mode == ViewMode::TextView {
            return true;
        }

        if self.is_comic_tab() {
            if button == MouseButton::Left {
                match state {
                    ElementState::Pressed => {
                        self.drag_start = Some(self.cursor_pos);
                        let canvas_w = win_w.saturating_sub(sidebar_w).max(1);
                        let canvas_h = win_h.saturating_sub(top_bars_h + status_bar_h).max(1);
                        let total_bmp_w = if let Some(r2) = self.second_page_draw_rect {
                            self.page_draw_rect.2 + r2.2 + 8
                        } else {
                            self.page_draw_rect.2
                        };
                        let max_bmp_h = self
                            .second_page_draw_rect
                            .map_or(self.page_draw_rect.3, |r| self.page_draw_rect.3.max(r.3));
                        let overflows = self.comic.prefs.layout_mode == ComicLayoutMode::VerticalStrip
                            || total_bmp_w > canvas_w
                            || max_bmp_h > canvas_h;
                        if overflows {
                            self.hand_pan_drag_last = Some(self.cursor_pos);
                            if let Some(w) = self.window.as_ref() {
                                w.set_cursor(CursorIcon::Grabbing);
                            }
                        }
                    }
                    ElementState::Released => {
                        let drag_start = self.drag_start.take();
                        if self.hand_pan_drag_last.take().is_some() {
                            if let Some(w) = self.window.as_ref() {
                                w.set_cursor(CursorIcon::Default);
                            }
                        }
                        let is_tap = drag_start.is_none_or(|(sx, sy)| {
                            (self.cursor_pos.0 - sx).hypot(self.cursor_pos.1 - sy) < 6.0
                        });
                        if is_tap && self.comic.prefs.layout_mode != ComicLayoutMode::VerticalStrip {
                            let canvas_w = win_w.saturating_sub(sidebar_w).max(1);
                            let rel_x = (self.cursor_pos.0 - sidebar_w as f64)
                                / (canvas_w as f64);
                            let delta = if rel_x < 0.50 {
                                if self.comic.prefs.rtl_manga { 1 } else { -1 }
                            } else if self.comic.prefs.rtl_manga {
                                -1
                            } else {
                                1
                            };
                            self.comic_step_page(delta);
                        } else {
                            self.request_redraw();
                        }
                    }
                }
            } else if button == MouseButton::Right
                && state == ElementState::Pressed
                && self.comic.prefs.layout_mode != ComicLayoutMode::VerticalStrip
            {
                self.comic_step_page(-1);
            }
            return true;
        }

        false
    }

    fn handle_mouse_pdf_canvas(&mut self, state: ElementState, button: MouseButton, ctx: MouseInputCtx) {
        let MouseInputCtx {
            win_w,
            win_h,
            scale_factor,
            sidebar_w,
            menu_bar_h,
            tab_bar_h,
            top_bars_h,
            status_bar_h,
        } = ctx;
        let _ = (win_w, win_h, scale_factor, sidebar_w, menu_bar_h, tab_bar_h, top_bars_h, status_bar_h);
        // 3. Page View mouse drag interactions: Select, Move Note/TextBox, Annotations (8 tools), Redact, Crop, StampImage
        if button == MouseButton::Left {
            match state {
                ElementState::Pressed => {
                    if self.active_note_popover.is_some() {
                        self.active_note_popover = None;
                        self.request_redraw();
                    }
                    if self.mouse_mode == MouseMode::Hand {
                        self.hand_pan_drag_last = Some(self.cursor_pos);
                        if let Some(w) = self.window.as_ref() {
                            w.set_cursor(CursorIcon::Grabbing);
                        }
                        return;
                    }
                    if self.mouse_mode == MouseMode::EditObject {
                        if self.handle_object_editor_mouse_down(
                            self.cursor_pos.0,
                            self.cursor_pos.1,
                            scale_factor,
                        ) {
                            self.update_title_bar();
                            self.request_redraw();
                        }
                        return;
                    }
                    // Check if grabbing an existing Sticky Note or Text Box to drag-reposition it
                    if matches!(
                        self.mouse_mode,
                        MouseMode::Select | MouseMode::StickyNote | MouseMode::FreeText
                    ) {
                        if let Some((page_idx, pt_x, pt_y)) =
                            self.screen_point_to_pdf_point(self.cursor_pos.0, self.cursor_pos.1)
                        {
                            let hit_movable = self.doc.as_ref().and_then(|doc| {
                                let page = doc.pages().get(page_idx).ok()?;
                                // Prefer topmost (last-created) matching Sticky Note or Text Box
                                PdfEngine::find_movable_annotations_on_page(&page)
                                    .into_iter()
                                    .rev()
                                    .find(|m| {
                                        pt_x.value >= m.bounds.left().value - 6.0
                                            && pt_x.value <= m.bounds.right().value + 6.0
                                            && pt_y.value >= m.bounds.bottom().value - 6.0
                                            && pt_y.value <= m.bounds.top().value + 6.0
                                    })
                            });
                            if let Some(m) = hit_movable {
                                self.dragging_annotation = Some(DraggingAnnotation {
                                    page_index: page_idx,
                                    annot_index: m.index,
                                    is_sticky_note: m.is_sticky_note,
                                    orig_rect: m.bounds,
                                    start_pdf_x: pt_x.value,
                                    start_pdf_y: pt_y.value,
                                    start_screen_x: self.cursor_pos.0,
                                    start_screen_y: self.cursor_pos.1,
                                    note_text: if m.text.is_empty() { None } else { Some(m.text) },
                                });
                                return;
                            }
                        }
                    }
                    self.drag_start = Some(self.cursor_pos);
                    if self.mouse_mode == MouseMode::InkPen {
                        self.ink_stroke_screen_pts =
                            vec![(self.cursor_pos.0 as f32, self.cursor_pos.1 as f32)];
                    }
                }
                ElementState::Released => {
                    if self.mouse_mode == MouseMode::EditObject {
                        if self.handle_object_editor_mouse_up() {
                            self.update_title_bar();
                            self.request_redraw();
                        }
                        return;
                    }
                    if let Some(drag) = self.dragging_annotation.take() {
                        let (sx2, sy2) = self.cursor_pos;
                        let moved = (sx2 - drag.start_screen_x).abs() >= 5.0
                            || (sy2 - drag.start_screen_y).abs() >= 5.0;
                        if moved {
                            if let Some((end_page, end_x, end_y)) =
                                self.screen_point_to_pdf_point(sx2, sy2)
                            {
                                if end_page == drag.page_index {
                                    let dx = end_x.value - drag.start_pdf_x;
                                    let dy = end_y.value - drag.start_pdf_y;
                                    self.push_page_undo_snapshot(drag.page_index);
                                    if let Some(doc) = self.doc.as_mut() {
                                        match PdfEngine::move_annotation_by(
                                            doc,
                                            drag.page_index,
                                            drag.annot_index,
                                            dx,
                                            dy,
                                        ) {
                                            Ok(()) => {
                                                self.history.has_unsaved_edits = true;
                                                self.invalidate_page_caches();
                                                self.grid.thumbnail_cache.remove(&drag.page_index);
                                                let kind = if drag.is_sticky_note {
                                                    "Sticky Note"
                                                } else {
                                                    "Text Box"
                                                };
                                                self.status_notice = Some(format!(
                                                    "Moved {kind} on Page {} (Ctrl/Cmd+Z to undo)",
                                                    drag.page_index + 1
                                                ));
                                            }
                                            Err(e) => {
                                                let _ = self.history.undo_stack.pop_back();
                                                self.status_notice = Some(format!("Move annotation error: {e}"));
                                            }
                                        }
                                    }
                                }
                            }
                        } else if drag.is_sticky_note {
                            if let Some(txt) = drag.note_text {
                                self.active_note_popover = Some(
                                    super::doc_props_modal::ActiveNotePopover {
                                        page_idx: drag.page_index,
                                        annot_idx: drag.annot_index,
                                        text: txt,
                                        x: sx2.round() as i32,
                                        y: sy2.round() as i32,
                                    },
                                );
                            }
                        }
                        self.update_title_bar();
                        self.request_redraw();
                        return;
                    }
                    if let Some((sx1, sy1)) = self.drag_start.take() {
                        let (sx2, sy2) = self.cursor_pos;
                        let is_click = (sx2 - sx1).abs() < 5.0 && (sy2 - sy1).abs() < 5.0;

                        // Freehand Ink Pen stroke commit
                        if self.mouse_mode == MouseMode::InkPen {
                            let mut screen_pts = std::mem::take(&mut self.ink_stroke_screen_pts);
                            screen_pts.push((sx2 as f32, sy2 as f32));
                            if screen_pts.len() >= 2 {
                                let mut target_page: Option<u16> = None;
                                let mut pdf_pts: Vec<(f32, f32)> = Vec::with_capacity(screen_pts.len());
                                for (px, py) in screen_pts {
                                    if let Some((p_idx, pt_x, pt_y)) =
                                        self.screen_point_to_pdf_point(px as f64, py as f64)
                                    {
                                        if target_page.is_none() {
                                            target_page = Some(p_idx);
                                        }
                                        if target_page == Some(p_idx) {
                                            pdf_pts.push((pt_x.value, pt_y.value));
                                        }
                                    }
                                }
                                if let Some(page_idx) = target_page {
                                    if pdf_pts.len() >= 2 {
                                        let color = self.annotation_color;
                                        self.push_page_undo_snapshot(page_idx);
                                        if let Some(doc) = self.doc.as_mut() {
                                            match PdfEngine::add_freehand_ink(
                                                doc, page_idx, &pdf_pts, color, self.annotation_stroke_width,
                                            ) {
                                                Ok(()) => {
                                                    self.history.has_unsaved_edits = true;
                                                    self.invalidate_page_caches();
                                                    self.grid.thumbnail_cache.remove(&page_idx);
                                                    self.status_notice = Some(format!(
                                                        "Added {} ink stroke on Page {} (Ctrl/Cmd+Z to undo)",
                                                        color.label(),
                                                        page_idx + 1
                                                    ));
                                                }
                                                Err(e) => {
                                                    let _ = self.history.undo_stack.pop_back();
                                                    self.status_notice = Some(format!("Ink pen error: {e}"));
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            self.update_title_bar();
                            self.request_redraw();
                            return;
                        }

                        // Sticky Note placement click
                        if self.mouse_mode == MouseMode::StickyNote {
                            if let Some((page_idx, pt_x, pt_y)) =
                                self.screen_point_to_pdf_point(sx2, sy2)
                            {
                                self.view.current_page_index = page_idx;
                                self.input_mode = InputMode::StickyNotePrompt {
                                    page_idx,
                                    pdf_x: pt_x.value,
                                    pdf_y: pt_y.value,
                                    text_input: String::new(),
                                };
                                self.status_notice = None;
                            }
                            self.update_title_bar();
                            self.request_redraw();
                            return;
                        }

                        // FreeText / Text Box placement click
                        if self.mouse_mode == MouseMode::FreeText {
                            if let Some((page_idx, pt_x, pt_y)) =
                                self.screen_point_to_pdf_point(sx2, sy2)
                            {
                                self.view.current_page_index = page_idx;
                                self.input_mode = InputMode::FreeTextPrompt {
                                    page_idx,
                                    pdf_x: pt_x.value,
                                    pdf_y: pt_y.value,
                                    text_input: String::new(),
                                };
                                self.status_notice = None;
                            }
                            self.update_title_bar();
                            self.request_redraw();
                            return;
                        }

                        // Tier 2 Insert Image onto Page commit
                        if self.mouse_mode == MouseMode::InsertImage {
                            self.commit_insert_image((sx1, sy1), (sx2, sy2));
                            self.update_title_bar();
                            self.request_redraw();
                            return;
                        }

                        // Quick Measure / Ruler Tool commit
                        if self.mouse_mode == MouseMode::Measure {
                            if !is_click {
                                if let (
                                    Some((p1, x1, y1)),
                                    Some((p2, x2, y2)),
                                ) = (
                                    self.screen_point_to_pdf_point(sx1, sy1),
                                    self.screen_point_to_pdf_point(sx2, sy2),
                                ) {
                                    if p1 == p2 {
                                        let m = super::measure::MeasurementResult {
                                            page_idx: p1,
                                            x1_pt: x1.value,
                                            y1_pt: y1.value,
                                            x2_pt: x2.value,
                                            y2_pt: y2.value,
                                        };
                                        let st = super::measure::compute_measurement_stats(
                                            m.x1_pt,
                                            m.y1_pt,
                                            m.x2_pt,
                                            m.y2_pt,
                                            self.measure_unit,
                                        );
                                        let u = self.measure_unit.label();
                                        let au = self.measure_unit.area_label();
                                        self.last_measurement = Some(m);
                                        self.status_notice = Some(format!(
                                            "Measured: {:.2} {u}  (ΔX {:.2} × ΔY {:.2} {u}, Area {:.2} {au}, {:.1}°)",
                                            st.length, st.dx, st.dy, st.area, st.angle_deg
                                        ));
                                    }
                                }
                            }
                            self.update_title_bar();
                            self.request_redraw();
                            return;
                        }

                        // Vector Arrow shape commit (directional drag from start -> end)
                        if self.mouse_mode == MouseMode::ArrowShape {
                            if !is_click {
                                if let (
                                    Some((p1, x1, y1)),
                                    Some((p2, x2, y2)),
                                ) = (
                                    self.screen_point_to_pdf_point(sx1, sy1),
                                    self.screen_point_to_pdf_point(sx2, sy2),
                                ) {
                                    if p1 == p2 {
                                        let color = self.annotation_color;
                                        self.push_page_undo_snapshot(p1);
                                        if let Some(doc) = self.doc.as_mut() {
                                            match PdfEngine::add_arrow_shape(
                                                doc, p1, x1.value, y1.value, x2.value, y2.value, color, self.annotation_stroke_width,
                                            ) {
                                                Ok(()) => {
                                                    self.history.has_unsaved_edits = true;
                                                    self.invalidate_page_caches();
                                                    self.grid.thumbnail_cache.remove(&p1);
                                                    self.status_notice = Some(format!(
                                                        "Added {} arrow on Page {} (Ctrl/Cmd+Z to undo)",
                                                        color.label(),
                                                        p1 + 1
                                                    ));
                                                }
                                                Err(e) => {
                                                    let _ = self.history.undo_stack.pop_back();
                                                    self.status_notice = Some(format!("Arrow error: {e}"));
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            self.update_title_bar();
                            self.request_redraw();
                            return;
                        }

                        // Straight Line shape commit (directional drag with optional Shift 45° snap)
                        if self.mouse_mode == MouseMode::LineShape {
                            if !is_click {
                                let (mut ex, mut ey) = (sx2, sy2);
                                if self.shift_pressed {
                                    let dx = ex - sx1;
                                    let dy = ey - sy1;
                                    let len = dx.hypot(dy);
                                    if len > 1.0 {
                                        let step = std::f64::consts::FRAC_PI_4;
                                        let ang = (dy.atan2(dx) / step).round() * step;
                                        ex = sx1 + len * ang.cos();
                                        ey = sy1 + len * ang.sin();
                                    }
                                }
                                if let (
                                    Some((p1, x1, y1)),
                                    Some((p2, x2, y2)),
                                ) = (
                                    self.screen_point_to_pdf_point(sx1, sy1),
                                    self.screen_point_to_pdf_point(ex, ey),
                                ) {
                                    if p1 == p2 {
                                        let color = self.annotation_color;
                                        self.push_page_undo_snapshot(p1);
                                        if let Some(doc) = self.doc.as_mut() {
                                            match PdfEngine::add_line_shape(
                                                doc, p1, x1.value, y1.value, x2.value, y2.value, color, self.annotation_stroke_width,
                                            ) {
                                                Ok(()) => {
                                                    self.history.has_unsaved_edits = true;
                                                    self.invalidate_page_caches();
                                                    self.grid.thumbnail_cache.remove(&p1);
                                                    self.status_notice = Some(format!(
                                                        "Added {} line on Page {} (Ctrl/Cmd+Z to undo)",
                                                        color.label(),
                                                        p1 + 1
                                                    ));
                                                }
                                                Err(e) => {
                                                    let _ = self.history.undo_stack.pop_back();
                                                    self.status_notice = Some(format!("Line error: {e}"));
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            self.update_title_bar();
                            self.request_redraw();
                            return;
                        }

                        if is_click && self.mouse_mode != MouseMode::StampImage {
                            if let Some(link_target) =
                                self.resolve_link_at_screen_pos(sx2, sy2)
                            {
                                match link_target {
                                    ResolvedLinkTarget::InternalPage(target_p) => {
                                        let total = self.total_pages();
                                        if total > 0 {
                                            self.push_nav_history();
                                            self.view.current_page_index =
                                                target_p.min(total - 1);
                                            self.view.scroll_y = 0.0;
                                            self.invalidate_page_caches();
                                            self.status_notice = Some(format!(
                                                "Followed link to Page {} (Alt+Left to go Back)",
                                                self.view.current_page_index + 1
                                            ));
                                        }
                                    }
                                    ResolvedLinkTarget::ExternalUrl(url) => {
                                        self.input_mode =
                                            InputMode::ConfirmExternalUrl { url };
                                    }
                                }
                                self.update_title_bar();
                                self.request_redraw();
                                return;
                            }

                            if self.mouse_mode == MouseMode::Select {
                                let now = Instant::now();
                                if let Some((page_idx, pt_x, pt_y)) =
                                    self.screen_point_to_pdf_point(sx2, sy2)
                                {
                                    // Check if user clicked on an existing Sticky Note annotation to read it
                                    let hit_note = self.doc.as_ref().and_then(|doc| {
                                        let page = doc.pages().get(page_idx).ok()?;
                                        PdfEngine::find_movable_annotations_on_page(&page)
                                            .into_iter()
                                            .rev()
                                            .find(|m| {
                                                m.is_sticky_note
                                                    && pt_x.value >= m.bounds.left().value - 6.0
                                                    && pt_x.value <= m.bounds.right().value + 6.0
                                                    && pt_y.value >= m.bounds.bottom().value - 6.0
                                                    && pt_y.value <= m.bounds.top().value + 6.0
                                            })
                                    });
                                    if let Some(m) = hit_note {
                                        self.active_note_popover = Some(
                                            super::doc_props_modal::ActiveNotePopover {
                                                page_idx,
                                                annot_idx: m.index,
                                                text: m.text,
                                                x: sx2.round() as i32,
                                                y: sy2.round() as i32,
                                            },
                                        );
                                        self.request_redraw();
                                        return;
                                    }

                                    // Check if user clicked on a fillable PDF Form Field (Text, Checkbox, Radio)
                                    let hit_form = self.doc.as_ref().and_then(|doc| {
                                        let page = doc.pages().get(page_idx).ok()?;
                                        PdfEngine::find_form_field_at_point(&page, pt_x.value, pt_y.value)
                                    });
                                    if let Some(field) = hit_form {
                                        match field.kind {
                                            crate::engine::FormFieldKind::Checkbox
                                            | crate::engine::FormFieldKind::Radio => {
                                                self.push_page_undo_snapshot(page_idx);
                                                if let Some(doc) = self.doc.as_mut() {
                                                    match PdfEngine::toggle_form_button_at(
                                                        doc,
                                                        page_idx,
                                                        field.annot_index,
                                                    ) {
                                                        Ok(msg) => {
                                                            self.invalidate_page_caches();
                                                            self.grid.thumbnail_cache.remove(&page_idx);
                                                            self.status_notice = Some(format!(
                                                                "{msg} on Page {} (Ctrl+Z to undo, S to save)",
                                                                page_idx + 1
                                                            ));
                                                        }
                                                        Err(e) => {
                                                            let _ = self.history.undo_stack.pop_back();
                                                            self.status_notice = Some(format!(
                                                                "Form toggle failed: {e}"
                                                            ));
                                                        }
                                                    }
                                                }
                                            }
                                            crate::engine::FormFieldKind::Text => {
                                                self.input_mode = InputMode::EditFormField {
                                                    page_idx,
                                                    annot_idx: field.annot_index,
                                                    field_name: field.name,
                                                    value_input: field.value,
                                                };
                                                self.status_notice = None;
                                            }
                                            crate::engine::FormFieldKind::Choice => {
                                                self.input_mode = InputMode::SelectFormChoice {
                                                    page_idx,
                                                    annot_idx: field.annot_index,
                                                    field_name: field.name,
                                                    options: field.options,
                                                    selected_idx: field.selected_option,
                                                };
                                                self.status_notice = None;
                                            }
                                        }
                                        self.update_title_bar();
                                        self.request_redraw();
                                        return;
                                    }

                                    let is_double_click = self
                                        .last_select_click
                                        .map_or(false, |(lp, lx, ly, lt)| {
                                            lp == page_idx
                                                && now.duration_since(lt)
                                                    < Duration::from_millis(380)
                                                && (sx2 - lx).abs() < 8.0
                                                && (sy2 - ly).abs() < 8.0
                                        });
                                    if is_double_click {
                                        self.last_select_click = None;
                                        if self
                                            .select_word_at_pdf_point(page_idx, pt_x, pt_y)
                                        {
                                            if !self.capture_scrape_selection(page_idx, None) {
                                                self.status_notice = Some(format!(
                                                    "Selected word \"{}\" ({} chars) — Ctrl/Cmd+C to copy",
                                                    self.selected_text,
                                                    self.selected_text.chars().count()
                                                ));
                                            }
                                        } else {
                                            self.clear_text_selection();
                                        }
                                    } else {
                                        self.last_select_click =
                                            Some((page_idx, sx2, sy2, now));
                                        self.clear_text_selection();
                                    }
                                } else {
                                    self.clear_text_selection();
                                }
                                self.update_title_bar();
                                self.request_redraw();
                                return;
                            }
                        }
                        let allow_click = self.mouse_mode == MouseMode::StampImage;
                        if matches!(
                            self.mouse_mode,
                            MouseMode::Select
                                | MouseMode::Highlight
                                | MouseMode::Underline
                                | MouseMode::Strikethrough
                        ) {
                            if let Some((page_idx, (x1, y1), (x2, y2))) =
                                self.screen_drag_to_pdf_endpoints(sx1, sy1, sx2, sy2)
                            {
                                match self.mouse_mode {
                                    MouseMode::Select => {
                                        let count = self.select_text_between_points(
                                            page_idx, x1, y1, x2, y2,
                                        );
                                        if self.scrape_capture_is_active() {
                                            let fallback_box = [x1.min(x2), y1.min(y2), x1.max(x2), y1.max(y2)];
                                            if !self.capture_scrape_selection(page_idx, Some(fallback_box)) {
                                                self.clear_text_selection();
                                            }
                                        } else if count > 0 {
                                            self.status_notice = Some(format!(
                                                "Selected {count} character(s) on Page {} — Ctrl/Cmd+C to copy",
                                                page_idx + 1
                                            ));
                                        } else {
                                            self.clear_text_selection();
                                        }
                                    }
                                    MouseMode::Highlight => {
                                        self.clear_text_selection();
                                        let color = self.annotation_color;
                                        self.push_page_undo_snapshot(page_idx);
                                        if let Some(doc) = self.doc.as_mut() {
                                            match PdfEngine::highlight_text_between_points_with_color(
                                                doc, page_idx, x1, y1, x2, y2, color,
                                            ) {
                                                Ok(count) if count > 0 => {
                                                    self.history.has_unsaved_edits = true;
                                                    self.invalidate_page_caches();
                                                    self.grid.thumbnail_cache.remove(&page_idx);
                                                    self.status_notice = Some(format!(
                                                        "Highlighted {count} line(s) ({}) on Page {}",
                                                        color.label(),
                                                        page_idx + 1
                                                    ));
                                                }
                                                Ok(_) => {
                                                    let _ = self.history.undo_stack.pop_back();
                                                }
                                                Err(e) => {
                                                    let _ = self.history.undo_stack.pop_back();
                                                    self.status_notice =
                                                        Some(format!("Highlight error: {e}"));
                                                }
                                            }
                                        }
                                    }
                                    MouseMode::Underline => {
                                        self.clear_text_selection();
                                        let color = self.annotation_color;
                                        self.push_page_undo_snapshot(page_idx);
                                        if let Some(doc) = self.doc.as_mut() {
                                            match PdfEngine::underline_text_between_points(
                                                doc, page_idx, x1, y1, x2, y2, color,
                                            ) {
                                                Ok(count) if count > 0 => {
                                                    self.history.has_unsaved_edits = true;
                                                    self.invalidate_page_caches();
                                                    self.grid.thumbnail_cache.remove(&page_idx);
                                                    self.status_notice = Some(format!(
                                                        "Underlined {count} line(s) ({}) on Page {}",
                                                        color.label(),
                                                        page_idx + 1
                                                    ));
                                                }
                                                Ok(_) => {
                                                    let _ = self.history.undo_stack.pop_back();
                                                }
                                                Err(e) => {
                                                    let _ = self.history.undo_stack.pop_back();
                                                    self.status_notice =
                                                        Some(format!("Underline error: {e}"));
                                                }
                                            }
                                        }
                                    }
                                    MouseMode::Strikethrough => {
                                        self.clear_text_selection();
                                        let color = self.annotation_color;
                                        self.push_page_undo_snapshot(page_idx);
                                        if let Some(doc) = self.doc.as_mut() {
                                            match PdfEngine::strikeout_text_between_points(
                                                doc, page_idx, x1, y1, x2, y2, color,
                                            ) {
                                                Ok(count) if count > 0 => {
                                                    self.history.has_unsaved_edits = true;
                                                    self.invalidate_page_caches();
                                                    self.grid.thumbnail_cache.remove(&page_idx);
                                                    self.status_notice = Some(format!(
                                                        "Strikethrough {count} line(s) ({}) on Page {}",
                                                        color.label(),
                                                        page_idx + 1
                                                    ));
                                                }
                                                Ok(_) => {
                                                    let _ = self.history.undo_stack.pop_back();
                                                }
                                                Err(e) => {
                                                    let _ = self.history.undo_stack.pop_back();
                                                    self.status_notice =
                                                        Some(format!("Strikethrough error: {e}"));
                                                }
                                            }
                                        }
                                    }
                                    _ => {}
                                }
                            } else {
                                self.clear_text_selection();
                            }
                        } else if let Some((page_idx, pdf_rect)) = self.screen_drag_to_pdf_rect(
                            sx1,
                            sy1,
                            sx2,
                            sy2,
                            allow_click,
                        ) {
                            match self.mouse_mode {
                                MouseMode::Hand
                                | MouseMode::Select
                                | MouseMode::Highlight
                                | MouseMode::Underline
                                | MouseMode::Strikethrough => {}
                                MouseMode::RectShape => {
                                    let color = self.annotation_color;
                                    self.push_page_undo_snapshot(page_idx);
                                    if let Some(doc) = self.doc.as_mut() {
                                        match PdfEngine::add_rectangle_shape(
                                            doc, page_idx, pdf_rect, color, 1.8,
                                        ) {
                                            Ok(()) => {
                                                self.history.has_unsaved_edits = true;
                                                self.invalidate_page_caches();
                                                self.grid.thumbnail_cache.remove(&page_idx);
                                                self.status_notice = Some(format!(
                                                    "Added {} rectangle on Page {} (Ctrl/Cmd+Z to undo)",
                                                    color.label(),
                                                    page_idx + 1
                                                ));
                                            }
                                            Err(e) => {
                                                let _ = self.history.undo_stack.pop_back();
                                                self.status_notice =
                                                    Some(format!("Rectangle error: {e}"));
                                            }
                                        }
                                    }
                                }
                                MouseMode::CircleShape => {
                                    let color = self.annotation_color;
                                    let sw = self.annotation_stroke_width;
                                    self.push_page_undo_snapshot(page_idx);
                                    if let Some(doc) = self.doc.as_mut() {
                                        match PdfEngine::add_circle_shape(
                                            doc, page_idx, pdf_rect, color, sw,
                                        ) {
                                            Ok(()) => {
                                                self.history.has_unsaved_edits = true;
                                                self.invalidate_page_caches();
                                                self.grid.thumbnail_cache.remove(&page_idx);
                                                self.status_notice = Some(format!(
                                                    "Added {} circle/ellipse on Page {} (Ctrl/Cmd+Z to undo)",
                                                    color.label(),
                                                    page_idx + 1
                                                ));
                                            }
                                            Err(e) => {
                                                let _ = self.history.undo_stack.pop_back();
                                                self.status_notice =
                                                    Some(format!("Circle error: {e}"));
                                            }
                                        }
                                    }
                                }
                                MouseMode::StickyNote
                                | MouseMode::InkPen
                                | MouseMode::FreeText
                                | MouseMode::ArrowShape
                                | MouseMode::LineShape
                                | MouseMode::Measure
                                | MouseMode::EditObject
                                | MouseMode::InsertImage => {}
                                MouseMode::AddLink => {
                                    let rect_pt = (
                                        pdf_rect.left().value,
                                        pdf_rect.bottom().value,
                                        pdf_rect.right().value,
                                        pdf_rect.top().value,
                                    );
                                    self.input_mode = InputMode::AddLinkPrompt {
                                        page_idx,
                                        pdf_rect: rect_pt,
                                        target_input: String::new(),
                                    };
                                    self.status_notice = Some(format!(
                                        "Add Link on Page {}: type https://... or a page number (e.g. 5) and press Enter",
                                        page_idx + 1
                                    ));
                                }
                                MouseMode::AddFormText | MouseMode::AddFormCheckbox => {
                                    let kind = if self.mouse_mode == MouseMode::AddFormText {
                                        crate::engine::NewFormFieldKind::Text
                                    } else {
                                        crate::engine::NewFormFieldKind::Checkbox
                                    };
                                    let rect_pt = (
                                        pdf_rect.left().value,
                                        pdf_rect.bottom().value,
                                        pdf_rect.right().value,
                                        pdf_rect.top().value,
                                    );
                                    self.input_mode = InputMode::AddFormFieldPrompt {
                                        page_idx,
                                        pdf_rect: rect_pt,
                                        kind,
                                        name_input: String::new(),
                                    };
                                    self.status_notice = Some(
                                        "Form Builder: type a field name (or leave blank) and press Enter".to_string(),
                                    );
                                }
                                MouseMode::Whiteout => {
                                    // Sample median border pixel color from cached page bitmap (fallback white)
                                    let mut bg_rgb = (255u8, 255u8, 255u8);
                                    if let Some(cp) = self.cached_page.as_ref() {
                                        if cp.page_index == page_idx
                                            && cp.bitmap_width > 0
                                            && cp.bitmap_height > 0
                                        {
                                            let (_, (px, py, pw, ph)) =
                                                self.resolve_target_page_and_draw_rect(sx1, sy1);
                                            if pw > 0 && ph > 0 {
                                                let bx0 = (((sx1.min(sx2) - px as f64) / pw as f64)
                                                    * cp.bitmap_width as f64)
                                                    .round()
                                                    as i32;
                                                let bx1 = (((sx1.max(sx2) - px as f64) / pw as f64)
                                                    * cp.bitmap_width as f64)
                                                    .round()
                                                    as i32;
                                                let by0 = (((sy1.min(sy2) - py as f64) / ph as f64)
                                                    * cp.bitmap_height as f64)
                                                    .round()
                                                    as i32;
                                                let by1 = (((sy1.max(sy2) - py as f64) / ph as f64)
                                                    * cp.bitmap_height as f64)
                                                    .round()
                                                    as i32;
                                                let bw = cp.bitmap_width as i32;
                                                let bh = cp.bitmap_height as i32;
                                                let mut rs = Vec::with_capacity(48);
                                                let mut gs = Vec::with_capacity(48);
                                                let mut bs = Vec::with_capacity(48);
                                                let mut sample = |x: i32, y: i32| {
                                                    if x >= 0 && x < bw && y >= 0 && y < bh {
                                                        let idx = (y as usize) * (bw as usize)
                                                            + (x as usize);
                                                        if let Some(&p) = cp.pixels.get(idx) {
                                                            rs.push(((p >> 16) & 0xFF) as u8);
                                                            gs.push(((p >> 8) & 0xFF) as u8);
                                                            bs.push((p & 0xFF) as u8);
                                                        }
                                                    }
                                                };
                                                for k in 0..12 {
                                                    let t = k as f32 / 11.0;
                                                    let x = bx0 + ((bx1 - bx0) as f32 * t).round() as i32;
                                                    let y = by0 + ((by1 - by0) as f32 * t).round() as i32;
                                                    sample(x, by0 - 2);
                                                    sample(x, by1 + 2);
                                                    sample(bx0 - 2, y);
                                                    sample(bx1 + 2, y);
                                                }
                                                if !rs.is_empty() {
                                                    rs.sort_unstable();
                                                    gs.sort_unstable();
                                                    bs.sort_unstable();
                                                    let mid = rs.len() / 2;
                                                    bg_rgb = (rs[mid], gs[mid], bs[mid]);
                                                }
                                            }
                                        }
                                    }
                                    self.input_mode = InputMode::WhiteoutTypeOver {
                                        page_idx,
                                        pdf_rect,
                                        bg_rgb,
                                        text_input: String::new(),
                                    };
                                    self.status_notice = Some(format!(
                                        "Whiteout sampled background RGB({}, {}, {}). Type replacement text or press Enter for plain whiteout.",
                                        bg_rgb.0, bg_rgb.1, bg_rgb.2
                                    ));
                                }
                                MouseMode::Redact => {
                                    self.push_page_undo_snapshot(page_idx);
                                    if let Some(doc) = self.doc.as_mut() {
                                        match PdfEngine::redact_rect_on_page(
                                            doc, page_idx, pdf_rect,
                                        ) {
                                            Ok(removed) => {
                                                self.history.redacted = true;
                                                let saved_bytes_opt = doc.save_to_bytes().ok();
                                                let pw_for_inspect = self
                                                    .history
                                                    .pdf_password
                                                    .as_ref()
                                                    .map(|p| p.as_str());
                                                let ef_js = saved_bytes_opt
                                                    .as_deref()
                                                    .map(|b| {
                                                        PdfEngine::inspect_pdf_embedded_files_and_scripts_with_password(
                                                            b,
                                                            pw_for_inspect,
                                                        )
                                                    })
                                                    .filter(|&(ef, js)| ef > 0 || js > 0);
                                                let mut extra_warn = String::new();
                                                if let (Some((ef, js)), Some(raw_bytes)) =
                                                    (ef_js, saved_bytes_opt)
                                                {
                                                    let remove_now = rfd::MessageDialog::new()
                                                        .set_level(rfd::MessageLevel::Warning)
                                                        .set_title("Attachments & Scripts Detected")
                                                        .set_description(format!(
                                                            "This PDF also contains {ef} embedded file attachment(s) and {js} JavaScript action(s) that are not removed by visual redaction.\n\nRemove them too?"
                                                        ))
                                                        .set_buttons(rfd::MessageButtons::YesNo)
                                                        .show()
                                                        == rfd::MessageDialogResult::Yes;
                                                    if remove_now {
                                                        let pw = self
                                                            .history
                                                            .pdf_password
                                                            .as_ref()
                                                            .map(|p| p.as_str().to_string());
                                                        match PdfEngine::strip_pdf_embedded_files_and_scripts(
                                                            &raw_bytes,
                                                            pw.as_deref(),
                                                        )
                                                        .and_then(|cleaned| {
                                                            self.engine.load_pdf_from_bytes_safe_with_password(
                                                                cleaned,
                                                                pw.as_deref(),
                                                            )
                                                        }) {
                                                            Ok(new_doc) => {
                                                                self.doc = Some(new_doc);
                                                                extra_warn = format!(
                                                                    " Removed {ef} attachment(s) and {js} script(s)."
                                                                );
                                                            }
                                                            Err(e) => {
                                                                extra_warn = format!(
                                                                    " WARNING: Could not remove attachments/scripts ({e})."
                                                                );
                                                            }
                                                        }
                                                    } else {
                                                        extra_warn = format!(
                                                            " WARNING: PDF still contains {ef} embedded file(s) and {js} script(s)."
                                                        );
                                                    }
                                                }
                                                self.invalidate_page_caches();
                                                self.grid.thumbnail_cache.remove(&page_idx);
                                                self.status_notice = Some(format!(
                                                    "REDACTED area on Page {} ({} object(s)/annotation(s) removed or masked). Save to make it permanent.{extra_warn}",
                                                    page_idx + 1,
                                                    removed
                                                ));
                                            }
                                            Err(e) => {
                                                let _ = self.history.undo_stack.pop_back();
                                                self.status_notice =
                                                    Some(format!("Redaction error: {e}"));
                                            }
                                        }
                                    }
                                }
                                MouseMode::Crop => {
                                    self.push_page_undo_snapshot(page_idx);
                                    if let Some(doc) = self.doc.as_mut() {
                                        match self
                                            .engine
                                            .crop_page_to_rect(doc, page_idx, pdf_rect)
                                        {
                                            Ok(cropped_bytes) => {
                                                match self
                                                    .engine
                                                    .load_pdf_from_bytes_safe(cropped_bytes)
                                                {
                                                    Ok(new_doc) => {
                                                        self.doc = Some(new_doc);
                                                        self.mouse_mode =
                                                            MouseMode::Select;
                                                        self.view.scroll_y = 0.0;
                                                        self.invalidate_page_caches();
                                                        self.grid.thumbnail_cache
                                                            .remove(&page_idx);
                                                        self.status_notice = Some(format!(
                                                            "Cropped Page {} (Use Page -> Reset Page Crop or Cmd/Ctrl+Z to restore)",
                                                            page_idx + 1
                                                        ));
                                                    }
                                                    Err(e) => {
                                                        let _ = self.history.undo_stack.pop_back();
                                                        self.status_notice = Some(format!(
                                                            "Crop reload error: {e}"
                                                        ));
                                                    }
                                                }
                                            }
                                            Err(e) => {
                                                let _ = self.history.undo_stack.pop_back();
                                                self.status_notice =
                                                    Some(format!("Crop error: {e}"));
                                            }
                                        }
                                    }
                                }
                                MouseMode::StampImage => {
                                    if let Some(stamp) = self.pending_stamp_image.take() {
                                        self.push_page_undo_snapshot(page_idx);
                                        if let Some(doc) = self.doc.as_mut() {
                                            match self.engine.stamp_image_on_page(
                                                doc, page_idx, &stamp, pdf_rect,
                                            ) {
                                                Ok(()) => {
                                                    self.mouse_mode = MouseMode::Select;
                                                    self.invalidate_page_caches();
                                                    self.grid.thumbnail_cache.remove(&page_idx);
                                                    self.status_notice = Some(format!(
                                                        "Stamped image/signature onto Page {}! (Cmd/Ctrl+Z to undo)",
                                                        page_idx + 1
                                                    ));
                                                }
                                                Err(e) => {
                                                    self.pending_stamp_image = Some(stamp);
                                                    let _ = self.history.undo_stack.pop_back();
                                                    self.status_notice = Some(format!(
                                                        "Image stamp error: {e}"
                                                    ));
                                                }
                                            }
                                        }
                                    } else {
                                        self.mouse_mode = MouseMode::Select;
                                    }
                                }
                                MouseMode::OcrSnip => {
                                    self.mouse_mode = MouseMode::Select;
                                    let rect_pt = (
                                        pdf_rect.left().value,
                                        pdf_rect.bottom().value,
                                        pdf_rect.right().value,
                                        pdf_rect.top().value,
                                    );
                                    self.open_ocr_modal_for_snip(page_idx, rect_pt);
                                }
                                MouseMode::ScreenCapture => {}
                            }
                        }
                        self.update_title_bar();
                        self.request_redraw();
                    }
                }
            }
        } else if button == MouseButton::Right && state == ElementState::Pressed {
            if let Some((page_idx, pt_x, pt_y)) =
                self.screen_point_to_pdf_point(self.cursor_pos.0, self.cursor_pos.1)
            {
                let found = self.doc.as_ref().and_then(|doc| {
                    let page = doc.pages().get(page_idx).ok()?;
                    PdfEngine::find_annotation_at_point(&page, pt_x.value, pt_y.value)
                });
                if let Some(info) = found {
                    self.active_note_popover = None;
                    self.annot_context_menu = Some(
                        super::doc_props_modal::AnnotationContextMenuState {
                            page_idx,
                            annot_idx: info.index,
                            label: info.label,
                            is_text_editable: info.is_text_editable,
                            current_text: info.contents,
                            x: self.cursor_pos.0.round() as i32,
                            y: self.cursor_pos.1.round() as i32,
                        },
                    );
                    self.request_redraw();
                }
            }
        }
    }
}
