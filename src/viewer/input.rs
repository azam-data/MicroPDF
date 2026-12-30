use crate::engine::{Bookmark, MarginPosition, MarginZone, PdfEngine};
use pdfium_render::prelude::*;
use softbuffer::{Context as SoftContext, Surface};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{Key, NamedKey};
use winit::window::{CursorIcon, Window, WindowId};
use super::state::*;

impl<'a> PdfViewerApp<'a> {
    pub(super) fn set_view_mode(&mut self, mode: ViewMode) {
        if self.compare_mode.is_some() {
            match mode {
                ViewMode::FitPage => {
                    self.set_compare_fit_mode(super::compare_mode::CompareFitMode::FitPage);
                    return;
                }
                ViewMode::FitWidth | ViewMode::FitTextWidth => {
                    self.set_compare_fit_mode(super::compare_mode::CompareFitMode::FitWidth);
                    return;
                }
                _ => {}
            }
        }
        if self.view.view_mode == mode {
            return;
        }
        if mode == ViewMode::ThumbnailGrid {
            if self.view.view_mode.is_page_view() {
                self.view.last_page_view_mode = self.view.view_mode;
            }
            self.invalidate_page_caches();
            self.spare_pixel_buf = Vec::new();
            self.view.view_mode = ViewMode::ThumbnailGrid;
            self.status_notice = Some(
                "Thumbnail Grid View (Click page, Drag reorder, [BW]/[R] badges, Tab/Enter to view)"
                    .to_string(),
            );
        } else if mode == ViewMode::TextView {
            if self.view.view_mode.is_page_view() {
                self.view.last_page_view_mode = self.view.view_mode;
            }
            self.grid.thumbnail_cache.clear();
            self.grid.thumbnail_cache.shrink_to_fit();
            self.invalidate_page_caches();
            self.view.view_mode = ViewMode::TextView;
            self.view.scroll_y = 0.0;
            self.view.pan_x = 0.0;
            self.status_notice = Some(
                "Reflowable Text View (T) — Click A-/A+ to resize, Copy Text, or Export .md/.tex"
                    .to_string(),
            );
        } else {
            // Free thumbnail & text-view caches immediately when returning to Page View
            self.grid.thumbnail_cache.clear();
            self.grid.thumbnail_cache.shrink_to_fit();
            self.cached_text_view = None;
            self.grid.drag_page = None;
            self.grid.hovered_thumb = None;
            self.view.view_mode = mode;
            self.view.last_page_view_mode = mode;
            if mode == ViewMode::ContinuousScroll {
                self.view.scroll_mode = ScrollMode::ContinuousVertical;
            }
            self.view.scroll_y = 0.0;
            self.view.scroll_x = 0.0;
            self.view.pan_x = 0.0;
            self.invalidate_page_caches();
            let flow_suffix = match self.effective_scroll_mode() {
                ScrollMode::SinglePage => "",
                ScrollMode::ContinuousVertical => " + Continuous Vertical",
                ScrollMode::ContinuousHorizontal => " + Book Horizontal Scroll",
                ScrollMode::MagazineBook => " + Magazine / Book",
            };
            self.status_notice = Some(match mode {
                ViewMode::FitPage => format!("View Mode: Fit Full Page (1){flow_suffix}"),
                ViewMode::FitWidth => format!("View Mode: Fit Page Width (2){flow_suffix}"),
                ViewMode::FitTextWidth => {
                    format!("View Mode: Fit Text Width (3) — Auto-trimmed margins{flow_suffix}")
                }
                ViewMode::TwoPageSpread => {
                    format!("View Mode: Two-Page Side-by-Side Spread (4){flow_suffix}")
                }
                ViewMode::ContinuousScroll => {
                    "View Mode: Continuous Vertical Scroll (5)".to_string()
                }
                ViewMode::ThumbnailGrid => "Thumbnail Grid View".to_string(),
                ViewMode::TextView => "Reflowable Text View (T)".to_string(),
            });
        }
        self.update_title_bar();
        self.request_redraw();
    }

    pub(super) fn toggle_view_mode(&mut self) {
        if self.view.view_mode == ViewMode::ThumbnailGrid {
            let restore = if self.view.last_page_view_mode.is_page_view() {
                self.view.last_page_view_mode
            } else {
                ViewMode::FitPage
            };
            self.set_view_mode(restore);
        } else {
            self.set_view_mode(ViewMode::ThumbnailGrid);
        }
    }

    /// Resolves which page (`current_page_index` vs `current_page_index + 1` in `TwoPageSpread`,
    /// or the hit page in `ContinuousVertical` / `ContinuousHorizontal`) and its corresponding screen `draw_rect` contains `(sx, sy)`.
    pub(super) fn resolve_target_page_and_draw_rect(&self, sx: f64, sy: f64) -> (u16, (i32, i32, u32, u32)) {
        if self.is_continuous_scroll() {
            let ix = sx.round() as i32;
            let iy = sy.round() as i32;
            for &(p_idx, rect) in &self.continuous_draw_rects {
                let (rx, ry, rw, rh) = rect;
                if ix >= rx && ix <= rx + (rw as i32) && iy >= ry && iy <= ry + (rh as i32) {
                    return (p_idx, rect);
                }
            }
            if let Some(&(p_idx, rect)) = self.continuous_draw_rects.iter().min_by_key(|&&(_, (rx, ry, rw, rh))| {
                let cx = rx + (rw as i32) / 2;
                let cy = ry + (rh as i32) / 2;
                (ix - cx).abs() + (iy - cy).abs()
            }) {
                return (p_idx, rect);
            }
        }
        if self.view.view_mode == ViewMode::TwoPageSpread
            || self.effective_scroll_mode() == ScrollMode::MagazineBook
        {
            if let (Some(second_cache), Some(second_rect)) =
                (&self.cached_second_page, self.second_page_draw_rect)
            {
                let (rx, _ry, _rw, _rh) = second_rect;
                if (sx.round() as i32) >= rx - (SPREAD_GAP_PX as i32 / 2) {
                    return (second_cache.page_index, second_rect);
                }
            }
            let left_idx = self
                .cached_page
                .as_ref()
                .map(|c| c.page_index)
                .unwrap_or(self.view.current_page_index);
            return (left_idx, self.page_draw_rect);
        }
        (self.view.current_page_index, self.page_draw_rect)
    }

    /// Converts screen drag start `(sx1, sy1)` and end `(sx2, sy2)` into `(page_idx, PdfRect)`.
    /// If `allow_single_click` is true (used for Stamp Image mode), a simple click produces a
    /// default-sized stamp box centered at `(sx1, sy1)`.
    pub(super) fn screen_drag_to_pdf_rect(
        &self,
        sx1: f64,
        sy1: f64,
        sx2: f64,
        sy2: f64,
        allow_single_click: bool,
    ) -> Option<(u16, PdfRect)> {
        let doc = self.doc.as_ref()?;
        let (page_idx, (px, py, pw, ph)) = self.resolve_target_page_and_draw_rect(sx1, sy1);
        let page = doc.pages().get(page_idx).ok()?;
        if pw == 0 || ph == 0 {
            return None;
        }

        let mut bx1 = (sx1 - px as f64).clamp(0.0, pw as f64) as i32;
        let mut by1 = (sy1 - py as f64).clamp(0.0, ph as f64) as i32;
        let mut bx2 = (sx2 - px as f64).clamp(0.0, pw as f64) as i32;
        let mut by2 = (sy2 - py as f64).clamp(0.0, ph as f64) as i32;

        if (bx2 - bx1).abs() < 4 && (by2 - by1).abs() < 4 {
            if !allow_single_click {
                return None;
            }
            // Default stamp size (~22% of page width, preserving stamp aspect ratio)
            let aspect = self
                .pending_stamp_image
                .as_ref()
                .map(|s| (s.height as f32 / (s.width.max(1) as f32)).clamp(0.15, 4.0))
                .unwrap_or(0.45);
            let default_w = ((pw as f32) * 0.22).max(40.0) as i32;
            let default_h = ((default_w as f32) * aspect).max(20.0) as i32;
            let cx = bx1;
            let cy = by1;
            bx1 = (cx - default_w / 2).clamp(0, pw as i32);
            bx2 = (cx + default_w / 2).clamp(0, pw as i32);
            by1 = (cy - default_h / 2).clamp(0, ph as i32);
            by2 = (cy + default_h / 2).clamp(0, ph as i32);
        }

        let config = PdfRenderConfig::new()
            .set_fixed_width(pw as i32)
            .set_fixed_height(ph as i32);

        let (pt1_x, pt1_y, pt2_x, pt2_y) = match (
            page.pixels_to_points(bx1, by1, &config),
            page.pixels_to_points(bx2, by2, &config),
        ) {
            (Ok((x1, y1)), Ok((x2, y2))) => (x1.value, y1.value, x2.value, y2.value),
            _ => {
                let page_w = page.width().value;
                let page_h = page.height().value;
                let u1 = (bx1 as f32) / (pw as f32);
                let v1 = (by1 as f32) / (ph as f32);
                let u2 = (bx2 as f32) / (pw as f32);
                let v2 = (by2 as f32) / (ph as f32);
                (
                    u1 * page_w,
                    (1.0 - v1) * page_h,
                    u2 * page_w,
                    (1.0 - v2) * page_h,
                )
            }
        };

        let bottom = pt1_y.min(pt2_y);
        let top = pt1_y.max(pt2_y);
        let left = pt1_x.min(pt2_x);
        let right = pt1_x.max(pt2_x);

        Some((page_idx, PdfRect::new_from_values(bottom, left, top, right)))
    }

    /// Converts screen coordinates `(sx, sy)` into `(page_idx, x_pts, y_pts)` if `(sx, sy)` lies inside a rendered page.
    pub(super) fn screen_point_to_pdf_point(&self, sx: f64, sy: f64) -> Option<(u16, PdfPoints, PdfPoints)> {
        let doc = self.doc.as_ref()?;
        let (page_idx, (px, py, pw, ph)) = self.resolve_target_page_and_draw_rect(sx, sy);
        if pw == 0 || ph == 0 {
            return None;
        }
        let ix = sx.round() as i32;
        let iy = sy.round() as i32;
        if ix < px || ix > px + (pw as i32) || iy < py || iy > py + (ph as i32) {
            return None;
        }
        let bx = (ix - px).clamp(0, pw as i32);
        let by = (iy - py).clamp(0, ph as i32);
        let page = doc.pages().get(page_idx).ok()?;
        let config = PdfRenderConfig::new()
            .set_fixed_width(pw as i32)
            .set_fixed_height(ph as i32);
        match page.pixels_to_points(bx, by, &config) {
            Ok((pt_x, pt_y)) => Some((page_idx, pt_x, pt_y)),
            Err(_) => {
                let page_w = page.width().value;
                let page_h = page.height().value;
                let u = (bx as f32) / (pw as f32);
                let v = (by as f32) / (ph as f32);
                Some((
                    page_idx,
                    PdfPoints::new(u * page_w),
                    PdfPoints::new((1.0 - v) * page_h),
                ))
            }
        }
    }

    /// Converts screen drag endpoints `(sx1, sy1) -> (sx2, sy2)` into ordered PDF coordinates
    /// `(page_idx, (pt1_x, pt1_y), (pt2_x, pt2_y))` without collapsing into a rectangle.
    pub(super) fn screen_drag_to_pdf_endpoints(
        &self,
        sx1: f64,
        sy1: f64,
        sx2: f64,
        sy2: f64,
    ) -> Option<(u16, (f32, f32), (f32, f32))> {
        let doc = self.doc.as_ref()?;
        let (page_idx, (px, py, pw, ph)) = self.resolve_target_page_and_draw_rect(sx1, sy1);
        let page = doc.pages().get(page_idx).ok()?;
        if pw == 0 || ph == 0 {
            return None;
        }
        let bx1 = (sx1 - px as f64).clamp(0.0, pw as f64) as i32;
        let by1 = (sy1 - py as f64).clamp(0.0, ph as f64) as i32;
        let bx2 = (sx2 - px as f64).clamp(0.0, pw as f64) as i32;
        let by2 = (sy2 - py as f64).clamp(0.0, ph as f64) as i32;
        if (bx2 - bx1).abs() < 3 && (by2 - by1).abs() < 3 {
            return None;
        }
        let config = PdfRenderConfig::new()
            .set_fixed_width(pw as i32)
            .set_fixed_height(ph as i32);
        let pts = match (
            page.pixels_to_points(bx1, by1, &config),
            page.pixels_to_points(bx2, by2, &config),
        ) {
            (Ok((x1, y1)), Ok((x2, y2))) => ((x1.value, y1.value), (x2.value, y2.value)),
            _ => {
                let page_w = page.width().value;
                let page_h = page.height().value;
                (
                    ((bx1 as f32 / pw as f32) * page_w, (1.0 - by1 as f32 / ph as f32) * page_h),
                    ((bx2 as f32 / pw as f32) * page_w, (1.0 - by2 as f32 / ph as f32) * page_h),
                )
            }
        };
        Some((page_idx, pts.0, pts.1))
    }

    /// Resolves any internal destination or external URI link at screen coordinates `(sx, sy)`.
    pub(super) fn resolve_link_at_screen_pos(&self, sx: f64, sy: f64) -> Option<ResolvedLinkTarget> {
        let (page_idx, pt_x, pt_y) = self.screen_point_to_pdf_point(sx, sy)?;
        let doc = self.doc.as_ref()?;
        let page = doc.pages().get(page_idx).ok()?;

        let extract_target = |link: &PdfLink<'_>| -> Option<ResolvedLinkTarget> {
            if let Some(dest) = link.destination() {
                if let Ok(target_p) = dest.page_index() {
                    return Some(ResolvedLinkTarget::InternalPage(target_p));
                }
            }
            if let Some(action) = link.action() {
                match action {
                    PdfAction::LocalDestination(local) => {
                        if let Ok(dest) = local.destination() {
                            if let Ok(target_p) = dest.page_index() {
                                return Some(ResolvedLinkTarget::InternalPage(target_p));
                            }
                        }
                    }
                    PdfAction::Uri(uri_act) => {
                        if let Ok(url) = uri_act.uri() {
                            let trimmed = url.trim().to_string();
                            if !trimmed.is_empty() {
                                return Some(ResolvedLinkTarget::ExternalUrl(trimmed));
                            }
                        }
                    }
                    _ => {}
                }
            }
            None
        };

        if let Some(link) = page.links().link_at_point(pt_x, pt_y) {
            if let Some(t) = extract_target(&link) {
                return Some(t);
            }
        }

        for link in page.links().iter() {
            if let Ok(r) = link.rect() {
                let left = r.left().value.min(r.right().value);
                let right = r.left().value.max(r.right().value);
                let bottom = r.bottom().value.min(r.top().value);
                let top = r.bottom().value.max(r.top().value);
                if pt_x.value >= left
                    && pt_x.value <= right
                    && pt_y.value >= bottom
                    && pt_y.value <= top
                {
                    if let Some(t) = extract_target(&link) {
                        return Some(t);
                    }
                }
            }
        }
        None
    }

    /// Pushes `(self.view.current_page_index, self.view.scroll_y)` onto `self.view.nav_back_stack`,
    /// clears `self.view.nav_forward_stack`, and enforces the hard 50-entry history cap.
    pub(super) fn push_nav_history(&mut self) {
        let entry = (self.view.current_page_index, self.view.scroll_y);
        if self.view.nav_back_stack.back() != Some(&entry) {
            while self.view.nav_back_stack.len() >= MAX_NAV_HISTORY {
                self.view.nav_back_stack.pop_front();
            }
            self.view.nav_back_stack.push_back(entry);
        }
        self.view.nav_forward_stack.clear();
    }

    /// Navigates back in the `(page, scroll)` history (`Alt+Left`).
    pub(super) fn navigate_back(&mut self) {
        let Some((prev_page, prev_scroll)) = self.view.nav_back_stack.pop_back() else {
            self.status_notice = Some("No previous location in navigation history".to_string());
            self.update_title_bar();
            self.request_redraw();
            return;
        };
        while self.view.nav_back_stack.len() + self.view.nav_forward_stack.len() >= MAX_NAV_HISTORY {
            if !self.view.nav_forward_stack.is_empty() {
                self.view.nav_forward_stack.remove(0);
            } else {
                break;
            }
        }
        self.view.nav_forward_stack
            .push((self.view.current_page_index, self.view.scroll_y));
        let total = self.total_pages();
        if total > 0 {
            self.view.current_page_index = prev_page.min(total - 1);
            self.view.scroll_y = prev_scroll;
            self.invalidate_page_caches();
            self.status_notice = Some(format!(
                "Navigated Back to Page {} (Alt+Right to go Forward)",
                self.view.current_page_index + 1
            ));
            self.update_title_bar();
            self.request_redraw();
        }
    }

    /// Navigates forward in the `(page, scroll)` history (`Alt+Right`).
    pub(super) fn navigate_forward(&mut self) {
        let Some((next_page, next_scroll)) = self.view.nav_forward_stack.pop() else {
            self.status_notice = Some("No forward location in navigation history".to_string());
            self.update_title_bar();
            self.request_redraw();
            return;
        };
        while self.view.nav_back_stack.len() + self.view.nav_forward_stack.len() >= MAX_NAV_HISTORY {
            if self.view.nav_back_stack.pop_front().is_none() {
                break;
            }
        }
        self.view.nav_back_stack
            .push_back((self.view.current_page_index, self.view.scroll_y));
        let total = self.total_pages();
        if total > 0 {
            self.view.current_page_index = next_page.min(total - 1);
            self.view.scroll_y = next_scroll;
            self.invalidate_page_caches();
            self.status_notice = Some(format!(
                "Navigated Forward to Page {}",
                self.view.current_page_index + 1
            ));
            self.update_title_bar();
            self.request_redraw();
        }
    }

    /// Opens an external HTTP/HTTPS/mailto URL in the OS default browser after user confirmation.
    pub(super) fn open_external_url_in_browser(url: &str) -> anyhow::Result<()> {
        let trimmed = url.trim();
        let lower = trimmed.to_ascii_lowercase();
        if !(lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("mailto:"))
            || trimmed
                .chars()
                .any(|c| c.is_control() || c.is_whitespace() || c == '"' || c == '\'')
        {
            anyhow::bail!("Refused unsafe URL scheme (only http://, https://, and mailto: allowed)");
        }

        #[cfg(target_os = "windows")]
        {
            #[link(name = "shell32")]
            unsafe extern "system" {
                fn ShellExecuteW(
                    hwnd: *mut std::ffi::c_void,
                    lp_operation: *const u16,
                    lp_file: *const u16,
                    lp_parameters: *const u16,
                    lp_directory: *const u16,
                    n_show_cmd: i32,
                ) -> isize;
            }
            const SW_SHOWNORMAL: i32 = 1;
            let op_w: [u16; 5] = [b'o' as u16, b'p' as u16, b'e' as u16, b'n' as u16, 0];
            let url_w: Vec<u16> = trimmed.encode_utf16().chain(std::iter::once(0)).collect();
            let rc = unsafe {
                ShellExecuteW(
                    std::ptr::null_mut(),
                    op_w.as_ptr(),
                    url_w.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    SW_SHOWNORMAL,
                )
            };
            if rc <= 32 {
                anyhow::bail!("Windows ShellExecuteW failed with code {rc}");
            }
            Ok(())
        }

        #[cfg(not(target_os = "windows"))]
        {
            let child = {
                #[cfg(target_os = "macos")]
                {
                    std::process::Command::new("open").arg(trimmed).spawn()?
                }
                #[cfg(not(target_os = "macos"))]
                {
                    std::process::Command::new("xdg-open").arg(trimmed).spawn()?
                }
            };
            std::thread::spawn(move || {
                let mut c = child;
                let _ = c.wait();
            });
            Ok(())
        }
    }

    /// Populates `self.cached_char_boxes` for `page_idx` ONLY, immediately dropping any previous page's character boxes.
    pub(super) fn ensure_page_char_boxes(&mut self, page_idx: u16) {
        if self
            .cached_char_boxes
            .as_ref()
            .map_or(false, |(cached_p, _)| *cached_p == page_idx)
        {
            return;
        }
        self.cached_char_boxes = None;
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let Ok(page) = doc.pages().get(page_idx) else {
            return;
        };
        let Ok(text_page) = page.text() else {
            return;
        };

        let mut boxes = Vec::new();
        for ch in text_page.chars().iter() {
            let Some(uc) = ch.unicode_char() else {
                continue;
            };
            if uc == '\0' {
                continue;
            }
            let rect_opt = ch
                .loose_bounds()
                .or_else(|_| ch.tight_bounds())
                .ok()
                .and_then(|b| {
                    let bottom = b.bottom().value.min(b.top().value);
                    let top = b.bottom().value.max(b.top().value);
                    let left = b.left().value.min(b.right().value);
                    let right = b.left().value.max(b.right().value);
                    if (right - left) >= 0.05 && (top - bottom) >= 0.05 {
                        Some(PdfRect::new_from_values(bottom, left, top, right))
                    } else {
                        None
                    }
                });
            boxes.push(PageCharBox {
                ch: uc,
                rect: rect_opt,
            });
        }
        self.cached_char_boxes = Some((page_idx, boxes));
    }

    pub(super) fn clear_text_selection(&mut self) {
        self.selected_text.clear();
        self.selected_text_page = None;
        self.selected_text_rects.clear();
    }

    /// Selects all characters on `page_idx` whose bounding boxes intersect `pdf_rect`
    /// and populates `self.selected_text` and `self.selected_text_rects`.
    pub(super) fn select_text_in_pdf_rect(&mut self, page_idx: u16, pdf_rect: PdfRect) -> usize {
        self.ensure_page_char_boxes(page_idx);
        let Some((cached_p, ref chars)) = self.cached_char_boxes else {
            self.clear_text_selection();
            return 0;
        };
        if cached_p != page_idx || chars.is_empty() {
            self.clear_text_selection();
            return 0;
        }

        let sel_bottom = pdf_rect.bottom().value.min(pdf_rect.top().value);
        let sel_top = pdf_rect.bottom().value.max(pdf_rect.top().value);
        let sel_left = pdf_rect.left().value.min(pdf_rect.right().value);
        let sel_right = pdf_rect.left().value.max(pdf_rect.right().value);

        let mut text_out = String::new();
        let mut line_rects: Vec<PdfRect> = Vec::new();
        let mut prev_rect: Option<PdfRect> = None;

        for item in chars.iter() {
            let Some(cb) = item.rect else {
                continue;
            };
            let cx = (cb.left().value + cb.right().value) * 0.5;
            let cy = (cb.bottom().value + cb.top().value) * 0.5;
            let overlaps = cb.left().value <= sel_right
                && cb.right().value >= sel_left
                && cb.bottom().value <= sel_top
                && cb.top().value >= sel_bottom;
            let center_in =
                cx >= sel_left && cx <= sel_right && cy >= sel_bottom && cy <= sel_top;

            if !(center_in || overlaps) {
                continue;
            }

            if item.ch == '\r' {
                continue;
            }

            if let Some(pr) = prev_rect {
                let pr_mid_y = (pr.bottom().value + pr.top().value) * 0.5;
                let cb_mid_y = (cb.bottom().value + cb.top().value) * 0.5;
                let lh = (pr.top().value - pr.bottom().value).max(4.0);
                if (pr_mid_y - cb_mid_y).abs() >= lh * 0.65 {
                    if !text_out.ends_with('\n') && !text_out.is_empty() {
                        text_out.push('\n');
                    }
                } else {
                    let gap_x = cb.left().value - pr.right().value;
                    let cw = (pr.right().value - pr.left().value).max(2.0);
                    if gap_x > cw * 0.45
                        && !text_out.ends_with(' ')
                        && !text_out.ends_with('\n')
                        && !item.ch.is_whitespace()
                    {
                        text_out.push(' ');
                    }
                }
            }

            text_out.push(item.ch);
            if !item.ch.is_whitespace() {
                prev_rect = Some(cb);
            }

            if let Some(last) = line_rects.last_mut() {
                let last_mid_y = (last.bottom().value + last.top().value) * 0.5;
                let cb_mid_y = (cb.bottom().value + cb.top().value) * 0.5;
                let lh = (last.top().value - last.bottom().value).max(4.0);
                if (last_mid_y - cb_mid_y).abs() < lh * 0.65 {
                    *last = PdfRect::new_from_values(
                        last.bottom().value.min(cb.bottom().value),
                        last.left().value.min(cb.left().value),
                        last.top().value.max(cb.top().value),
                        last.right().value.max(cb.right().value),
                    );
                    continue;
                }
            }
            line_rects.push(cb);
        }

        let trimmed = text_out.trim().to_string();
        if trimmed.is_empty() || line_rects.is_empty() {
            self.clear_text_selection();
            return 0;
        }

        let char_count = trimmed.chars().count();
        self.selected_text = trimmed;
        self.selected_text_page = Some(page_idx);
        self.selected_text_rects = line_rects;
        char_count
    }

    /// Selects text flowing in reading order between two PDF points `(start_x, start_y)` and
    /// `(end_x, end_y)`. Falls back to rectangular selection if the page has no text layer.
    pub(super) fn select_text_between_points(
        &mut self,
        page_idx: u16,
        start_x: f32,
        start_y: f32,
        end_x: f32,
        end_y: f32,
    ) -> usize {
        self.ensure_page_char_boxes(page_idx);
        let Some((cached_p, ref chars)) = self.cached_char_boxes else {
            self.clear_text_selection();
            return 0;
        };
        if cached_p != page_idx || chars.is_empty() {
            self.clear_text_selection();
            return 0;
        }

        let nearest_idx = |px: f32, py: f32| -> Option<usize> {
            let mut best: Option<(usize, f32)> = None;
            for (idx, item) in chars.iter().enumerate() {
                let Some(b) = item.rect else {
                    continue;
                };
                let l = b.left().value.min(b.right().value);
                let r = b.left().value.max(b.right().value);
                let bot = b.bottom().value.min(b.top().value);
                let top = b.bottom().value.max(b.top().value);
                let dx = if px < l {
                    l - px
                } else if px > r {
                    px - r
                } else {
                    0.0
                };
                let dy = if py < bot {
                    bot - py
                } else if py > top {
                    py - top
                } else {
                    0.0
                };
                let score = dx * dx + (dy * 3.5) * (dy * 3.5);
                if best.map_or(true, |(_, d)| score < d) {
                    best = Some((idx, score));
                    if score == 0.0 {
                        break;
                    }
                }
            }
            best.map(|(i, _)| i)
        };

        let (Some(i1), Some(i2)) = (nearest_idx(start_x, start_y), nearest_idx(end_x, end_y)) else {
            return self.select_text_in_pdf_rect(
                page_idx,
                PdfRect::new_from_values(
                    start_y.min(end_y),
                    start_x.min(end_x),
                    start_y.max(end_y),
                    start_x.max(end_x),
                ),
            );
        };
        let (lo, hi) = if i1 <= i2 { (i1, i2) } else { (i2, i1) };

        let mut text_out = String::new();
        let mut line_rects: Vec<PdfRect> = Vec::new();
        let mut prev_rect: Option<PdfRect> = None;

        for item in &chars[lo..=hi] {
            if item.ch == '\r' {
                continue;
            }
            let Some(cb) = item.rect else {
                if item.ch == '\n' && !text_out.ends_with('\n') && !text_out.is_empty() {
                    text_out.push('\n');
                }
                continue;
            };
            if let Some(pr) = prev_rect {
                let pr_mid_y = (pr.bottom().value + pr.top().value) * 0.5;
                let cb_mid_y = (cb.bottom().value + cb.top().value) * 0.5;
                let lh = (pr.top().value - pr.bottom().value).max(4.0);
                if (pr_mid_y - cb_mid_y).abs() >= lh * 0.65 {
                    if !text_out.ends_with('\n') && !text_out.is_empty() {
                        text_out.push('\n');
                    }
                } else {
                    let gap_x = cb.left().value - pr.right().value;
                    let cw = (pr.right().value - pr.left().value).max(2.0);
                    if gap_x > cw * 0.45
                        && !text_out.ends_with(' ')
                        && !text_out.ends_with('\n')
                        && !item.ch.is_whitespace()
                    {
                        text_out.push(' ');
                    }
                }
            }

            text_out.push(item.ch);
            if !item.ch.is_whitespace() {
                prev_rect = Some(cb);
            } else if line_rects.is_empty() {
                continue;
            }

            if let Some(last) = line_rects.last_mut() {
                let last_mid_y = (last.bottom().value + last.top().value) * 0.5;
                let cb_mid_y = (cb.bottom().value + cb.top().value) * 0.5;
                let lh = (last.top().value - last.bottom().value).max(4.0);
                let gap_h = (cb.left().value - last.right().value)
                    .max(last.left().value - cb.right().value);
                if (last_mid_y - cb_mid_y).abs() < lh * 0.65 && gap_h < lh * 3.5 {
                    *last = PdfRect::new_from_values(
                        last.bottom().value.min(cb.bottom().value),
                        last.left().value.min(cb.left().value),
                        last.top().value.max(cb.top().value),
                        last.right().value.max(cb.right().value),
                    );
                    continue;
                }
            }
            if !item.ch.is_whitespace() {
                line_rects.push(cb);
            }
        }

        let trimmed = text_out.trim().to_string();
        if trimmed.is_empty() || line_rects.is_empty() {
            self.clear_text_selection();
            return 0;
        }
        let char_count = trimmed.chars().count();
        self.selected_text = trimmed;
        self.selected_text_page = Some(page_idx);
        self.selected_text_rects = line_rects;
        char_count
    }

    /// Selects the contiguous word under `(pt_x, pt_y)` on `page_idx` (triggered by double-click in `MouseMode::Select`).
    pub(super) fn select_word_at_pdf_point(
        &mut self,
        page_idx: u16,
        pt_x: PdfPoints,
        pt_y: PdfPoints,
    ) -> bool {
        self.ensure_page_char_boxes(page_idx);
        let Some((cached_p, ref chars)) = self.cached_char_boxes else {
            return false;
        };
        if cached_p != page_idx || chars.is_empty() {
            return false;
        }

        let is_word_char = |c: char| c.is_alphanumeric() || c == '_' || c == '-';
        let x = pt_x.value;
        let y = pt_y.value;

        let mut hit_idx: Option<usize> = None;
        let mut best_dist_sq = 64.0_f32; // Within 8pt tolerance
        for (idx, item) in chars.iter().enumerate() {
            if !is_word_char(item.ch) {
                continue;
            }
            let Some(r) = item.rect else {
                continue;
            };
            let dx = if x < r.left().value {
                r.left().value - x
            } else if x > r.right().value {
                x - r.right().value
            } else {
                0.0
            };
            let dy = if y < r.bottom().value {
                r.bottom().value - y
            } else if y > r.top().value {
                y - r.top().value
            } else {
                0.0
            };
            let d2 = dx * dx + dy * dy;
            if d2 <= best_dist_sq {
                best_dist_sq = d2;
                hit_idx = Some(idx);
                if d2 == 0.0 {
                    break;
                }
            }
        }

        let Some(center_idx) = hit_idx else {
            return false;
        };

        let mut start = center_idx;
        while start > 0 && is_word_char(chars[start - 1].ch) {
            if let (Some(r_cur), Some(r_prev)) = (chars[start].rect, chars[start - 1].rect) {
                let lh = (r_cur.top().value - r_cur.bottom().value).max(4.0);
                if ((r_cur.bottom().value - r_prev.bottom().value).abs() > lh * 0.8)
                    || ((r_cur.left().value - r_prev.right().value) > lh * 0.6)
                {
                    break;
                }
            }
            start -= 1;
        }

        let mut end = center_idx;
        while end + 1 < chars.len() && is_word_char(chars[end + 1].ch) {
            if let (Some(r_cur), Some(r_next)) = (chars[end].rect, chars[end + 1].rect) {
                let lh = (r_cur.top().value - r_cur.bottom().value).max(4.0);
                if ((r_cur.bottom().value - r_next.bottom().value).abs() > lh * 0.8)
                    || ((r_next.left().value - r_cur.right().value) > lh * 0.6)
                {
                    break;
                }
            }
            end += 1;
        }

        let mut word = String::new();
        let mut union_rect: Option<PdfRect> = None;
        for item in &chars[start..=end] {
            word.push(item.ch);
            if let Some(cb) = item.rect {
                union_rect = Some(match union_rect {
                    Some(u) => PdfRect::new_from_values(
                        u.bottom().value.min(cb.bottom().value),
                        u.left().value.min(cb.left().value),
                        u.top().value.max(cb.top().value),
                        u.right().value.max(cb.right().value),
                    ),
                    None => cb,
                });
            }
        }

        if word.is_empty() {
            return false;
        }
        self.selected_text = word;
        self.selected_text_page = Some(page_idx);
        self.selected_text_rects = union_rect.into_iter().collect();
        true
    }

    /// Copies `text` to the OS system clipboard without external crate dependencies.
    pub(super) fn copy_text_to_os_clipboard(text: &str) -> anyhow::Result<()> {
        #[cfg(target_os = "windows")]
        {
            const CF_UNICODETEXT: u32 = 13;
            const GMEM_MOVEABLE: u32 = 0x0002;
            #[link(name = "user32")]
            unsafe extern "system" {
                fn OpenClipboard(hwnd: *mut std::ffi::c_void) -> i32;
                fn EmptyClipboard() -> i32;
                fn SetClipboardData(
                    format: u32,
                    hmem: *mut std::ffi::c_void,
                ) -> *mut std::ffi::c_void;
                fn CloseClipboard() -> i32;
            }
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn GlobalAlloc(flags: u32, bytes: usize) -> *mut std::ffi::c_void;
                fn GlobalLock(hmem: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
                fn GlobalUnlock(hmem: *mut std::ffi::c_void) -> i32;
                fn GlobalFree(hmem: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
            }
            let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0u16)).collect();
            let byte_len = wide
                .len()
                .checked_mul(std::mem::size_of::<u16>())
                .ok_or_else(|| anyhow::anyhow!("Clipboard text too large"))?;
            unsafe {
                let mut opened = false;
                for _ in 0..5 {
                    if OpenClipboard(std::ptr::null_mut()) != 0 {
                        opened = true;
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                if !opened {
                    anyhow::bail!("Failed to open Windows clipboard");
                }
                if EmptyClipboard() == 0 {
                    CloseClipboard();
                    anyhow::bail!("Failed to empty Windows clipboard");
                }
                let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
                if hmem.is_null() {
                    CloseClipboard();
                    anyhow::bail!("GlobalAlloc failed for clipboard");
                }
                let dst = GlobalLock(hmem) as *mut u16;
                if dst.is_null() {
                    GlobalFree(hmem);
                    CloseClipboard();
                    anyhow::bail!("GlobalLock failed for clipboard");
                }
                std::ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
                GlobalUnlock(hmem);
                if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
                    GlobalFree(hmem);
                    CloseClipboard();
                    anyhow::bail!("SetClipboardData failed");
                }
                CloseClipboard();
            }
            return Ok(());
        }

        #[cfg(not(target_os = "windows"))]
        {
            use std::io::Write;
            use std::process::{Command, Stdio};

            #[cfg(target_os = "macos")]
            let mut child = Command::new("pbcopy").stdin(Stdio::piped()).spawn()?;

            #[cfg(target_os = "linux")]
            let mut child = Command::new("wl-copy")
                .stdin(Stdio::piped())
                .spawn()
                .or_else(|_| {
                    Command::new("xclip")
                        .args(["-selection", "clipboard"])
                        .stdin(Stdio::piped())
                        .spawn()
                })?;

            if let Some(mut stdin) = child.stdin.take() {
                stdin.write_all(text.as_bytes())?;
            }
            let status = child.wait()?;
            if !status.success() {
                anyhow::bail!("Clipboard command exited with status {status}");
            }
            Ok(())
        }
    }

    /// Reads plain UTF-8 text from the OS system clipboard without external crate dependencies.
    pub(super) fn read_text_from_os_clipboard() -> anyhow::Result<String> {
        #[cfg(target_os = "windows")]
        {
            const CF_UNICODETEXT: u32 = 13;
            #[link(name = "user32")]
            unsafe extern "system" {
                fn OpenClipboard(hwnd: *mut std::ffi::c_void) -> i32;
                fn GetClipboardData(format: u32) -> *mut std::ffi::c_void;
                fn CloseClipboard() -> i32;
            }
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn GlobalLock(hmem: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
                fn GlobalUnlock(hmem: *mut std::ffi::c_void) -> i32;
                fn GlobalSize(hmem: *mut std::ffi::c_void) -> usize;
            }
            unsafe {
                let mut opened = false;
                for _ in 0..5 {
                    if OpenClipboard(std::ptr::null_mut()) != 0 {
                        opened = true;
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                if !opened {
                    anyhow::bail!("Failed to open Windows clipboard");
                }
                let hmem = GetClipboardData(CF_UNICODETEXT);
                if hmem.is_null() {
                    CloseClipboard();
                    return Ok(String::new());
                }
                let max_units = GlobalSize(hmem) / std::mem::size_of::<u16>();
                let ptr = GlobalLock(hmem) as *const u16;
                if ptr.is_null() || max_units == 0 {
                    CloseClipboard();
                    return Ok(String::new());
                }
                let raw = std::slice::from_raw_parts(ptr, max_units);
                let len = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
                let text = String::from_utf16_lossy(&raw[..len]).replace("\r\n", "\n");
                GlobalUnlock(hmem);
                CloseClipboard();
                return Ok(text);
            }
        }

        #[cfg(not(target_os = "windows"))]
        {
            use std::process::Command;

            #[cfg(target_os = "macos")]
            let out = Command::new("pbpaste").output()?;

            #[cfg(target_os = "linux")]
            let out = Command::new("wl-paste")
                .arg("-n")
                .output()
                .or_else(|_| {
                    Command::new("xclip")
                        .args(["-selection", "clipboard", "-o"])
                        .output()
                })?;

            if !out.status.success() {
                anyhow::bail!("Clipboard read failed with status {}", out.status);
            }
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        }
    }

    /// Copies `self.selected_text` to the OS clipboard (`Ctrl/Cmd+C`).
    pub(super) fn copy_selected_text_to_clipboard(&mut self) {
        if self.selected_text.is_empty() {
            self.status_notice = Some(
                "No text selected — Drag or double-click text in Select mode first".to_string(),
            );
            self.update_title_bar();
            self.request_redraw();
            return;
        }
        let count = self.selected_text.chars().count();
        match Self::copy_text_to_os_clipboard(&self.selected_text) {
            Ok(()) => {
                self.status_notice = Some(format!("Copied {count} character(s) to clipboard"));
            }
            Err(e) => {
                self.status_notice = Some(format!("Clipboard copy failed: {e}"));
            }
        }
        self.update_title_bar();
        self.request_redraw();
    }

    pub(super) fn navigate_to_page(&mut self, new_index: u16) {
        let total = self.total_pages();
        if total == 0 {
            return;
        }
        let clamped = new_index.min(total - 1);
        if clamped != self.view.current_page_index {
            let mag_prev = if self.effective_scroll_mode() == ScrollMode::MagazineBook
                && self.page_turn_anim_ms > 0
                && self.view.view_mode.is_page_view()
                && !self.is_markdown_tab()
                && !self.is_comic_tab()
            {
                self.capture_pdf_spread_snapshot()
            } else {
                None
            };
            let dir = if clamped > self.view.current_page_index { 1 } else { -1 };
            self.view.current_page_index = clamped;
            self.view.scroll_y = 0.0;
            self.view.scroll_x = 0.0;
            self.invalidate_page_caches();
            if let Some((rect, px)) = mag_prev {
                self.trigger_spread_curl(dir, rect, px);
            } else {
                self.trigger_page_turn_anim(dir);
            }
            self.status_notice = None;
            self.update_title_bar();
            self.request_redraw();
        }
    }

    pub(super) fn step_pages_forward(&mut self) {
        if self.is_comic_tab() {
            self.comic_step_page(1);
            return;
        }
        let total = self.total_pages();
        if total == 0 {
            return;
        }
        if self.effective_scroll_mode() == ScrollMode::MagazineBook {
            if self.view.current_page_index == 0 {
                if total > 1 {
                    self.navigate_to_page(1);
                }
            } else {
                let left = if self.view.current_page_index % 2 == 0 {
                    self.view.current_page_index - 1
                } else {
                    self.view.current_page_index
                };
                if left + 2 < total {
                    self.navigate_to_page(left + 2);
                }
            }
            return;
        }
        let step = if self.view.view_mode == ViewMode::TwoPageSpread {
            2
        } else {
            1
        };
        if self.view.current_page_index + step < total {
            self.navigate_to_page(self.view.current_page_index + step);
        } else if self.view.current_page_index + 1 < total {
            self.navigate_to_page(total - 1);
        }
    }

    pub(super) fn step_pages_backward(&mut self) {
        if self.is_comic_tab() {
            self.comic_step_page(-1);
            return;
        }
        if self.effective_scroll_mode() == ScrollMode::MagazineBook {
            if self.view.current_page_index == 0 {
                return;
            }
            let left = if self.view.current_page_index % 2 == 0 {
                self.view.current_page_index - 1
            } else {
                self.view.current_page_index
            };
            if left <= 1 {
                self.navigate_to_page(0);
            } else {
                self.navigate_to_page(left - 2);
            }
            return;
        }
        let step = if self.view.view_mode == ViewMode::TwoPageSpread {
            2
        } else {
            1
        };
        if self.view.current_page_index > 0 {
            self.navigate_to_page(self.view.current_page_index.saturating_sub(step));
        }
    }

    /// Sets `self.view.zoom_level` (clamped to `25%..=800%`) while adjusting `self.view.pan_x` and `self.view.scroll_y`
    /// so the document point under `(anchor_x, anchor_y)` stays fixed on screen.
    pub(super) fn set_zoom_around_cursor(&mut self, new_zoom: f32, anchor_x: f64, anchor_y: f64) {
        if self.compare_mode.is_some() {
            let clamped = new_zoom.clamp(MIN_ZOOM_LEVEL, 4.0);
            if (clamped - self.view.zoom_level).abs() < 0.001 {
                return;
            }
            self.view.zoom_level = clamped;
            if let Some(ref mut cmp) = self.compare_mode {
                cmp.invalidate_caches();
            }
            self.status_notice = Some(format!("Compare Zoom: {:.0}%", self.view.zoom_level * 100.0));
            self.update_title_bar();
            self.request_redraw();
            return;
        }
        let clamped = new_zoom.clamp(MIN_ZOOM_LEVEL, MAX_ZOOM_LEVEL);
        let old_zoom = self.view.zoom_level.clamp(MIN_ZOOM_LEVEL, MAX_ZOOM_LEVEL);
        if (clamped - old_zoom).abs() < 0.001 {
            return;
        }
        let ratio = clamped / old_zoom;

        let (sidebar_w, top_bars_h, content_w, content_h) = if let Some(w) = self.window.as_ref() {
            let sz = w.inner_size();
            let sf = self.effective_scale_factor(w.scale_factor());
            let sw = self.sidebar_width_px(sf).min(sz.width.saturating_sub(64));
            let th = self.top_bars_height_px(sf).min(sz.height.saturating_sub(32));
            let sb = self
                .status_bar_height_px(sf)
                .min(sz.height.saturating_sub(th + 16));
            (
                sw,
                th,
                sz.width.saturating_sub(sw).max(1),
                sz.height.saturating_sub(th + sb).max(1),
            )
        } else {
            (0, 52, 1024, 1006)
        };

        let (_, (draw_x, draw_y, old_w, old_h)) =
            self.resolve_target_page_and_draw_rect(anchor_x, anchor_y);

        if old_w > 0 && old_h > 0 {
            let in_page_x = anchor_x >= draw_x as f64 && anchor_x <= (draw_x + old_w as i32) as f64;
            let in_page_y = anchor_y >= draw_y as f64 && anchor_y <= (draw_y + old_h as i32) as f64;

            let (ax, u) = if in_page_x {
                (
                    anchor_x as f32,
                    ((anchor_x as f32 - draw_x as f32) / (old_w as f32)).clamp(0.0, 1.0),
                )
            } else {
                (
                    (sidebar_w as f32) + (content_w as f32) * 0.5,
                    0.5,
                )
            };
            let (ay, v) = if in_page_y {
                (
                    anchor_y as f32,
                    ((anchor_y as f32 - draw_y as f32) / (old_h as f32)).clamp(0.0, 1.0),
                )
            } else {
                (
                    (top_bars_h as f32) + (content_h as f32) * 0.5,
                    0.5,
                )
            };

            let new_w = (old_w as f32) * ratio;
            let new_h = (old_h as f32) * ratio;
            let new_draw_x = ax - u * new_w;
            let new_draw_y = ay - v * new_h;

            match self.effective_scroll_mode() {
                ScrollMode::ContinuousHorizontal => {
                    self.view.pan_x = 0.0;
                    self.view.scroll_x = ((sidebar_w + PAGE_MARGIN_PX) as f32) - new_draw_x;
                    if new_h > content_h as f32 {
                        self.view.scroll_y = ((top_bars_h as f32) - new_draw_y)
                            .clamp(0.0, (new_h - content_h as f32).max(0.0));
                    } else {
                        self.view.scroll_y = 0.0;
                    }
                }
                ScrollMode::ContinuousVertical => {
                    if new_w > content_w as f32 {
                        self.view.pan_x = ((sidebar_w as f32) - new_draw_x)
                            .clamp(0.0, (new_w - content_w as f32).max(0.0));
                    } else {
                        self.view.pan_x = 0.0;
                    }
                    self.view.scroll_y = ((top_bars_h + PAGE_MARGIN_PX) as f32) - new_draw_y;
                }
                ScrollMode::SinglePage | ScrollMode::MagazineBook => {
                    if new_w > content_w as f32 {
                        self.view.pan_x = ((sidebar_w as f32) - new_draw_x)
                            .clamp(0.0, (new_w - content_w as f32).max(0.0));
                    } else {
                        self.view.pan_x = 0.0;
                    }
                    if new_h > content_h as f32 {
                        self.view.scroll_y = ((top_bars_h as f32) - new_draw_y)
                            .clamp(0.0, (new_h - content_h as f32).max(0.0));
                    } else {
                        self.view.scroll_y = 0.0;
                    }
                }
            }
        }

        self.view.zoom_level = clamped;
        for (_, old_tile) in self.tile_cache.drain() {
            if old_tile.pixels.capacity() > self.spare_pixel_buf.capacity() {
                self.spare_pixel_buf = old_tile.pixels;
            }
        }
        let pct = (self.view.zoom_level * 100.0).round() as u32;
        self.status_notice = Some(format!(
            "Zoom: {pct}% ('+'/'-' or Ctrl+Wheel to zoom, '0' to reset to 100%)"
        ));
        self.update_title_bar();
        self.request_redraw();
    }

    pub(super) fn zoom_by_step(&mut self, factor: f32) {
        if self.is_comic_tab() {
            self.view.zoom_level = (self.view.zoom_level * factor).clamp(0.25, 6.0);
            let pct = (self.view.zoom_level * 100.0).round() as u32;
            self.status_notice = Some(format!("Comic Zoom: {pct}%"));
            self.update_title_bar();
            self.request_redraw();
            return;
        }
        if self.is_markdown_tab() {
            self.view.zoom_level = (self.view.zoom_level * factor).clamp(0.6, 3.0);
            let pct = (self.view.zoom_level * 100.0).round() as u32;
            self.status_notice = Some(format!("Markdown Zoom: {pct}%"));
            self.update_title_bar();
            self.request_redraw();
            return;
        }
        let target = (self.view.zoom_level * factor).clamp(MIN_ZOOM_LEVEL, MAX_ZOOM_LEVEL);
        let (cx, cy) = self.cursor_pos;
        self.set_zoom_around_cursor(target, cx, cy);
    }

    pub(super) fn reset_zoom(&mut self) {
        self.view.zoom_level = 1.0;
        self.view.pan_x = 0.0;
        self.view.scroll_y = 0.0;
        self.view.scroll_x = 0.0;
        if self.is_comic_tab() {
            self.status_notice = Some("Comic Zoom reset to 100%".to_string());
            self.update_title_bar();
            self.request_redraw();
            return;
        }
        if self.is_markdown_tab() {
            self.status_notice = Some("Markdown Zoom reset to 100%".to_string());
            self.update_title_bar();
            self.request_redraw();
            return;
        }
        if let Some(ref mut cmp) = self.compare_mode {
            cmp.fit_mode = super::compare_mode::CompareFitMode::ActualSize;
            cmp.invalidate_caches();
        }
        for (_, old_tile) in self.tile_cache.drain() {
            if old_tile.pixels.capacity() > self.spare_pixel_buf.capacity() {
                self.spare_pixel_buf = old_tile.pixels;
            }
        }
        self.status_notice = Some("Zoom reset to 100%".to_string());
        self.update_title_bar();
        self.request_redraw();
    }

    pub(super) fn pan_horizontal(&mut self, delta_x: f32) -> bool {
        if self.is_comic_tab() {
            let Some(w) = self.window.as_ref() else {
                return false;
            };
            let sz = w.inner_size();
            let sf = self.effective_scale_factor(w.scale_factor());
            let cw = sz.width.saturating_sub(self.sidebar_width_px(sf)).max(1);
            let total_w = if let Some(r2) = self.second_page_draw_rect {
                (r2.0 + r2.2 as i32 - self.page_draw_rect.0).max(0) as u32
            } else {
                self.page_draw_rect.2
            };
            if total_w > cw {
                let max_pan = ((total_w as f32 + 24.0) - cw as f32).max(0.0) * 0.5;
                let next_pan = (self.view.pan_x - delta_x).clamp(-max_pan, max_pan);
                if (next_pan - self.view.pan_x).abs() > 0.5 {
                    self.view.pan_x = next_pan;
                    self.request_redraw();
                    return true;
                }
            }
            return false;
        }
        if !self.view.view_mode.is_page_view() {
            return false;
        }
        if self.effective_scroll_mode() == ScrollMode::ContinuousHorizontal {
            self.view.scroll_x += delta_x;
            self.request_redraw();
            return true;
        }
        let (_, _, bmp_w, _) = self.page_draw_rect;
        let content_w = self
            .cached_page
            .as_ref()
            .map(|c| c.viewport_width)
            .or_else(|| {
                self.continuous_page_cache
                    .get(&self.view.current_page_index)
                    .map(|c| c.viewport_width)
            })
            .unwrap_or(1024);
        if bmp_w > content_w {
            let max_pan = (bmp_w - content_w) as f32;
            let new_pan = (self.view.pan_x + delta_x).clamp(0.0, max_pan);
            if (new_pan - self.view.pan_x).abs() > 0.5 {
                self.view.pan_x = new_pan;
                self.request_redraw();
                return true;
            }
        }
        false
    }

    /// Scrolls vertically in `ContinuousVertical`, horizontally in `ContinuousHorizontal` (Book mode),
    /// or in any page view when the page bitmap exceeds the viewport height,
    /// seamlessly transitioning to the next/previous page when scrolling past the bottom/top!
    pub(super) fn scroll_or_turn_page_vertical(&mut self, scroll_delta_px: f32) -> bool {
        if self.is_comic_tab() {
            let Some(w) = self.window.as_ref() else {
                return false;
            };
            let sz = w.inner_size();
            let sf = self.effective_scale_factor(w.scale_factor());
            let cw = sz.width.saturating_sub(self.sidebar_width_px(sf)).max(1);
            let ch = sz.height.saturating_sub(self.top_bars_height_px(sf) + self.status_bar_height_px(sf)).max(1);
            if self.comic.prefs.layout_mode == ComicLayoutMode::VerticalStrip {
                let max_s = self.comic_max_scroll_y(cw, ch, sf);
                self.view.scroll_y = (self.view.scroll_y + scroll_delta_px).clamp(0.0, max_s);
                self.request_redraw();
                return true;
            }
            let bmp_h = self.second_page_draw_rect.map_or(self.page_draw_rect.3, |r| self.page_draw_rect.3.max(r.3));
            let pad = if self.is_presentation || self.is_fullscreen {
                0.0
            } else {
                (18.0 * sf as f32).round()
            };
            let max_s = ((bmp_h as f32 + pad * 2.0) - ch as f32).max(0.0);
            if max_s > 4.0 {
                let next_y = (self.view.scroll_y + scroll_delta_px).clamp(0.0, max_s);
                if (next_y - self.view.scroll_y).abs() > 0.5 {
                    self.view.scroll_y = next_y;
                    self.request_redraw();
                    return true;
                }
            }
            return false;
        }
        if self.is_markdown_tab() {
            if let Some(w) = self.window.as_ref() {
                let sz = w.inner_size();
                let sf = self.effective_scale_factor(w.scale_factor());
                let top_bars_h = self.top_bars_height_px(sf);
                let status_bar_h = self.status_bar_height_px(sf);
                let canvas_h = sz.height.saturating_sub(top_bars_h + status_bar_h);
                if (self.effective_scroll_mode() == ScrollMode::MagazineBook
                    || (self.is_distinct_epub_mode() && self.epub_prefs.two_page_spread))
                    && self.md_editor_mode == super::text_editor::MdEditorMode::Preview
                {
                    let dir = if scroll_delta_px > 0.0 { 1 } else { -1 };
                    self.step_md_magazine_spread(dir, sz.width, canvas_h, sf);
                } else {
                    let max_s = self.md_max_scroll_y(canvas_h, sf);
                    self.view.scroll_y = (self.view.scroll_y + scroll_delta_px).clamp(0.0, max_s);
                    self.request_redraw();
                }
            }
            return true;
        }
        if self.view.view_mode.is_page_view() {
            match self.effective_scroll_mode() {
                ScrollMode::ContinuousVertical => {
                    self.view.scroll_y += scroll_delta_px;
                    self.request_redraw();
                    return true;
                }
                ScrollMode::ContinuousHorizontal => {
                    self.view.scroll_x += scroll_delta_px;
                    self.request_redraw();
                    return true;
                }
                ScrollMode::SinglePage | ScrollMode::MagazineBook => {}
            }
        }
        if self.view.view_mode == ViewMode::TextView {
            let max_s = self.text_view_max_scroll.max(0.0);
            if max_s > 1.0 {
                if scroll_delta_px > 0.0 && self.view.scroll_y < max_s - 1.0 {
                    self.view.scroll_y = (self.view.scroll_y + scroll_delta_px).min(max_s);
                    self.request_redraw();
                    return true;
                } else if scroll_delta_px < 0.0 && self.view.scroll_y > 1.0 {
                    self.view.scroll_y = (self.view.scroll_y + scroll_delta_px).max(0.0);
                    self.request_redraw();
                    return true;
                }
            }
            return false;
        }
        if self.view.view_mode.is_page_view() {
            if let Some(cache) = &self.cached_page {
                let bmp_h = cache.bitmap_height;
                let content_h = cache.viewport_height;
                if bmp_h > content_h {
                    let max_scroll = (bmp_h - content_h) as f32;
                    let new_scroll = self.view.scroll_y + scroll_delta_px;
                    if scroll_delta_px > 0.0 {
                        if self.view.scroll_y < max_scroll - 1.0 {
                            self.view.scroll_y = new_scroll.min(max_scroll);
                            self.request_redraw();
                            return true;
                        } else if matches!(self.view.view_mode, ViewMode::FitWidth | ViewMode::FitTextWidth)
                            && self.view.current_page_index + 1 < self.total_pages()
                        {
                            self.view.current_page_index += 1;
                            self.view.scroll_y = 0.0;
                            self.invalidate_page_caches();
                            self.update_title_bar();
                            self.request_redraw();
                            return true;
                        }
                    } else if scroll_delta_px < 0.0 {
                        if self.view.scroll_y > 1.0 {
                            self.view.scroll_y = new_scroll.max(0.0);
                            self.request_redraw();
                            return true;
                        } else if matches!(self.view.view_mode, ViewMode::FitWidth | ViewMode::FitTextWidth)
                            && self.view.current_page_index > 0
                        {
                            self.view.current_page_index -= 1;
                            self.view.scroll_y = 99999.0; // Clamped to bottom of previous page on render
                            self.invalidate_page_caches();
                            self.update_title_bar();
                            self.request_redraw();
                            return true;
                        }
                    }
                    return true;
                }
            }
        }
        false
    }

    pub(super) fn rotate_page_clockwise(&mut self, page_idx: u16) {
        let Some((old_rot, next_rot)) = self.doc.as_ref().and_then(|doc| {
            let page = doc.pages().get(page_idx).ok()?;
            let cur = page.rotation().unwrap_or(PdfPageRenderRotation::None);
            let next = match cur {
                PdfPageRenderRotation::None => PdfPageRenderRotation::Degrees90,
                PdfPageRenderRotation::Degrees90 => PdfPageRenderRotation::Degrees180,
                PdfPageRenderRotation::Degrees180 => PdfPageRenderRotation::Degrees270,
                PdfPageRenderRotation::Degrees270 => PdfPageRenderRotation::None,
            };
            Some((cur, next))
        }) else {
            return;
        };
        self.push_page_rotate_undo(page_idx, old_rot, next_rot);
        if let Some(doc) = self.doc.as_mut() {
            if let Ok(mut page) = doc.pages_mut().get(page_idx) {
                page.set_rotation(next_rot);
            }
        }
        self.invalidate_page_caches();
        self.grid.thumbnail_cache.remove(&page_idx);
        self.status_notice = Some(format!("Rotated page {} by 90°", page_idx + 1));
        self.update_title_bar();
        self.request_redraw();
    }

    pub(super) fn convert_page_to_bw_in_place(&mut self, page_idx: u16) {
        self.push_undo_snapshot();
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let bytes = match doc.save_to_bytes() {
            Ok(b) => b,
            Err(e) => {
                self.status_notice = Some(format!("BW serialize error: {e}"));
                self.update_title_bar();
                return;
            }
        };
        match self.engine.convert_page_to_bw(&bytes, page_idx) {
            Ok(bw_bytes) => match self
                .engine
                .load_pdf_from_bytes_safe_with_password(bw_bytes, self.history.pdf_password.as_deref())
            {
                Ok(new_doc) => {
                    self.doc = Some(new_doc);
                    self.history.bw_pages.insert(page_idx);
                    self.invalidate_page_caches();
                    self.grid.thumbnail_cache.remove(&page_idx);
                    self.status_notice = Some(format!(
                        "Converted Page {} to Grayscale [BW] (Cmd/Ctrl+Z to undo)",
                        page_idx + 1
                    ));
                    self.update_title_bar();
                    self.request_redraw();
                }
                Err(e) => {
                    self.status_notice = Some(format!("BW reload error: {e}"));
                    self.update_title_bar();
                }
            },
            Err(e) => {
                self.status_notice = Some(format!("BW conversion error: {e}"));
                self.update_title_bar();
            }
        }
    }

    pub(super) fn reset_current_page_crop(&mut self) {
        let page_idx = self.view.current_page_index;
        self.push_page_undo_snapshot(page_idx);
        let Some(doc) = self.doc.as_mut() else {
            return;
        };
        match self.engine.reset_page_crop(doc, page_idx) {
            Ok(bytes) => match self
                .engine
                .load_pdf_from_bytes_safe_with_password(bytes, self.history.pdf_password.as_deref())
            {
                Ok(new_doc) => {
                    self.doc = Some(new_doc);
                    self.invalidate_page_caches();
                    self.grid.thumbnail_cache.remove(&page_idx);
                    self.status_notice = Some(format!(
                        "Reset crop on Page {} to full MediaBox",
                        page_idx + 1
                    ));
                    self.update_title_bar();
                    self.request_redraw();
                }
                Err(e) => {
                    self.status_notice = Some(format!("Reset crop reload error: {e}"));
                    self.update_title_bar();
                }
            },
            Err(e) => {
                let _ = self.history.undo_stack.pop_back();
                self.status_notice = Some(format!("Reset crop failed: {e}"));
                self.update_title_bar();
            }
        }
    }

    pub(super) fn flatten_and_unlock_current_pdf(&mut self) {
        // v1.1: signed documents need a second press, because flattening and removing
        // /Perms invalidates digital signatures.
        let sig_count = self.doc.as_ref().map(|d| d.signatures().len()).unwrap_or(0);
        if sig_count > 0 {
            let confirmed = self
                .flatten_confirm_at
                .is_some_and(|t| t.elapsed() <= FLATTEN_CONFIRM_WINDOW);
            if !confirmed {
                self.flatten_confirm_at = Some(Instant::now());
                self.status_notice = Some(format!(
                    "This PDF has {sig_count} digital signature(s). Flatten & Unlock will INVALIDATE them. Press U again within 5 s to continue."
                ));
                self.update_title_bar();
                self.request_redraw();
                return;
            }
        }
        self.flatten_confirm_at = None;

        self.push_undo_snapshot();
        let Some(doc) = self.doc.as_mut() else {
            return;
        };
        match self.engine.flatten_and_unlock_doc(doc) {
            Ok(report) => match self.engine.load_pdf_from_bytes_safe_with_password(
                report.bytes,
                self.history.pdf_password.as_deref(),
            ) {
                Ok(new_doc) => {
                    self.doc = Some(new_doc);
                    self.invalidate_page_caches();
                    self.grid.thumbnail_cache.clear();
                    let mut notice = String::from("Flattened annotations/forms");
                    if report.permissions_removed {
                        notice.push_str(" & removed permission restrictions");
                    } else {
                        notice.push_str("; WARNING: permission restrictions could NOT be removed");
                    }
                    if !report.failed_pages.is_empty() {
                        notice.push_str(&format!(
                            "; WARNING: {} page(s) failed to flatten (first: p.{})",
                            report.failed_pages.len(),
                            report.failed_pages[0]
                        ));
                    }
                    notice.push_str(" (Press 'S' to save)");
                    self.status_notice = Some(notice);
                    self.update_title_bar();
                    self.request_redraw();
                }
                Err(e) => {
                    self.status_notice = Some(format!("Flatten reload error: {e}"));
                    self.update_title_bar();
                }
            },
            Err(e) => {
                let _ = self.history.undo_stack.pop_back();
                self.status_notice = Some(format!("Flatten failed: {e}"));
                self.update_title_bar();
            }
        }
    }

    pub(super) fn delete_current_page(&mut self) {
        let total = self.total_pages();
        if total <= 1 {
            self.status_notice = Some("Cannot delete the only remaining page".to_string());
            self.update_title_bar();
            return;
        }
        let deleted_idx = self.view.current_page_index;
        self.push_page_deleted_undo(deleted_idx);
        let delete_ok = self
            .doc
            .as_ref()
            .and_then(|doc| doc.pages().get(deleted_idx).ok())
            .is_some_and(|page| page.delete().is_ok());
        if delete_ok {
            let new_total = self.total_pages();
            if self.view.current_page_index >= new_total && new_total > 0 {
                self.view.current_page_index = new_total - 1;
            }
            PdfEngine::remap_bookmarks_after_delete(
                &mut self.outline.bookmarks,
                deleted_idx as usize,
                new_total as usize,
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
                .filter_map(|&p| {
                    if p == deleted_idx {
                        None
                    } else if p > deleted_idx {
                        Some(p - 1)
                    } else {
                        Some(p)
                    }
                })
                .collect();
            self.history.bw_pages = next_bw;
            self.search.matches.clear();
            self.search.current_match = 0;
            self.invalidate_page_caches();
            self.grid.thumbnail_cache.clear();
            self.status_notice = Some("Deleted page (Cmd/Ctrl+Z to undo)".to_string());
            self.update_title_bar();
            self.request_redraw();
        } else {
            let _ = self.history.undo_stack.pop_back();
        }
    }

    pub(super) fn insert_blank_pages_at(&mut self, insert_at: u16, count: u16, before: bool) {
        let count = count.clamp(1, 50);
        let Some(cur_len) = self.doc.as_ref().map(|d| d.pages().len()) else {
            return;
        };
        let clamped_idx = insert_at.min(cur_len);
        if count == 1 {
            self.push_page_inserted_undo(clamped_idx);
        } else {
            self.push_undo_snapshot();
        }
        let Some(doc) = self.doc.as_mut() else {
            return;
        };
        match PdfEngine::insert_blank_pages_in_doc(doc, clamped_idx, count) {
            Ok(inserted_idx) => {
                PdfEngine::remap_bookmarks_after_insert(
                    &mut self.outline.bookmarks,
                    clamped_idx as usize,
                    count as usize,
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
                    .map(|&p| if p >= clamped_idx { p.saturating_add(count) } else { p })
                    .collect();
                self.history.bw_pages = next_bw;
                self.search.matches.clear();
                self.search.current_match = 0;
                self.view.current_page_index = inserted_idx;
                self.history.has_unsaved_edits = true;
                self.invalidate_page_caches();
                self.grid.thumbnail_cache.clear();
                let plural = if count == 1 { "page" } else { "pages" };
                let where_str = if before {
                    format!("before Page {}", inserted_idx + 1)
                } else {
                    format!("at Page {}", inserted_idx + 1)
                };
                self.status_notice = Some(format!("Inserted {count} blank {plural} {where_str}"));
                self.update_title_bar();
                self.request_redraw();
            }
            Err(e) => {
                let _ = self.history.undo_stack.pop_back();
                self.status_notice = Some(format!("Insert blank pages failed: {e}"));
                self.update_title_bar();
                self.request_redraw();
            }
        }
    }

    pub(super) fn insert_blank_page_after_current(&mut self) {
        let target = if self.view.view_mode == ViewMode::ThumbnailGrid {
            self.grid.hovered_thumb.unwrap_or(self.view.current_page_index)
        } else {
            self.view.current_page_index
        };
        self.insert_blank_pages_at(target.saturating_add(1), 1, false);
    }

    pub(super) fn insert_blank_page_before_current(&mut self) {
        let target = if self.view.view_mode == ViewMode::ThumbnailGrid {
            self.grid.hovered_thumb.unwrap_or(self.view.current_page_index)
        } else {
            self.view.current_page_index
        };
        self.insert_blank_pages_at(target, 1, true);
    }

    pub(super) fn merge_pdf_dialog(&mut self) {
        let Some(second_path) = rfd::FileDialog::new()
            .set_title("Select PDF to Merge")
            .add_filter("PDF Document", &["pdf"])
            .pick_file()
        else {
            return;
        };

        let second_doc = match self.engine.load_pdf_safe(&second_path) {
            Ok(d) => d,
            Err(e) => {
                self.status_notice = Some(format!("Merge load failed: {e}"));
                self.update_title_bar();
                return;
            }
        };

        self.push_undo_snapshot();
        let Some(doc) = self.doc.as_mut() else {
            return;
        };
        match doc.pages_mut().append(&second_doc) {
            Ok(()) => {
                self.invalidate_page_caches();
                self.grid.thumbnail_cache.clear();
                self.status_notice = Some("Merged successfully!".to_string());
                self.update_title_bar();
                self.request_redraw();
            }
            Err(e) => {
                self.status_notice = Some(format!("Merge failed: {e}"));
                self.update_title_bar();
            }
        }
    }

    /// Legacy direct-picker Batch Combine Multiple PDFs (superseded by Interactive Combine Modal).
    #[allow(dead_code)]
    pub(super) fn combine_multiple_pdfs_dialog(&mut self) {
        let Some(paths) = rfd::FileDialog::new()
            .set_title("Select 2 or More PDFs to Combine in Order")
            .add_filter("PDF", &["pdf"])
            .pick_files()
        else {
            return;
        };

        if paths.len() < 2 {
            self.status_notice =
                Some("Select at least 2 PDF files to combine (Shift+M)".to_string());
            self.update_title_bar();
            self.request_redraw();
            return;
        }

        let num_files = paths.len();
        match self.engine.combine_multiple_pdfs(&paths) {
            Ok((combined_bytes, total_pages)) => {
                let virtual_path = match paths[0].parent() {
                    Some(p) if !p.as_os_str().is_empty() => p.join("Combined.pdf"),
                    _ => PathBuf::from("Combined.pdf"),
                };
                match self.open_bytes_in_new_tab(combined_bytes, virtual_path) {
                    Ok(()) => {
                        self.status_notice = Some(format!(
                            "Combined {num_files} PDFs ({total_pages} pages) into 'Combined.pdf' (Press 'S' to save)"
                        ));
                    }
                    Err(e) => {
                        self.status_notice = Some(format!("Failed to open Combined.pdf tab: {e}"));
                    }
                }
            }
            Err(e) => {
                self.status_notice = Some(format!("Combine PDFs failed: {e}"));
            }
        }
        self.update_title_bar();
        self.request_redraw();
    }

    /// Opens native file dialog to choose a PNG/JPG signature or image stamp (`P` key).
    pub(super) fn pick_stamp_image_dialog(&mut self) {
        let Some(img_path) = rfd::FileDialog::new()
            .set_title("Select Signature or Image Stamp (PNG with transparency or JPG)")
            .add_filter("Images", &["png", "jpg", "jpeg"])
            .pick_file()
        else {
            return;
        };

        let fname = img_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("stamp.png")
            .to_string();

        match PdfEngine::load_stamp_image(&img_path) {
            Ok(buf) => {
                let w = buf.width;
                let h = buf.height;
                self.pending_stamp_image = Some(buf);
                self.mouse_mode = MouseMode::StampImage;
                self.status_notice = Some(format!(
                    "Loaded '{fname}' ({w}x{h}) — Click or Drag on page to stamp signature/image!"
                ));
            }
            Err(e) => {
                self.status_notice = Some(format!("Failed to load image '{fname}': {e}"));
            }
        }
        self.update_title_bar();
        self.request_redraw();
    }

    pub(super) fn execute_text_search(&mut self, query: &str) {
        let trimmed = query.trim().to_string();
        let case_sensitive = self.search.case_sensitive;
        let whole_word = self.search.whole_word;
        let q_chars: Vec<char> = if case_sensitive {
            trimmed.chars().collect()
        } else {
            trimmed.chars().flat_map(|c| c.to_lowercase()).collect()
        };
        if q_chars.is_empty() {
            self.search.query.clear();
            self.search.matches.clear();
            self.md_search_matches.clear();
            self.search.current_match = 0;
            self.search.incremental = None;
            self.status_notice = Some("Cleared text search highlights".to_string());
            self.update_title_bar();
            self.request_redraw();
            return;
        }

        if self.is_markdown_tab() {
            self.search.query = trimmed.clone();
            self.search.matches.clear();
            self.md_search_matches.clear();
            self.search.incremental = None;
            self.search.current_match = 0;

            let matches = if let Some(md_doc) = self.markdown_doc.as_ref() {
                super::markdown_view::search_markdown_doc(
                    md_doc,
                    &trimmed,
                    case_sensitive,
                    whole_word,
                )
            } else {
                Vec::new()
            };

            if matches.is_empty() {
                self.status_notice = Some(format!("No matches found for '{}'", trimmed));
            } else {
                let cur_blk = self.current_visible_epub_block_idx();
                let start_idx = matches
                    .iter()
                    .position(|m| m.ast_block_idx >= cur_blk)
                    .unwrap_or(0);
                self.md_search_matches = matches;
                self.search.current_match = start_idx;
                self.jump_to_md_search_match(start_idx);
                self.status_notice = Some(format!(
                    "Match {}/{} for '{}' (F3 next / Shift+F3 prev)",
                    start_idx + 1,
                    self.md_search_matches.len(),
                    trimmed
                ));
            }
            self.update_title_bar();
            self.request_redraw();
            return;
        }

        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let total_pages = doc.pages().len();
        if total_pages == 0 {
            return;
        }

        self.search.query = trimmed.clone();
        self.search.matches.clear();
        self.md_search_matches.clear();
        self.search.current_match = 0;
        self.search.incremental = Some(IncrementalSearchState {
            query: trimmed,
            q_chars,
            case_sensitive,
            whole_word,
            next_page: 0,
            total_pages,
            origin_page: self.view.current_page_index,
            jumped_to_first: false,
        });

        // Immediately run the first ~8 ms time-slice so small/medium PDFs finish in a single frame
        // while 1,000+ page PDFs stay responsive and continue across frames in `about_to_wait`.
        self.step_incremental_search(Duration::from_millis(8));
    }

    /// Advances an active incremental search by searching pages until `budget` (~8 ms) elapses
    /// (or at least `max_pages_override` if specified for deterministic testing).
    /// Keeps ONLY the `SearchMatch` list (`self.search.matches`) in memory, never a per-page text cache.
    /// Returns `true` if incremental search is still in progress after this slice.
    pub(super) fn step_incremental_search(&mut self, budget: Duration) -> bool {
        self.step_incremental_search_with_limit(budget, usize::MAX)
    }

    pub(super) fn step_incremental_search_with_limit(
        &mut self,
        budget: Duration,
        max_pages: usize,
    ) -> bool {
        let Some(mut state) = self.search.incremental.take() else {
            return false;
        };
        if self.doc.is_none() {
            return false;
        }

        let slice_start = Instant::now();
        let mut pages_scanned_in_slice = 0usize;

        while state.next_page < state.total_pages && pages_scanned_in_slice < max_pages {
            let page_idx = state.next_page;
            let page_matches = match self.doc.as_ref() {
                Some(doc) => PdfEngine::search_text_on_single_page_opts(
                    doc,
                    page_idx,
                    &state.q_chars,
                    state.case_sensitive,
                    state.whole_word,
                ),
                None => break,
            };
            if !page_matches.is_empty() {
                self.search.matches.extend(page_matches);
                if !state.jumped_to_first {
                    if let Some(first_on_or_after) = self
                        .search.matches
                        .iter()
                        .position(|m| m.page_index >= state.origin_page)
                    {
                        state.jumped_to_first = true;
                        self.search.current_match = first_on_or_after;
                        let target_page = self.search.matches[first_on_or_after].page_index;
                        if target_page != self.view.current_page_index {
                            self.view.current_page_index = target_page;
                            self.view.scroll_y = 0.0;
                            self.invalidate_page_caches();
                        }
                    }
                }
            }

            state.next_page += 1;
            pages_scanned_in_slice += 1;

            if slice_start.elapsed() >= budget {
                break;
            }
        }

        if state.next_page < state.total_pages {
            let scanned = state.next_page;
            let total = state.total_pages;
            let found = self.search.matches.len();
            let q = state.query.clone();
            self.search.incremental = Some(state);
            self.status_notice = Some(format!(
                "Searching '{}' (Page {}/{}, {} match(es) so far) — Press Esc to cancel",
                q, scanned, total, found
            ));
            self.update_title_bar();
            self.request_redraw();
            true
        } else {
            // Search finished across all pages
            if self.search.matches.is_empty() {
                self.search.current_match = 0;
                self.status_notice = Some(format!("No matches found for '{}'", state.query));
            } else {
                if !state.jumped_to_first {
                    self.search.current_match = 0;
                    let target_page = self.search.matches[0].page_index;
                    if target_page != self.view.current_page_index {
                        self.view.current_page_index = target_page;
                        self.view.scroll_y = 0.0;
                        self.invalidate_page_caches();
                    }
                }
                let idx = self.search.current_match.min(self.search.matches.len() - 1);
                let target_page = self.search.matches[idx].page_index;
                self.status_notice = Some(format!(
                    "Match {}/{} for '{}' on Page {} (F3 next / Shift+F3 prev)",
                    idx + 1,
                    self.search.matches.len(),
                    state.query,
                    target_page + 1
                ));
            }
            self.update_title_bar();
            self.request_redraw();
            false
        }
    }

    pub(super) fn cancel_incremental_search(&mut self) -> bool {
        if let Some(state) = self.search.incremental.take() {
            self.status_notice = Some(format!(
                "Search cancelled at Page {}/{} ({} match(es) found for '{}')",
                state.next_page,
                state.total_pages,
                self.search.matches.len(),
                state.query
            ));
            self.update_title_bar();
            self.request_redraw();
            true
        } else {
            false
        }
    }

    pub(super) fn jump_to_next_search_match(&mut self) {
        if self.is_markdown_tab() {
            if self.md_search_matches.is_empty() {
                self.input_mode = InputMode::SearchText {
                    query_input: self.search.query.clone(),
                };
                self.update_title_bar();
                self.request_redraw();
                return;
            }
            self.search.current_match = (self.search.current_match + 1) % self.md_search_matches.len();
            self.jump_to_md_search_match(self.search.current_match);
            self.status_notice = Some(format!(
                "Match {}/{} for '{}'",
                self.search.current_match + 1,
                self.md_search_matches.len(),
                self.search.query
            ));
            self.update_title_bar();
            self.request_redraw();
            return;
        }
        if self.search.matches.is_empty() {
            self.input_mode = InputMode::SearchText {
                query_input: self.search.query.clone(),
            };
            self.update_title_bar();
            self.request_redraw();
            return;
        }
        self.search.current_match = (self.search.current_match + 1) % self.search.matches.len();
        let target_page = self.search.matches[self.search.current_match].page_index;
        if target_page != self.view.current_page_index {
            self.view.current_page_index = target_page;
            self.view.scroll_y = 0.0;
            self.invalidate_page_caches();
        }
        self.status_notice = Some(format!(
            "Match {}/{} for '{}' on Page {}",
            self.search.current_match + 1,
            self.search.matches.len(),
            self.search.query,
            target_page + 1
        ));
        self.update_title_bar();
        self.request_redraw();
    }

    pub(super) fn jump_to_prev_search_match(&mut self) {
        if self.is_markdown_tab() {
            if self.md_search_matches.is_empty() {
                self.input_mode = InputMode::SearchText {
                    query_input: self.search.query.clone(),
                };
                self.update_title_bar();
                self.request_redraw();
                return;
            }
            let len = self.md_search_matches.len();
            self.search.current_match = if self.search.current_match == 0 {
                len - 1
            } else {
                self.search.current_match - 1
            };
            self.jump_to_md_search_match(self.search.current_match);
            self.status_notice = Some(format!(
                "Match {}/{} for '{}'",
                self.search.current_match + 1,
                len,
                self.search.query
            ));
            self.update_title_bar();
            self.request_redraw();
            return;
        }
        if self.search.matches.is_empty() {
            self.input_mode = InputMode::SearchText {
                query_input: self.search.query.clone(),
            };
            self.update_title_bar();
            self.request_redraw();
            return;
        }
        let len = self.search.matches.len();
        self.search.current_match = if self.search.current_match == 0 {
            len - 1
        } else {
            self.search.current_match - 1
        };
        let target_page = self.search.matches[self.search.current_match].page_index;
        if target_page != self.view.current_page_index {
            self.view.current_page_index = target_page;
            self.view.scroll_y = 0.0;
            self.invalidate_page_caches();
        }
        self.status_notice = Some(format!(
            "Match {}/{} for '{}' on Page {}",
            self.search.current_match + 1,
            self.search.matches.len(),
            self.search.query,
            target_page + 1
        ));
        self.update_title_bar();
        self.request_redraw();
    }

    pub(super) fn execute_split_range(&mut self, range_spec: &str) {
        let trimmed = range_spec.trim();
        if trimmed.is_empty() {
            self.status_notice = Some("Split cancelled (empty range)".to_string());
            self.update_title_bar();
            return;
        }

        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let stem = self
            .file_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("document");
        let default_name = format!("{stem}_split.pdf");

        let mut dialog = rfd::FileDialog::new()
            .set_title("Save Extracted/Split PDF")
            .add_filter("PDF Document", &["pdf"])
            .set_file_name(&default_name);
        if let Some(parent) = self.file_path.parent() {
            if !parent.as_os_str().is_empty() && parent.exists() {
                dialog = dialog.set_directory(parent);
            }
        }
        let Some(save_path) = dialog.save_file() else {
            self.status_notice = Some("Split cancelled".to_string());
            self.update_title_bar();
            self.request_redraw();
            return;
        };

        match self
            .engine
            .extract_page_spec_from_doc(doc, trimmed, &save_path)
        {
            Ok(count) => {
                let saved_name = save_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(&default_name);
                self.status_notice =
                    Some(format!("Extracted {count} page(s) to '{saved_name}'"));
            }
            Err(e) => {
                self.status_notice = Some(format!("Split error: {e}"));
            }
        }
        self.update_title_bar();
    }

    pub(super) fn open_file_dialog(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Open Documents")
            .add_filter("Supported Documents (PDF, Markdown, LaTeX, EPUB, Word, Comic)", &["pdf", "md", "markdown", "tex", "epub", "docx", "cbz"])
            .add_filter("PDF Document", &["pdf"])
            .add_filter("Word Document", &["docx"])
            .add_filter("Comic Book Archive", &["cbz"])
            .add_filter("EPUB E-Book", &["epub"])
            .add_filter("Markdown Document", &["md", "markdown"])
            .add_filter("LaTeX Document", &["tex"])
            .pick_file()
        {
            let fname = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("file.pdf")
                .to_string();
            match self.open_document_with_outcome(path, true) {
                Ok(OpenOutcome::Opened) => {
                    self.status_notice = Some(format!(
                        "Opened '{fname}' in Tab {}",
                        self.active_tab + 1
                    ));
                }
                Ok(OpenOutcome::LoadingInBackground) => {
                    self.status_notice = Some(format!(
                        "Opening '{fname}' in Tab {}...",
                        self.active_tab + 1
                    ));
                }
                Err(e) => {
                    self.status_notice = Some(format!("ERROR opening '{fname}': {e}"));
                }
            }
            self.update_title_bar();
            self.request_redraw();
        }
    }

    pub(super) fn create_new_markdown_file_dialog(&mut self) {
        if let Some(mut path) = rfd::FileDialog::new()
            .set_title("New Markdown Document (.md)")
            .set_file_name("untitled.md")
            .add_filter("Markdown Document", &["md", "markdown"])
            .save_file()
        {
            if path.extension().is_none() {
                path.set_extension("md");
            }
            if let Err(e) = self.create_and_open_starter_document(path, false) {
                self.status_notice = Some(format!("ERROR creating Markdown file: {e}"));
                self.request_redraw();
            }
        }
    }

    pub(super) fn create_new_latex_file_dialog(&mut self) {
        if let Some(mut path) = rfd::FileDialog::new()
            .set_title("New LaTeX Document (.tex)")
            .set_file_name("untitled.tex")
            .add_filter("LaTeX Document", &["tex"])
            .save_file()
        {
            if path.extension().is_none() {
                path.set_extension("tex");
            }
            if let Err(e) = self.create_and_open_starter_document(path, true) {
                self.status_notice = Some(format!("ERROR creating LaTeX file: {e}"));
                self.request_redraw();
            }
        }
    }

    pub(super) fn create_and_open_starter_document(
        &mut self,
        path: PathBuf,
        is_latex: bool,
    ) -> anyhow::Result<()> {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Untitled");
        let starter = if is_latex {
            format!(
                "\\documentclass{{article}}\n\\usepackage{{amsmath,amssymb}}\n\\title{{{stem}}}\n\\begin{{document}}\n\\maketitle\n\n\\section{{Introduction}}\nWrite your LaTeX content here.\n\n\\end{{document}}\n"
            )
        } else {
            format!(
                "# {stem}\n\nStart writing Markdown here.\n\n## Notes\n\n- Offline live preview in Split view\n- Press `Ctrl+S` to save changes\n"
            )
        };
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        std::fs::write(&path, starter)?;
        let fname = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(if is_latex { "untitled.tex" } else { "untitled.md" })
            .to_string();
        self.open_document_in_new_tab(path)?;
        self.md_editor_mode = super::text_editor::MdEditorMode::Split;
        self.ensure_md_editor_initialized();
        self.md_layout = None;
        self.status_notice = Some(format!(
            "Created '{fname}' in Split view (Ctrl+S to save)"
        ));
        self.update_title_bar();
        self.request_redraw();
        Ok(())
    }

    fn handle_markdown_editor_key(&mut self, key: &winit::keyboard::Key, text: Option<&str>) -> bool {
        use winit::keyboard::{Key, NamedKey};
        self.ensure_md_editor_initialized();
        let (sf, ew, view_h) = if let Some(ref pop) = self.editor_popout {
            if self.md_editor_mode == super::text_editor::MdEditorMode::Preview {
                let psf = self.effective_scale_factor(pop.window.scale_factor());
                let psz = pop.window.inner_size();
                let hdr_h = super::text_editor::editor_header_height_px(psf);
                (psf, psz.width.max(120), psz.height.saturating_sub(hdr_h).max(120) as f32)
            } else {
                let wsf = self
                    .window
                    .as_ref()
                    .map(|w| self.effective_scale_factor(w.scale_factor()))
                    .unwrap_or(1.0);
                let (ew, vh) = self
                    .window
                    .as_ref()
                    .and_then(|w| {
                        let sz = w.inner_size();
                        let top_bars_h = self.top_bars_height_px(wsf);
                        let status_bar_h = self.status_bar_height_px(wsf);
                        let sidebar_w = self.sidebar_width_px(wsf).min(sz.width.saturating_sub(64));
                        self.md_editor_rect(sidebar_w, top_bars_h, sz.width, sz.height, status_bar_h, wsf)
                            .map(|(_, _, w_px, h_px)| (w_px, h_px as f32))
                    })
                    .unwrap_or((600, 500.0));
                (wsf, ew, vh)
            }
        } else {
            let wsf = self
                .window
                .as_ref()
                .map(|w| self.effective_scale_factor(w.scale_factor()))
                .unwrap_or(1.0);
            let (ew, vh) = self
                .window
                .as_ref()
                .and_then(|w| {
                    let sz = w.inner_size();
                    let top_bars_h = self.top_bars_height_px(wsf);
                    let status_bar_h = self.status_bar_height_px(wsf);
                    let sidebar_w = self.sidebar_width_px(wsf).min(sz.width.saturating_sub(64));
                    self.md_editor_rect(sidebar_w, top_bars_h, sz.width, sz.height, status_bar_h, wsf)
                        .map(|(_, _, w_px, h_px)| (w_px, h_px as f32))
                })
                .unwrap_or((600, 500.0));
            (wsf, ew, vh)
        };
        let zoom = self.view.zoom_level;

        if self.cmd_or_ctrl_pressed {
            if let Key::Character(ch) = key {
                let s = ch.as_str();
                if s.eq_ignore_ascii_case("s") {
                    self.save_active_markdown();
                    return true;
                } else if s.eq_ignore_ascii_case("f") {
                    self.input_mode = InputMode::SearchText {
                        query_input: self.search.query.clone(),
                    };
                    self.status_notice = None;
                    self.update_title_bar();
                    self.request_redraw();
                    return true;
                } else if s.eq_ignore_ascii_case("g") {
                    if self.shift_pressed || s == "G" {
                        self.jump_to_prev_search_match();
                    } else {
                        self.jump_to_next_search_match();
                    }
                    return true;
                } else if s.eq_ignore_ascii_case("a") {
                    if let Some(ref mut ed) = self.md_editor {
                        ed.select_all();
                    }
                    self.request_redraw();
                    return true;
                } else if s.eq_ignore_ascii_case("c") {
                    if let Some(sel) = self.md_editor.as_ref().and_then(|e| e.selected_text()) {
                        let _ = Self::copy_text_to_os_clipboard(&sel);
                    }
                    return true;
                } else if s.eq_ignore_ascii_case("x") {
                    let mut changed = false;
                    if let Some(ref mut ed) = self.md_editor {
                        if let Some(sel) = ed.selected_text() {
                            let _ = Self::copy_text_to_os_clipboard(&sel);
                            changed = ed.delete_selection();
                            ed.ensure_cursor_visible(ew, view_h, sf, zoom);
                        }
                    }
                    if changed {
                        self.sync_markdown_from_editor();
                    }
                    return true;
                } else if s.eq_ignore_ascii_case("v") {
                    if let Ok(clip) = Self::read_text_from_os_clipboard() {
                        if !clip.is_empty() {
                            if let Some(ref mut ed) = self.md_editor {
                                ed.insert_str(&clip);
                                ed.ensure_cursor_visible(ew, view_h, sf, zoom);
                            }
                            self.sync_markdown_from_editor();
                        }
                    }
                    return true;
                } else if s.eq_ignore_ascii_case("z") {
                    let changed = if let Some(ref mut ed) = self.md_editor {
                        let ok = if self.shift_pressed || s == "Z" { ed.redo() } else { ed.undo() };
                        ed.ensure_cursor_visible(ew, view_h, sf, zoom);
                        ok
                    } else {
                        false
                    };
                    if changed {
                        self.sync_markdown_from_editor();
                    }
                    return true;
                } else if s.eq_ignore_ascii_case("y") {
                    let changed = if let Some(ref mut ed) = self.md_editor {
                        let ok = ed.redo();
                        ed.ensure_cursor_visible(ew, view_h, sf, zoom);
                        ok
                    } else {
                        false
                    };
                    if changed {
                        self.sync_markdown_from_editor();
                    }
                    return true;
                } else if s.eq_ignore_ascii_case("d") && self.shift_pressed {
                    if let Some(ref mut ed) = self.md_editor {
                        ed.duplicate_line();
                        ed.ensure_cursor_visible(ew, view_h, sf, zoom);
                    }
                    self.sync_markdown_from_editor();
                    return true;
                } else if s.eq_ignore_ascii_case("b") {
                    let is_tex = Self::is_latex_path(&self.file_path);
                    if let Some(ref mut ed) = self.md_editor {
                        if is_tex {
                            ed.wrap_selection("\\textbf{", "}");
                        } else {
                            ed.wrap_selection("**", "**");
                        }
                        ed.ensure_cursor_visible(ew, view_h, sf, zoom);
                    }
                    self.sync_markdown_from_editor();
                    return true;
                } else if s.eq_ignore_ascii_case("i") {
                    let is_tex = Self::is_latex_path(&self.file_path);
                    if let Some(ref mut ed) = self.md_editor {
                        if is_tex {
                            ed.wrap_selection("\\textit{", "}");
                        } else {
                            ed.wrap_selection("*", "*");
                        }
                        ed.ensure_cursor_visible(ew, view_h, sf, zoom);
                    }
                    self.sync_markdown_from_editor();
                    return true;
                } else if s == "/" {
                    let syntax = if Self::is_latex_path(&self.file_path) {
                        super::text_editor::EditorSyntax::LaTeX
                    } else {
                        super::text_editor::EditorSyntax::Markdown
                    };
                    if let Some(ref mut ed) = self.md_editor {
                        ed.toggle_comment(syntax);
                        ed.ensure_cursor_visible(ew, view_h, sf, zoom);
                    }
                    self.sync_markdown_from_editor();
                    return true;
                }
            }
            return false;
        }

        if self.alt_pressed {
            match key {
                Key::Named(NamedKey::ArrowUp) => {
                    if let Some(ref mut ed) = self.md_editor {
                        ed.move_line(-1);
                        ed.ensure_cursor_visible(ew, view_h, sf, zoom);
                    }
                    self.sync_markdown_from_editor();
                    return true;
                }
                Key::Named(NamedKey::ArrowDown) => {
                    if let Some(ref mut ed) = self.md_editor {
                        ed.move_line(1);
                        ed.ensure_cursor_visible(ew, view_h, sf, zoom);
                    }
                    self.sync_markdown_from_editor();
                    return true;
                }
                _ => return false,
            }
        }

        let shift = self.shift_pressed;
        match key {
            Key::Named(NamedKey::Escape)
            | Key::Named(NamedKey::F1)
            | Key::Named(NamedKey::F3)
            | Key::Named(NamedKey::F5)
            | Key::Named(NamedKey::F11) => return false,
            Key::Named(NamedKey::ArrowUp) => {
                if let Some(ref mut ed) = self.md_editor {
                    ed.move_cursor(-1, 0, shift);
                    ed.ensure_cursor_visible(ew, view_h, sf, zoom);
                }
                self.request_redraw();
                return true;
            }
            Key::Named(NamedKey::ArrowDown) => {
                if let Some(ref mut ed) = self.md_editor {
                    ed.move_cursor(1, 0, shift);
                    ed.ensure_cursor_visible(ew, view_h, sf, zoom);
                }
                self.request_redraw();
                return true;
            }
            Key::Named(NamedKey::ArrowLeft) => {
                if let Some(ref mut ed) = self.md_editor {
                    ed.move_cursor(0, -1, shift);
                    ed.ensure_cursor_visible(ew, view_h, sf, zoom);
                }
                self.request_redraw();
                return true;
            }
            Key::Named(NamedKey::ArrowRight) => {
                if let Some(ref mut ed) = self.md_editor {
                    ed.move_cursor(0, 1, shift);
                    ed.ensure_cursor_visible(ew, view_h, sf, zoom);
                }
                self.request_redraw();
                return true;
            }
            Key::Named(NamedKey::Home) => {
                if let Some(ref mut ed) = self.md_editor {
                    ed.move_home(shift);
                    ed.ensure_cursor_visible(ew, view_h, sf, zoom);
                }
                self.request_redraw();
                return true;
            }
            Key::Named(NamedKey::End) => {
                if let Some(ref mut ed) = self.md_editor {
                    ed.move_end(shift);
                    ed.ensure_cursor_visible(ew, view_h, sf, zoom);
                }
                self.request_redraw();
                return true;
            }
            Key::Named(NamedKey::PageUp) => {
                if let Some(ref mut ed) = self.md_editor {
                    ed.move_cursor(-15, 0, shift);
                    ed.ensure_cursor_visible(ew, view_h, sf, zoom);
                }
                self.request_redraw();
                return true;
            }
            Key::Named(NamedKey::PageDown) => {
                if let Some(ref mut ed) = self.md_editor {
                    ed.move_cursor(15, 0, shift);
                    ed.ensure_cursor_visible(ew, view_h, sf, zoom);
                }
                self.request_redraw();
                return true;
            }
            Key::Named(NamedKey::Enter) => {
                if let Some(ref mut ed) = self.md_editor {
                    ed.insert_newline_auto_indent();
                    ed.ensure_cursor_visible(ew, view_h, sf, zoom);
                }
                self.sync_markdown_from_editor();
                return true;
            }
            Key::Named(NamedKey::Tab) => {
                if let Some(ref mut ed) = self.md_editor {
                    ed.indent_or_outdent(shift);
                    ed.ensure_cursor_visible(ew, view_h, sf, zoom);
                }
                self.sync_markdown_from_editor();
                return true;
            }
            Key::Named(NamedKey::Backspace) => {
                if let Some(ref mut ed) = self.md_editor {
                    ed.backspace();
                    ed.ensure_cursor_visible(ew, view_h, sf, zoom);
                }
                self.sync_markdown_from_editor();
                return true;
            }
            Key::Named(NamedKey::Delete) => {
                if let Some(ref mut ed) = self.md_editor {
                    ed.delete_forward();
                    ed.ensure_cursor_visible(ew, view_h, sf, zoom);
                }
                self.sync_markdown_from_editor();
                return true;
            }
            Key::Named(NamedKey::Space) => {
                if let Some(ref mut ed) = self.md_editor {
                    ed.insert_str(" ");
                    ed.ensure_cursor_visible(ew, view_h, sf, zoom);
                }
                self.sync_markdown_from_editor();
                return true;
            }
            _ => {
                if let Some(t) = text {
                    let clean: String = t.chars().filter(|c| !c.is_control()).collect();
                    if !clean.is_empty() {
                        if let Some(ref mut ed) = self.md_editor {
                            let mut chars = clean.chars();
                            if let (Some(ch), None) = (chars.next(), chars.next()) {
                                ed.insert_char_smart(ch);
                            } else {
                                ed.insert_str(&clean);
                            }
                            ed.ensure_cursor_visible(ew, view_h, sf, zoom);
                        }
                        self.sync_markdown_from_editor();
                        return true;
                    }
                }
            }
        }
        false
    }

    pub(super) fn save_file_dialog(&mut self) {
        if self.is_markdown_tab() {
            self.save_active_markdown();
            return;
        }
        if self.doc.is_none() {
            return;
        }
        let stem = self
            .file_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("document");
        let default_name = format!("{stem}_edited.pdf");

        let mut dialog = rfd::FileDialog::new()
            .add_filter("PDF Document", &["pdf"])
            .set_file_name(&default_name);
        if let Some(parent) = self.file_path.parent() {
            if !parent.as_os_str().is_empty() && parent.exists() {
                dialog = dialog.set_directory(parent);
            }
        }
        let target_path = dialog.save_file();

        if let Some(save_path) = target_path {
            let _ = self.save_active_doc_to(save_path);
        }
    }

    /// Opens a Save As dialog so an annotated or edited PDF can be saved under a new name
    /// while leaving the original file completely untouched (`Ctrl/Cmd+Shift+S`).
    pub(super) fn save_as_file_dialog(&mut self) {
        if self.doc.is_none() {
            return;
        }
        let stem = self
            .file_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("document");
        let default_name = format!("{stem}_copy.pdf");
        let mut dialog = rfd::FileDialog::new()
            .set_title("Save PDF As (Original File Remains Intact)")
            .add_filter("PDF Document", &["pdf"])
            .set_file_name(&default_name);
        if let Some(parent) = self.file_path.parent() {
            if !parent.as_os_str().is_empty() && parent.exists() {
                dialog = dialog.set_directory(parent);
            }
        }
        if let Some(save_path) = dialog.save_file() {
            let orig_path = self.file_path.clone();
            if self.save_active_doc_to(save_path.clone()) && !same_file(&orig_path, &save_path) {
                let fname = save_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("copy.pdf");
                self.status_notice = Some(format!(
                    "Saved As '{fname}' — original file left intact"
                ));
                self.update_title_bar();
                self.request_redraw();
            }
        }
    }

    /// Opens a multi-file PDF picker to add files into the Interactive Combine Modal.
    pub(super) fn combine_add_files_dialog(&mut self) {
        let Some(paths) = rfd::FileDialog::new()
            .set_title("Add PDF Files to Combine")
            .add_filter("PDF Document", &["pdf"])
            .pick_files()
        else {
            return;
        };
        self.add_files_to_combine_modal(paths);
    }

    /// Exports the currently open PDF to a structured Markdown (`.md`) file using the pure-Rust extractor.
    pub(super) fn export_markdown_dialog(&mut self) {
        if self.doc.is_none() {
            self.status_notice = Some("Open a PDF first to export as Markdown".to_string());
            self.request_redraw();
            return;
        }
        let stem = self
            .file_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("document");
        let default_name = format!("{stem}.md");
        let mut dialog = rfd::FileDialog::new()
            .set_title("Export PDF as Markdown (.md)")
            .add_filter("Markdown", &["md"])
            .set_file_name(&default_name);
        if let Some(parent) = self.file_path.parent() {
            if !parent.as_os_str().is_empty() && parent.exists() {
                dialog = dialog.set_directory(parent);
            }
        }
        let Some(save_path) = dialog.save_file() else {
            return;
        };
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let pages = crate::export::extract_document_blocks(doc);
        let label = format!("Exporting Markdown '{default_name}'");
        self.spawn_background_job(label, move || {
            let md = crate::export::render_blocks_to_markdown(&pages);
            let byte_len = md.len();
            let result = crate::engine::PdfEngine::write_atomic(&save_path, md.as_bytes());
            BackgroundJobResult::ExportWriteDone {
                kind_label: "Markdown",
                save_path,
                default_name,
                byte_len,
                result,
            }
        });
    }

    /// Exports the currently open PDF to a clean, compilable LaTeX (`.tex`) document.
    pub(super) fn export_latex_dialog(&mut self) {
        if self.doc.is_none() {
            self.status_notice = Some("Open a PDF first to export as LaTeX".to_string());
            self.request_redraw();
            return;
        }
        let stem = self
            .file_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("document")
            .to_string();
        let default_name = format!("{stem}.tex");
        let mut dialog = rfd::FileDialog::new()
            .set_title("Export PDF as LaTeX (.tex)")
            .add_filter("LaTeX Document", &["tex"])
            .set_file_name(&default_name);
        if let Some(parent) = self.file_path.parent() {
            if !parent.as_os_str().is_empty() && parent.exists() {
                dialog = dialog.set_directory(parent);
            }
        }
        let Some(save_path) = dialog.save_file() else {
            return;
        };
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let pages = crate::export::extract_document_blocks(doc);
        let label = format!("Exporting LaTeX '{default_name}'");
        self.spawn_background_job(label, move || {
            let tex = crate::export::render_blocks_to_latex(&stem, &pages);
            let byte_len = tex.len();
            let result = crate::engine::PdfEngine::write_atomic(&save_path, tex.as_bytes());
            BackgroundJobResult::ExportWriteDone {
                kind_label: "LaTeX",
                save_path,
                default_name,
                byte_len,
                result,
            }
        });
    }

    /// Exports the currently open PDF (or Markdown/LaTeX tab) to an EPUB 3 (`.epub`) e-book.
    pub(super) fn export_epub_dialog(&mut self) {
        if self.is_markdown_tab() {
            self.run_markdown_epub_export();
            return;
        }
        let Some(doc) = self.doc.as_ref() else {
            self.status_notice = Some("Open a PDF first to export as EPUB (.epub)".to_string());
            self.request_redraw();
            return;
        };
        let stem = self
            .file_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("document")
            .to_string();
        let default_name = format!("{stem}.epub");
        let mut dialog = rfd::FileDialog::new()
            .set_title("Export PDF as EPUB E-Book (.epub)")
            .add_filter("EPUB E-Book", &["epub"])
            .set_file_name(&default_name);
        if let Some(parent) = self.file_path.parent() {
            if !parent.as_os_str().is_empty() && parent.exists() {
                dialog = dialog.set_directory(parent);
            }
        }
        let Some(save_path) = dialog.save_file() else {
            return;
        };
        let pages = crate::export::extract_document_blocks(doc);
        let label = format!("Exporting EPUB '{default_name}'");
        self.spawn_background_job(label, move || {
            let md = crate::export::render_blocks_to_markdown(&pages);
            let parsed = crate::markdown::parse_markdown(&md, &stem);
            let result = crate::epub_export::export_markdown_doc_to_epub(&parsed, &save_path);
            BackgroundJobResult::ExportWriteDone {
                kind_label: "EPUB",
                save_path,
                default_name,
                byte_len: 0,
                result,
            }
        });
    }

    /// Exports the currently open PDF (or Markdown tab) to a native Microsoft Word (`.docx`) document using pure Rust.
    pub(super) fn export_docx_dialog(&mut self) {
        if self.is_markdown_tab() {
            self.run_markdown_docx_export();
            return;
        }
        if self.doc.is_none() {
            self.status_notice = Some("Open a PDF first to export to Word (.docx)".to_string());
            self.request_redraw();
            return;
        }
        let stem = self
            .file_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("document")
            .to_string();
        let default_name = format!("{stem}.docx");
        let mut dialog = rfd::FileDialog::new()
            .set_title("Export PDF as Word Document (.docx)")
            .add_filter("Word Document", &["docx"])
            .set_file_name(&default_name);
        if let Some(parent) = self.file_path.parent() {
            if !parent.as_os_str().is_empty() && parent.exists() {
                dialog = dialog.set_directory(parent);
            }
        }
        let Some(save_path) = dialog.save_file() else {
            return;
        };
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let pages = crate::export::extract_document_blocks(doc);
        let label = format!("Exporting Word '{default_name}'");
        self.spawn_background_job(label, move || {
            let bytes = crate::export::render_blocks_to_docx(&stem, &pages);
            let byte_len = bytes.len();
            let result = crate::engine::PdfEngine::write_atomic(&save_path, &bytes);
            BackgroundJobResult::ExportWriteDone {
                kind_label: "Word document",
                save_path,
                default_name,
                byte_len,
                result,
            }
        });
    }

    /// Exports tables and page text from the currently open PDF to an Excel (`.xlsx`) workbook using pure Rust.
    pub(super) fn export_xlsx_dialog(&mut self) {
        if self.doc.is_none() {
            self.status_notice = Some("Open a PDF first to export to Excel (.xlsx)".to_string());
            self.request_redraw();
            return;
        }
        let stem = self
            .file_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("document")
            .to_string();
        let default_name = format!("{stem}.xlsx");
        let mut dialog = rfd::FileDialog::new()
            .set_title("Export PDF as Excel Workbook (.xlsx)")
            .add_filter("Excel Workbook", &["xlsx"])
            .set_file_name(&default_name);
        if let Some(parent) = self.file_path.parent() {
            if !parent.as_os_str().is_empty() && parent.exists() {
                dialog = dialog.set_directory(parent);
            }
        }
        let Some(save_path) = dialog.save_file() else {
            return;
        };
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let xlsx_input = crate::export::extract_xlsx_input(doc, self.excel_export_opts);
        let label = format!("Exporting Excel '{default_name}'");
        self.spawn_background_job(label, move || {
            let bytes = crate::export::build_xlsx_from_input(xlsx_input);
            let byte_len = bytes.len();
            let result = crate::engine::PdfEngine::write_atomic(&save_path, &bytes);
            BackgroundJobResult::ExportWriteDone {
                kind_label: "Excel workbook",
                save_path,
                default_name,
                byte_len,
                result,
            }
        });
    }

    /// Saves a ready-to-edit sample bookmark `.txt` template (`Help -> Bookmark Import Format (.txt)`).
    pub(super) fn save_bookmark_sample_txt_dialog(&mut self) {
        let mut dialog = rfd::FileDialog::new()
            .set_title("Save Sample Bookmark Import File (.txt)")
            .add_filter("Text File", &["txt"])
            .set_file_name("bookmarks_sample.txt");
        if let Some(parent) = self.file_path.parent() {
            if !parent.as_os_str().is_empty() && parent.exists() {
                dialog = dialog.set_directory(parent);
            }
        }
        let Some(save_path) = dialog.save_file() else {
            return;
        };
        match std::fs::write(&save_path, super::overlays::BOOKMARK_SAMPLE_TXT.as_bytes()) {
            Ok(()) => {
                let fname = save_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("bookmarks_sample.txt");
                self.show_bookmark_format_overlay = false;
                self.status_notice = Some(format!(
                    "Saved sample bookmark template to '{fname}' — edit and press L to import"
                ));
            }
            Err(e) => {
                self.status_notice = Some(format!("Failed to save sample .txt: {e}"));
            }
        }
        self.update_title_bar();
        self.request_redraw();
    }

    /// Saves the active document to `save_path` (which may be the open file itself), then
    /// reopens it from there. Shows the outcome in the status bar.
    /// Saves the active document to `save_path` (which may be the open file itself), then
    /// reopens it from there. Shows the outcome in the status bar.
    ///
    /// The bytes go to a temp file next to `save_path` first, which then replaces `save_path` by
    /// rename, so the original is never rewritten in place. If the rename fails (FAT32/exFAT and
    /// some network shares refuse to replace a file that is open), the documents this app has
    /// open on `save_path` are closed and the rename is retried. If it still fails, the original
    /// is left untouched, the temp file stays next to it as the saved copy, and the active tab
    /// keeps working from that copy with its edits still marked unsaved.
    /// Serializes the active PDF for Protect (AES-256 encryption). When any redaction has been
    /// applied, runs the same deep-clean post-redaction pass that Save uses (fail-closed) so
    /// redacted text or prior objects can never leak into the encrypted output.
    pub(super) fn prepare_pdf_bytes_for_encrypt(&self) -> anyhow::Result<Vec<u8>> {
        let doc = self
            .doc
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("No PDF document open"))?;
        let raw = doc
            .save_to_bytes()
            .map_err(|e| anyhow::anyhow!("Failed to serialize PDF bytes: {e}"))?;
        if self.history.redacted {
            let update_outlines = self.outline.bookmarks_dirty;
            let bookmarks: &[crate::engine::Bookmark] = if update_outlines {
                &self.outline.bookmarks
            } else {
                &[]
            };
            let has_labels = self.outline.skip_pages > 0 || self.outline.roman_end > 0;
            PdfEngine::embed_metadata_in_pdf_bytes_with_password(
                &raw,
                self.outline.skip_pages,
                self.outline.roman_end,
                has_labels,
                bookmarks,
                update_outlines,
                true,
                self.history.pdf_password.as_ref().map(|p| p.as_str()),
            )
            .map_err(|e| anyhow::anyhow!("Post-redaction cleanup failed: {e:#}"))
        } else {
            Ok(raw)
        }
    }

    /// Prepares the base PDF bytes for digital signing.
    /// - If redactions were applied in memory, runs full post-redaction deep cleanup first.
    /// - If there are no unsaved edits and the file exists on disk, reads the exact original
    ///   file bytes verbatim so counter-signing preserves all prior signatures' ByteRange hashes.
    /// - Otherwise refuses to sign unsaved edits until the user saves first.
    pub(super) fn prepare_pdf_bytes_for_signing(&self) -> anyhow::Result<Vec<u8>> {
        if self.history.redacted {
            return self.prepare_pdf_bytes_for_encrypt();
        }
        if self.history.has_unsaved_edits {
            anyhow::bail!(
                "Please save your changes first (Ctrl+S) before digitally signing so edits and prior signatures stay intact."
            );
        }
        if !self.file_path.as_os_str().is_empty() && self.file_path.exists() {
            return std::fs::read(&self.file_path).map_err(anyhow::Error::from);
        }
        let doc = self
            .doc
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("No PDF document open"))?;
        doc.save_to_bytes()
            .map_err(|e| anyhow::anyhow!("Failed to serialize PDF bytes: {e}"))
    }

    pub(super) fn save_active_doc_to(&mut self, save_path: std::path::PathBuf) -> bool {
        let Some(doc) = self.doc.as_ref() else {
            return false;
        };
        let expected_pages = doc.pages().len() as usize;
        let has_signatures = doc.signatures().len() > 0;
        // Warn before normal Save on a digitally signed PDF via a proper Yes/No dialog so both
        // Ctrl+S and Close-Tab -> Save work cleanly without losing the warning.
        if !self.save_incremental
            && !self.history.redacted
            && !self.history.metadata_scrubbed
            && !self.history.signed_save_warning_shown
            && has_signatures
        {
            let proceed = rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Warning)
                .set_title("Digitally Signed PDF")
                .set_description(
                    "This PDF is digitally signed. Normal Save will invalidate its digital signature(s).\n\nOverwrite anyway? (Choose No to cancel and enable File -> Save Mode: Incremental.)",
                )
                .set_buttons(rfd::MessageButtons::YesNo)
                .show()
                == rfd::MessageDialogResult::Yes;
            if !proceed {
                self.status_notice = Some(
                    "Save cancelled to preserve digital signature(s). Enable File -> Save Mode: Incremental to preserve signatures."
                        .to_string(),
                );
                self.update_title_bar();
                self.request_redraw();
                return false;
            }
            self.history.signed_save_warning_shown = true;
        }

        // Fast direct-to-temp streaming save for large (>= 4 MB) PDFs when no `lopdf` rewrite
        // (redaction, bookmark edits, page labels, metadata scrub, or incremental append) is needed.
        // Avoids allocating a 180 MB `Vec<u8>` in RAM and skips a redundant 180 MB `lopdf` parse.
        let on_disk_large = !self.file_path.as_os_str().is_empty()
            && std::fs::metadata(&self.file_path)
                .map(|m| m.len() as usize >= BG_PDF_SAVE_THRESHOLD_BYTES)
                .unwrap_or(false);
        if on_disk_large
            && !self.history.redacted
            && !self.history.metadata_scrubbed
            && !self.outline.bookmarks_dirty
            && self.outline.skip_pages == 0
            && self.outline.roman_end == 0
            && !self.save_incremental
        {
            let saved_gen = self.history.undo_generation;
            let pw_opt = self.history.pdf_password.as_ref().map(|p| p.as_str().to_string());
            let saved_ok = match PdfEngine::save_doc_to_temp_next_to(doc, &save_path) {
                Err(e) => {
                    self.status_notice = Some(format!("Save error: {e:#}"));
                    false
                }
                Ok(temp) => {
                    let verified = self
                        .engine
                        .load_pdf_with_password(&temp, pw_opt.as_deref())
                        .map(|d| d.pages().len() as usize);
                    match verified {
                        Ok(actual) if expected_pages == 0 || actual == expected_pages => {
                            match self.replace_with_saved_temp(&temp, &save_path) {
                                Ok(()) => {
                                    self.finish_successful_save_at_generation(save_path, None, saved_gen);
                                    if self.status_notice.as_deref()
                                        == Some("Saved PDF (sanitized metadata + embedded /PageLabels & /Outlines)")
                                    {
                                        self.status_notice = Some("Saved PDF".to_string());
                                    }
                                    self.history.signed_save_warning_shown = false;
                                    true
                                }
                                Err(e) => {
                                    let fname = save_path
                                        .file_name()
                                        .map(|n| n.to_string_lossy().into_owned())
                                        .unwrap_or_default();
                                    self.status_notice = Some(format!(
                                        "Could not replace '{fname}' ({e}). The original is unchanged; your saved copy is {}",
                                        temp.display()
                                    ));
                                    false
                                }
                            }
                        }
                        Ok(actual) => {
                            let _ = std::fs::remove_file(&temp);
                            self.status_notice = Some(format!(
                                "Save aborted: verification found {actual} page(s) instead of {expected_pages}. Original file was left untouched."
                            ));
                            false
                        }
                        Err(e) => {
                            let _ = std::fs::remove_file(&temp);
                            self.status_notice = Some(format!(
                                "Save aborted: saved file failed verification ({e:#}). Original file was left untouched."
                            ));
                            false
                        }
                    }
                }
            };
            self.update_title_bar();
            self.request_redraw();
            return saved_ok;
        }

        let raw_bytes = match doc.save_to_bytes() {
            Ok(b) => b,
            Err(e) => {
                self.status_notice = Some(format!("Save error: Failed to serialize PDF bytes: {e}"));
                self.update_title_bar();
                self.request_redraw();
                return false;
            }
        };
        let update_outlines = self.outline.bookmarks_dirty && !self.outline.bookmarks_truncated;
        let has_labels = self.outline.skip_pages > 0 || self.outline.roman_end > 0;
        let needs_lopdf_rewrite =
            self.history.redacted || self.history.metadata_scrubbed || update_outlines || has_labels;
        let is_encrypted_pdf = self.history.pdf_password.is_some()
            || lopdf::Document::load_mem(&raw_bytes)
                .is_ok_and(|d| d.is_encrypted() || d.was_encrypted());

        // When a lopdf rewrite (redaction, metadata scrub, bookmark/label edit) is required on a
        // password-protected PDF, lopdf re-encrypts with only the opened password. Warn before
        // overwriting so the user knows any separate owner/reader password will be replaced.
        if is_encrypted_pdf && needs_lopdf_rewrite {
            let proceed = rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Warning)
                .set_title("Password-Protected PDF")
                .set_description(
                    "Saving redactions, metadata cleanup, or bookmark changes to a password-protected PDF will re-encrypt it using only the password used to open it (replacing any separate owner or reader password).\n\nContinue?",
                )
                .set_buttons(rfd::MessageButtons::YesNo)
                .show()
                == rfd::MessageDialogResult::Yes;
            if !proceed {
                self.status_notice = Some("Save cancelled.".to_string());
                self.update_title_bar();
                self.request_redraw();
                return false;
            }
        }

        if raw_bytes.len() >= BG_PDF_SAVE_THRESHOLD_BYTES {
            return self.spawn_pdf_save_in_background(
                raw_bytes,
                save_path,
                expected_pages,
                has_signatures,
                is_encrypted_pdf,
            );
        }

        let bookmarks_to_write: &[crate::engine::Bookmark] = if update_outlines {
            &self.outline.bookmarks
        } else {
            &[]
        };
        // Skip lopdf rewrite for normal saves of encrypted PDFs (preserves both user & owner
        // passwords + permissions via PDFium's own output) and clean incremental saves.
        let skip_metadata_rewrite =
            (self.save_incremental || is_encrypted_pdf) && !needs_lopdf_rewrite;
        let (final_bytes, warning) = if skip_metadata_rewrite {
            (raw_bytes, None)
        } else {
            match PdfEngine::embed_metadata_in_pdf_bytes_with_password(
                &raw_bytes,
                self.outline.skip_pages,
                self.outline.roman_end,
                has_labels,
                bookmarks_to_write,
                update_outlines,
                self.history.redacted,
                self.history.pdf_password.as_ref().map(|p| p.as_str()),
            ) {
                Ok(b) => (b, None),
                Err(e) if self.history.redacted => {
                    self.status_notice = Some(format!(
                        "Save error: Post-redaction cleanup failed ({e:#}). Nothing was written."
                    ));
                    self.update_title_bar();
                    self.request_redraw();
                    return false;
                }
                Err(e) => (
                    raw_bytes,
                    Some(format!("metadata was not sanitized ({e})")),
                ),
            }
        };
        // Always build incremental updates on the opened source file (`self.file_path`), never on
        // an unrelated destination being overwritten via Save As, and bypass incremental save after
        // Redaction or Scrub Metadata so private data is never left in prior revisions.
        let source_path = self.file_path.clone();
        let (final_bytes, warning, used_incremental) = if self.save_incremental
            && !self.history.redacted
            && !self.history.metadata_scrubbed
            && !source_path.as_os_str().is_empty()
            && source_path.exists()
        {
            match std::fs::read(&source_path)
                .map_err(anyhow::Error::from)
                .and_then(|orig| {
                    crate::pdf_security::build_incremental_pdf_update(&orig, &final_bytes)
                }) {
                Ok(inc) => (inc, warning, true),
                Err(e) if has_signatures => {
                    let proceed = rfd::MessageDialog::new()
                        .set_level(rfd::MessageLevel::Warning)
                        .set_title("Incremental Save Unavailable")
                        .set_description(format!(
                            "This digitally signed PDF cannot be saved incrementally ({e}).\n\nSaving will perform a full rewrite and invalidate existing signature(s). Save anyway?"
                        ))
                        .set_buttons(rfd::MessageButtons::YesNo)
                        .show()
                        == rfd::MessageDialogResult::Yes;
                    if !proceed {
                        self.status_notice = Some(
                            "Save cancelled to preserve digital signature(s).".to_string(),
                        );
                        self.update_title_bar();
                        self.request_redraw();
                        return false;
                    }
                    let extra = format!("incremental save fell back to full rewrite ({e})");
                    let combined = match warning {
                        Some(w) => format!("{w}; {extra}"),
                        None => extra,
                    };
                    (final_bytes, Some(combined), false)
                }
                Err(e) => {
                    let extra = format!("incremental save fell back to full rewrite ({e})");
                    let combined = match warning {
                        Some(w) => format!("{w}; {extra}"),
                        None => extra,
                    };
                    (final_bytes, Some(combined), false)
                }
            }
        } else {
            (final_bytes, warning, false)
        };
        let saved_gen = self.history.undo_generation;
        let pw_opt = self.history.pdf_password.as_ref().map(|p| p.as_str().to_string());
        let temp = PdfEngine::write_temp_next_to(&save_path, &final_bytes).map(|t| (t, warning));
        let saved_ok = match temp {
            Err(e) => {
                self.status_notice = Some(format!("Save error: {e:#}"));
                false
            }
            Ok((temp, warning)) => {
                // Verify saved file with PDFium (the same library that counted `expected_pages`)
                // before replacing the original so both counts always agree and 0-page/corrupt
                // writes are caught before touching the user's file.
                let verified = self
                    .engine
                    .load_pdf_with_password(&temp, pw_opt.as_deref())
                    .map(|d| d.pages().len() as usize);
                match verified {
                    Ok(actual) if expected_pages == 0 || actual == expected_pages => {
                        match self.replace_with_saved_temp(&temp, &save_path) {
                            Ok(()) => {
                                self.finish_successful_save_at_generation(
                                    save_path,
                                    warning,
                                    saved_gen,
                                );
                                self.history.signed_save_warning_shown = false;
                                if !used_incremental {
                                    self.history.metadata_scrubbed = false;
                                }
                                if used_incremental {
                                    self.status_notice = Some(
                                        "Saved PDF incrementally (original bytes & signatures preserved)"
                                            .to_string(),
                                    );
                                } else if is_encrypted_pdf && skip_metadata_rewrite {
                                    self.status_notice = Some("Saved PDF".to_string());
                                }
                                true
                            }
                            Err(e) => {
                                let fname = save_path
                                    .file_name()
                                    .map(|n| n.to_string_lossy().into_owned())
                                    .unwrap_or_default();
                                self.status_notice = Some(format!(
                                    "Could not replace '{fname}' ({e}). The original is unchanged; your saved copy is {}",
                                    temp.display()
                                ));
                                false
                            }
                        }
                    }
                    Ok(actual) => {
                        let _ = std::fs::remove_file(&temp);
                        self.status_notice = Some(format!(
                            "Save aborted: verification found {actual} page(s) instead of {expected_pages}. Original file was left untouched."
                        ));
                        false
                    }
                    Err(e) => {
                        let _ = std::fs::remove_file(&temp);
                        self.status_notice = Some(format!(
                            "Save aborted: saved file failed verification ({e:#}). Original file was left untouched."
                        ));
                        false
                    }
                }
            }
        };
        self.update_title_bar();
        self.request_redraw();
        saved_ok
    }

    /// Offloads heavy `lopdf` metadata embedding and atomic temp-file writing onto a
    /// background worker thread so saving large (4+ MB / 100+ MB) PDFs never freezes the UI.
    /// Returns `false` if another background save for `save_path` is already in flight.
    pub(super) fn spawn_pdf_save_in_background(
        &mut self,
        raw_bytes: Vec<u8>,
        save_path: std::path::PathBuf,
        expected_pages: usize,
        has_signatures: bool,
        is_encrypted_pdf: bool,
    ) -> bool {
        let fname = save_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "document.pdf".to_string());
        if self.in_flight_saves.iter().any(|(_, _, p)| p == &save_path) {
            self.status_notice = Some(format!(
                "A background save for '{fname}' is already in progress. Please wait a moment."
            ));
            self.update_title_bar();
            self.request_redraw();
            return false;
        }
        let tab_id = self
            .tabs
            .get(self.active_tab)
            .map(|t| t.tab_id)
            .unwrap_or(0);
        let saved_generation = self.history.undo_generation;
        let skip_pages = self.outline.skip_pages;
        let roman_end = self.outline.roman_end;
        let has_labels = skip_pages > 0 || roman_end > 0;
        let update_outlines = self.outline.bookmarks_dirty && !self.outline.bookmarks_truncated;
        let bookmarks = if update_outlines {
            self.outline.bookmarks.clone()
        } else {
            Vec::new()
        };
        let redacted = self.history.redacted;
        let metadata_scrubbed = self.history.metadata_scrubbed;
        let pdf_password = self.history.pdf_password.clone();
        let save_incremental = self.save_incremental;
        let source_path_bg = self.file_path.clone();
        let save_path_bg = save_path.clone();

        self.in_flight_saves
            .push((tab_id, saved_generation, save_path.clone()));
        self.pending_save_jobs += 1;
        self.status_notice = Some(format!("Saving '{fname}' in background..."));
        self.update_title_bar();
        self.request_redraw();

        self.spawn_background_job(format!("Saving {fname}"), move || {
            let needs_lopdf_rewrite =
                redacted || metadata_scrubbed || update_outlines || has_labels;
            let skip_metadata_rewrite =
                (save_incremental || is_encrypted_pdf) && !needs_lopdf_rewrite;
            let (final_bytes, warning) = if skip_metadata_rewrite {
                (raw_bytes, None)
            } else {
                match PdfEngine::embed_metadata_in_pdf_bytes_with_password(
                    &raw_bytes,
                    skip_pages,
                    roman_end,
                    has_labels,
                    &bookmarks,
                    update_outlines,
                    redacted,
                    pdf_password.as_ref().map(|p| p.as_str()),
                ) {
                    Ok(b) => (b, None),
                    Err(e) if redacted => {
                        return BackgroundJobResult::PdfSaveTempReady {
                            tab_id,
                            save_path: save_path_bg,
                            saved_generation,
                            expected_pages,
                            result: Err(anyhow::anyhow!(
                                "Post-redaction cleanup failed ({e:#}). Nothing was written."
                            )),
                        };
                    }
                    Err(e) => (
                        raw_bytes,
                        Some(format!("metadata was not sanitized ({e})")),
                    ),
                }
            };
            let (final_bytes, warning) = if save_incremental
                && !redacted
                && !metadata_scrubbed
                && !source_path_bg.as_os_str().is_empty()
                && source_path_bg.exists()
            {
                match std::fs::read(&source_path_bg)
                    .map_err(anyhow::Error::from)
                    .and_then(|orig| {
                        crate::pdf_security::build_incremental_pdf_update(&orig, &final_bytes)
                    }) {
                    Ok(inc) => (inc, warning),
                    Err(e) if has_signatures => {
                        return BackgroundJobResult::PdfSaveTempReady {
                            tab_id,
                            save_path: save_path_bg,
                            saved_generation,
                            expected_pages,
                            result: Err(anyhow::anyhow!(
                                "Signed PDF cannot be saved incrementally ({e}). Disable File -> Save Mode: Incremental to perform a full rewrite."
                            )),
                        };
                    }
                    Err(e) => {
                        let extra = format!("incremental save fell back to full rewrite ({e})");
                        let combined = match warning {
                            Some(w) => format!("{w}; {extra}"),
                            None => extra,
                        };
                        (final_bytes, Some(combined))
                    }
                }
            } else {
                (final_bytes, warning)
            };
            if final_bytes.is_empty() {
                return BackgroundJobResult::PdfSaveTempReady {
                    tab_id,
                    save_path: save_path_bg,
                    saved_generation,
                    expected_pages,
                    result: Err(anyhow::anyhow!(
                        "Saved PDF output is empty. Original file was left untouched."
                    )),
                };
            }
            let res = PdfEngine::write_temp_next_to(&save_path_bg, &final_bytes)
                .map(|t| (t, warning));
            BackgroundJobResult::PdfSaveTempReady {
                tab_id,
                save_path: save_path_bg,
                saved_generation,
                expected_pages,
                result: res,
            }
        });
        true
    }

    /// Finalizes a completed background PDF save on the main thread (performs PDFium page-count
    /// verification, cross-tab-safe atomic rename, reloads the streaming handle if still on the
    /// same tab, and preserves `has_unsaved_edits` if the user edited while saving was in flight).
    pub(super) fn complete_background_pdf_save(
        &mut self,
        tab_id: u64,
        save_path: std::path::PathBuf,
        saved_generation: u64,
        expected_pages: usize,
        result: anyhow::Result<(std::path::PathBuf, Option<String>)>,
    ) {
        if let Some(pos) = self
            .in_flight_saves
            .iter()
            .position(|(tid, saved_gen, p)| {
                *tid == tab_id && *saved_gen == saved_generation && p == &save_path
            })
        {
            self.in_flight_saves.remove(pos);
        }
        self.pending_save_jobs = self.pending_save_jobs.saturating_sub(1);
        let active_matches = self
            .tabs
            .get(self.active_tab)
            .is_some_and(|t| t.tab_id == tab_id);
        let pw_opt = if active_matches {
            self.history.pdf_password.as_ref().map(|p| p.as_str().to_string())
        } else {
            self.tabs
                .iter()
                .find(|t| t.tab_id == tab_id)
                .and_then(|t| t.history.pdf_password.as_ref().map(|p| p.as_str().to_string()))
        };
        let mut save_succeeded = false;
        match result {
            Err(e) => {
                self.status_notice = Some(format!("Save error: {e:#}"));
                self.pending_app_exit = false;
                self.confirmed_discard_exit = false;
                self.pending_close_after_save = None;
            }
            Ok((temp, warning)) => {
                let verified = self
                    .engine
                    .load_pdf_with_password(&temp, pw_opt.as_deref())
                    .map(|d| d.pages().len() as usize);
                match verified {
                    Ok(actual) if expected_pages == 0 || actual == expected_pages => {
                        match self.replace_with_saved_temp(&temp, &save_path) {
                            Ok(()) => {
                                save_succeeded = true;
                                if active_matches {
                                    self.finish_successful_save_at_generation(
                                        save_path,
                                        warning,
                                        saved_generation,
                                    );
                                    self.history.signed_save_warning_shown = false;
                    } else {
                        let saved_mtime = Self::read_file_mtime(&save_path);
                        self.record_recent_file(&save_path);
                        if let Some(t) = self.tabs.iter_mut().find(|t| t.tab_id == tab_id) {
                            t.file_path = save_path.clone();
                            t.history.saved_undo_generation = saved_generation;
                            let still_dirty = t.history.undo_generation != saved_generation;
                            t.history.has_unsaved_edits = still_dirty;
                            t.history.last_file_mtime = saved_mtime;
                            if !still_dirty {
                                t.history.metadata_scrubbed = false;
                                t.outline.bookmarks_dirty = false;
                            }
                        }
                        if self
                            .tabs
                            .iter()
                            .find(|t| t.tab_id == tab_id)
                            .is_some_and(|t| !t.history.has_unsaved_edits)
                        {
                            let sess_dir = crate::recovery::session_dir(
                                &self.recovery_dir,
                                &self.recovery_session_id,
                            );
                            crate::recovery::clear_recovery_snapshot(
                                &sess_dir,
                                &format!("tab_{tab_id}"),
                            );
                        }
                        let fname = save_path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        self.status_notice = Some(match warning {
                            None => format!("Saved '{fname}' in background"),
                            Some(w) => format!("Saved '{fname}' in background, WARNING: {w}"),
                        });
                    }
                }
                Err(e) => {
                    self.pending_app_exit = false;
                    self.confirmed_discard_exit = false;
                    self.pending_close_after_save = None;
                    let fname = save_path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    self.status_notice = Some(format!(
                        "Could not replace '{fname}' ({e}). The original is unchanged; your saved copy is {}",
                        temp.display()
                    ));
                }
                        }
                    }
                    Ok(actual) => {
                        let _ = std::fs::remove_file(&temp);
                        self.pending_app_exit = false;
                        self.confirmed_discard_exit = false;
                        self.pending_close_after_save = None;
                        self.status_notice = Some(format!(
                            "Save aborted: verification found {actual} page(s) instead of {expected_pages}. Original file was left untouched."
                        ));
                    }
                    Err(e) => {
                        let _ = std::fs::remove_file(&temp);
                        self.pending_app_exit = false;
                        self.confirmed_discard_exit = false;
                        self.pending_close_after_save = None;
                        self.status_notice = Some(format!(
                            "Save aborted: saved file failed verification ({e:#}). Original file was left untouched."
                        ));
                    }
                }
            }
        }
        if save_succeeded && self.pending_save_jobs == 0 {
            if let Some(act) = self.pending_close_after_save.take() {
                self.execute_close_action_confirmed(act);
            }
        }
        self.update_title_bar();
        self.request_redraw();
    }

    /// Renames the saved `temp` file over `target`, closing and reopening this app's documents
    /// on `target` if the first attempt fails. Preserves in-memory edits before closing `self.doc`
    /// so editing during a background save on a locked drive never closes the document or loses edits.
    fn replace_with_saved_temp(&mut self, temp: &Path, target: &Path) -> std::io::Result<()> {
        let first_err = match (self.rename_for_save)(temp, target) {
            Ok(()) => return Ok(()),
            Err(e) => e,
        };

        let active_holds = self.doc.is_some() && same_file(&self.file_path, target);
        // Other tabs on the same file are closed too, unless they have unsaved edits of their
        // own: those are never dropped (the retry may then fail and is reported).
        let other_tabs: Vec<usize> = (0..self.tabs.len())
            .filter(|&i| {
                i != self.active_tab
                    && self.tabs[i].doc.is_some()
                    && !self.tabs[i].history.has_unsaved_edits
                    && same_file(&self.tabs[i].file_path, target)
            })
            .collect();
        if !active_holds && other_tabs.is_empty() {
            return Err(first_err);
        }

        // Snapshot latest in-memory bytes before closing `self.doc` so mid-save edits survive.
        let preserved_in_mem = if active_holds {
            let snap = self.doc.as_ref().and_then(|d| d.save_to_bytes().ok());
            self.invalidate_page_caches();
            self.grid.thumbnail_cache.clear();
            self.doc = None;
            snap
        } else {
            None
        };
        for &i in &other_tabs {
            self.tabs[i].doc = None;
        }

        let result = (self.rename_for_save)(temp, target);

        for &i in &other_tabs {
            let pw = self.tabs[i].history.pdf_password.as_deref();
            self.tabs[i].doc = self
                .engine
                .load_pdf_safe_with_password(target, pw)
                .ok();
            if result.is_ok() {
                self.tabs[i].history.last_file_mtime = Self::read_file_mtime(target);
            }
        }
        if active_holds {
            let pw = self.history.pdf_password.as_deref();
            if let Some(bytes) = preserved_in_mem {
                self.doc = self
                    .engine
                    .load_pdf_from_bytes_safe_with_password(bytes, pw)
                    .or_else(|_| self.engine.load_pdf_safe_with_password(target, pw))
                    .ok();
            } else if result.is_err() {
                self.doc = self
                    .engine
                    .load_pdf_safe_with_password(temp, pw)
                    .or_else(|_| self.engine.load_pdf_safe_with_password(target, pw))
                    .ok();
            }
        }
        result
    }

    fn finish_successful_save_at_generation(
        &mut self,
        save_path: std::path::PathBuf,
        warning: Option<String>,
        saved_generation: u64,
    ) {
        let mut reopen_error = None;
        let still_dirty = self.history.undo_generation != saved_generation;
        if !still_dirty {
            self.outline.bookmarks_dirty = false;
            self.history.metadata_scrubbed = false;
            match self
                .engine
                .load_pdf_safe_with_password(&save_path, self.history.pdf_password.as_deref())
            {
                Ok(reloaded) => {
                    self.doc = Some(reloaded);
                    self.invalidate_page_caches();
                }
                // Keep the document already open, unless it was closed for the rename.
                Err(e) if self.doc.is_none() => reopen_error = Some(e),
                Err(_) => {}
            }
        }
        let saved_mtime = Self::read_file_mtime(&save_path);
        self.record_recent_file(&save_path);
        self.file_path = save_path.clone();
        self.history.saved_undo_generation = saved_generation;
        self.history.has_unsaved_edits = still_dirty;
        self.history.last_file_mtime = saved_mtime;
        if self.active_tab < self.tabs.len() {
            self.tabs[self.active_tab].file_path = save_path;
            self.tabs[self.active_tab].history.saved_undo_generation = saved_generation;
            self.tabs[self.active_tab].history.has_unsaved_edits = still_dirty;
            self.tabs[self.active_tab].history.last_file_mtime = saved_mtime;
            if !still_dirty {
                self.tabs[self.active_tab].outline.bookmarks_dirty = false;
                self.tabs[self.active_tab].history.metadata_scrubbed = false;
            }
        }
        if !still_dirty {
            self.clear_active_tab_recovery();
        }
        self.status_notice = Some(match (reopen_error, warning) {
            (Some(e), _) => format!("Saved PDF, but could not reopen it: {e:#}"),
            (None, None) if self.history.redacted => {
                "Saved PDF (redaction finalized: orphaned objects, /Info & thumbnails removed)".to_string()
            }
            (None, None) => "Saved PDF (sanitized metadata + embedded /PageLabels & /Outlines)".to_string(),
            (None, Some(w)) => format!("Saved PDF, but WARNING: {w}"),
        });
    }

    fn pick_images_for_pdf_dialog(&mut self) {
        if let Some(paths) = rfd::FileDialog::new()
            .set_title("Select Images to Convert into PDF")
            .add_filter(
                "Images (PNG, JPG, BMP, WebP, GIF, TIFF)",
                &["png", "jpg", "jpeg", "bmp", "webp", "gif", "tif", "tiff"],
            )
            .pick_files()
        {
            self.add_images_to_create_modal(paths);
        }
    }

    fn export_pages_as_images_dir_dialog(&mut self) {
        let Some(st) = self.export_images_modal.clone().or_else(|| match &self.inspector_panel {
            super::inspector::InspectorPanel::Export(ex) => Some(ex.images.clone()),
            _ => None,
        }) else {
            return;
        };
        let Ok(pages) = st.resolved_pages(self.view.current_page_index, self.total_pages()) else {
            return;
        };
        let Some(dir) = rfd::FileDialog::new()
            .set_title("Choose Destination Folder for Exported Page Images")
            .pick_folder()
        else {
            return;
        };
        let stem = self
            .file_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("document")
            .to_string();
        self.export_images_modal = None;
        if let Some(doc) = self.doc.as_ref() {
            match PdfEngine::export_pages_as_images(doc, &pages, st.dpi, st.format, &dir, &stem) {
                Ok(n) => {
                    self.status_notice = Some(format!(
                        "Exported {n} page(s) as {} ({} DPI) to '{}'",
                        st.format.extension().to_uppercase(),
                        st.dpi,
                        dir.display()
                    ));
                }
                Err(e) => {
                    self.status_notice = Some(format!("Image export failed: {e}"));
                }
            }
        }
        self.update_title_bar();
        self.request_redraw();
    }

    fn extract_selected_pages_dialog(&mut self, pages: &[u16]) {
        if pages.is_empty() || self.doc.is_none() {
            return;
        }
        let stem = self
            .file_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("document");
        let default_name = format!("{stem}_extracted.pdf");
        let mut dlg = rfd::FileDialog::new()
            .set_title(format!("Extract {} Selected Page(s) to New PDF", pages.len()))
            .add_filter("PDF Document", &["pdf"])
            .set_file_name(&default_name);
        if let Some(parent) = self.file_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            dlg = dlg.set_directory(parent);
        }
        let Some(out_path) = dlg.save_file() else {
            return;
        };
        if let Some(doc) = self.doc.as_ref() {
            let one_based: Vec<u16> = pages.iter().map(|&p| p + 1).collect();
            let spec: String = one_based
                .iter()
                .map(|p| p.to_string())
                .collect::<Vec<_>>()
                .join(",");
            match self.engine.extract_page_spec_from_doc(doc, &spec, &out_path) {
                Ok(n) => {
                    let fname = out_path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("extracted.pdf");
                    self.status_notice = Some(format!("Extracted {n} selected page(s) to '{fname}'"));
                }
                Err(e) => {
                    self.status_notice = Some(format!("Extract selected pages failed: {e}"));
                }
            }
        }
        self.update_title_bar();
        self.request_redraw();
    }

    fn export_bookmarks_txt_dialog(&mut self) {
        if self.outline.bookmarks.is_empty() {
            self.status_notice = Some("No bookmarks to export".to_string());
            self.request_redraw();
            return;
        }
        let stem = self
            .file_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("document");
        let default_name = format!("{stem}_bookmarks.txt");
        let mut dlg = rfd::FileDialog::new()
            .set_title("Export Bookmarks as .txt")
            .add_filter("Text File", &["txt"])
            .set_file_name(&default_name);
        if let Some(parent) = self.file_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            dlg = dlg.set_directory(parent);
        }
        if let Some(path) = dlg.save_file() {
            self.export_bookmarks_to_path(&path);
        }
    }

    /// Opens the interactive Optimize dialog (`Tools -> Optimize...`).
    pub(super) fn open_optimize_prompt(&mut self) {
        if self.doc.is_none() {
            return;
        }
        if self.ui_skin.is_docubench() {
            self.input_mode = InputMode::Normal;
            self.status_notice = None;
            self.open_inspector_panel(super::inspector::InspectorPanel::Optimize(
                super::inspector::OptimizeInspectorState::default(),
            ));
            return;
        }
        self.input_mode = InputMode::OptimizePrompt {
            preset: crate::optimize::OptimizePreset::Balanced,
            mode: crate::optimize::ColorMode::Color,
            clean_scans: true,
            scan_mode: crate::optimize::ScanOptimizeMode::AutoMrc,
            grain_despeckle: 2,
            strip_font_hinting: true,
            previewing: false,
        };
        self.status_notice = None;
        self.update_title_bar();
        self.request_redraw();
    }

    /// Opens the `Tools -> Batch Optimize Folder...` modal (works even with no PDF open).
    pub(super) fn open_batch_optimize_modal(&mut self) {
        self.open_menu = None;
        if self.batch_optimize.is_none() {
            let default_in = self
                .file_path
                .parent()
                .filter(|p| !p.as_os_str().is_empty() && p.is_dir())
                .map(|p| p.to_path_buf());
            let default_out = default_in.as_ref().map(|d| {
                let name = d.file_name().and_then(|s| s.to_str()).unwrap_or("pdfs");
                d.parent().unwrap_or(d).join(format!("{name}_optimized"))
            });
            self.batch_optimize = Some(BatchOptimizeModal {
                input_dir: default_in,
                output_dir: default_out,
                preset: crate::optimize::OptimizePreset::Balanced,
                scan_mode: crate::optimize::ScanOptimizeMode::AutoMrc,
                grain_despeckle: 2,
                strip_font_hinting: true,
                skip_existing: true,
                write_csv: true,
                runner: None,
                last_summary: None,
            });
        }
        self.request_redraw();
    }

    pub(super) fn start_batch_optimize_run(&mut self) {
        let Some(ref mut bm) = self.batch_optimize else {
            return;
        };
        if bm.runner.is_some() {
            return;
        }
        let (Some(in_dir), Some(out_dir)) = (bm.input_dir.clone(), bm.output_dir.clone()) else {
            bm.last_summary = Some("Please select both Input and Output folders first.".to_string());
            self.request_redraw();
            return;
        };
        let mut opts = crate::optimize::OptimizeOptions::preset(bm.preset);
        opts.scan_mode = bm.scan_mode;
        opts.grain_despeckle = bm.grain_despeckle;
        opts.strip_font_hinting = bm.strip_font_hinting;
        match crate::optimize::BatchOptimizeRunner::new(
            in_dir,
            out_dir,
            opts,
            bm.skip_existing,
            bm.write_csv,
        ) {
            Ok(runner) => {
                let total = runner.total_files();
                if total == 0 {
                    bm.last_summary = Some("No files found in input folder.".to_string());
                } else {
                    bm.last_summary = None;
                    bm.runner = Some(runner);
                    self.status_notice = Some(format!(
                        "Batch optimizing {total} file(s)... (Esc to cancel)"
                    ));
                }
            }
            Err(e) => {
                bm.last_summary = Some(format!("Batch error: {e}"));
            }
        }
        self.update_title_bar();
        self.request_redraw();
    }

    pub(super) fn step_batch_optimize(&mut self) -> bool {
        let Some(ref mut bm) = self.batch_optimize else {
            return false;
        };
        let Some(ref mut runner) = bm.runner else {
            return false;
        };
        runner.step_one(Some(self.engine));
        if runner.is_done() {
            let saved_pct = if runner.total_orig_bytes > 0 && runner.total_out_bytes <= runner.total_orig_bytes {
                (1.0 - (runner.total_out_bytes as f64 / runner.total_orig_bytes as f64)) * 100.0
            } else {
                0.0
            };
            let mb = |b: u64| (b as f64) / (1024.0 * 1024.0);
            let summary = format!(
                "Done: {} opt, {} kept, {} copied, {} skipped ({:.1} -> {:.1} MB, {:.0}% saved)",
                runner.optimized_count,
                runner.kept_original_count,
                runner.copied_other_count,
                runner.skipped_count,
                mb(runner.total_orig_bytes),
                mb(runner.total_out_bytes),
                saved_pct,
            );
            bm.last_summary = Some(summary.clone());
            bm.runner = None;
            self.status_notice = Some(format!("Batch Optimize — {summary}"));
            self.update_title_bar();
            self.request_redraw();
            false
        } else {
            self.request_redraw();
            true
        }
    }

    pub(super) fn cancel_or_close_batch_optimize(&mut self) {
        if let Some(ref mut bm) = self.batch_optimize {
            if bm.runner.is_some() {
                bm.runner = None;
                bm.last_summary = Some("Batch optimization cancelled.".to_string());
                self.status_notice = Some("Batch optimization cancelled".to_string());
                self.update_title_bar();
                self.request_redraw();
                return;
            }
        }
        self.batch_optimize = None;
        self.request_redraw();
    }

    /// Starts an incremental `OptimizeJob` to be stepped one image per event-loop iteration.
    pub(super) fn start_optimize_job(&mut self, opts: crate::optimize::OptimizeOptions) {
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let stem = self
            .file_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("document")
            .to_string();
        let dir = self
            .file_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.to_path_buf())
            .unwrap_or_default();
        let mut out_name = format!("{stem}_optimized.pdf");
        let mut out_path = dir.join(&out_name);
        let mut n = 2;
        while out_path == self.file_path {
            out_name = format!("{stem}_optimized-{n}.pdf");
            out_path = dir.join(&out_name);
            n += 1;
        }

        let disk_size = std::fs::metadata(&self.file_path)
            .map(|m| m.len() as usize)
            .unwrap_or(0);

        let raw_bytes = match doc.save_to_bytes() {
            Ok(b) => b,
            Err(e) => {
                self.status_notice = Some(format!("Optimize error: {e:#}"));
                self.update_title_bar();
                self.request_redraw();
                return;
            }
        };

        let verify_pages = opts.verify_pages;
        let job = match crate::optimize::OptimizeJob::new(raw_bytes, opts) {
            Ok(j) => j,
            Err(e) => {
                self.status_notice = Some(format!("Optimize error: {e:#}"));
                self.update_title_bar();
                self.request_redraw();
                return;
            }
        };

        let total = job.total();
        let is_done = job.is_done();
        self.optimize_job = Some(ActiveOptimizeJob {
            job,
            out_path,
            out_name,
            disk_size,
            skip_pages: self.outline.skip_pages,
            roman_end: self.outline.roman_end,
            bookmarks: self.outline.bookmarks.clone(),
            redacted: self.history.redacted,
            verify_pages,
        });

        if is_done {
            self.finish_active_optimize_job();
        } else {
            self.status_notice = Some(format!(
                "Optimizing image 0 / {} (Esc to cancel)",
                total
            ));
            self.update_title_bar();
            self.request_redraw();
        }
    }

    /// Runs a single `OptimizeJob::step()` per event-loop iteration. Returns `true` if more steps remain.
    pub(super) fn step_optimize_job(&mut self) -> bool {
        let Some(active) = self.optimize_job.as_mut() else {
            return false;
        };
        if !active.job.is_done() {
            active.job.step();
        }
        let processed = active.job.processed();
        let total = active.job.total();
        let done = active.job.is_done();
        if !done {
            self.status_notice = Some(format!(
                "Optimizing image {} / {} (Esc to cancel)",
                processed, total
            ));
            self.update_title_bar();
            self.request_redraw();
            true
        } else {
            self.finish_active_optimize_job();
            false
        }
    }

    /// Cancels an active `OptimizeJob` (`Esc` key), dropping the job and writing nothing.
    pub(super) fn cancel_optimize_job(&mut self) {
        if let Some(active) = self.optimize_job.take() {
            self.status_notice = Some(format!(
                "Optimize cancelled at image {} / {} (nothing written)",
                active.job.processed(),
                active.job.total()
            ));
            self.update_title_bar();
            self.request_redraw();
        }
    }

    pub(super) fn finish_active_optimize_job(&mut self) {
        let Some(active) = self.optimize_job.take() else {
            return;
        };
        let report = match active.job.finish() {
            Ok(r) => r,
            Err(e) => {
                self.status_notice = Some(format!("Optimize error: {e:#}"));
                self.update_title_bar();
                self.request_redraw();
                return;
            }
        };
        let orig_len = active.disk_size.max(report.original_len);
        if let Some(ref reason) = report.skipped_reason {
            self.status_notice = Some(format!("Optimize: {reason}; nothing written"));
            self.update_title_bar();
            self.request_redraw();
            return;
        }
        if report.kept_original {
            self.status_notice = Some(if report.images_seen == 0 && report.deduped_streams == 0 && report.fonts_stripped == 0 {
                "Optimize: PDF is already compact (text/vector only — no images to compress); nothing written".to_string()
            } else {
                format!(
                    "Optimize: already compact ({} image(s) checked, {} stream(s) deduped — no smaller output); nothing written",
                    report.images_seen, report.deduped_streams
                )
            });
            self.update_title_bar();
            self.request_redraw();
            return;
        }

        // Fast 40 DPI visual verification against the open document before writing to disk.
        if active.verify_pages {
            if let Some(doc) = self.doc.as_ref() {
                if matches!(
                    self.engine.verify_optimized_pdf(doc, &report.bytes, &report.mrc_pages),
                    Ok(false)
                ) {
                    self.status_notice = Some(
                        "Optimize reverted: visual verification detected quality drop; nothing written"
                            .to_string(),
                    );
                    self.update_title_bar();
                    self.request_redraw();
                    return;
                }
            }
        }

        let (final_bytes, warning) = match PdfEngine::embed_metadata_in_pdf_bytes_with_skip(
            &report.bytes,
            active.skip_pages,
            active.roman_end,
            active.skip_pages > 0 || active.roman_end > 0,
            &active.bookmarks,
            active.redacted,
        ) {
            Ok(b) => (b, None),
            Err(e) if active.redacted => {
                self.status_notice = Some(format!(
                    "Optimize refused: post-redaction cleanup failed ({e}). Nothing was written."
                ));
                self.update_title_bar();
                self.request_redraw();
                return;
            }
            Err(e) => (
                report.bytes,
                Some(format!(" (WARNING: metadata not sanitized: {e})")),
            ),
        };
        let new_len = final_bytes.len();
        let fmt_size = |bytes: usize| -> String {
            if bytes >= 1024 * 1024 {
                format!("{:.2} MB", (bytes as f64) / (1024.0 * 1024.0))
            } else {
                format!("{:.0} KB", ((bytes as f64) / 1024.0).max(1.0))
            }
        };
        match PdfEngine::write_atomic(&active.out_path, &final_bytes) {
            Ok(()) => {
                let saved_pct = if orig_len > 0 && new_len < orig_len {
                    (((orig_len - new_len) as f64 / (orig_len as f64)) * 100.0).round() as u32
                } else {
                    0
                };
                let mrc_part = if report.mrc_converted > 0 {
                    format!(", {} MRC", report.mrc_converted)
                } else {
                    String::new()
                };
                let font_part = if report.fonts_stripped > 0 {
                    format!(", {} fonts", report.fonts_stripped)
                } else {
                    String::new()
                };
                let dedup_part = if report.deduped_streams > 0 {
                    format!(", {} deduped", report.deduped_streams)
                } else {
                    String::new()
                };
                let skip_part = if report.images_skipped > 0 {
                    format!(", {} kept", report.images_skipped)
                } else {
                    String::new()
                };
                self.status_notice = Some(format!(
                    "Optimized {} -> {} ({}% smaller; {} image(s) recompressed{}{}{}{}) -> '{}'{}",
                    fmt_size(orig_len),
                    fmt_size(new_len),
                    saved_pct,
                    report.images_rewritten,
                    mrc_part,
                    font_part,
                    skip_part,
                    dedup_part,
                    active.out_name,
                    warning.unwrap_or_default()
                ));
            }
            Err(e) => {
                self.status_notice = Some(format!("Failed to write '{}': {e}", active.out_name));
            }
        }
        self.update_title_bar();
        self.request_redraw();
    }

    /// Renders a transient 1-page preview of the current page with the selected `OptimizeOptions`
    /// directly into `self.cached_page` and drops all temporary buffers immediately (zero permanent RAM).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_optimize_preview_current_page(
        &mut self,
        preset: crate::optimize::OptimizePreset,
        mode: crate::optimize::ColorMode,
        clean_scans: bool,
        scan_mode: crate::optimize::ScanOptimizeMode,
        grain_despeckle: u8,
        strip_font_hinting: bool,
    ) {
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let total = doc.pages().len();
        if total == 0 {
            return;
        }
        let page_idx = self.view.current_page_index.min(total - 1);

        let mut opts = crate::optimize::OptimizeOptions::preset(preset);
        opts.mode = mode;
        opts.clean_scans = clean_scans;
        opts.scan_mode = scan_mode;
        opts.grain_despeckle = grain_despeckle;
        opts.strip_font_hinting = strip_font_hinting;
        opts.verify_pages = false;

        let preview_bytes_res: anyhow::Result<Vec<u8>> = (|| {
            let mut temp_doc = self.engine.pdfium()?.create_new_pdf()?;
            temp_doc
                .pages_mut()
                .copy_page_from_document(doc, page_idx, 0)?;
            let raw_bytes = temp_doc.save_to_bytes()?;
            drop(temp_doc);

            let mut job = crate::optimize::OptimizeJob::new(raw_bytes.clone(), opts)?;
            while !job.is_done() {
                job.step();
            }
            let report = job.finish()?;
            if report.kept_original || report.bytes.is_empty() {
                Ok(raw_bytes)
            } else {
                Ok(report.bytes)
            }
        })();

        let preview_bytes = match preview_bytes_res {
            Ok(b) => b,
            Err(e) => {
                self.status_notice = Some(format!("Preview error: {e}"));
                return;
            }
        };

        let Ok(opt_doc) = self.engine.load_pdf_from_bytes_safe(preview_bytes) else {
            return;
        };

        let (win_w, win_h, sidebar_w, top_bars_h, status_bar_h) =
            if let Some(w) = self.window.as_ref() {
                let sz = w.inner_size();
                let sf = self.effective_scale_factor(w.scale_factor());
                (
                    self.canvas_right_px(sz.width.max(1), sf),
                    sz.height.max(1),
                    self.sidebar_width_px(sf).min(sz.width.saturating_sub(64)),
                    self.top_bars_height_px(sf).min(sz.height.saturating_sub(32)),
                    self.status_bar_height_px(sf),
                )
            } else {
                (
                    1024,
                    1080,
                    0,
                    MENU_BAR_HEIGHT_LOGICAL + TAB_BAR_HEIGHT_LOGICAL,
                    STATUS_BAR_HEIGHT_LOGICAL,
                )
            };

        if !matches!(
            self.view.view_mode,
            ViewMode::FitPage | ViewMode::FitWidth | ViewMode::FitTextWidth
        ) {
            self.view.view_mode = ViewMode::FitPage;
        }
        let orig_doc = self.doc.replace(opt_doc);
        let orig_page = self.view.current_page_index;
        self.view.current_page_index = 0;
        self.invalidate_page_caches();
        let _ = self.ensure_current_page_rendered(
            win_w,
            win_h,
            sidebar_w,
            top_bars_h,
            status_bar_h,
        );
        if let Some(c) = self.cached_page.as_mut() {
            c.page_index = orig_page;
        }
        self.view.current_page_index = orig_page;
        self.doc = orig_doc;
    }

    /// Triggers Print Preview (`Ctrl/Cmd+P` or `File -> Print...`) of the current in-memory document.
    pub(super) fn trigger_print(&mut self) {
        if self.active_doc_kind() == super::theme::DocKind::Epub {
            self.open_markdown_export_modal();
            return;
        }
        self.open_print_preview();
    }

    fn print_progress_notice(job: &crate::print::PagedPrintJob) -> String {
        let (sent, total) = job.progress();
        format!("Printing page {} / {total} (Esc to cancel)", (sent + 1).min(total))
    }

    /// Starts sending `job` to the printer, one page per event-loop iteration.
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    pub(super) fn start_print_job(&mut self, job: crate::print::PagedPrintJob<'a>, title: String) {
        self.status_notice = Some(Self::print_progress_notice(&job));
        self.print_job = Some(ActivePrintJob { job, title });
        self.update_title_bar();
        self.request_redraw();
    }

    /// Renders and sends one page of the active print job. Returns `true` while pages remain.
    pub(super) fn step_print_job(&mut self) -> bool {
        let Some(active) = self.print_job.as_mut() else {
            return false;
        };
        let result = active.job.step(self.engine);
        let running = matches!(result, Ok(true));
        self.status_notice = Some(match result {
            Ok(true) => Self::print_progress_notice(&active.job),
            Ok(false) => format!(
                "Printed {} page(s) x {} copy/copies of '{}'",
                active.job.pages_per_copy(),
                active.job.copies(),
                active.title
            ),
            Err(e) => format!("Print error: {e:#} (printing aborted)"),
        });
        if !running {
            self.print_job = None;
            self.maybe_release_print_temp_doc();
        }
        self.update_title_bar();
        self.request_redraw();
        running
    }

    /// Cancels the active print job (`Esc`): the printer document is aborted (`AbortDoc`).
    pub(super) fn cancel_print_job(&mut self) {
        if let Some(mut active) = self.print_job.take() {
            let (sent, total) = active.job.progress();
            active.job.cancel();
            self.maybe_release_print_temp_doc();
            self.status_notice = Some(format!(
                "Printing cancelled after {sent} of {total} page(s)"
            ));
            self.update_title_bar();
            self.request_redraw();
        }
    }

    /// Checks the background `lp` submission without waiting. Returns `true` while it runs.
    pub(super) fn poll_lp_job(&mut self) -> bool {
        let Some(active) = self.lp_job.as_mut() else {
            return false;
        };
        let Some(result) = active.job.poll() else {
            return true;
        };
        let printer = active.printer.clone();
        self.lp_job = None;
        self.maybe_release_print_temp_doc();
        self.status_notice = Some(match result {
            Ok(out) => {
                let suffix = if out.job_info.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", out.job_info)
                };
                format!(
                    "Sent {} page(s) x {} copy/copies to printer '{printer}'{suffix}",
                    out.pages, out.copies
                )
            }
            Err(e) => format!("Print error: {e:#}"),
        });
        self.update_title_bar();
        self.request_redraw();
        false
    }

    pub(super) fn parse_page_range_input(&self, input: &str) -> Option<(u16, u16)> {
        let total = self.total_pages();
        if total == 0 {
            return None;
        }
        let s = input.trim();
        if s.is_empty() || s.eq_ignore_ascii_case("all") {
            return Some((1, total));
        }
        if let Some((a, b)) = s.split_once('-') {
            let start = a.trim().parse::<u16>().ok()?;
            let end = b.trim().parse::<u16>().ok()?;
            if start >= 1 && start <= end && end <= total {
                return Some((start, end));
            }
            return None;
        }
        let single = s.parse::<u16>().ok()?;
        if single >= 1 && single <= total {
            Some((single, single))
        } else {
            None
        }
    }

    pub(super) fn handle_prompt_submission(&mut self) {
        let mode = std::mem::replace(&mut self.input_mode, InputMode::Normal);
        match mode {
            InputMode::Normal => {}
            InputMode::SearchText { query_input } => {
                self.input_mode = InputMode::SearchText {
                    query_input: query_input.clone(),
                };
                self.search.bar_focused = true;
                self.execute_text_search(&query_input);
                return;
            }
            InputMode::JumpToPage { input } => {
                let total = self.total_pages() as usize;
                if let Some(target_idx) = PdfEngine::resolve_logical_page_str_with_skip(
                    &input,
                    self.outline.skip_pages,
                    self.outline.roman_end,
                    total,
                ) {
                    self.push_nav_history();
                    self.view.current_page_index = target_idx as u16;
                    self.view.pan_x = 0.0;
                    if self.is_comic_tab() && self.comic.prefs.layout_mode == ComicLayoutMode::VerticalStrip {
                        if let Some(w) = self.window.as_ref() {
                            let sz = w.inner_size();
                            let sf = self.effective_scale_factor(w.scale_factor());
                            let cw = sz.width.saturating_sub(self.sidebar_width_px(sf)).max(1);
                            let ch = sz.height.saturating_sub(self.top_bars_height_px(sf) + self.status_bar_height_px(sf)).max(1);
                            let max_s = self.comic_max_scroll_y(cw, ch, sf);
                            let norm = if total <= 1 { 0.0 } else { target_idx as f32 / (total - 1) as f32 };
                            self.view.scroll_y = max_s * norm;
                        } else {
                            self.view.scroll_y = 0.0;
                        }
                    } else {
                        self.view.scroll_y = 0.0;
                    }
                    self.invalidate_page_caches();
                    let lbl = PdfEngine::format_logical_page_label_with_skip(
                        target_idx,
                        self.outline.skip_pages,
                        self.outline.roman_end,
                    );
                    self.status_notice = Some(format!(
                        "Jumped to Page {} (Physical {} of {})",
                        lbl,
                        target_idx + 1,
                        total
                    ));
                    self.request_redraw();
                } else {
                    self.status_notice = Some(format!(
                        "Invalid page '{}' (use logical#, Roman 'i..v', or '#physical')",
                        input.trim()
                    ));
                }
            }
            InputMode::PageTurnSpeed { input } => {
                let trimmed = input.trim();
                match trimmed.parse::<u64>() {
                    Ok(ms) => {
                        self.set_page_turn_anim_ms(ms);
                        return;
                    }
                    Err(_) => {
                        self.status_notice = Some(format!(
                            "Invalid animation time '{}' — enter milliseconds (0 to 3000)",
                            trimmed
                        ));
                    }
                }
            }
            InputMode::PageNumbers { input } => {
                let trimmed = input.trim();
                let roman_end = if trimmed.is_empty() {
                    0
                } else {
                    match trimmed.parse::<u16>() {
                        Ok(n) => n,
                        Err(_) => {
                            self.status_notice =
                                Some("Invalid number for Roman page end".to_string());
                            self.update_title_bar();
                            self.request_redraw();
                            return;
                        }
                    }
                };
                self.push_undo_snapshot();
                let total = self.total_pages() as usize;
                if let Some(doc) = self.doc.as_mut() {
                    match PdfEngine::apply_page_numbers_to_doc(doc, roman_end) {
                        Ok(()) => {
                            self.outline.roman_end = roman_end as usize;
                            PdfEngine::resync_bookmarks_logical_pages_with_skip(
                                &mut self.outline.bookmarks,
                                self.outline.skip_pages,
                                self.outline.roman_end,
                                total,
                            );
                            self.persist_bookmarks();
                            self.invalidate_page_caches();
                            self.grid.thumbnail_cache.clear();
                            self.status_notice = Some(format!(
                                "Stamped page numbers (Roman 1..={roman_end}) & synced bookmarks"
                            ));
                            self.request_redraw();
                        }
                        Err(e) => {
                            self.status_notice = Some(format!("Page numbering failed: {e}"));
                        }
                    }
                }
            }
            InputMode::HeaderFooterRange { range_input } => {
                if let Some((start_page, end_page)) = self.parse_page_range_input(&range_input) {
                    self.input_mode = InputMode::HeaderFooterPosition {
                        start_page,
                        end_page,
                        pos_input: String::new(),
                    };
                } else {
                    self.status_notice = Some(format!(
                        "Invalid page range '{}' (use e.g. '1-5' or 'all')",
                        range_input.trim()
                    ));
                }
            }
            InputMode::HeaderFooterPosition {
                start_page,
                end_page,
                pos_input,
            } => {
                if let Some(position) = MarginPosition::parse(&pos_input) {
                    self.input_mode = InputMode::HeaderFooterText {
                        start_page,
                        end_page,
                        position,
                        text_input: String::new(),
                    };
                } else {
                    self.status_notice = Some(format!(
                        "Invalid position '{}' (use HL, HC, HR, FL, FC, or FR)",
                        pos_input.trim()
                    ));
                }
            }
            InputMode::HeaderFooterText {
                start_page,
                end_page,
                position,
                text_input,
            } => {
                let raw = text_input.trim();
                self.push_undo_snapshot();
                if let Some(doc) = self.doc.as_mut() {
                    match PdfEngine::apply_aligned_header_footer_to_doc(
                        doc, position, raw, start_page, end_page,
                    ) {
                        Ok(()) => {
                            self.invalidate_page_caches();
                            self.grid.thumbnail_cache.clear();
                            if raw.is_empty() {
                                self.status_notice = Some(format!(
                                    "Cleared margin zone on pages {start_page}..={end_page}"
                                ));
                            } else {
                                self.status_notice = Some(format!(
                                    "Stamped {:?} on pages {start_page}..={end_page}",
                                    position
                                ));
                            }
                            self.request_redraw();
                        }
                        Err(e) => {
                            self.status_notice = Some(format!("Header/Footer failed: {e}"));
                        }
                    }
                }
            }
            InputMode::ClearMargins { input } => {
                let mut parts = input.split_whitespace();
                let choice = parts.next().unwrap_or("");
                let range_str = parts.next().unwrap_or("all");
                if let Some((start_p, end_p)) = self.parse_page_range_input(range_str) {
                    self.push_undo_snapshot();
                    if let Some(doc) = self.doc.as_mut() {
                        let res = match choice {
                            "1" => PdfEngine::clear_margin_zone_in_doc(
                                doc,
                                MarginZone::Footer,
                                start_p,
                                end_p,
                            ),
                            "2" => PdfEngine::clear_margin_zone_in_doc(
                                doc,
                                MarginZone::Header,
                                start_p,
                                end_p,
                            ),
                            "3" => PdfEngine::clear_margin_zone_in_doc(
                                doc,
                                MarginZone::Header,
                                start_p,
                                end_p,
                            )
                            .and_then(|()| {
                                PdfEngine::clear_margin_zone_in_doc(
                                    doc,
                                    MarginZone::Footer,
                                    start_p,
                                    end_p,
                                )
                            }),
                            _ => Err(anyhow::anyhow!(
                                "Enter '1' (Footers/Page#), '2' (Headers), or '3' (Both)"
                            )),
                        };
                        match res {
                            Ok(()) => {
                                self.invalidate_page_caches();
                                self.grid.thumbnail_cache.clear();
                                self.status_notice = Some(format!(
                                    "Cleared margins (option {choice}) on pages {start_p}..={end_p}"
                                ));
                                self.request_redraw();
                            }
                            Err(e) => {
                                self.status_notice = Some(format!("{e}"));
                            }
                        }
                    }
                } else {
                    self.status_notice = Some("Invalid page range for Clear Margins".to_string());
                }
            }
            InputMode::Watermark { input } => {
                let text = input.trim();
                if !text.is_empty() {
                    self.push_undo_snapshot();
                    if let Some(doc) = self.doc.as_mut() {
                        match PdfEngine::apply_watermark_to_doc(doc, text, true) {
                            Ok(()) => {
                                self.invalidate_page_caches();
                                self.grid.thumbnail_cache.clear();
                                self.status_notice = Some(format!("Stamped watermark '{text}'"));
                                self.request_redraw();
                            }
                            Err(e) => {
                                self.status_notice = Some(format!("Watermark failed: {e}"));
                            }
                        }
                    }
                }
            }
            InputMode::SplitRange { input } => {
                self.pending_dialog = Some(PendingDialog::Split(input));
            }
            InputMode::AddBookmark { title_input } => {
                if self.outline.bookmarks_truncated {
                    self.status_notice = Some(
                        "Bookmark changes cannot be saved in this file (outline exceeds 4,000 entries)."
                            .to_string(),
                    );
                    self.request_redraw();
                } else {
                    let trimmed = title_input.trim();
                    let title = if trimmed.is_empty() {
                        format!("Page {}", self.view.current_page_index + 1)
                    } else {
                        trimmed.to_string()
                    };
                    let page_idx = self.view.current_page_index as usize;
                    let logical_page = PdfEngine::format_logical_page_label_with_skip(
                        page_idx,
                        self.outline.skip_pages,
                        self.outline.roman_end,
                    );
                    let next_serial = (self
                        .outline
                        .bookmarks
                        .iter()
                        .filter(|b| b.level == 0)
                        .count()
                        + 1)
                    .to_string();
                    self.push_metadata_undo_snapshot();
                    self.outline.bookmarks.push(Bookmark {
                        serial: next_serial,
                        title: title.clone(),
                        logical_page,
                        page_index: page_idx,
                        level: 0,
                        uri: None,
                    });
                    self.outline.selected_bookmark = Some(self.outline.bookmarks.len() - 1);
                    self.show_bookmarks = true;
                    self.persist_bookmarks();
                    self.invalidate_page_caches();
                    self.status_notice =
                        Some(format!("Added bookmark '{title}' (press S to save into PDF)"));
                    self.request_redraw();
                }
            }
            InputMode::EditBookmark {
                bookmark_idx,
                title_input,
            } => {
                if self.outline.bookmarks_truncated {
                    self.status_notice = Some(
                        "Bookmark changes cannot be saved in this file (outline exceeds 4,000 entries)."
                            .to_string(),
                    );
                    self.request_redraw();
                } else {
                    let trimmed = title_input.trim();
                    if !trimmed.is_empty() && bookmark_idx < self.outline.bookmarks.len() {
                        self.push_metadata_undo_snapshot();
                        if let Some(bm) = self.outline.bookmarks.get_mut(bookmark_idx) {
                            bm.title = trimmed.to_string();
                            self.persist_bookmarks();
                            self.status_notice =
                                Some("Updated bookmark title (press S to save)".to_string());
                            self.request_redraw();
                        }
                    }
                }
            }
            InputMode::ConfirmExternalUrl { url } => {
                match Self::open_external_url_in_browser(&url) {
                    Ok(()) => {
                        self.status_notice =
                            Some(format!("Opened external URL in browser: {url}"));
                    }
                    Err(e) => {
                        self.status_notice = Some(format!("Failed to open URL: {e}"));
                    }
                }
            }
            InputMode::PasswordPrompt {
                path,
                mut password_input,
                attempts_left,
                open_in_new_tab,
            } => {
                let matching_recovery = self
                    .pending_encrypted_recovery
                    .as_ref()
                    .filter(|r| r.payload_path == path)
                    .cloned();
                let fname = matching_recovery
                    .as_ref()
                    .map(|r| r.tab_title.clone())
                    .unwrap_or_else(|| {
                        path.file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("document.pdf")
                            .to_string()
                    });
                let res: anyhow::Result<()> = if let Some(ref rec) = matching_recovery {
                    let target_path = if rec.orig_path.as_os_str().is_empty() {
                        std::path::PathBuf::from("recovered.pdf")
                    } else {
                        rec.orig_path.clone()
                    };
                    std::fs::read(&rec.payload_path)
                        .map_err(anyhow::Error::from)
                        .and_then(|payload| {
                            self.open_bytes_in_new_tab_with_password(
                                payload,
                                target_path,
                                Some(&password_input),
                            )
                        })
                        .map(|()| {
                            self.history.redacted = rec.redacted;
                            self.history.metadata_scrubbed = rec.metadata_scrubbed;
                            crate::recovery::clear_recovery_entry(&self.recovery_dir, rec);
                            self.pending_encrypted_recovery = None;
                        })
                } else if open_in_new_tab && !self.tabs.is_empty() {
                    self.open_document_in_new_tab_with_password(path.clone(), Some(&password_input))
                        .map(|_| ())
                } else {
                    self.load_document_with_password(path.clone(), Some(&password_input))
                        .map(|_| ())
                };
                // Zeroize and clear the password input buffer after attempting to open the PDF
                for b in unsafe { password_input.as_bytes_mut() } {
                    unsafe { std::ptr::write_volatile(b, 0) };
                }
                password_input.clear();
                password_input.shrink_to_fit();

                match res {
                    Ok(()) => {
                        if matching_recovery.is_some() {
                            self.status_notice = Some(format!(
                                "Restored encrypted recovery backup '{fname}' — review and press Ctrl+S to save"
                            ));
                        } else {
                            self.status_notice = Some(format!("Unlocked and opened '{fname}'"));
                        }
                    }
                    Err(e) if PdfEngine::is_password_error(&e) => {
                        let rem = attempts_left.saturating_sub(1);
                        if rem > 0 {
                            self.input_mode = InputMode::PasswordPrompt {
                                path,
                                password_input: String::new(),
                                attempts_left: rem,
                                open_in_new_tab,
                            };
                            self.status_notice = Some(format!(
                                "Incorrect password for '{fname}' ({rem} attempt(s) left)"
                            ));
                        } else {
                            if matching_recovery.is_some() {
                                self.pending_encrypted_recovery = None;
                            }
                            self.status_notice = Some(format!(
                                "Failed to open '{fname}': maximum 3 password attempts exceeded"
                            ));
                        }
                    }
                    Err(e) => {
                        if matching_recovery.is_some() {
                            self.pending_encrypted_recovery = None;
                        }
                        self.status_notice = Some(format!("ERROR opening '{fname}': {e}"));
                    }
                }
            }
            InputMode::RestoreSessionPrompt { .. } => {
                self.restore_pending_session();
                return;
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
                if previewing {
                    self.invalidate_page_caches();
                }
                let mut opts = crate::optimize::OptimizeOptions::preset(preset);
                opts.mode = mode;
                opts.clean_scans = clean_scans;
                opts.scan_mode = scan_mode;
                opts.grain_despeckle = grain_despeckle;
                opts.strip_font_hinting = strip_font_hinting;
                self.start_optimize_job(opts);
                return;
            }
            InputMode::PrintPrompt {
                printers,
                selected_printer,
                copies,
                range_input,
                fit_to_page,
            } => {
                let Some(printer) = printers.get(selected_printer).cloned() else {
                    self.status_notice = Some(
                        "Print failed: no CUPS printers found via 'lpstat -p -d'".to_string(),
                    );
                    self.update_title_bar();
                    self.request_redraw();
                    return;
                };
                let title = self.filename_display();
                let Some(doc) = self.doc.as_ref() else {
                    return;
                };
                let req = crate::print::CupsPrintRequest {
                    printer: &printer,
                    copies,
                    range_input: &range_input,
                    fit_to_page,
                    title: &title,
                };
                match crate::print::start_cups_print_with(
                    self.engine,
                    doc,
                    &req,
                    self.history.redacted,
                    &self.lp_program,
                    &std::env::temp_dir(),
                ) {
                    Ok(job) => {
                        self.status_notice =
                            Some(format!("Sending to printer '{printer}'..."));
                        self.lp_job = Some(ActiveLpJob { job, printer });
                    }
                    Err(e) => {
                        self.status_notice = Some(format!("Print error: {e:#}"));
                    }
                }
            }
            InputMode::StickyNotePrompt {
                page_idx,
                pdf_x,
                pdf_y,
                text_input,
            } => {
                let note = text_input.trim().to_string();
                if !note.is_empty() {
                    let color = self.annotation_color;
                    self.push_page_undo_snapshot(page_idx);
                    if let Some(doc) = self.doc.as_mut() {
                        match PdfEngine::add_sticky_note(doc, page_idx, pdf_x, pdf_y, &note, color)
                        {
                            Ok(()) => {
                                self.history.has_unsaved_edits = true;
                                self.invalidate_page_caches();
                                self.grid.thumbnail_cache.remove(&page_idx);
                                self.status_notice = Some(format!(
                                    "Added sticky note on Page {} — click note in Select mode to read",
                                    page_idx + 1
                                ));
                            }
                            Err(e) => {
                                let _ = self.history.undo_stack.pop_back();
                                self.status_notice = Some(format!("Sticky note error: {e}"));
                            }
                        }
                    }
                }
            }
            InputMode::EpubNotePrompt {
                block_idx,
                start_word,
                end_word,
                quote,
                color_idx,
                text_input,
            } => {
                let note = text_input.trim().to_string();
                let id = self.epub_book_data.next_id.max(1);
                self.epub_book_data.next_id = id + 1;
                self.epub_book_data.highlights.push(super::book_ui::EpubHighlight {
                    id,
                    block_idx,
                    start_word,
                    end_word,
                    quote,
                    color_idx,
                    note: if note.is_empty() { None } else { Some(note) },
                });
                self.save_epub_book_data();
                self.epub_selection_drag = None;
                self.epub_selection_pill_rect = None;
                self.status_notice = Some("Saved EPUB highlight & note".to_string());
                self.request_redraw();
            }
            InputMode::FreeTextPrompt {
                page_idx,
                pdf_x,
                pdf_y,
                text_input,
            } => {
                let text = text_input.trim().to_string();
                if !text.is_empty() {
                    let color = self.annotation_color;
                    self.push_page_undo_snapshot(page_idx);
                    if let Some(doc) = self.doc.as_mut() {
                        match PdfEngine::add_freetext_box(
                            doc, page_idx, pdf_x, pdf_y, &text, 12.0, color,
                        ) {
                            Ok(()) => {
                                self.history.has_unsaved_edits = true;
                                self.invalidate_page_caches();
                                self.grid.thumbnail_cache.remove(&page_idx);
                                self.status_notice = Some(format!(
                                    "Added text annotation on Page {} (Ctrl/Cmd+Z to undo)",
                                    page_idx + 1
                                ));
                            }
                            Err(e) => {
                                let _ = self.history.undo_stack.pop_back();
                                self.status_notice = Some(format!("Text box error: {e}"));
                            }
                        }
                    }
                }
            }
            InputMode::EditAnnotationText {
                page_idx,
                annot_idx,
                label,
                text_input,
            } => {
                let text = text_input.trim().to_string();
                if !text.is_empty() {
                    let fallback = self.annotation_color;
                    self.push_page_undo_snapshot(page_idx);
                    if let Some(doc) = self.doc.as_mut() {
                        match PdfEngine::update_annotation_contents(
                            doc, page_idx, annot_idx, &text, fallback,
                        ) {
                            Ok(()) => {
                                self.invalidate_page_caches();
                                self.grid.thumbnail_cache.remove(&page_idx);
                                self.status_notice = Some(format!(
                                    "Updated {label} text on Page {} (Ctrl+Z to undo)",
                                    page_idx + 1
                                ));
                            }
                            Err(e) => {
                                let _ = self.history.undo_stack.pop_back();
                                self.status_notice = Some(format!("Edit annotation error: {e}"));
                            }
                        }
                    }
                }
            }
            InputMode::EditPageObjectText {
                page_idx,
                obj_idx,
                text_input,
                font_idx,
                font_size_pt,
                color_idx,
            } => {
                let text = text_input.trim().to_string();
                if !text.is_empty() {
                    let font_name = super::object_editor::object_text_font_pdf_name(font_idx);
                    let color_rgb = super::object_editor::object_text_color_rgb(color_idx);
                    self.push_page_undo_snapshot(page_idx);
                    let res = self.doc.as_mut().map(|doc| {
                        crate::page_edit::replace_text_object_styled(
                            doc,
                            page_idx,
                            obj_idx,
                            &text,
                            font_name,
                            Some(font_size_pt),
                            Some(color_rgb),
                        )
                    });
                    match res {
                        Some(Ok(new_idx)) => {
                            self.invalidate_page_caches();
                            self.grid.thumbnail_cache.remove(&page_idx);
                            self.refresh_object_editor_index();
                            if let Some(ed) = self.object_editor.as_mut() {
                                ed.selected = ed.entries.iter().position(|e| e.index == new_idx);
                                ed.selected_extra.clear();
                            }
                            self.status_notice = Some(format!(
                                "Updated text object on Page {} ({} {:.0}pt; Cmd/Ctrl+Z to undo)",
                                page_idx + 1,
                                super::object_editor::object_text_font_label(font_idx),
                                font_size_pt
                            ));
                        }
                        Some(Err(e)) => {
                            let _ = self.history.undo_stack.pop_back();
                            self.status_notice = Some(format!("Edit text object error: {e}"));
                        }
                        None => {
                            let _ = self.history.undo_stack.pop_back();
                        }
                    }
                }
            }
            InputMode::AddLinkPrompt {
                page_idx,
                pdf_rect,
                target_input,
            } => {
                let raw = target_input.trim().to_string();
                if !raw.is_empty() {
                    let stripped_num = raw.strip_prefix('#').unwrap_or(&raw);
                    let link_target = if let Ok(pnum) = stripped_num.parse::<u16>() {
                        if pnum >= 1 {
                            Some(crate::page_edit::LinkTarget::Page(pnum - 1))
                        } else {
                            None
                        }
                    } else {
                        let url = if raw.contains("://") || raw.starts_with("mailto:") {
                            raw.clone()
                        } else {
                            format!("https://{raw}")
                        };
                        Some(crate::page_edit::LinkTarget::Uri(url))
                    };
                    if let Some(target) = link_target {
                        self.push_undo_snapshot();
                        let res = self
                            .doc
                            .as_ref()
                            .ok_or_else(|| anyhow::anyhow!("No open PDF"))
                            .and_then(|d| Ok(d.save_to_bytes()?))
                            .and_then(|bytes| {
                                crate::page_edit::add_link_annotation_bytes(
                                    &bytes, page_idx, pdf_rect, &target,
                                )
                            })
                            .and_then(|updated| self.engine.load_pdf_from_bytes_safe(updated));
                        match res {
                            Ok(new_doc) => {
                                self.doc = Some(new_doc);
                                self.history.has_unsaved_edits = true;
                                self.invalidate_page_caches();
                                self.grid.thumbnail_cache.remove(&page_idx);
                                let desc = match target {
                                    crate::page_edit::LinkTarget::Page(p) => format!("Page {}", p + 1),
                                    crate::page_edit::LinkTarget::Uri(u) => u,
                                };
                                self.status_notice = Some(format!(
                                    "Added clickable link -> {desc} on Page {} (Ctrl/Cmd+Z to undo)",
                                    page_idx + 1
                                ));
                            }
                            Err(e) => {
                                let _ = self.history.undo_stack.pop_back();
                                self.status_notice = Some(format!("Add link error: {e}"));
                            }
                        }
                    }
                }
            }
            InputMode::WhiteoutTypeOver {
                page_idx,
                pdf_rect,
                bg_rgb,
                text_input,
            } => {
                let text = text_input.trim().to_string();
                self.push_page_undo_snapshot(page_idx);
                if let Some(doc) = self.doc.as_mut() {
                    match PdfEngine::apply_whiteout_and_type_over(
                        doc, page_idx, pdf_rect, bg_rgb, &text, 12.0,
                    ) {
                        Ok(()) => {
                            self.history.has_unsaved_edits = true;
                            self.invalidate_page_caches();
                            self.grid.thumbnail_cache.remove(&page_idx);
                            let action = if text.is_empty() {
                                "Applied visual whiteout"
                            } else {
                                "Applied Whiteout & Type Over"
                            };
                            self.status_notice = Some(format!(
                                "{action} on Page {} (Visual cover-up — not Redaction; Ctrl/Cmd+Z to undo)",
                                page_idx + 1
                            ));
                        }
                        Err(e) => {
                            let _ = self.history.undo_stack.pop_back();
                            self.status_notice = Some(format!("Whiteout error: {e}"));
                        }
                    }
                }
            }
            InputMode::EditFormField {
                page_idx,
                annot_idx,
                field_name,
                value_input,
            } => {
                self.push_page_undo_snapshot(page_idx);
                if let Some(doc) = self.doc.as_mut() {
                    match PdfEngine::set_form_text_value_at(doc, page_idx, annot_idx, &value_input) {
                        Ok(()) => {
                            self.invalidate_page_caches();
                            self.grid.thumbnail_cache.remove(&page_idx);
                            self.status_notice = Some(format!(
                                "Updated form field '{field_name}' on Page {} (Ctrl+Z to undo, S to save)",
                                page_idx + 1
                            ));
                        }
                        Err(e) => {
                            let _ = self.history.undo_stack.pop_back();
                            self.status_notice = Some(format!("Form field update failed: {e}"));
                        }
                    }
                }
            }
            InputMode::SelectFormChoice {
                page_idx,
                annot_idx,
                field_name,
                options,
                selected_idx,
            } => {
                if let Some(label) = options.get(selected_idx).cloned() {
                    self.push_undo_snapshot();
                    let res = self
                        .doc
                        .as_ref()
                        .ok_or_else(|| anyhow::anyhow!("No open PDF"))
                        .and_then(|d| Ok(d.save_to_bytes()?))
                        .and_then(|bytes| {
                            PdfEngine::set_form_choice_option_bytes(
                                &bytes,
                                page_idx,
                                annot_idx,
                                &label,
                                selected_idx,
                            )
                        })
                        .and_then(|updated| self.engine.load_pdf_from_bytes_safe(updated));
                    match res {
                        Ok(new_doc) => {
                            self.doc = Some(new_doc);
                            self.history.has_unsaved_edits = true;
                            self.invalidate_page_caches();
                            self.grid.thumbnail_cache.remove(&page_idx);
                            self.status_notice = Some(format!(
                                "Selected '{}' for '{}' on Page {} (Ctrl+Z to undo, S to save)",
                                label,
                                field_name,
                                page_idx + 1
                            ));
                        }
                        Err(e) => {
                            let _ = self.history.undo_stack.pop_back();
                            self.status_notice = Some(format!("Dropdown update failed: {e}"));
                        }
                    }
                }
            }
            InputMode::AddFormFieldPrompt {
                page_idx,
                pdf_rect,
                kind,
                name_input,
            } => {
                self.push_undo_snapshot();
                let res = self
                    .doc
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("No open PDF"))
                    .and_then(|d| Ok(d.save_to_bytes()?))
                    .and_then(|bytes| {
                        PdfEngine::add_form_field_bytes(&bytes, page_idx, pdf_rect, kind, &name_input)
                    })
                    .and_then(|updated| self.engine.load_pdf_from_bytes_safe(updated));
                match res {
                    Ok(new_doc) => {
                        self.doc = Some(new_doc);
                        self.history.has_unsaved_edits = true;
                        self.invalidate_page_caches();
                        self.grid.thumbnail_cache.remove(&page_idx);
                        let lbl = match kind {
                            crate::engine::NewFormFieldKind::Text => "Text Field",
                            crate::engine::NewFormFieldKind::Checkbox => "Checkbox",
                        };
                        self.status_notice = Some(format!(
                            "Created fillable {lbl} on Page {} — press Esc to fill it (Ctrl+Z to undo)",
                            page_idx + 1
                        ));
                    }
                    Err(e) => {
                        let _ = self.history.undo_stack.pop_back();
                        self.status_notice = Some(format!("Form Builder error: {e}"));
                    }
                }
            }
            InputMode::EditMetadataPrompt { input } => {
                let parts: Vec<&str> = input.split('|').collect();
                let title = parts.first().copied().unwrap_or("").trim();
                let author = parts.get(1).copied().unwrap_or("").trim();
                let subject = parts.get(2).copied().unwrap_or("").trim();
                let keywords = parts.get(3).copied().unwrap_or("").trim();
                self.push_undo_snapshot();
                let res = self
                    .doc
                    .as_ref()
                    .ok_or_else(|| anyhow::anyhow!("No open PDF"))
                    .and_then(|d| Ok(d.save_to_bytes()?))
                    .and_then(|bytes| {
                        crate::pdf_security::update_document_metadata_bytes(
                            &bytes, title, author, subject, keywords,
                        )
                    })
                    .and_then(|updated| self.engine.load_pdf_from_bytes_safe(updated));
                match res {
                    Ok(new_doc) => {
                        self.doc = Some(new_doc);
                        self.history.has_unsaved_edits = true;
                        self.status_notice = Some(
                            "Updated PDF metadata (/Title, /Author, /Subject, /Keywords) — Ctrl+Z to undo, S to save"
                                .to_string(),
                        );
                    }
                    Err(e) => {
                        let _ = self.history.undo_stack.pop_back();
                        self.status_notice = Some(format!("Metadata update failed: {e}"));
                    }
                }
            }
            InputMode::EncryptPdfPrompt {
                password_input,
                allow_print,
                allow_copy,
                allow_modify,
            } => {
                if password_input.is_empty() {
                    self.status_notice = Some("Encryption cancelled: password cannot be empty".to_string());
                } else if self.doc.is_some() {
                    let default_name = format!(
                        "{}_protected.pdf",
                        self.file_path
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("document")
                    );
                    if let Some(out_path) = rfd::FileDialog::new()
                        .set_file_name(&default_name)
                        .add_filter("PDF Document", &["pdf"])
                        .save_file()
                    {
                        let opts = crate::pdf_security::PdfEncryptionOptions {
                            user_password: password_input,
                            owner_password: String::new(),
                            allow_print,
                            allow_copy,
                            allow_modify,
                        };
                        let res = self
                            .prepare_pdf_bytes_for_encrypt()
                            .and_then(|bytes| crate::pdf_security::encrypt_pdf_bytes_aes256(&bytes, &opts))
                            .and_then(|enc| PdfEngine::write_atomic(&out_path, &enc));
                        match res {
                            Ok(()) => {
                                self.status_notice = Some(format!(
                                    "Saved AES-256 password-protected PDF to '{}'",
                                    out_path.display()
                                ));
                            }
                            Err(e) => {
                                self.status_notice = Some(format!("PDF encryption failed: {e}"));
                            }
                        }
                    }
                }
            }
            InputMode::SignPdfPassphrasePrompt {
                p12_path,
                passphrase_input,
            } => {
                if self.doc.is_some() {
                    if self.history.has_unsaved_edits && !self.history.redacted {
                        self.status_notice = Some(
                            "Please save your changes first (Ctrl+S) before digitally signing so edits and prior signatures stay intact."
                                .to_string(),
                        );
                    } else {
                        let default_name = format!(
                            "{}_signed.pdf",
                            self.file_path
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or("document")
                        );
                        if let Some(out_path) = rfd::FileDialog::new()
                            .set_file_name(&default_name)
                            .add_filter("PDF Document", &["pdf"])
                            .save_file()
                        {
                            let res = self
                                .prepare_pdf_bytes_for_signing()
                                .and_then(|bytes| {
                                    crate::pdf_security::sign_pdf_with_pkcs12(
                                        &bytes,
                                        &p12_path,
                                        &passphrase_input,
                                        "MicroPDF Signer",
                                        "Digitally signed with MicroPDF",
                                    )
                                })
                                .and_then(|signed| PdfEngine::write_atomic(&out_path, &signed));
                            match res {
                                Ok(()) => {
                                    self.status_notice = Some(format!(
                                        "Digitally signed PDF saved to '{}'",
                                        out_path.display()
                                    ));
                                }
                                Err(e) => {
                                    self.status_notice = Some(format!("Digital signing failed: {e}"));
                                }
                            }
                        }
                    }
                }
            }
            InputMode::PdfLayersModal { .. } => {}
        }
        self.update_title_bar();
        self.request_redraw();
    }

    pub(super) fn pick_compare_pdf_dialog(&mut self) {
        let mut dialog = rfd::FileDialog::new()
            .set_title("Choose Second PDF to Compare Side-by-Side")
            .add_filter("PDF Document", &["pdf"]);
        if let Some(parent) = self.file_path.parent() {
            if !parent.as_os_str().is_empty() && parent.exists() {
                dialog = dialog.set_directory(parent);
            }
        }
        if let Some(path) = dialog.pick_file() {
            self.open_compare_with_path(path);
        }
    }

    pub(super) fn handle_key_input(&mut self, logical_key: Key, text: Option<&str>) {
        // 0. Unsaved Changes confirmation dialog takes absolute highest keyboard priority
        if self.unsaved_changes_modal.is_some() {
            match logical_key {
                Key::Named(NamedKey::Escape) => {
                    self.handle_unsaved_modal_click(super::doc_props_modal::UnsavedChangesHit::Cancel);
                }
                Key::Named(NamedKey::Enter) => {
                    self.handle_unsaved_modal_click(super::doc_props_modal::UnsavedChangesHit::Save);
                }
                Key::Character(ref c) if c.eq_ignore_ascii_case("s") => {
                    self.handle_unsaved_modal_click(super::doc_props_modal::UnsavedChangesHit::Save);
                }
                Key::Character(ref c) if c.eq_ignore_ascii_case("d") => {
                    self.handle_unsaved_modal_click(super::doc_props_modal::UnsavedChangesHit::Discard);
                }
                _ => {}
            }
            return;
        }
        // 0a. Guided Manual Duplex modal
        if self.manual_duplex_wait.is_some() {
            match logical_key {
                Key::Named(NamedKey::Escape) => {
                    self.handle_manual_duplex_click(
                        super::print_preview::ManualDuplexHit::Cancel,
                    );
                }
                Key::Named(NamedKey::Enter) => {
                    self.handle_manual_duplex_click(
                        super::print_preview::ManualDuplexHit::PrintPass2,
                    );
                }
                _ => {}
            }
            return;
        }
        // 0a2. Document Properties modal
        if self.doc_props_modal.is_some() {
            if matches!(logical_key, Key::Named(NamedKey::Escape)) {
                self.doc_props_modal = None;
                self.request_redraw();
            }
            return;
        }
        // 0a3. Create PDF from Images modal
        if self.create_pdf_images_modal.is_some() {
            match logical_key {
                Key::Named(NamedKey::Escape) => {
                    self.create_pdf_images_modal = None;
                    self.request_redraw();
                }
                Key::Named(NamedKey::Enter) => {
                    self.handle_create_pdf_images_click(
                        super::image_tools_modal::CreatePdfImagesHit::CreateNow,
                    );
                }
                Key::Named(NamedKey::ArrowDown) => {
                    if let Some(ref mut st) = self.create_pdf_images_modal {
                        let max_off = st.entries.len().saturating_sub(1);
                        st.scroll_offset = (st.scroll_offset + 1).min(max_off);
                    }
                    self.request_redraw();
                }
                Key::Named(NamedKey::ArrowUp) => {
                    if let Some(ref mut st) = self.create_pdf_images_modal {
                        st.scroll_offset = st.scroll_offset.saturating_sub(1);
                    }
                    self.request_redraw();
                }
                Key::Named(NamedKey::PageDown) => {
                    if let Some(ref mut st) = self.create_pdf_images_modal {
                        let max_off = st.entries.len().saturating_sub(1);
                        st.scroll_offset = (st.scroll_offset + 5).min(max_off);
                    }
                    self.request_redraw();
                }
                Key::Named(NamedKey::PageUp) => {
                    if let Some(ref mut st) = self.create_pdf_images_modal {
                        st.scroll_offset = st.scroll_offset.saturating_sub(5);
                    }
                    self.request_redraw();
                }
                _ => {}
            }
            return;
        }
        // 0a4. Export Pages as Images modal
        if self.export_images_modal.is_some() {
            self.handle_export_images_key(&logical_key, text);
            return;
        }
        // 0a5. Export PDF to Excel options modal
        if self.excel_export_modal.is_some() {
            match logical_key {
                Key::Named(NamedKey::Escape) => {
                    self.handle_excel_export_click(super::excel_export_modal::ExcelExportHit::Cancel);
                }
                Key::Named(NamedKey::Enter) => {
                    self.handle_excel_export_click(super::excel_export_modal::ExcelExportHit::ExportNow);
                }
                _ => {}
            }
            return;
        }
        // 0a5b. Export Markdown modal
        if self.markdown_export_modal.is_some() {
            match logical_key {
                Key::Named(NamedKey::Escape) => {
                    self.handle_markdown_export_click(super::markdown_export_modal::MarkdownExportHit::Cancel);
                }
                Key::Named(NamedKey::Enter) => {
                    self.handle_markdown_export_click(super::markdown_export_modal::MarkdownExportHit::ExportPdf);
                }
                _ => {}
            }
            return;
        }
        // 0a6. Split to Single-Page PDFs modal
        if self.split_pages_modal.is_some() {
            self.handle_split_pages_key(&logical_key, text);
            return;
        }
        // 0a6b. Portable Sidecar OCR modal
        if self.ocr_modal.is_some() {
            self.handle_ocr_key(&logical_key, text);
            return;
        }
        // 0a7. Detailed Watermark modal
        if self.watermark_modal.is_some() {
            self.handle_watermark_key(&logical_key, text);
            return;
        }
        // 0a8. Portable Stamp & Signature Manager modal
        if self.stamp_manager_modal.is_some() {
            self.handle_stamp_manager_key(&logical_key, text);
            return;
        }
        // 0a8b. Batch Optimize PDFs modal
        if self.batch_optimize.is_some() {
            if matches!(logical_key, Key::Named(NamedKey::Escape)) {
                self.batch_optimize = None;
                self.request_redraw();
            }
            return;
        }
        // 0b. Print Preview modal takes top keyboard priority
        if self.print_preview.is_some() {
            self.handle_print_preview_key(logical_key, text);
            return;
        }
        // 0c. Combine Multiple PDFs modal
        if self.combine_modal.is_some() {
            self.handle_combine_key(logical_key, text);
            return;
        }
        // 0d. Header & Footer visual modal
        if self.header_footer_modal.is_some() {
            use super::doc_tools_modal::{HeaderFooterHit, HfField};
            // Ctrl/Cmd + A selects all text in the focused field; Ctrl/Cmd + V pastes clipboard text
            if self.cmd_or_ctrl_pressed {
                if let Key::Character(ch) = &logical_key {
                    let s = ch.as_str();
                    if s.eq_ignore_ascii_case("a") {
                        if let Some(m) = self.header_footer_modal.as_mut() {
                            m.select_all = true;
                        }
                        self.request_redraw();
                        return;
                    } else if s.eq_ignore_ascii_case("v") {
                        if let Ok(clip) = Self::read_text_from_os_clipboard() {
                            let clean: String = clip
                                .chars()
                                .map(|c| if c == '\n' || c == '\r' || c == '\t' { ' ' } else { c })
                                .filter(|c| !c.is_control())
                                .collect();
                            if !clean.is_empty() {
                                if let Some(m) = self.header_footer_modal.as_mut() {
                                    if m.select_all {
                                        m.focused_text_mut().clear();
                                        m.select_all = false;
                                    }
                                    match m.focused_field {
                                        HfField::CustomRange => {
                                            m.all_pages = false;
                                            for c in clean.chars() {
                                                if c.is_ascii_digit() || c == '-' || c == ',' || c == ' ' {
                                                    m.custom_range.push(c);
                                                }
                                            }
                                        }
                                        HfField::ProfileName => {
                                            for c in clean.chars() {
                                                if c != '|' {
                                                    m.profile.name.push(c);
                                                }
                                            }
                                        }
                                        _ => {
                                            m.focused_text_mut().push_str(&clean);
                                        }
                                    }
                                    m.status_msg = None;
                                }
                                self.request_redraw();
                            }
                        }
                        return;
                    }
                }
            }
            if let Some(m) = self.header_footer_modal.as_mut() {
                let cur_font = m.profile.font_name.clone();
                if let Some(picked) = m.font_dropdown.handle_key(&logical_key, &cur_font) {
                    if let Some(name) = picked {
                        m.profile.font_name = name;
                    }
                    self.request_redraw();
                    return;
                }
            }
            match logical_key {
                Key::Named(NamedKey::Escape) => {
                    self.handle_header_footer_click(HeaderFooterHit::Cancel);
                }
                Key::Named(NamedKey::Enter) => {
                    self.handle_header_footer_click(HeaderFooterHit::Apply);
                }
                Key::Named(NamedKey::Tab) => {
                    const ORDER: [HfField; 8] = [
                        HfField::ProfileName,
                        HfField::CustomRange,
                        HfField::HeaderLeft,
                        HfField::HeaderCenter,
                        HfField::HeaderRight,
                        HfField::FooterLeft,
                        HfField::FooterCenter,
                        HfField::FooterRight,
                    ];
                    if let Some(m) = self.header_footer_modal.as_mut() {
                        let idx = ORDER.iter().position(|&f| f == m.focused_field).unwrap_or(0);
                        let next_idx = if self.shift_pressed {
                            (idx + ORDER.len() - 1) % ORDER.len()
                        } else {
                            (idx + 1) % ORDER.len()
                        };
                        m.focused_field = ORDER[next_idx];
                        m.select_all = false;
                        if m.focused_field == HfField::CustomRange {
                            m.all_pages = false;
                        }
                    }
                    self.request_redraw();
                }
                Key::Named(NamedKey::Delete) => {
                    if let Some(m) = self.header_footer_modal.as_mut() {
                        m.focused_text_mut().clear();
                        m.select_all = false;
                        m.status_msg = None;
                    }
                    self.request_redraw();
                }
                Key::Named(NamedKey::Backspace) => {
                    if let Some(m) = self.header_footer_modal.as_mut() {
                        if m.select_all || self.cmd_or_ctrl_pressed {
                            m.focused_text_mut().clear();
                            m.select_all = false;
                        } else {
                            m.focused_text_mut().pop();
                        }
                        m.status_msg = None;
                    }
                    self.request_redraw();
                }
                _ => {
                    if self.cmd_or_ctrl_pressed {
                        return;
                    }
                    let mut typed = String::new();
                    if let Some(t) = text {
                        for c in t.chars() {
                            if !c.is_control() {
                                typed.push(c);
                            }
                        }
                    } else if let Key::Character(ch) = &logical_key {
                        for c in ch.chars() {
                            if !c.is_control() {
                                typed.push(c);
                            }
                        }
                    } else if logical_key == Key::Named(NamedKey::Space) {
                        typed.push(' ');
                    }
                    if !typed.is_empty() {
                        if let Some(m) = self.header_footer_modal.as_mut() {
                            if m.select_all {
                                m.focused_text_mut().clear();
                                m.select_all = false;
                            }
                            match m.focused_field {
                                HfField::CustomRange => {
                                    m.all_pages = false;
                                    for c in typed.chars() {
                                        if c.is_ascii_digit() || c == '-' || c == ',' || c == ' ' {
                                            m.custom_range.push(c);
                                        }
                                    }
                                }
                                HfField::ProfileName => {
                                    for c in typed.chars() {
                                        if c != '|' && c != '\n' && c != '\r' {
                                            m.profile.name.push(c);
                                        }
                                    }
                                }
                                _ => {
                                    m.focused_text_mut().push_str(&typed);
                                }
                            }
                            m.status_msg = None;
                        }
                        self.request_redraw();
                    }
                }
            }
            return;
        }
        // 0e. Page Numbering visual modal
        if self.page_number_modal.is_some() {
            use super::doc_tools_modal::{PageNumberHit, PnNumericFocus};
            if let Some(m) = self.page_number_modal.as_mut() {
                let cur_font = m.config.font_name.clone();
                if let Some(picked) = m.font_dropdown.handle_key(&logical_key, &cur_font) {
                    if let Some(name) = picked {
                        m.config.font_name = name;
                    }
                    self.request_redraw();
                    return;
                }
            }
            let total = self.total_pages().max(1);
            match logical_key {
                Key::Named(NamedKey::Escape) => {
                    self.handle_page_number_click(PageNumberHit::Cancel);
                }
                Key::Named(NamedKey::Enter) => {
                    self.handle_page_number_click(PageNumberHit::Apply);
                }
                Key::Named(NamedKey::ArrowLeft) => {
                    self.handle_page_number_click(PageNumberHit::PrevPage);
                }
                Key::Named(NamedKey::ArrowRight) => {
                    self.handle_page_number_click(PageNumberHit::NextPage);
                }
                Key::Named(NamedKey::Tab) => {
                    if let Some(m) = self.page_number_modal.as_mut() {
                        m.focused_numeric = Some(match m.focused_numeric {
                            Some(PnNumericFocus::SkipPages) => PnNumericFocus::RomanPages,
                            _ => PnNumericFocus::SkipPages,
                        });
                    }
                    self.request_redraw();
                }
                Key::Named(NamedKey::Backspace) => {
                    if let Some(m) = self.page_number_modal.as_mut() {
                        match m.focused_numeric {
                            Some(PnNumericFocus::SkipPages) => {
                                m.config.skip_pages /= 10;
                                m.status_msg = None;
                            }
                            Some(PnNumericFocus::RomanPages) => {
                                m.config.roman_end /= 10;
                                m.status_msg = None;
                            }
                            None => {}
                        }
                    }
                    self.request_redraw();
                }
                Key::Named(NamedKey::Delete) => {
                    if let Some(m) = self.page_number_modal.as_mut() {
                        match m.focused_numeric {
                            Some(PnNumericFocus::SkipPages) => {
                                m.config.skip_pages = 0;
                                m.status_msg = None;
                            }
                            Some(PnNumericFocus::RomanPages) => {
                                m.config.roman_end = 0;
                                m.status_msg = None;
                            }
                            None => {}
                        }
                    }
                    self.request_redraw();
                }
                _ => {
                    let digit_char = text
                        .and_then(|t| t.chars().find(|c| c.is_ascii_digit()))
                        .or_else(|| {
                            if let Key::Character(ch) = &logical_key {
                                ch.chars().find(|c| c.is_ascii_digit())
                            } else {
                                None
                            }
                        });
                    if let Some(d_ch) = digit_char {
                        let d = (d_ch as u8 - b'0') as u16;
                        if let Some(m) = self.page_number_modal.as_mut() {
                            match m.focused_numeric {
                                Some(PnNumericFocus::SkipPages) => {
                                    let max_skip = total.saturating_sub(1);
                                    let next = m.config.skip_pages.saturating_mul(10).saturating_add(d);
                                    m.config.skip_pages = next.min(max_skip);
                                    let max_rom = total.saturating_sub(m.config.skip_pages);
                                    if m.config.roman_end > max_rom {
                                        m.config.roman_end = max_rom;
                                    }
                                    m.status_msg = None;
                                }
                                Some(PnNumericFocus::RomanPages) => {
                                    let max_rom = total.saturating_sub(m.config.skip_pages);
                                    let next = m.config.roman_end.saturating_mul(10).saturating_add(d);
                                    m.config.roman_end = next.min(max_rom);
                                    m.status_msg = None;
                                }
                                None => {}
                            }
                        }
                        self.request_redraw();
                    }
                }
            }
            return;
        }
        if self.favorites_modal.is_some() {
            let _ = self.handle_favorites_key(&logical_key, text);
            return;
        }
        if let Some(g) = self.user_guide_modal {
            match logical_key {
                Key::Named(NamedKey::Escape) => self.close_user_guide_modal(),
                Key::Named(NamedKey::ArrowDown) => self.scroll_user_guide(48.0),
                Key::Named(NamedKey::ArrowUp) => self.scroll_user_guide(-48.0),
                Key::Named(NamedKey::PageDown) | Key::Named(NamedKey::Space) => {
                    self.scroll_user_guide(220.0);
                }
                Key::Named(NamedKey::PageUp) => self.scroll_user_guide(-220.0),
                Key::Named(NamedKey::ArrowRight) => {
                    if g.chapter + 1 < super::user_guide::USER_GUIDE_CHAPTERS.len() {
                        self.select_user_guide_chapter(g.chapter + 1);
                    }
                }
                Key::Named(NamedKey::ArrowLeft) => {
                    if g.chapter > 0 {
                        self.select_user_guide_chapter(g.chapter - 1);
                    }
                }
                _ => {}
            }
            return;
        }
        if self.show_customize_toolbar
            || self.show_preferences_modal
            || self.show_about_overlay
            || self.show_bookmark_format_overlay
        {
            if matches!(logical_key, Key::Named(NamedKey::Escape)) {
                self.show_customize_toolbar = false;
                self.show_preferences_modal = false;
                self.prefs_skin_dropdown_open = false;
                self.prefs_scale_dropdown_open = false;
                self.prefs_menubar_dropdown_open = false;
                self.prefs_startup_dropdown_open = false;
                self.show_about_overlay = false;
                self.show_bookmark_format_overlay = false;
                self.request_redraw();
            }
            return;
        }
        // Focused text fields in non-modal side panels (Right Inspector / Deskew bar) run AFTER
        // all blocking modals so modals always receive Escape/Enter/typing priority (H12).
        if !self.has_blocking_modal() {
            if self.handle_inspector_key(&logical_key, text) {
                return;
            }
            if let Some(ref mut bar) = self.deskew_bar {
                use super::deskew::DeskewTextFocus;
                if bar.focus != DeskewTextFocus::None {
                    match logical_key {
                        Key::Named(NamedKey::Escape) => {
                            bar.focus = DeskewTextFocus::None;
                            bar.angle_input = format!("{:.1}", bar.angle_deg);
                            self.request_redraw();
                            return;
                        }
                        Key::Named(NamedKey::Enter) => {
                            if bar.focus == DeskewTextFocus::Angle {
                                if let Ok(v) = bar.angle_input.trim().parse::<f32>() {
                                    bar.set_angle(v);
                                } else {
                                    bar.angle_input = format!("{:.1}", bar.angle_deg);
                                }
                                bar.focus = DeskewTextFocus::None;
                                self.request_redraw();
                                return;
                            } else {
                                bar.focus = DeskewTextFocus::None;
                                self.apply_deskew_from_bar();
                                return;
                            }
                        }
                        Key::Named(NamedKey::Backspace) | Key::Named(NamedKey::Delete) => {
                            match bar.focus {
                                DeskewTextFocus::Angle => {
                                    bar.angle_input.pop();
                                    if let Ok(v) = bar.angle_input.trim().parse::<f32>() {
                                        let snapped = (v.clamp(-15.0, 15.0) * 10.0).round() / 10.0;
                                        bar.angle_deg = if snapped.abs() < 0.05 { 0.0 } else { snapped };
                                        bar.preview_cache = None;
                                    }
                                }
                                DeskewTextFocus::Range => {
                                    bar.range_input.pop();
                                }
                                DeskewTextFocus::None => {}
                            }
                            self.request_redraw();
                            return;
                        }
                        _ => {
                            if let Some(t) = text {
                                match bar.focus {
                                    DeskewTextFocus::Angle => {
                                        for ch in t.chars() {
                                            if (ch.is_ascii_digit() || ch == '.' || ch == '-' || ch == '+')
                                                && bar.angle_input.len() < 7
                                            {
                                                bar.angle_input.push(ch);
                                            }
                                        }
                                        if let Ok(v) = bar.angle_input.trim().parse::<f32>() {
                                            let snapped = (v.clamp(-15.0, 15.0) * 10.0).round() / 10.0;
                                            bar.angle_deg = if snapped.abs() < 0.05 { 0.0 } else { snapped };
                                            bar.preview_cache = None;
                                        }
                                    }
                                    DeskewTextFocus::Range => {
                                        for ch in t.chars() {
                                            if (ch.is_ascii_digit() || ch == '-' || ch == ',' || ch == ' ')
                                                && bar.range_input.len() < 24
                                            {
                                                bar.range_input.push(ch);
                                            }
                                        }
                                    }
                                    DeskewTextFocus::None => {}
                                }
                                self.request_redraw();
                            }
                            return;
                        }
                    }
                }
            }
        }

        // 1. If in an interactive command/dialog prompt mode, handle typing, Backspace, Delete, Ctrl+A/V, F3, Enter, Esc.
        //    When the persistent Find bar is visible but unfocused (50% opacity), let regular keys pass through.
        if matches!(&self.input_mode, InputMode::SearchText { .. }) && !self.search.bar_focused {
            if self.cmd_or_ctrl_pressed
                && matches!(&logical_key, Key::Character(c) if c.eq_ignore_ascii_case("f"))
            {
                self.search.bar_focused = true;
                self.request_redraw();
                return;
            }
            if matches!(logical_key, Key::Named(NamedKey::F3)) {
                if self.shift_pressed {
                    self.jump_to_prev_search_match();
                } else {
                    self.jump_to_next_search_match();
                }
                return;
            }
        }
        let trap_prompt_keys = self.input_mode != InputMode::Normal
            && !(matches!(&self.input_mode, InputMode::SearchText { .. }) && !self.search.bar_focused);
        if trap_prompt_keys {
            // Allow F3 / Shift+F3 / Ctrl+G / Ctrl+Shift+G to step through matches while SearchText pill is focused
            if matches!(&self.input_mode, InputMode::SearchText { .. }) {
                let is_find_step = matches!(logical_key, Key::Named(NamedKey::F3))
                    || (self.cmd_or_ctrl_pressed
                        && matches!(&logical_key, Key::Character(c) if c.eq_ignore_ascii_case("g")));
                if is_find_step {
                    let q = match &self.input_mode {
                        InputMode::SearchText { query_input } => query_input.clone(),
                        _ => String::new(),
                    };
                    if !q.trim().is_empty() && q.trim() != self.search.query {
                        self.execute_text_search(q.trim());
                    } else if self.shift_pressed {
                        self.jump_to_prev_search_match();
                    } else {
                        self.jump_to_next_search_match();
                    }
                    self.update_title_bar();
                    self.request_redraw();
                    return;
                }
            }

            // Handle Ctrl/Cmd+V (paste) and Ctrl/Cmd+A (clear/replace) inside active text prompts;
            // ignore all other Ctrl/Cmd combos so shortcuts don't inject stray letters.
            if self.cmd_or_ctrl_pressed {
                if let Key::Character(ch) = &logical_key {
                    let s = ch.as_str();
                    if s.eq_ignore_ascii_case("v") {
                        if let Ok(clip) = Self::read_text_from_os_clipboard() {
                            let clean: String = clip
                                .chars()
                                .filter(|c| !c.is_control() || *c == ' ')
                                .take(256)
                                .collect();
                            if !clean.is_empty() {
                                match &mut self.input_mode {
                                    InputMode::SearchText { query_input } => query_input.push_str(&clean),
                                    InputMode::JumpToPage { input } => {
                                        for c in clean.chars() {
                                            if c.is_ascii_alphanumeric() || c == '#' {
                                                input.push(c);
                                            }
                                        }
                                    }
                                    InputMode::PageNumbers { input }
                                    | InputMode::PageTurnSpeed { input } => {
                                        for c in clean.chars() {
                                            if c.is_ascii_digit() {
                                                input.push(c);
                                            }
                                        }
                                    }
                                    InputMode::HeaderFooterRange { range_input } => {
                                        for c in clean.chars() {
                                            if c.is_ascii_alphanumeric() || c == '-' {
                                                range_input.push(c);
                                            }
                                        }
                                    }
                                    InputMode::HeaderFooterPosition { pos_input, .. } => {
                                        for c in clean.chars() {
                                            if c.is_ascii_alphabetic() {
                                                pos_input.push(c.to_ascii_uppercase());
                                            }
                                        }
                                    }
                                    InputMode::SplitRange { input } => {
                                        for c in clean.chars() {
                                            if c.is_ascii_digit() || c == '-' || c == ',' || c == ' ' {
                                                input.push(c);
                                            }
                                        }
                                    }
                                    InputMode::ClearMargins { input } => {
                                        for c in clean.chars() {
                                            if c.is_ascii_alphanumeric() || c == '-' || c == ' ' {
                                                input.push(c);
                                            }
                                        }
                                    }
                                    InputMode::HeaderFooterText { text_input, .. }
                                    | InputMode::StickyNotePrompt { text_input, .. }
                                    | InputMode::EpubNotePrompt { text_input, .. }
                                    | InputMode::FreeTextPrompt { text_input, .. }
                                    | InputMode::EditAnnotationText { text_input, .. }
                                    | InputMode::EditPageObjectText { text_input, .. }
                                    | InputMode::WhiteoutTypeOver { text_input, .. }
                                    | InputMode::AddLinkPrompt { target_input: text_input, .. }
                                    | InputMode::AddFormFieldPrompt { name_input: text_input, .. }
                                    | InputMode::EditMetadataPrompt { input: text_input }
                                    | InputMode::EncryptPdfPrompt { password_input: text_input, .. }
                                    | InputMode::SignPdfPassphrasePrompt { passphrase_input: text_input, .. }
                                    | InputMode::EditFormField { value_input: text_input, .. }
                                    | InputMode::AddBookmark { title_input: text_input }
                                    | InputMode::EditBookmark { title_input: text_input, .. } => {
                                        text_input.push_str(&clean);
                                    }
                                    InputMode::Watermark { input } => input.push_str(&clean),
                                    InputMode::PasswordPrompt { password_input, .. } => {
                                        password_input.push_str(&clean);
                                    }
                                    InputMode::PrintPrompt { range_input, .. } => {
                                        for c in clean.chars() {
                                            if c.is_ascii_digit() || c == '-' || c == ',' || c == ' ' {
                                                range_input.push(c);
                                            }
                                        }
                                    }
                                    InputMode::ConfirmExternalUrl { .. }
                        | InputMode::SelectFormChoice { .. }
                        | InputMode::PdfLayersModal { .. }
                                    | InputMode::RestoreSessionPrompt { .. }
                                    | InputMode::OptimizePrompt { .. }
                                    | InputMode::Normal => {}
                                }
                                self.update_title_bar();
                                self.request_redraw();
                            }
                        }
                    } else if s.eq_ignore_ascii_case("a") {
                        // Quick clear-to-replace for single-line prompts (no selection cursor needed)
                        match &mut self.input_mode {
                            InputMode::SearchText { query_input } => query_input.clear(),
                            InputMode::JumpToPage { input }
                            | InputMode::PageTurnSpeed { input }
                            | InputMode::PageNumbers { input }
                            | InputMode::ClearMargins { input }
                            | InputMode::Watermark { input }
                            | InputMode::SplitRange { input } => input.clear(),
                            InputMode::HeaderFooterRange { range_input } => range_input.clear(),
                            InputMode::HeaderFooterPosition { pos_input, .. } => pos_input.clear(),
                            InputMode::HeaderFooterText { text_input, .. }
                            | InputMode::StickyNotePrompt { text_input, .. }
                            | InputMode::EpubNotePrompt { text_input, .. }
                            | InputMode::FreeTextPrompt { text_input, .. }
                            | InputMode::EditAnnotationText { text_input, .. }
                            | InputMode::EditPageObjectText { text_input, .. }
                            | InputMode::WhiteoutTypeOver { text_input, .. }
                                    | InputMode::AddLinkPrompt { target_input: text_input, .. }
                                    | InputMode::AddFormFieldPrompt { name_input: text_input, .. }
                                    | InputMode::EditMetadataPrompt { input: text_input }
                                    | InputMode::EncryptPdfPrompt { password_input: text_input, .. }
                                    | InputMode::SignPdfPassphrasePrompt { passphrase_input: text_input, .. }
                            | InputMode::EditFormField { value_input: text_input, .. }
                            | InputMode::AddBookmark { title_input: text_input }
                            | InputMode::EditBookmark { title_input: text_input, .. } => text_input.clear(),
                            InputMode::PasswordPrompt { password_input, .. } => password_input.clear(),
                            InputMode::PrintPrompt { range_input, .. } => range_input.clear(),
                            InputMode::ConfirmExternalUrl { .. }
                        | InputMode::SelectFormChoice { .. }
                        | InputMode::PdfLayersModal { .. }
                            | InputMode::RestoreSessionPrompt { .. }
                            | InputMode::OptimizePrompt { .. }
                            | InputMode::Normal => {}
                        }
                        self.update_title_bar();
                        self.request_redraw();
                    }
                }
                return;
            }

            match logical_key {
                Key::Named(NamedKey::Escape) => {
                    if matches!(&self.input_mode, InputMode::SearchText { .. })
                        && self.active_search_match_count() > 0
                    {
                        self.search.bar_focused = false;
                        self.request_redraw();
                        return;
                    }
                    match std::mem::replace(&mut self.input_mode, InputMode::Normal) {
                        InputMode::PasswordPrompt {
                            mut password_input, ..
                        } => {
                            password_input.clear();
                            password_input.shrink_to_fit();
                        }
                        InputMode::OptimizePrompt {
                            previewing: true, ..
                        } => {
                            self.invalidate_page_caches();
                        }
                        InputMode::SearchText { .. } => {
                            self.search.bar_focused = false;
                            self.cancel_incremental_search();
                            self.search.matches.clear();
                            self.md_search_matches.clear();
                            self.search.query.clear();
                        }
                        _ => {}
                    }
                    self.pending_restore_tabs.clear();
                    self.status_notice = Some("Cancelled".to_string());
                    self.update_title_bar();
                    self.request_redraw();
                }
                Key::Named(NamedKey::Delete) => {
                    match &mut self.input_mode {
                        InputMode::SearchText { query_input } => query_input.clear(),
                        InputMode::JumpToPage { input }
                        | InputMode::PageTurnSpeed { input }
                        | InputMode::PageNumbers { input }
                        | InputMode::ClearMargins { input }
                        | InputMode::Watermark { input }
                        | InputMode::SplitRange { input } => input.clear(),
                        InputMode::HeaderFooterRange { range_input } => range_input.clear(),
                        InputMode::HeaderFooterPosition { pos_input, .. } => pos_input.clear(),
                        InputMode::HeaderFooterText { text_input, .. }
                        | InputMode::StickyNotePrompt { text_input, .. }
                        | InputMode::EpubNotePrompt { text_input, .. }
                        | InputMode::FreeTextPrompt { text_input, .. }
                        | InputMode::EditAnnotationText { text_input, .. }
                            | InputMode::EditPageObjectText { text_input, .. }
                            | InputMode::WhiteoutTypeOver { text_input, .. }
                                    | InputMode::AddLinkPrompt { target_input: text_input, .. }
                                    | InputMode::AddFormFieldPrompt { name_input: text_input, .. }
                                    | InputMode::EditMetadataPrompt { input: text_input }
                                    | InputMode::EncryptPdfPrompt { password_input: text_input, .. }
                                    | InputMode::SignPdfPassphrasePrompt { passphrase_input: text_input, .. }
                        | InputMode::EditFormField { value_input: text_input, .. }
                        | InputMode::AddBookmark { title_input: text_input }
                        | InputMode::EditBookmark { title_input: text_input, .. } => text_input.clear(),
                        InputMode::PasswordPrompt { password_input, .. } => password_input.clear(),
                        InputMode::PrintPrompt { range_input, .. } => range_input.clear(),
                        InputMode::ConfirmExternalUrl { .. }
                        | InputMode::SelectFormChoice { .. }
                        | InputMode::PdfLayersModal { .. }
                        | InputMode::RestoreSessionPrompt { .. }
                        | InputMode::OptimizePrompt { .. }
                        | InputMode::Normal => {}
                    }
                    self.update_title_bar();
                    self.request_redraw();
                }
                Key::Named(NamedKey::Backspace) => {
                    match &mut self.input_mode {
                        InputMode::SearchText { query_input } => {
                            query_input.pop();
                        }
                        InputMode::JumpToPage { input }
                        | InputMode::PageTurnSpeed { input }
                        | InputMode::PageNumbers { input }
                        | InputMode::ClearMargins { input }
                        | InputMode::Watermark { input }
                        | InputMode::SplitRange { input } => {
                            input.pop();
                        }
                        InputMode::HeaderFooterRange { range_input } => {
                            range_input.pop();
                        }
                        InputMode::HeaderFooterPosition { pos_input, .. } => {
                            pos_input.pop();
                        }
                        InputMode::HeaderFooterText { text_input, .. }
                        | InputMode::StickyNotePrompt { text_input, .. }
                        | InputMode::EpubNotePrompt { text_input, .. }
                        | InputMode::FreeTextPrompt { text_input, .. }
                        | InputMode::EditAnnotationText { text_input, .. }
                            | InputMode::EditPageObjectText { text_input, .. }
                            | InputMode::WhiteoutTypeOver { text_input, .. }
                                    | InputMode::AddLinkPrompt { target_input: text_input, .. }
                                    | InputMode::AddFormFieldPrompt { name_input: text_input, .. }
                                    | InputMode::EditMetadataPrompt { input: text_input }
                                    | InputMode::EncryptPdfPrompt { password_input: text_input, .. }
                                    | InputMode::SignPdfPassphrasePrompt { passphrase_input: text_input, .. }
                        | InputMode::EditFormField { value_input: text_input, .. } => {
                            text_input.pop();
                        }
                        InputMode::AddBookmark { title_input }
                        | InputMode::EditBookmark { title_input, .. } => {
                            title_input.pop();
                        }
                        InputMode::PasswordPrompt { password_input, .. } => {
                            password_input.pop();
                        }
                        InputMode::PrintPrompt { range_input, .. } => {
                            range_input.pop();
                        }
                        InputMode::ConfirmExternalUrl { .. }
                        | InputMode::SelectFormChoice { .. }
                        | InputMode::PdfLayersModal { .. }
                        | InputMode::RestoreSessionPrompt { .. }
                        | InputMode::OptimizePrompt { .. }
                        | InputMode::Normal => {}
                    }
                    self.update_title_bar();
                    self.request_redraw();
                }
                Key::Named(NamedKey::Tab) => {
                    if let InputMode::PrintPrompt {
                        printers,
                        selected_printer,
                        ..
                    } = &mut self.input_mode
                    {
                        if !printers.is_empty() {
                            *selected_printer = (*selected_printer + 1) % printers.len();
                        }
                        self.update_title_bar();
                        self.request_redraw();
                    } else if let InputMode::EditPageObjectText { font_idx, .. } = &mut self.input_mode {
                        *font_idx = (*font_idx + 1) % super::object_editor::OBJECT_TEXT_FONTS.len();
                        self.update_title_bar();
                        self.request_redraw();
                    } else if let InputMode::SelectFormChoice {
                        options,
                        selected_idx,
                        ..
                    } = &mut self.input_mode
                    {
                        if !options.is_empty() {
                            *selected_idx = (*selected_idx + 1) % options.len();
                        }
                        self.update_title_bar();
                        self.request_redraw();
                    }
                }
                Key::Named(NamedKey::ArrowUp) => {
                    if let InputMode::PrintPrompt { copies, .. } = &mut self.input_mode {
                        *copies = (*copies + 1).min(99);
                        self.update_title_bar();
                        self.request_redraw();
                    } else if let InputMode::EditPageObjectText { font_size_pt, .. } = &mut self.input_mode {
                        *font_size_pt = (*font_size_pt + 1.0).min(144.0);
                        self.update_title_bar();
                        self.request_redraw();
                    } else if let InputMode::SelectFormChoice {
                        options,
                        selected_idx,
                        ..
                    } = &mut self.input_mode
                    {
                        if !options.is_empty() {
                            *selected_idx = if *selected_idx == 0 {
                                options.len() - 1
                            } else {
                                *selected_idx - 1
                            };
                        }
                        self.update_title_bar();
                        self.request_redraw();
                    } else if let InputMode::PdfLayersModal {
                        layers,
                        selected_idx,
                        scroll_offset,
                    } = &mut self.input_mode
                    {
                        if !layers.is_empty() {
                            *selected_idx = selected_idx.saturating_sub(1);
                            if *selected_idx < *scroll_offset {
                                *scroll_offset = *selected_idx;
                            }
                        }
                        self.update_title_bar();
                        self.request_redraw();
                    }
                }
                Key::Named(NamedKey::ArrowDown) => {
                    if let InputMode::PrintPrompt { copies, .. } = &mut self.input_mode {
                        *copies = copies.saturating_sub(1).max(1);
                        self.update_title_bar();
                        self.request_redraw();
                    } else if let InputMode::EditPageObjectText { font_size_pt, .. } = &mut self.input_mode {
                        *font_size_pt = (*font_size_pt - 1.0).max(6.0);
                        self.update_title_bar();
                        self.request_redraw();
                    } else if let InputMode::SelectFormChoice {
                        options,
                        selected_idx,
                        ..
                    } = &mut self.input_mode
                    {
                        if !options.is_empty() {
                            *selected_idx = (*selected_idx + 1) % options.len();
                        }
                        self.update_title_bar();
                        self.request_redraw();
                    } else if let InputMode::PdfLayersModal {
                        layers,
                        selected_idx,
                        scroll_offset,
                    } = &mut self.input_mode
                    {
                        if !layers.is_empty() {
                            *selected_idx = (*selected_idx + 1).min(layers.len() - 1);
                            if *selected_idx >= *scroll_offset + Self::PDF_LAYERS_MAX_VISIBLE_ROWS {
                                *scroll_offset = *selected_idx + 1 - Self::PDF_LAYERS_MAX_VISIBLE_ROWS;
                            }
                        }
                        self.update_title_bar();
                        self.request_redraw();
                    }
                }
                Key::Named(NamedKey::F2) => {
                    if let InputMode::EditPageObjectText { color_idx, .. } = &mut self.input_mode {
                        *color_idx = (*color_idx + 1) % super::object_editor::OBJECT_TEXT_COLORS.len();
                        self.update_title_bar();
                        self.request_redraw();
                    } else if let InputMode::EncryptPdfPrompt { allow_print, .. } = &mut self.input_mode {
                        *allow_print = !*allow_print;
                        self.update_title_bar();
                        self.request_redraw();
                    }
                }
                Key::Named(NamedKey::F3) => {
                    if let InputMode::EncryptPdfPrompt { allow_copy, .. } = &mut self.input_mode {
                        *allow_copy = !*allow_copy;
                        self.update_title_bar();
                        self.request_redraw();
                    } else if matches!(self.input_mode, InputMode::SearchText { .. }) {
                        if self.shift_pressed {
                            self.jump_to_prev_search_match();
                        } else {
                            self.jump_to_next_search_match();
                        }
                    }
                }
                Key::Named(NamedKey::F4) => {
                    if let InputMode::EncryptPdfPrompt { allow_modify, .. } = &mut self.input_mode {
                        *allow_modify = !*allow_modify;
                        self.update_title_bar();
                        self.request_redraw();
                    }
                }
                Key::Named(NamedKey::Enter) => {
                    if let InputMode::PdfLayersModal { selected_idx, .. } = self.input_mode {
                        self.toggle_pdf_layer_at(selected_idx);
                        return;
                    }
                    if let InputMode::SearchText { ref query_input } = self.input_mode {
                        let trimmed = query_input.trim();
                        if !trimmed.is_empty()
                            && trimmed == self.search.query
                            && self.active_search_match_count() > 0
                        {
                            if self.shift_pressed {
                                self.jump_to_prev_search_match();
                            } else {
                                self.jump_to_next_search_match();
                            }
                            return;
                        }
                    }
                    self.handle_prompt_submission();
                }
                _ => {
                    let mut typed = String::new();
                    if let Some(t) = text {
                        for c in t.chars() {
                            if !c.is_control() {
                                typed.push(c);
                            }
                        }
                    } else if let Key::Character(ch) = &logical_key {
                        for c in ch.chars() {
                            if !c.is_control() {
                                typed.push(c);
                            }
                        }
                    } else if logical_key == Key::Named(NamedKey::Space) {
                        typed.push(' ');
                    }

                    if !typed.is_empty() {
                        if let InputMode::PdfLayersModal { selected_idx, .. } = self.input_mode {
                            for c in typed.chars() {
                                match c {
                                    ' ' => {
                                        self.toggle_pdf_layer_at(selected_idx);
                                        return;
                                    }
                                    'a' | 'A' => {
                                        self.set_all_pdf_layers_visible(true);
                                        return;
                                    }
                                    'h' | 'H' => {
                                        self.set_all_pdf_layers_visible(false);
                                        return;
                                    }
                                    _ => {}
                                }
                            }
                            return;
                        }
                        let mut auto_submit_clear = false;
                        let mut opt_preview_action: Option<Option<(
                            crate::optimize::OptimizePreset,
                            crate::optimize::ColorMode,
                            bool,
                            crate::optimize::ScanOptimizeMode,
                            u8,
                            bool,
                        )>> = None;
                        match &mut self.input_mode {
                            InputMode::SearchText { query_input } => {
                                query_input.push_str(&typed);
                            }
                            InputMode::JumpToPage { input } => {
                                for c in typed.chars() {
                                    if c.is_ascii_alphanumeric() || c == '#' {
                                        input.push(c);
                                    }
                                }
                            }
                            InputMode::PageNumbers { input }
                            | InputMode::PageTurnSpeed { input } => {
                                for c in typed.chars() {
                                    if c.is_ascii_digit() && input.len() < 4 {
                                        input.push(c);
                                    }
                                }
                            }
                            InputMode::HeaderFooterRange { range_input } => {
                                for c in typed.chars() {
                                    if c.is_ascii_alphanumeric() || c == '-' {
                                        range_input.push(c);
                                    }
                                }
                            }
                            InputMode::HeaderFooterPosition { pos_input, .. } => {
                                for c in typed.chars() {
                                    if c.is_ascii_alphabetic() {
                                        pos_input.push(c.to_ascii_uppercase());
                                    }
                                }
                            }
                            InputMode::ClearMargins { input } => {
                                for c in typed.chars() {
                                    if c.is_ascii_alphanumeric() || c == '-' || c == ' ' {
                                        input.push(c);
                                    }
                                }
                                // If the user presses '1', '2', or '3' directly, execute immediately on all pages
                                if matches!(input.trim(), "1" | "2" | "3") {
                                    auto_submit_clear = true;
                                }
                            }
                            InputMode::SplitRange { input } => {
                                for c in typed.chars() {
                                    if c.is_ascii_digit() || c == '-' || c == ',' || c == ' ' {
                                        input.push(c);
                                    }
                                }
                            }
                            InputMode::HeaderFooterText { text_input, .. }
                            | InputMode::StickyNotePrompt { text_input, .. }
                            | InputMode::EpubNotePrompt { text_input, .. }
                            | InputMode::FreeTextPrompt { text_input, .. }
                            | InputMode::EditAnnotationText { text_input, .. }
                            | InputMode::EditPageObjectText { text_input, .. }
                            | InputMode::WhiteoutTypeOver { text_input, .. }
                                    | InputMode::AddLinkPrompt { target_input: text_input, .. }
                                    | InputMode::AddFormFieldPrompt { name_input: text_input, .. }
                                    | InputMode::EditMetadataPrompt { input: text_input }
                                    | InputMode::EncryptPdfPrompt { password_input: text_input, .. }
                                    | InputMode::SignPdfPassphrasePrompt { passphrase_input: text_input, .. }
                            | InputMode::EditFormField { value_input: text_input, .. }
                            | InputMode::AddBookmark {
                                title_input: text_input,
                            }
                            | InputMode::EditBookmark {
                                title_input: text_input,
                                ..
                            } => {
                                text_input.push_str(&typed);
                            }
                            InputMode::Watermark { input } => {
                                input.push_str(&typed);
                            }
                            InputMode::PasswordPrompt { password_input, .. } => {
                                password_input.push_str(&typed);
                            }
                            InputMode::RestoreSessionPrompt { .. } => {
                                if typed.eq_ignore_ascii_case("y") {
                                    auto_submit_clear = true;
                                } else if typed.eq_ignore_ascii_case("n") {
                                    self.input_mode = InputMode::Normal;
                                    self.pending_restore_tabs.clear();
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
                                let mut changed_opts = false;
                                let mut toggled_preview = false;
                                for ch in typed.chars() {
                                    match ch {
                                        '1' => {
                                            *preset = crate::optimize::OptimizePreset::Smaller;
                                            changed_opts = true;
                                        }
                                        '2' => {
                                            *preset = crate::optimize::OptimizePreset::Balanced;
                                            changed_opts = true;
                                        }
                                        '3' => {
                                            *preset = crate::optimize::OptimizePreset::Print;
                                            changed_opts = true;
                                        }
                                        'c' | 'C' => {
                                            *mode = crate::optimize::ColorMode::Color;
                                            changed_opts = true;
                                        }
                                        'g' | 'G' => {
                                            *mode = crate::optimize::ColorMode::Gray;
                                            changed_opts = true;
                                        }
                                        'b' | 'B' => {
                                            *mode = crate::optimize::ColorMode::BlackWhite;
                                            changed_opts = true;
                                        }
                                        'm' | 'M' => {
                                            *scan_mode = match *scan_mode {
                                                crate::optimize::ScanOptimizeMode::AutoMrc => {
                                                    crate::optimize::ScanOptimizeMode::BlackWhiteOnly
                                                }
                                                crate::optimize::ScanOptimizeMode::BlackWhiteOnly => {
                                                    crate::optimize::ScanOptimizeMode::Off
                                                }
                                                crate::optimize::ScanOptimizeMode::Off => {
                                                    crate::optimize::ScanOptimizeMode::AutoMrc
                                                }
                                            };
                                            changed_opts = true;
                                        }
                                        'd' | 'D' => {
                                            *grain_despeckle = (*grain_despeckle + 1) % 4;
                                            changed_opts = true;
                                        }
                                        'f' | 'F' => {
                                            *strip_font_hinting = !*strip_font_hinting;
                                            changed_opts = true;
                                        }
                                        's' | 'S' | ' ' => {
                                            *clean_scans = !*clean_scans;
                                            changed_opts = true;
                                        }
                                        'p' | 'P' => {
                                            *previewing = !*previewing;
                                            toggled_preview = true;
                                        }
                                        _ => {}
                                    }
                                }
                                if toggled_preview || (changed_opts && *previewing) {
                                    if *previewing {
                                        opt_preview_action = Some(Some((
                                            *preset,
                                            *mode,
                                            *clean_scans,
                                            *scan_mode,
                                            *grain_despeckle,
                                            *strip_font_hinting,
                                        )));
                                    } else {
                                        opt_preview_action = Some(None);
                                    }
                                }
                            }
                            InputMode::PrintPrompt {
                                copies,
                                range_input,
                                fit_to_page,
                                ..
                            } => {
                                for c in typed.chars() {
                                    match c {
                                        'f' | 'F' => {
                                            *fit_to_page = !*fit_to_page;
                                        }
                                        '+' | '=' | ']' => {
                                            *copies = (*copies + 1).min(99);
                                        }
                                        '[' => {
                                            *copies = copies.saturating_sub(1).max(1);
                                        }
                                        '-' => {
                                            if range_input.is_empty() {
                                                *copies = copies.saturating_sub(1).max(1);
                                            } else {
                                                range_input.push('-');
                                            }
                                        }
                                        _ if c.is_ascii_digit()
                                            || c == ','
                                            || c == ' '
                                            || c.eq_ignore_ascii_case(&'a')
                                            || c.eq_ignore_ascii_case(&'l') =>
                                        {
                                            range_input.push(c);
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            InputMode::ConfirmExternalUrl { .. }
                            | InputMode::SelectFormChoice { .. }
                            | InputMode::PdfLayersModal { .. }
                            | InputMode::Normal => {}
                        }
                        if let Some(action) = opt_preview_action {
                            match action {
                                Some((p, m, cs, sm, gd, sfh)) => {
                                    self.render_optimize_preview_current_page(p, m, cs, sm, gd, sfh);
                                }
                                None => {
                                    self.invalidate_page_caches();
                                }
                            }
                        }
                        if auto_submit_clear {
                            self.handle_prompt_submission();
                        } else {
                            self.update_title_bar();
                            self.request_redraw();
                        }
                    }
                }
            }
            return;
        }

        // 2. If Help Overlay is open, ONLY `Esc`, `?`, `/`, or `F1` closes it — never leak keys beneath it!
        if self.show_help_overlay {
            if matches!(
                logical_key,
                Key::Named(NamedKey::Escape) | Key::Named(NamedKey::F1)
            ) {
                self.show_help_overlay = false;
                self.request_redraw();
            } else if let Key::Character(ch) = &logical_key {
                if ch.as_str() == "?" || ch.as_str() == "/" {
                    self.show_help_overlay = false;
                    self.request_redraw();
                }
            }
            return;
        }

        // 2a. Open EPUB Aa curated OS Serif Font Dropdown keyboard navigation (Up/Down/Enter/Esc)
        if self.show_aa_popover && self.epub_font_dropdown.open {
            let cur = match &self.epub_prefs.font_choice {
                super::book_ui::EpubFontChoice::OsSerif(n) => n.clone(),
                _ => String::new(),
            };
            if let Some(picked) = self.epub_font_dropdown.handle_key_with_items(
                &logical_key,
                &cur,
                super::book_ui::curated_os_book_fonts(),
            ) {
                if let Some(chosen) = picked {
                    super::ui_draw::set_custom_os_font(Some(&chosen));
                    self.epub_prefs.font_choice = super::book_ui::EpubFontChoice::OsSerif(chosen);
                    self.md_layout = None;
                    self.mark_session_dirty();
                }
                self.request_redraw();
                return;
            }
        }

        // 2b. Markdown / LaTeX live editor (Split or Edit mode)
        if self.is_markdown_tab()
            && self.md_editor_mode != super::text_editor::MdEditorMode::Preview
            && self.open_menu.is_none()
            && !self.show_help_overlay
        {
            if self.handle_markdown_editor_key(&logical_key, text) {
                return;
            }
        }

        // 3. OS-native modifier shortcuts: Cmd/Ctrl + Z/C/F/G/P/S/W/0/+/-/Tab/1..9.
        // Any unrecognized Ctrl/Cmd or Alt+Character combo returns early so e.g. Ctrl+D NEVER triggers bare 'D' (Delete Page)!
        if self.cmd_or_ctrl_pressed {
            match &logical_key {
                Key::Named(NamedKey::Tab) => {
                    if self.tabs.len() > 1 {
                        if self.shift_pressed {
                            let prev = if self.active_tab == 0 {
                                self.tabs.len() - 1
                            } else {
                                self.active_tab - 1
                            };
                            self.switch_to_tab(prev);
                        } else {
                            self.cycle_next_tab();
                        }
                    }
                    return;
                }
                Key::Character(ch) => {
                    let s = ch.as_str();
                    if s.eq_ignore_ascii_case("z") {
                        if self.shift_pressed || s == "Z" {
                            self.perform_redo();
                        } else {
                            self.perform_undo();
                        }
                    } else if s.eq_ignore_ascii_case("y") {
                        self.perform_redo();
                    } else if s.eq_ignore_ascii_case("c") {
                        if self
                            .screen_capture
                            .as_ref()
                            .is_some_and(|st| !st.pixels.is_empty())
                        {
                            self.execute_screen_capture_pill_hit(
                                super::screen_capture::ScreenCapturePillHit::Copy,
                            );
                        } else {
                            self.copy_selected_text_to_clipboard();
                        }
                    } else if s.eq_ignore_ascii_case("f") {
                        if self.active_screen() == super::screen::ActiveScreen::Document {
                            self.open_find_ui();
                        }
                    } else if s.eq_ignore_ascii_case("g") {
                        if self.active_screen() == super::screen::ActiveScreen::Document {
                            if self.shift_pressed || s == "G" {
                                self.jump_to_prev_search_match();
                            } else {
                                self.jump_to_next_search_match();
                            }
                        }
                    } else if s.eq_ignore_ascii_case("p") {
                        if self.shift_pressed || s == "P" {
                            self.open_command_palette();
                        } else if self.active_screen() == super::screen::ActiveScreen::Document {
                            self.trigger_print();
                        }
                    } else if s.eq_ignore_ascii_case("s") {
                        if self.active_screen() == super::screen::ActiveScreen::Document {
                            if self.shift_pressed || s == "S" {
                                self.pending_dialog = Some(PendingDialog::SaveAs);
                            } else {
                                self.pending_dialog = Some(PendingDialog::Save);
                            }
                        }
                    } else if s.eq_ignore_ascii_case("d") {
                        self.open_favorites_modal();
                    } else if s.eq_ignore_ascii_case("o") {
                        if self.shift_pressed || s == "O" {
                            if self.active_screen() == super::screen::ActiveScreen::Document
                                && self.doc.is_some()
                            {
                                self.open_optimize_prompt();
                            }
                        } else {
                            self.pending_dialog = Some(PendingDialog::Open);
                        }
                    } else if s.eq_ignore_ascii_case("r") {
                        if self.active_screen() == super::screen::ActiveScreen::Document
                            && self.doc.is_some()
                            && !self.is_comic_tab()
                        {
                            let target_page = if self.view.view_mode == ViewMode::ThumbnailGrid {
                                self.grid.hovered_thumb.unwrap_or(self.view.current_page_index)
                            } else {
                                self.view.current_page_index
                            };
                            self.rotate_page_clockwise(target_page);
                        }
                    } else if s.eq_ignore_ascii_case("k") {
                        if self.shift_pressed || s == "K" {
                            if self.active_screen() == super::screen::ActiveScreen::Document
                                && self.doc.is_some()
                                && !self.is_comic_tab()
                            {
                                let target_page = if self.view.view_mode == ViewMode::ThumbnailGrid {
                                    self.grid.hovered_thumb.unwrap_or(self.view.current_page_index)
                                } else {
                                    self.view.current_page_index
                                };
                                self.convert_page_to_bw_in_place(target_page);
                            }
                        } else if !self.alt_pressed {
                            self.open_command_palette();
                        }
                    } else if s.eq_ignore_ascii_case("i") && (self.shift_pressed || s == "I") {
                        if self.active_screen() == super::screen::ActiveScreen::Document
                            && self.doc.is_some()
                            && !self.is_comic_tab()
                        {
                            self.insert_blank_page_after_current();
                        }
                    } else if s.eq_ignore_ascii_case("w") {
                        if self.active_screen() == super::screen::ActiveScreen::Document
                            && !self.tabs.is_empty()
                        {
                            let _ = self.request_close_action(
                                super::doc_props_modal::PendingCloseAction::CloseTab(self.active_tab),
                            );
                        }
                    } else if s == "0" {
                        self.reset_zoom();
                    } else if s == "+" || s == "=" {
                        self.zoom_by_step(1.25);
                    } else if s == "-" || s == "_" {
                        self.zoom_by_step(0.8);
                    } else if let Some(d) = s.chars().next().filter(|_| s.len() == 1).and_then(|c| c.to_digit(10)) {
                        if (1..=9).contains(&d) {
                            let target = (d as usize) - 1;
                            if target < self.tabs.len() {
                                self.switch_to_tab(target);
                            }
                        }
                    }
                    return;
                }
                _ => return,
            }
        }
        if self.alt_pressed && matches!(logical_key, Key::Character(_)) {
            return;
        }

        // Distinct EPUB sidebar TOC search bar capture when open
        if self.is_distinct_epub_mode()
            && self.show_bookmarks
            && self.book_toc_search.is_some()
            && !self.cmd_or_ctrl_pressed
        {
            match logical_key {
                Key::Named(NamedKey::Escape) => {
                    self.book_toc_search = None;
                    self.request_redraw();
                    return;
                }
                Key::Named(NamedKey::Backspace) => {
                    if let Some(ref mut q) = self.book_toc_search {
                        q.pop();
                    }
                    self.request_redraw();
                    return;
                }
                _ => {
                    if let Some(t) = text {
                        let clean: String = t.chars().filter(|c| !c.is_control()).collect();
                        if !clean.is_empty() {
                            if let Some(ref mut q) = self.book_toc_search {
                                q.push_str(&clean);
                            }
                            self.request_redraw();
                        }
                    }
                    return;
                }
            }
        }

        // 4. Normal Mode hotkeys
        if self.mouse_mode == MouseMode::EditObject
            && self.view.view_mode.is_page_view()
            && !self.alt_pressed
        {
            if self.ctrl_pressed {
                if let Key::Character(c) = &logical_key {
                    if c.eq_ignore_ascii_case("c") && self.object_editor_copy_selected() {
                        return;
                    }
                    if c.eq_ignore_ascii_case("v") && self.object_editor_paste() {
                        return;
                    }
                    if c.eq_ignore_ascii_case("d") && self.object_editor_duplicate_selected() {
                        return;
                    }
                }
            } else {
                let has_sel = self
                    .object_editor
                    .as_ref()
                    .is_some_and(|ed| ed.selected.is_some());
                let has_multi = self
                    .object_editor
                    .as_ref()
                    .is_some_and(|ed| ed.selected.is_some() && !ed.selected_extra.is_empty());
                match &logical_key {
                    Key::Named(NamedKey::Delete) | Key::Named(NamedKey::Backspace) if has_sel => {
                        if self.object_editor_delete_selected() {
                            self.update_title_bar();
                            self.request_redraw();
                        }
                        return;
                    }
                    Key::Named(NamedKey::ArrowLeft) if has_sel => {
                        let step = if self.shift_pressed { 10.0 } else { 1.0 };
                        if self.object_editor_nudge_selected(-step, 0.0) {
                            self.update_title_bar();
                            self.request_redraw();
                        }
                        return;
                    }
                    Key::Named(NamedKey::ArrowRight) if has_sel => {
                        let step = if self.shift_pressed { 10.0 } else { 1.0 };
                        if self.object_editor_nudge_selected(step, 0.0) {
                            self.update_title_bar();
                            self.request_redraw();
                        }
                        return;
                    }
                    Key::Named(NamedKey::ArrowUp) if has_sel => {
                        let step = if self.shift_pressed { 10.0 } else { 1.0 };
                        if self.object_editor_nudge_selected(0.0, step) {
                            self.update_title_bar();
                            self.request_redraw();
                        }
                        return;
                    }
                    Key::Named(NamedKey::ArrowDown) if has_sel => {
                        let step = if self.shift_pressed { 10.0 } else { 1.0 };
                        if self.object_editor_nudge_selected(0.0, -step) {
                            self.update_title_bar();
                            self.request_redraw();
                        }
                        return;
                    }
                    Key::Named(NamedKey::Enter) if has_sel => {
                        if self.object_editor_edit_selected_text() {
                            self.update_title_bar();
                            self.request_redraw();
                        }
                        return;
                    }
                    Key::Character(c) if has_sel && c.eq_ignore_ascii_case("e") => {
                        if self.object_editor_edit_selected_text() {
                            self.update_title_bar();
                            self.request_redraw();
                        }
                        return;
                    }
                    Key::Character(c) if has_sel && c.as_str() == "]" => {
                        if self.object_editor_bring_to_front() {
                            return;
                        }
                    }
                    Key::Character(c) if has_multi && c.eq_ignore_ascii_case("l") => {
                        if self.object_editor_align_selected(crate::page_edit::AlignKind::Left) {
                            return;
                        }
                    }
                    Key::Character(c) if has_multi && c.eq_ignore_ascii_case("c") => {
                        if self.object_editor_align_selected(crate::page_edit::AlignKind::CenterH) {
                            return;
                        }
                    }
                    Key::Character(c) if has_multi && c.eq_ignore_ascii_case("r") => {
                        if self.object_editor_align_selected(crate::page_edit::AlignKind::Right) {
                            return;
                        }
                    }
                    Key::Character(c) if has_multi && c.eq_ignore_ascii_case("t") => {
                        if self.object_editor_align_selected(crate::page_edit::AlignKind::Top) {
                            return;
                        }
                    }
                    Key::Character(c) if has_multi && c.eq_ignore_ascii_case("m") => {
                        if self.object_editor_align_selected(crate::page_edit::AlignKind::MiddleV) {
                            return;
                        }
                    }
                    Key::Character(c) if has_multi && c.eq_ignore_ascii_case("b") => {
                        if self.object_editor_align_selected(crate::page_edit::AlignKind::Bottom) {
                            return;
                        }
                    }
                    Key::Named(NamedKey::Escape) => {
                        if has_sel {
                            if let Some(ed) = self.object_editor.as_mut() {
                                ed.selected = None;
                                ed.selected_extra.clear();
                                ed.drag = None;
                            }
                            self.status_notice = Some(
                                "Deselected object. Click another object or press Esc again to exit Edit Page Objects."
                                    .to_string(),
                            );
                            self.update_title_bar();
                            self.request_redraw();
                        } else {
                            self.exit_object_edit_mode();
                        }
                        return;
                    }
                    _ => {}
                }
            }
        }

        match logical_key {
            Key::Named(NamedKey::Tab) => {
                if self.ctrl_pressed {
                    self.cycle_next_tab();
                } else {
                    self.toggle_view_mode();
                }
            }
            Key::Named(NamedKey::Enter) => {
                if self.view.view_mode == ViewMode::ThumbnailGrid {
                    self.toggle_view_mode();
                }
            }
            Key::Named(NamedKey::F1) => {
                self.show_help_overlay = !self.show_help_overlay;
                self.request_redraw();
            }
            Key::Named(NamedKey::F3) => {
                if self.shift_pressed {
                    self.jump_to_prev_search_match();
                } else {
                    self.jump_to_next_search_match();
                }
            }
            Key::Named(NamedKey::F5) => {
                if self.is_presentation {
                    self.exit_presentation_or_fullscreen();
                } else {
                    self.enter_presentation_mode();
                }
            }
            Key::Named(NamedKey::F11) => {
                self.toggle_fullscreen();
            }
            Key::Named(NamedKey::Escape) => {
                if self.screen_capture.is_some() || self.mouse_mode == MouseMode::ScreenCapture {
                    self.cancel_screen_capture();
                } else if self.app_menu_open {
                    self.app_menu_open = false;
                    self.request_redraw();
                } else if self.show_ui_scale_popover {
                    self.show_ui_scale_popover = false;
                    self.ui_scale_skin_dropdown_open = false;
                    self.request_redraw();
                } else if self.active_row2_popover.is_some() {
                    self.active_row2_popover = None;
                    self.request_redraw();
                } else if self.open_menu.is_some() {
                    self.open_menu = None;
                    self.request_redraw();
                } else if self.tab_context_menu.is_some() {
                    self.tab_context_menu = None;
                    self.request_redraw();
                } else if self.show_tab_list_popover {
                    self.show_tab_list_popover = false;
                    self.request_redraw();
                } else if self.grid.context_menu.is_some() {
                    self.grid.context_menu = None;
                    self.request_redraw();
                } else if self.annot_context_menu.is_some() {
                    self.annot_context_menu = None;
                    self.request_redraw();
                } else if self.show_aa_popover && self.epub_font_dropdown.open {
                    self.epub_font_dropdown.close();
                    self.request_redraw();
                } else if self.show_aa_popover || self.book_info_popover {
                    self.show_aa_popover = false;
                    self.epub_font_dropdown.close();
                    self.book_info_popover = false;
                    self.request_redraw();
                } else if self.epub_selection_drag.is_some() {
                    self.epub_selection_drag = None;
                    self.epub_selection_pill_rect = None;
                    self.request_redraw();
                } else if self.show_bookmark_format_overlay {
                    self.show_bookmark_format_overlay = false;
                    self.request_redraw();
                } else if self.show_reading_mode_popover {
                    self.show_reading_mode_popover = false;
                    self.request_redraw();
                } else if self.show_scroll_mode_popover {
                    self.show_scroll_mode_popover = false;
                    self.request_redraw();
                } else if self.show_notifications {
                    self.show_notifications = false;
                    self.request_redraw();
                } else if self.dragging_annotation.is_some() {
                    self.dragging_annotation = None;
                    self.request_redraw();
                } else if self.active_note_popover.is_some() {
                    self.active_note_popover = None;
                    self.request_redraw();
                } else if !self.grid.selected_thumbs.is_empty() {
                    self.grid.selected_thumbs.clear();
                    self.request_redraw();
                } else if self.show_help_overlay {
                    self.show_help_overlay = false;
                    self.request_redraw();
                } else if self.compare_mode.is_some() {
                    self.close_compare_mode();
                } else if self.deskew_bar.is_some() {
                    self.close_deskew_bar();
                } else if matches!(self.input_mode, InputMode::SearchText { .. }) {
                    self.input_mode = InputMode::Normal;
                    self.search.bar_focused = false;
                    self.cancel_incremental_search();
                    self.search.matches.clear();
                    self.md_search_matches.clear();
                    self.search.query.clear();
                    self.search.current_match = 0;
                    self.status_notice = Some("Closed Find bar & cleared search highlights".to_string());
                    self.update_title_bar();
                    self.request_redraw();
                } else if self.search.incremental.is_some() {
                    self.cancel_incremental_search();
                } else if !self.md_search_matches.is_empty() {
                    self.md_search_matches.clear();
                    self.search.query.clear();
                    self.search.current_match = 0;
                    self.status_notice = Some("Cleared text search highlights".to_string());
                    self.update_title_bar();
                    self.request_redraw();
                } else if self.batch_optimize.is_some() {
                    self.cancel_or_close_batch_optimize();
                } else if self.optimize_job.is_some() {
                    self.cancel_optimize_job();
                } else if self.ocr_job.is_some()
                    && matches!(self.inspector_panel, super::inspector::InspectorPanel::Ocr(_))
                {
                    if let Some(job) = self.ocr_job.take() {
                        job.request_cancel();
                        drop(job);
                        self.status_notice = Some("OCR cancelled".to_string());
                        self.request_redraw();
                    }
                } else if self.scrape_capture_is_active() {
                    if let super::inspector::InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                        st.capture_target = super::scrape_inspector::ScrapeCaptureTarget::None;
                    }
                    self.status_notice = Some("Stopped Data Scrape capture (press Esc again to close panel)".to_string());
                    self.request_redraw();
                } else if self.inspector_panel.is_open() {
                    self.close_inspector_panel();
                } else if self.print_job.is_some() {
                    self.cancel_print_job();
                } else if self.is_presentation || self.is_fullscreen {
                    self.exit_presentation_or_fullscreen();
                } else if !self.selected_text_rects.is_empty() {
                    self.clear_text_selection();
                    self.status_notice = Some("Cleared text selection".to_string());
                    self.update_title_bar();
                    self.request_redraw();
                } else if self.mouse_mode != MouseMode::Select {
                    self.mouse_mode = MouseMode::Select;
                    self.last_measurement = None;
                    self.pending_stamp_image = None;
                    self.pending_insert_image_path = None;
                    self.object_editor = None;
                    self.ink_stroke_screen_pts.clear();
                    self.status_notice =
                        Some("Returned to Mouse Mode: Select Text".to_string());
                    self.update_title_bar();
                    self.request_redraw();
                } else if self.view.view_mode == ViewMode::ThumbnailGrid {
                    self.toggle_view_mode();
                } else if self.view.view_mode == ViewMode::TextView {
                    let restore = if self.view.last_page_view_mode.is_page_view() {
                        self.view.last_page_view_mode
                    } else {
                        ViewMode::FitPage
                    };
                    self.set_view_mode(restore);
                }
            }
            Key::Named(NamedKey::Delete) => {
                if self.active_screen() != super::screen::ActiveScreen::Document {
                    return;
                }
                if self.shift_pressed && self.doc.is_some() && !self.is_comic_tab() {
                    self.delete_current_page();
                } else if self.show_bookmarks {
                    // If Bookmark Sidebar is open and a bookmark is selected, Delete removes it
                    if let Some(sel) = self.outline.selected_bookmark {
                        if sel < self.outline.bookmarks.len() {
                            if self.outline.bookmarks_truncated {
                                self.status_notice = Some(
                                    "Bookmark changes cannot be saved in this file (outline exceeds 4,000 entries)."
                                        .to_string(),
                                );
                                self.request_redraw();
                            } else {
                                self.push_metadata_undo_snapshot();
                                let removed = self.outline.bookmarks.remove(sel);
                                self.history.has_unsaved_edits = true;
                                if self.outline.bookmarks.is_empty() {
                                    self.outline.selected_bookmark = None;
                                } else if sel >= self.outline.bookmarks.len() {
                                    self.outline.selected_bookmark = Some(self.outline.bookmarks.len() - 1);
                                }
                                self.persist_bookmarks();
                                self.status_notice = Some(format!(
                                    "Deleted bookmark '{}' (Ctrl+Z to undo, S to save)",
                                    removed.title
                                ));
                                self.update_title_bar();
                                self.request_redraw();
                            }
                        }
                    }
                }
            }
            Key::Named(NamedKey::ArrowDown) => {
                if !self.scroll_or_turn_page_vertical(64.0) {
                    self.step_pages_forward();
                }
            }
            Key::Named(NamedKey::ArrowUp) => {
                if !self.scroll_or_turn_page_vertical(-64.0) {
                    self.step_pages_backward();
                }
            }
            Key::Named(NamedKey::ArrowRight) => {
                if self.alt_pressed {
                    self.navigate_forward();
                } else if self.is_comic_tab() {
                    if !self.pan_horizontal(64.0) {
                        let delta = if self.comic.prefs.rtl_manga { -1 } else { 1 };
                        self.comic_step_page(delta);
                    }
                } else if self.is_markdown_tab() {
                    let step = self.window.as_ref().map(|w| (w.inner_size().height as f32 * 0.80).max(240.0)).unwrap_or(480.0);
                    self.scroll_or_turn_page_vertical(step);
                } else if !self.pan_horizontal(64.0) {
                    self.step_pages_forward();
                }
            }
            Key::Named(NamedKey::PageDown) | Key::Named(NamedKey::Space) => {
                if self.is_comic_tab() {
                    if self.comic.prefs.layout_mode == ComicLayoutMode::VerticalStrip {
                        let step = self.window.as_ref().map(|w| (w.inner_size().height as f32 * 0.80).max(240.0)).unwrap_or(480.0);
                        self.scroll_or_turn_page_vertical(step);
                    } else {
                        self.comic_step_page(1);
                    }
                } else if self.is_markdown_tab() {
                    let step = self.window.as_ref().map(|w| (w.inner_size().height as f32 * 0.80).max(240.0)).unwrap_or(480.0);
                    self.scroll_or_turn_page_vertical(step);
                } else {
                    self.step_pages_forward();
                }
            }
            Key::Named(NamedKey::ArrowLeft) => {
                if self.alt_pressed {
                    self.navigate_back();
                } else if self.is_comic_tab() {
                    if !self.pan_horizontal(-64.0) {
                        let delta = if self.comic.prefs.rtl_manga { 1 } else { -1 };
                        self.comic_step_page(delta);
                    }
                } else if self.is_markdown_tab() {
                    let step = self.window.as_ref().map(|w| (w.inner_size().height as f32 * 0.80).max(240.0)).unwrap_or(480.0);
                    self.scroll_or_turn_page_vertical(-step);
                } else if !self.pan_horizontal(-64.0) {
                    self.step_pages_backward();
                }
            }
            Key::Named(NamedKey::PageUp) => {
                if self.is_comic_tab() {
                    if self.comic.prefs.layout_mode == ComicLayoutMode::VerticalStrip {
                        let step = self.window.as_ref().map(|w| (w.inner_size().height as f32 * 0.80).max(240.0)).unwrap_or(480.0);
                        self.scroll_or_turn_page_vertical(-step);
                    } else {
                        self.comic_step_page(-1);
                    }
                } else if self.is_markdown_tab() {
                    let step = self.window.as_ref().map(|w| (w.inner_size().height as f32 * 0.80).max(240.0)).unwrap_or(480.0);
                    self.scroll_or_turn_page_vertical(-step);
                } else {
                    self.step_pages_backward();
                }
            }
            Key::Named(NamedKey::Home) => {
                if self.is_comic_tab() {
                    self.view.current_page_index = 0;
                    self.view.scroll_y = 0.0;
                    self.view.pan_x = 0.0;
                    self.update_title_bar();
                    self.request_redraw();
                } else if self.is_markdown_tab() {
                    self.view.scroll_y = 0.0;
                    self.request_redraw();
                } else {
                    self.navigate_to_page(0);
                }
            }
            Key::Named(NamedKey::End) => {
                if self.is_comic_tab() {
                    let total = self.total_pages();
                    if total > 0 {
                        self.view.current_page_index = total - 1;
                    }
                    if self.comic.prefs.layout_mode == ComicLayoutMode::VerticalStrip {
                        if let Some(w) = self.window.as_ref() {
                            let sz = w.inner_size();
                            let sf = self.effective_scale_factor(w.scale_factor());
                            let cw = sz.width.saturating_sub(self.sidebar_width_px(sf)).max(1);
                            let ch = sz.height.saturating_sub(self.top_bars_height_px(sf) + self.status_bar_height_px(sf)).max(1);
                            self.view.scroll_y = self.comic_max_scroll_y(cw, ch, sf);
                        }
                    } else {
                        self.view.scroll_y = 0.0;
                    }
                    self.view.pan_x = 0.0;
                    self.update_title_bar();
                    self.request_redraw();
                } else if self.is_markdown_tab() {
                    if let Some(w) = self.window.as_ref() {
                        let sz = w.inner_size();
                        let sf = self.effective_scale_factor(w.scale_factor());
                        let canvas_h = sz.height.saturating_sub(self.top_bars_height_px(sf) + self.status_bar_height_px(sf));
                        self.view.scroll_y = self.md_max_scroll_y(canvas_h, sf);
                        self.request_redraw();
                    }
                } else {
                    let total = self.total_pages();
                    if total > 0 {
                        self.navigate_to_page(total - 1);
                    }
                }
            }
            Key::Character(ch) => {
                let s = ch.as_str();
                if self.is_comic_tab() {
                    if s == "?" || s == "/" {
                        self.show_help_overlay = !self.show_help_overlay;
                        self.request_redraw();
                    } else if s.eq_ignore_ascii_case("r") {
                        self.comic.prefs.rtl_manga = !self.comic.prefs.rtl_manga;
                        self.mark_session_dirty();
                        self.status_notice = Some(if self.comic.prefs.rtl_manga {
                            "Comic Reading Direction: Right-to-Left (Manga)".to_string()
                        } else {
                            "Comic Reading Direction: Left-to-Right".to_string()
                        });
                        self.update_title_bar();
                        self.request_redraw();
                    } else if s.eq_ignore_ascii_case("d") {
                        self.comic.prefs.layout_mode = if self.comic.prefs.layout_mode == ComicLayoutMode::TwoPageSpread {
                            ComicLayoutMode::SinglePage
                        } else {
                            ComicLayoutMode::TwoPageSpread
                        };
                        self.view.scroll_y = 0.0;
                        self.view.pan_x = 0.0;
                        self.mark_session_dirty();
                        self.status_notice = Some(format!("Comic Layout: {}", self.comic.prefs.layout_mode.label()));
                        self.update_title_bar();
                        self.request_redraw();
                    } else if s.eq_ignore_ascii_case("f") {
                        self.comic.prefs.fit_mode = ComicFitMode::FitPage;
                        self.view.zoom_level = 1.0;
                        self.view.scroll_y = 0.0;
                        self.view.pan_x = 0.0;
                        self.mark_session_dirty();
                        self.status_notice = Some("Comic Fit: Fit Page".to_string());
                        self.update_title_bar();
                        self.request_redraw();
                    } else if s.eq_ignore_ascii_case("w") {
                        self.comic.prefs.fit_mode = ComicFitMode::FitWidth;
                        self.view.zoom_level = 1.0;
                        self.view.scroll_y = 0.0;
                        self.view.pan_x = 0.0;
                        self.mark_session_dirty();
                        self.status_notice = Some("Comic Fit: Fit Width".to_string());
                        self.update_title_bar();
                        self.request_redraw();
                    } else if s.eq_ignore_ascii_case("b") {
                        self.show_bookmarks = !self.show_bookmarks;
                        self.status_notice = Some(if self.show_bookmarks {
                            "Page Thumbnails Sidebar ON".to_string()
                        } else {
                            "Page Thumbnails Sidebar OFF".to_string()
                        });
                        self.update_title_bar();
                        self.request_redraw();
                    } else if s.eq_ignore_ascii_case("v") {
                        self.set_reading_filter(self.reading_filter.next());
                    } else if s.eq_ignore_ascii_case("u") {
                        self.toggle_comic_crisp_upscale();
                    } else if s == "+" || s == "=" {
                        self.zoom_by_step(1.25);
                    } else if s == "-" || s == "_" {
                        self.zoom_by_step(0.8);
                    } else if s == "0" {
                        self.reset_zoom();
                    } else if s.eq_ignore_ascii_case("g") {
                        self.input_mode = InputMode::JumpToPage { input: String::new() };
                        self.status_notice = None;
                        self.update_title_bar();
                        self.request_redraw();
                    } else if s.chars().all(|c| c.is_ascii_digit()) && !s.is_empty() {
                        self.input_mode = InputMode::JumpToPage { input: s.to_string() };
                        self.status_notice = None;
                        self.update_title_bar();
                        self.request_redraw();
                    } else if s.eq_ignore_ascii_case("o") {
                        self.pending_dialog = Some(PendingDialog::Open);
                    }
                    return;
                }
                if s == "?" || s == "/" {
                    self.show_help_overlay = !self.show_help_overlay;
                    self.request_redraw();
                } else if self.active_screen() != super::screen::ActiveScreen::Document {
                    if s.eq_ignore_ascii_case("o") {
                        self.pending_dialog = Some(PendingDialog::Open);
                    } else if s.eq_ignore_ascii_case("v") {
                        self.set_reading_filter(self.reading_filter.next());
                    }
                } else if s == "1" {
                    self.set_view_mode(ViewMode::FitPage);
                } else if s == "2" {
                    self.set_view_mode(ViewMode::FitWidth);
                } else if s == "3" {
                    self.set_view_mode(ViewMode::FitTextWidth);
                } else if s == "4" {
                    self.set_view_mode(ViewMode::TwoPageSpread);
                } else if s == "5" {
                    self.set_scroll_mode(self.effective_scroll_mode().next());
                } else if s.eq_ignore_ascii_case("t") {
                    if self.view.view_mode == ViewMode::TextView {
                        let restore = if self.view.last_page_view_mode.is_page_view() {
                            self.view.last_page_view_mode
                        } else {
                            ViewMode::FitPage
                        };
                        self.set_view_mode(restore);
                    } else {
                        self.set_view_mode(ViewMode::TextView);
                    }
                } else if s.eq_ignore_ascii_case("v") {
                    self.set_reading_filter(self.reading_filter.next());
                } else if s.eq_ignore_ascii_case("p") {
                    self.open_stamp_manager_modal();
                } else if s.eq_ignore_ascii_case("u") {
                    self.flatten_and_unlock_current_pdf();
                } else if s.eq_ignore_ascii_case("b") {
                    self.show_bookmarks = !self.show_bookmarks;
                    self.invalidate_page_caches();
                    self.status_notice = Some(if self.show_bookmarks {
                        "Bookmarks Sidebar ON ('A' Add, 'L' Import .txt, 'E' Edit, Del Remove)"
                            .to_string()
                    } else {
                        "Bookmarks Sidebar OFF".to_string()
                    });
                    self.update_title_bar();
                    self.request_redraw();
                } else if s.eq_ignore_ascii_case("l") {
                    self.pending_dialog = Some(PendingDialog::ImportBookmarksTxt);
                } else if s == "+" || s == "=" {
                    self.zoom_by_step(1.25);
                } else if s == "-" || s == "_" {
                    self.zoom_by_step(0.8);
                } else if s == "0" {
                    self.reset_zoom();
                } else if s.eq_ignore_ascii_case("a") && self.show_bookmarks {
                    self.input_mode = InputMode::AddBookmark {
                        title_input: String::new(),
                    };
                    self.status_notice = None;
                    self.update_title_bar();
                    self.request_redraw();
                } else if s.eq_ignore_ascii_case("e") && self.show_bookmarks {
                    if let Some(sel) = self.outline.selected_bookmark {
                        if let Some(bm) = self.outline.bookmarks.get(sel) {
                            self.input_mode = InputMode::EditBookmark {
                                bookmark_idx: sel,
                                title_input: bm.title.clone(),
                            };
                            self.status_notice = None;
                            self.update_title_bar();
                            self.request_redraw();
                        }
                    }
                } else if s.eq_ignore_ascii_case("g") {
                    self.input_mode = InputMode::JumpToPage {
                        input: String::new(),
                    };
                    self.status_notice = None;
                    self.update_title_bar();
                    self.request_redraw();
                } else if s.chars().all(|c| c.is_ascii_digit()) && !s.is_empty() {
                    self.input_mode = InputMode::JumpToPage {
                        input: s.to_string(),
                    };
                    self.status_notice = None;
                    self.update_title_bar();
                    self.request_redraw();
                } else if s.eq_ignore_ascii_case("n") {
                    self.open_page_number_modal();
                } else if s.eq_ignore_ascii_case("h") || s.eq_ignore_ascii_case("c") {
                    self.open_header_footer_modal();
                } else if s.eq_ignore_ascii_case("w") {
                    self.open_watermark_modal();
                    self.status_notice = None;
                    self.update_title_bar();
                    self.request_redraw();
                } else if s.eq_ignore_ascii_case("x") {
                    self.input_mode = InputMode::SplitRange {
                        input: String::new(),
                    };
                    self.status_notice = None;
                    self.update_title_bar();
                    self.request_redraw();
                } else if s.eq_ignore_ascii_case("m") {
                    if self.shift_pressed || s == "M" {
                        self.pending_dialog = Some(PendingDialog::CombineMultiple);
                    } else {
                        self.pending_dialog = Some(PendingDialog::Merge);
                    }
                } else if s.eq_ignore_ascii_case("o") {
                    self.pending_dialog = Some(PendingDialog::Open);
                } else if s.eq_ignore_ascii_case("s") {
                    self.pending_dialog = Some(PendingDialog::Save);
                }
            }
            _ => {}
        }
    }

    fn spawn_editor_popout(&mut self, event_loop: &ActiveEventLoop) {
        if !matches!(self.active_doc_kind(), super::theme::DocKind::Markdown | super::theme::DocKind::LaTeX) {
            return;
        }
        if let Some(ref pop) = self.editor_popout {
            pop.window.focus_window();
            return;
        }
        let Some(ref ctx) = self.context else {
            return;
        };
        let fname = self.filename_display();
        let icon = crate::app_icon::build_window_icon();
        #[allow(unused_mut)]
        let mut win_attrs = Window::default_attributes()
            .with_title(format!("MicroPDF Editor — {fname}"))
            .with_inner_size(LogicalSize::new(760.0, 860.0))
            .with_window_icon(icon.clone());
        #[cfg(target_os = "windows")]
        {
            use winit::platform::windows::WindowAttributesExtWindows;
            win_attrs = win_attrs.with_taskbar_icon(icon);
        }
        let Ok(raw_win) = event_loop.create_window(win_attrs) else {
            return;
        };
        let pop_win = Rc::new(raw_win);
        let Ok(surface) = Surface::new(ctx, pop_win.clone()) else {
            return;
        };
        self.ensure_md_editor_initialized();
        self.md_editor_mode = super::text_editor::MdEditorMode::Preview;
        self.md_layout = None;
        self.editor_popout = Some(EditorPopoutWindow {
            surface: Some(surface),
            window: pop_win,
            cursor_pos: (0.0, 0.0),
            hovered_action: None,
            hovered_scrollbar: false,
            shift_pressed: self.shift_pressed,
            ctrl_pressed: self.ctrl_pressed,
            cmd_or_ctrl_pressed: self.cmd_or_ctrl_pressed,
            alt_pressed: self.alt_pressed,
        });
        self.request_redraw();
    }

    fn handle_popout_window_event(&mut self, event: WindowEvent) {
        let Some(pop_win) = self.editor_popout.as_ref().map(|p| p.window.clone()) else {
            return;
        };
        let sz = pop_win.inner_size();
        let pop_w = sz.width.max(1);
        let pop_h = sz.height.max(1);
        let sf = self.effective_scale_factor(pop_win.scale_factor());
        let hdr_h = super::text_editor::editor_header_height_px(sf).min(pop_h.saturating_sub(24));
        let ey = hdr_h as i32;
        let eh = pop_h.saturating_sub(hdr_h);

        match event {
            WindowEvent::CloseRequested => {
                self.close_editor_popout(true);
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                pop_win.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                let _ = self.render_editor_popout();
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                let st = modifiers.state();
                self.shift_pressed = st.shift_key();
                self.ctrl_pressed = st.control_key();
                self.alt_pressed = st.alt_key();
                self.cmd_or_ctrl_pressed = st.super_key() || st.control_key();
                if let Some(ref mut pop) = self.editor_popout {
                    pop.shift_pressed = self.shift_pressed;
                    pop.ctrl_pressed = self.ctrl_pressed;
                    pop.cmd_or_ctrl_pressed = self.cmd_or_ctrl_pressed;
                    pop.alt_pressed = self.alt_pressed;
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                if let Some(ref mut pop) = self.editor_popout {
                    pop.cursor_pos = (position.x, position.y);
                }
                if self.md_editor.as_ref().is_some_and(|e| e.scrollbar_drag) {
                    let zoom = self.view.zoom_level;
                    if let Some(ref mut ed) = self.md_editor {
                        ed.scroll_to_scrollbar_y(position.y, 0, ey, pop_w, eh, sf, zoom);
                    }
                    pop_win.request_redraw();
                    return;
                }
                if self.md_editor.as_ref().is_some_and(|e| e.dragging) {
                    let zoom = self.view.zoom_level;
                    if let Some(ref mut ed) = self.md_editor {
                        ed.cursor = ed.hit_pos(position.x.round() as i32, position.y.round() as i32, 0, ey, pop_w, sf, zoom);
                    }
                    pop_win.request_redraw();
                    return;
                }
                let syntax = self.active_editor_syntax();
                let new_hov = super::text_editor::hit_test_editor_header(
                    position.x,
                    position.y,
                    0,
                    0,
                    pop_w,
                    hdr_h,
                    syntax,
                    self.md_editor_mode,
                    true,
                    sf,
                );
                let px = position.x.round() as i32;
                let py = position.y.round() as i32;
                let on_sb = py >= ey
                    && self
                        .md_editor
                        .as_mut()
                        .is_some_and(|ed| ed.hit_scrollbar(px, py, 0, ey, pop_w, eh, sf, self.view.zoom_level));
                let mut changed = false;
                if let Some(ref mut pop) = self.editor_popout {
                    if pop.hovered_action != new_hov || pop.hovered_scrollbar != on_sb {
                        pop.hovered_action = new_hov;
                        pop.hovered_scrollbar = on_sb;
                        changed = true;
                    }
                }
                pop_win.set_cursor(if new_hov.is_some() {
                    CursorIcon::Pointer
                } else if py >= ey && !on_sb {
                    CursorIcon::Text
                } else {
                    CursorIcon::Default
                });
                if changed {
                    pop_win.request_redraw();
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if state == ElementState::Released && button == MouseButton::Left {
                    if let Some(ref mut ed) = self.md_editor {
                        if ed.dragging || ed.scrollbar_drag {
                            ed.dragging = false;
                            ed.scrollbar_drag = false;
                            pop_win.request_redraw();
                            return;
                        }
                    }
                }
                if state == ElementState::Pressed && button == MouseButton::Left {
                    let (mx, my) = self.editor_popout.as_ref().map(|p| p.cursor_pos).unwrap_or((0.0, 0.0));
                    let syntax = self.active_editor_syntax();
                    if let Some(act) = super::text_editor::hit_test_editor_header(
                        mx,
                        my,
                        0,
                        0,
                        pop_w,
                        hdr_h,
                        syntax,
                        self.md_editor_mode,
                        true,
                        sf,
                    ) {
                        self.handle_editor_bar_action(act, pop_w, eh as f32, sf);
                        return;
                    }
                    let px = mx.round() as i32;
                    let py = my.round() as i32;
                    if py >= ey {
                        self.ensure_md_editor_initialized();
                        let shift = self.shift_pressed;
                        let zoom = self.view.zoom_level;
                        if let Some(ref mut ed) = self.md_editor {
                            if ed.hit_scrollbar(px, py, 0, ey, pop_w, eh, sf, zoom) {
                                ed.scrollbar_drag = true;
                                ed.scroll_to_scrollbar_y(my, 0, ey, pop_w, eh, sf, zoom);
                            } else {
                                let old = ed.cursor;
                                let pos = ed.hit_pos(px, py, 0, ey, pop_w, sf, zoom);
                                ed.cursor = pos;
                                ed.sel_anchor = if shift { ed.sel_anchor.or(Some(old)) } else { Some(pos) };
                                ed.dragging = true;
                            }
                        }
                        pop_win.request_redraw();
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let dy = match delta {
                    winit::event::MouseScrollDelta::LineDelta(_, y) => y * 48.0,
                    winit::event::MouseScrollDelta::PixelDelta(p) => p.y as f32,
                };
                self.ensure_md_editor_initialized();
                let zoom = self.view.zoom_level;
                if let Some(ref mut ed) = self.md_editor {
                    let max_s = ed.max_scroll_y(pop_w, eh as f32, sf, zoom);
                    ed.scroll_y = (ed.scroll_y - dy).clamp(0.0, max_s);
                    pop_win.request_redraw();
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state == ElementState::Pressed {
                    let _ = self.handle_markdown_editor_key(&event.logical_key, event.text.as_deref());
                }
            }
            _ => {}
        }
    }

    /// Returns the window edge/corner `ResizeDirection` if `(mx, my)` is within the outer
    /// resize border of a non-maximized borderless window (Windows/Linux).
    pub(super) fn window_resize_direction_at_edge(
        &self,
        mx: f64,
        my: f64,
        win_w: u32,
        win_h: u32,
        sf: f64,
    ) -> Option<winit::window::ResizeDirection> {
        use winit::window::ResizeDirection;
        if !self.uses_custom_titlebar_controls() {
            return None;
        }
        if self.window.as_ref().is_some_and(|w| w.is_maximized()) {
            return None;
        }
        let b = (5.0 * sf).max(4.0);
        let w = win_w as f64;
        let h = win_h as f64;
        if w < b * 4.0 || h < b * 4.0 {
            return None;
        }
        let left = mx < b;
        let right = mx >= w - b;
        let top = my < b;
        let bottom = my >= h - b;
        match (left, right, top, bottom) {
            (true, _, true, _) => Some(ResizeDirection::NorthWest),
            (_, true, true, _) => Some(ResizeDirection::NorthEast),
            (true, _, _, true) => Some(ResizeDirection::SouthWest),
            (_, true, _, true) => Some(ResizeDirection::SouthEast),
            (_, _, true, _) => Some(ResizeDirection::North),
            (_, _, _, true) => Some(ResizeDirection::South),
            (true, _, _, _) => Some(ResizeDirection::West),
            (_, true, _, _) => Some(ResizeDirection::East),
            _ => None,
        }
    }
}

impl<'a> ApplicationHandler<super::a11y::AppUserEvent> for PdfViewerApp<'a> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_none() {
            let icon = crate::app_icon::build_window_icon();
            #[allow(unused_mut)]
            let mut win_attrs = Window::default_attributes()
                .with_title("MicroPDF")
                .with_inner_size(LogicalSize::new(1024.0, 1080.0))
                .with_maximized(true)
                .with_visible(false)
                .with_window_icon(icon.clone());
            #[cfg(not(target_os = "macos"))]
            {
                win_attrs = win_attrs.with_decorations(false);
            }
            #[cfg(target_os = "windows")]
            {
                use winit::platform::windows::WindowAttributesExtWindows;
                win_attrs = win_attrs.with_taskbar_icon(icon);
            }
            #[cfg(target_os = "macos")]
            {
                use winit::platform::macos::WindowAttributesExtMacOS;
                win_attrs = win_attrs
                    .with_titlebar_transparent(true)
                    .with_fullsize_content_view(true)
                    .with_title_hidden(true);
            }

            let window = Rc::new(
                event_loop
                    .create_window(win_attrs)
                    .expect("Failed to create winit window"),
            );
            // AccessKit requires the adapter to be created before the window is shown.
            if let Some(proxy) = self.event_loop_proxy.clone() {
                let adapter = accesskit_winit::Adapter::with_event_loop_proxy(
                    event_loop,
                    window.as_ref(),
                    proxy,
                );
                self.a11y_adapter = Some(adapter);
            }
            super::bring_window_to_foreground(&window);

            let context =
                SoftContext::new(window.clone()).expect("Failed to create softbuffer context");
            let surface = Surface::new(&context, window.clone())
                .expect("Failed to create softbuffer surface");

            self.window = Some(window);
            self.context = Some(context);
            self.surface = Some(surface);
            self.update_title_bar();
            self.request_redraw();
        }
    }

    fn user_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        event: super::a11y::AppUserEvent,
    ) {
        match event {
            super::a11y::AppUserEvent::Wake => {
                self.poll_single_instance_listener();
                self.poll_background_jobs();
                self.request_redraw();
            }
            super::a11y::AppUserEvent::AccessKit(ak_ev) => {
                if self.window.as_ref().is_some_and(|w| w.id() == ak_ev.window_id) {
                    match ak_ev.window_event {
                        accesskit_winit::WindowEvent::InitialTreeRequested => {
                            self.a11y_active = true;
                            self.push_a11y_tree_update();
                        }
                        accesskit_winit::WindowEvent::ActionRequested(req) => {
                            super::a11y::handle_accessibility_action(self, req);
                            self.push_a11y_tree_update();
                            self.request_redraw();
                        }
                        accesskit_winit::WindowEvent::AccessibilityDeactivated => {
                            self.a11y_active = false;
                        }
                    }
                }
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        event_loop.set_control_flow(winit::event_loop::ControlFlow::Wait);
        self.poll_single_instance_listener();
        self.poll_background_jobs();
        if self.pending_app_exit {
            if self.pending_save_jobs > 0 {
                self.status_notice = Some("Saving before exit...".to_string());
                event_loop.set_control_flow(winit::event_loop::ControlFlow::WaitUntil(
                    std::time::Instant::now() + std::time::Duration::from_millis(50),
                ));
                self.request_redraw();
                return;
            }
            if !self.confirmed_discard_exit && self.has_any_dirty_tab() {
                self.pending_app_exit = false;
                if !self.request_close_action(super::doc_props_modal::PendingCloseAction::ExitApp) {
                    return;
                }
            }
            self.flush_dirty_session_ini();
            self.close_editor_popout(false);
            self.invalidate_page_caches();
            self.grid.thumbnail_cache.clear();
            self.tabs.clear();
            crate::recovery::clear_session_recovery_snapshots(
                &self.recovery_dir,
                &self.recovery_session_id,
            );
            self.doc = None;
            self.a11y_adapter = None;
            self.surface = None;
            self.context = None;
            self.window = None;
            event_loop.exit();
            return;
        }
        self.poll_auto_reload_if_due();
        self.poll_crash_recovery_autosave_if_due();
        self.flush_dirty_session_ini_if_due();
        if self.crash_recovery_enabled && self.has_any_dirty_tab() {
            let next_autosave = self.last_recovery_autosave
                + std::time::Duration::from_secs(crate::recovery::AUTOSAVE_INTERVAL_SECS);
            event_loop.set_control_flow(winit::event_loop::ControlFlow::WaitUntil(next_autosave));
        }
        if self.optimize_job.is_some() {
            let still_running = self.step_optimize_job();
            if still_running {
                event_loop.set_control_flow(winit::event_loop::ControlFlow::Poll);
            }
        }
        let batch_running = self
            .batch_optimize
            .as_ref()
            .is_some_and(|bm| bm.runner.is_some());
        if batch_running && self.step_batch_optimize() {
            event_loop.set_control_flow(winit::event_loop::ControlFlow::Poll);
        }
        // One printed page per iteration while a print job runs.
        let printing = self.print_job.is_some() && self.step_print_job();
        if printing {
            event_loop.set_control_flow(winit::event_loop::ControlFlow::Poll);
        }
        let sending_to_lp = self.lp_job.is_some() && self.poll_lp_job();
        let running_ocr = self.ocr_job.is_some() && self.step_ocr_job();
        if (self.showing_today_tab && self.vault.unlocked) || self.today.pomodoro_running {
            self.tick_today_timers();
        }
        if self.search.incremental.is_some() {
            let still_searching = self.step_incremental_search(Duration::from_millis(8));
            if still_searching {
                event_loop.set_control_flow(winit::event_loop::ControlFlow::Poll);
            }
        } else if let Some(ref anim) = self.page_turn_anim {
            let elapsed_ms = anim.started_at.elapsed().as_millis() as u32;
            if u64::from(elapsed_ms) >= anim.duration_ms.max(1) {
                self.page_turn_anim = None;
                self.request_redraw();
            } else {
                self.request_redraw();
                event_loop.set_control_flow(winit::event_loop::ControlFlow::WaitUntil(
                    Instant::now() + Duration::from_millis(16),
                ));
            }
        } else if (sending_to_lp || running_ocr) && self.optimize_job.is_none() && !printing {
            // `lp` or OCR sidecar is still running: check it again soon.
            event_loop.set_control_flow(winit::event_loop::ControlFlow::WaitUntil(
                Instant::now() + Duration::from_millis(50),
            ));
        } else if self.optimize_job.is_none()
            && !printing
            && ((self.showing_today_tab && self.vault.unlocked)
                || self.today.pomodoro_running
                || self.session_dirty_at.is_some()
                || (self.window_focused && self.has_any_document()))
        {
            event_loop.set_control_flow(winit::event_loop::ControlFlow::WaitUntil(
                Instant::now() + Duration::from_millis(1000),
            ));
        }

        if self.pending_open_editor_popout {
            self.pending_open_editor_popout = false;
            self.spawn_editor_popout(event_loop);
        }

        if let Some(dialog) = self.pending_dialog.take() {
            match dialog {
                PendingDialog::Open => self.open_file_dialog(),
                PendingDialog::Save => self.save_file_dialog(),
                PendingDialog::SaveAs => self.save_as_file_dialog(),
                PendingDialog::Merge => self.merge_pdf_dialog(),
                PendingDialog::CombineMultiple => self.open_combine_modal(),
                PendingDialog::CombineAddFiles => self.combine_add_files_dialog(),
                PendingDialog::PickImagesForPdf => self.pick_images_for_pdf_dialog(),
                PendingDialog::PickComparePdf => self.pick_compare_pdf_dialog(),
                PendingDialog::ExportPagesAsImagesDir => self.export_pages_as_images_dir_dialog(),
                PendingDialog::SplitSinglePagesDir => self.execute_split_single_pages_dialog(),
                PendingDialog::ExportMarkdown => self.export_markdown_dialog(),
                PendingDialog::ExportLatex => self.export_latex_dialog(),
                PendingDialog::ExportDocx => self.export_docx_dialog(),
                PendingDialog::ExportXlsx => self.export_xlsx_dialog(),
                PendingDialog::ExportMdPdf => self.run_markdown_pdf_export(),
                PendingDialog::ExportMdDocx => self.run_markdown_docx_export(),
                PendingDialog::ExportEpub => self.export_epub_dialog(),
                PendingDialog::ExportMdEpub => self.run_markdown_epub_export(),
                PendingDialog::PickStampImage => self.pick_stamp_image_dialog(),
                PendingDialog::ImportStampAssetPng => self.import_stamp_asset_png_dialog(),
                PendingDialog::Split(spec) => self.execute_split_range(&spec),
                PendingDialog::ExtractSelectedPages(pages) => {
                    self.extract_selected_pages_dialog(&pages)
                }
                PendingDialog::ImportBookmarksTxt => self.import_bookmarks_txt_dialog(),
                PendingDialog::ExportBookmarksTxt => self.export_bookmarks_txt_dialog(),
                PendingDialog::SaveBookmarkSampleTxt => self.save_bookmark_sample_txt_dialog(),
                PendingDialog::SaveUserGuideTxt => self.save_user_guide_txt_dialog(),
                PendingDialog::AddFavoriteFile => self.add_favorite_file_dialog(),
                PendingDialog::NewMarkdownFile => self.create_new_markdown_file_dialog(),
                PendingDialog::NewLatexFile => self.create_new_latex_file_dialog(),
                PendingDialog::ImportScrapeBook => {
                    if let Some(path) = rfd::FileDialog::new()
                        .set_title("Import Recipe Book (.json)")
                        .add_filter("MicroPDF Recipe Book", &["json"])
                        .pick_file()
                    {
                        self.import_scrape_book_from_path(&path);
                    }
                }
                PendingDialog::ExportScrapeBook => {
                    let default_name = match &self.inspector_panel {
                        super::inspector::InspectorPanel::Scrape(st) => {
                            crate::scrape::sanitize_recipe_filename(&st.book.name)
                        }
                        _ => "recipe_book.json".to_string(),
                    };
                    if let Some(path) = rfd::FileDialog::new()
                        .set_title("Export Recipe Book (.json)")
                        .add_filter("MicroPDF Recipe Book", &["json"])
                        .set_file_name(&default_name)
                        .save_file()
                    {
                        self.export_scrape_book_to_path(&path);
                    }
                }
                PendingDialog::ScrapeBatchPdfs => {
                    if let Some(paths) = rfd::FileDialog::new()
                        .set_title("Select PDFs to Run Recipe Book On")
                        .add_filter("PDF Documents", &["pdf"])
                        .pick_files()
                    {
                        self.run_scrape_on_batch_pdfs(paths);
                    }
                }
                PendingDialog::ExportScrapeXlsx => {
                    let default_name = match &self.inspector_panel {
                        super::inspector::InspectorPanel::Scrape(st) => {
                            format!("{}.xlsx", crate::scrape::sanitize_recipe_filename(&st.book.name).trim_end_matches(".json"))
                        }
                        _ => "data_scrape.xlsx".to_string(),
                    };
                    if let Some(path) = rfd::FileDialog::new()
                        .set_title("Export Scraped Data to Excel (.xlsx)")
                        .add_filter("Excel Workbook", &["xlsx"])
                        .set_file_name(&default_name)
                        .save_file()
                    {
                        self.export_scrape_xlsx_to_path(&path);
                    }
                }
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        if self.editor_popout.as_ref().is_some_and(|p| p.window.id() == window_id) {
            self.handle_popout_window_event(event);
            return;
        }
        if let (Some(adapter), Some(win)) = (self.a11y_adapter.as_mut(), self.window.as_ref()) {
            adapter.process_event(win.as_ref(), &event);
        }
        match event {
            WindowEvent::CloseRequested => {
                if self.request_close_action(super::doc_props_modal::PendingCloseAction::ExitApp) {
                    if self.pending_save_jobs > 0 {
                        self.pending_app_exit = true;
                        self.status_notice = Some("Saving before exit...".to_string());
                        self.request_redraw();
                    } else {
                        crate::recovery::clear_session_recovery_snapshots(
                            &self.recovery_dir,
                            &self.recovery_session_id,
                        );
                        self.close_editor_popout(false);
                        self.invalidate_page_caches();
                        self.grid.thumbnail_cache.clear();
                        self.tabs.clear();
                        self.doc = None;
                        self.a11y_adapter = None;
                        self.surface = None;
                        self.context = None;
                        self.window = None;
                        event_loop.exit();
                    }
                }
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                self.invalidate_page_caches();
                self.request_redraw();
            }
            WindowEvent::Focused(focused) => {
                self.window_focused = focused;
                if focused {
                    self.poll_auto_reload_if_due();
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                let st = modifiers.state();
                self.shift_pressed = st.shift_key();
                self.ctrl_pressed = st.control_key();
                self.alt_pressed = st.alt_key();
                self.cmd_or_ctrl_pressed = st.super_key() || st.control_key();
            }
            WindowEvent::DroppedFile(dropped_path) => {
                self.handle_window_dropped_file(dropped_path);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                self.handle_window_mouse_wheel(delta);
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.handle_window_cursor_moved(position);
            }
            WindowEvent::MouseInput { state, button, .. } => {
                self.handle_window_mouse_input(state, button);
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if self.dispatch_screen_key(&event) {
                    return;
                }
                if event.state == ElementState::Pressed {
                    let text_ref = event.text.as_deref();
                    self.handle_key_input(event.logical_key, text_ref);
                }
            }
            WindowEvent::RedrawRequested => {
                if let Err(e) = self.render_to_window() {
                    eprintln!("Render error: {e:#}");
                }
                self.push_a11y_tree_update();
            }
            _ => {}
        }
    }
}

/// Whether `a` and `b` name the same file (compared after resolving links and `..`).
pub(super) fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

/// Finds the `(block_idx, word_idx)` of the rendered EPUB word under or closest to `(mx, my)`.
pub(super) fn epub_word_pos_at(
    word_rects: &[super::book_ui::EpubWordHit],
    mx: f64,
    my: f64,
) -> Option<(usize, usize)> {
    let ix = mx.round() as i32;
    let iy = my.round() as i32;
    for wr in word_rects {
        if wr.contains(ix, iy) {
            return Some((wr.block_idx, wr.word_idx));
        }
    }
    let mut best: Option<(i64, (usize, usize))> = None;
    for wr in word_rects {
        let cx = wr.x + (wr.w as i32) / 2;
        let cy = wr.y + (wr.h as i32) / 2;
        let dx = (ix - cx) as i64;
        let dy = ((iy - cy) * 4) as i64;
        let d2 = dx * dx + dy * dy;
        if dy.abs() <= (wr.h as i64) * 5 && best.is_none_or(|(bd, _)| d2 < bd) {
            best = Some((d2, (wr.block_idx, wr.word_idx)));
        }
    }
    best.map(|(_, pos)| pos)
}
