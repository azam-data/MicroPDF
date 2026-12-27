use crate::engine::PdfEngine;
use anyhow::Result;
use super::state::*;
use super::render::fill_rect_clipped;

impl<'a> PdfViewerApp<'a> {
    /// Renders a single 140x198 thumbnail for `page_idx` into `self.grid.thumbnail_cache` if not already cached.
    pub(super) fn ensure_thumbnail_rendered(&mut self, page_idx: u16) -> Result<()> {
        if self.grid.thumbnail_cache.contains_key(&page_idx) {
            return Ok(());
        }

        let Some(doc) = self.doc.as_ref() else {
            return Ok(());
        };
        let page = doc.pages().get(page_idx)?;
        let pw = page.width().value.max(1.0);
        let ph = page.height().value.max(1.0);

        let scale = (THUMB_W as f32 / pw).min(THUMB_H as f32 / ph);
        let tw = ((pw * scale).round() as i32).max(1);
        let th = ((ph * scale).round() as i32).max(1);

        let reused = std::mem::take(&mut self.spare_pixel_buf);
        let mut pixels = self.render_page_into_u32_vec(&page, tw, th, false, reused)?;
        drop(page);
        let max_thumb_pixels = (THUMB_W as usize) * (THUMB_H as usize);
        if pixels.capacity() > max_thumb_pixels {
            pixels.shrink_to_fit();
        }

        self.grid.thumbnail_cache.insert(
            page_idx,
            ThumbnailEntry {
                width: tw as u32,
                height: th as u32,
                pixels,
            },
        );
        Ok(())
    }

    /// Evicts thumbnails outside the visible grid rows plus one screen above and below,
    /// enforcing a hard cap of `MAX_THUMB_CACHE_ENTRIES` (300 entries).
    pub(super) fn update_visible_thumbnails(
        &mut self,
        viewport_w: u32,
        viewport_h: u32,
        sidebar_w: u32,
        top_bars_h: u32,
        status_bar_h: u32,
    ) {
        let total = self.total_pages();
        if total == 0 {
            self.grid.thumbnail_cache.clear();
            return;
        }
        let screen_h = viewport_h.saturating_sub(top_bars_h + status_bar_h).max(1) as i32;
        let vis_top = top_bars_h as i32;
        let vis_bot = viewport_h.saturating_sub(status_bar_h) as i32;
        let keep_top = vis_top - screen_h;
        let keep_bot = vis_bot + screen_h;

        let mut keep_min = total;
        let mut keep_max = 0u16;
        let mut visible_indices = Vec::new();

        for idx in 0..total {
            let (_, ty, _, th) = self.thumbnail_screen_rect(idx, viewport_w, sidebar_w, top_bars_h);
            let cell_bot = ty + (th as i32) + 30;
            if cell_bot >= keep_top && ty <= keep_bot {
                keep_min = keep_min.min(idx);
                keep_max = keep_max.max(idx);
            }
            if cell_bot >= vis_top && ty <= vis_bot {
                visible_indices.push(idx);
            }
        }

        let mut evicted_bufs: Vec<Vec<u32>> = Vec::new();
        if keep_min <= keep_max {
            let count = (keep_max - keep_min + 1) as usize;
            if count > MAX_THUMB_CACHE_ENTRIES {
                let mid = if !visible_indices.is_empty() {
                    visible_indices[visible_indices.len() / 2]
                } else {
                    keep_min + (keep_max - keep_min) / 2
                };
                let half = (MAX_THUMB_CACHE_ENTRIES / 2) as u16;
                keep_min = mid.saturating_sub(half);
                keep_max = (keep_min + (MAX_THUMB_CACHE_ENTRIES as u16) - 1).min(total - 1);
            }
            let out_of_range: Vec<u16> = self
                .grid.thumbnail_cache
                .keys()
                .copied()
                .filter(|&idx| idx < keep_min || idx > keep_max)
                .collect();
            for k in out_of_range {
                if let Some(entry) = self.grid.thumbnail_cache.remove(&k) {
                    evicted_bufs.push(entry.pixels);
                }
            }
        } else {
            self.grid.thumbnail_cache.clear();
        }

        for idx in visible_indices {
            if idx >= keep_min && idx <= keep_max {
                if !self.grid.thumbnail_cache.contains_key(&idx) {
                    if self.spare_pixel_buf.is_empty() {
                        if let Some(buf) = evicted_bufs.pop() {
                            self.spare_pixel_buf = buf;
                        }
                    }
                    let _ = self.ensure_thumbnail_rendered(idx);
                }
            }
        }

        while self.grid.thumbnail_cache.len() > MAX_THUMB_CACHE_ENTRIES {
            let center = self.view.current_page_index as i32;
            if let Some(&farthest) = self
                .grid.thumbnail_cache
                .keys()
                .max_by_key(|&&k| (k as i32 - center).abs())
            {
                self.grid.thumbnail_cache.remove(&farthest);
            } else {
                break;
            }
        }
    }

    /// Computes grid layout metrics for Thumbnail Grid View.
    pub(super) fn grid_metrics(
        &self,
        viewport_w: u32,
        sidebar_w: u32,
        top_bars_h: u32,
    ) -> (u32, u32, u32, u32, u32) {
        let content_w = viewport_w.saturating_sub(sidebar_w).max(1);
        let pad_x = 28u32;
        let pad_y = 36u32;
        let cell_w = THUMB_W + pad_x;
        let cell_h = THUMB_H + pad_y;
        let cols = ((content_w.saturating_sub(pad_x)) / cell_w).max(1);
        let grid_total_w = cols * cell_w;
        let start_x = sidebar_w + content_w.saturating_sub(grid_total_w) / 2 + pad_x / 2;
        let start_y = top_bars_h + 20u32;
        (cols, cell_w, cell_h, start_x, start_y)
    }

    /// Returns the screen rectangle `(x, y, THUMB_W, THUMB_H)` for `page_idx` in Thumbnail Grid View.
    pub(super) fn thumbnail_screen_rect(
        &self,
        page_idx: u16,
        viewport_w: u32,
        sidebar_w: u32,
        top_bars_h: u32,
    ) -> (i32, i32, u32, u32) {
        let (cols, cell_w, cell_h, start_x, start_y) =
            self.grid_metrics(viewport_w, sidebar_w, top_bars_h);
        let col = (page_idx as u32) % cols;
        let row = (page_idx as u32) / cols;
        let x = (start_x + col * cell_w) as i32;
        let y = (start_y + row * cell_h) as i32 - (self.grid.scroll_y.round() as i32);
        (x, y, THUMB_W, THUMB_H)
    }

    /// Hit-tests which thumbnail (and whether its top-left `[BW]` or top-right `[R]` badge was clicked) is at `(mx, my)`.
    pub(super) fn hit_test_thumbnail(
        &self,
        mx: f64,
        my: f64,
        viewport_w: u32,
        sidebar_w: u32,
        top_bars_h: u32,
    ) -> Option<(u16, ThumbBadgeHit)> {
        if (mx as u32) < sidebar_w || (my as u32) < top_bars_h {
            return None;
        }
        let total = self.total_pages();
        let ix = mx.round() as i32;
        let iy = my.round() as i32;

        let s = self
            .window
            .as_ref()
            .map(|w| self.effective_scale_factor(w.scale_factor()))
            .unwrap_or(1.0) as f32;
        let bw_w = (28.0 * s).round().clamp(24.0, 52.0) as i32;
        let bw_h = (18.0 * s).round().clamp(16.0, 34.0) as i32;
        let rot_w = (22.0 * s).round().clamp(20.0, 44.0) as i32;
        let pad = (3.0 * s).round() as i32;

        for idx in 0..total {
            let (tx, ty, tw, th) =
                self.thumbnail_screen_rect(idx, viewport_w, sidebar_w, top_bars_h);
            if ix >= tx && ix < tx + (tw as i32) && iy >= ty && iy < ty + (th as i32) + 22 {
                // Top-left `[BW]` badge
                let on_bw_badge =
                    ix >= tx + pad && ix <= tx + pad + bw_w && iy >= ty + pad && iy <= ty + pad + bw_h;
                if on_bw_badge {
                    return Some((idx, ThumbBadgeHit::BwConvert));
                }
                // Top-right `[R]` badge
                let badge_x = tx + (tw as i32) - rot_w - pad;
                let badge_y = ty + pad;
                let on_rotate_badge = ix >= badge_x
                    && ix <= badge_x + rot_w
                    && iy >= badge_y
                    && iy <= badge_y + bw_h;
                if on_rotate_badge {
                    return Some((idx, ThumbBadgeHit::Rotate));
                }
                return Some((idx, ThumbBadgeHit::None));
            }
        }
        None
    }

    /// Determines the target page index when dropping an item (reorder or external file drop) at `(mx, my)` in Grid View.
    pub(super) fn grid_drop_target_index(
        &self,
        mx: f64,
        my: f64,
        viewport_w: u32,
        sidebar_w: u32,
        top_bars_h: u32,
    ) -> u16 {
        let total = self.total_pages();
        if total == 0 {
            return 0;
        }
        if let Some((idx, _)) = self.hit_test_thumbnail(mx, my, viewport_w, sidebar_w, top_bars_h) {
            return idx;
        }
        let (cols, cell_w, cell_h, start_x, start_y) =
            self.grid_metrics(viewport_w, sidebar_w, top_bars_h);
        let rel_x = (mx as i32 - start_x as i32).max(0) as u32;
        let rel_y = (my as i32 + self.grid.scroll_y.round() as i32 - start_y as i32).max(0) as u32;
        let col = (rel_x / cell_w).min(cols - 1);
        let row = rel_y / cell_h;
        let computed = (row * cols + col) as u16;
        computed.min(total.saturating_sub(1))
    }

    #[inline(never)]
    pub(super) fn draw_thumbnail_grid(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        sidebar_w: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        scale_factor: f64,
    ) {
        let theme = self.ui_theme();
        let s = scale_factor as f32;
        let bottom_limit = buf_h.saturating_sub(status_bar_h);
        let total = self.total_pages();
        let canvas_right = self.canvas_right_px(buf_w, scale_factor);
        let label_sz = (11.0 * s).clamp(10.0, 22.0);
        let badge_sz = (9.5 * s).clamp(8.5, 18.0);

        for idx in 0..total {
            let (tx, ty, tw, th) = self.thumbnail_screen_rect(idx, canvas_right, sidebar_w, top_bars_h);
            if ty + (th as i32) + 32 < (top_bars_h as i32) || ty >= (bottom_limit as i32) {
                continue;
            }

            let is_current = idx == self.view.current_page_index;
            let is_multi_selected = self.grid.selected_thumbs.contains(&idx);
            let is_selected = is_current || is_multi_selected;
            let is_hovered = self.grid.hovered_thumb == Some(idx);
            let is_bw = self.history.bw_pages.contains(&idx);

            // Soft drop shadow behind page card (clipped to content region)
            if ty >= top_bars_h as i32 && (ty + th as i32) < bottom_limit as i32 {
                super::ui_draw::draw_soft_shadow(
                    buffer,
                    buf_w,
                    bottom_limit,
                    tx,
                    ty,
                    tw,
                    th,
                    3.0,
                    6,
                    2,
                    theme.shadow_rgb,
                    theme.shadow_max_alpha,
                );
            }

            // Paper card backdrop
            fill_rect_clipped(buffer, buf_w, bottom_limit, tx, ty, tw, th, theme.surface_bg);

            if let Some(entry) = self.grid.thumbnail_cache.get(&idx) {
                let ox = tx + ((tw.saturating_sub(entry.width)) / 2) as i32;
                let oy = ty + ((th.saturating_sub(entry.height)) / 2) as i32;

                for r in 0..entry.height {
                    let py = oy + (r as i32);
                    if py < (top_bars_h as i32) || py >= (bottom_limit as i32) {
                        continue;
                    }
                    let dst_row = (py as u32 * buf_w) as usize;
                    let src_row = (r * entry.width) as usize;
                    for c in 0..entry.width {
                        let px = ox + (c as i32);
                        if px < (sidebar_w as i32) || px >= (buf_w as i32) {
                            continue;
                        }
                        buffer[dst_row + px as usize] = entry.pixels[src_row + c as usize];
                    }
                }
            }

            // Subtle blue tint overlay when page is part of a multi-selection
            if is_multi_selected && ty < bottom_limit as i32 && (ty + th as i32) > top_bars_h as i32 {
                let clip_top = ty.max(top_bars_h as i32);
                let clip_bot = (ty + th as i32).min(bottom_limit as i32);
                let clip_left = tx.max(sidebar_w as i32);
                let clip_right = (tx + tw as i32).min(buf_w as i32);
                if clip_bot > clip_top && clip_right > clip_left {
                    let ar = (theme.accent >> 16) & 0xFF;
                    let ag = (theme.accent >> 8) & 0xFF;
                    let ab = theme.accent & 0xFF;
                    super::render::blend_rect_rgba(
                        buffer,
                        buf_w,
                        bottom_limit,
                        clip_left as u32,
                        clip_top as u32,
                        (clip_right - clip_left) as u32,
                        (clip_bot - clip_top) as u32,
                        (ar, ag, ab, 28),
                    );
                }
            }

            // Clean accent ring for selected/hovered page, hairline border otherwise
            let border_color = if is_selected {
                theme.accent
            } else if is_hovered {
                theme.accent_hover
            } else {
                theme.page_border
            };

            if tx >= sidebar_w as i32 && ty >= (top_bars_h as i32) {
                super::ui_draw::stroke_rounded_rect(buffer, buf_w, bottom_limit, tx, ty, tw, th, 2.5, border_color);
                if is_selected && tw > 4 && th > 4 {
                    super::ui_draw::stroke_rounded_rect(buffer, buf_w, bottom_limit, tx - 1, ty - 1, tw + 2, th + 2, 3.5, theme.accent);
                }
                if is_multi_selected && tw > 6 && th > 6 {
                    super::ui_draw::stroke_rounded_rect(buffer, buf_w, bottom_limit, tx - 2, ty - 2, tw + 4, th + 4, 4.0, theme.accent);
                }
            }

            // Clean corner action pills: show on hover (and keep BW badge visible if page is BW)
            let show_badges = is_hovered || is_current;
            let bw_w = (28.0 * s).round().clamp(24.0, 52.0) as u32;
            let bw_h = (18.0 * s).round().clamp(16.0, 34.0) as u32;
            let rot_w = (22.0 * s).round().clamp(20.0, 44.0) as u32;
            let b_pad = (3.0 * s).round() as i32;
            let b_rad = (4.0 * s).clamp(3.0, 7.0);
            if (show_badges || is_bw)
                && tx >= (sidebar_w as i32)
                && ty >= (top_bars_h as i32)
                && (ty + b_pad + bw_h as i32) < (bottom_limit as i32)
            {
                let bg = if is_bw { theme.accent } else { theme.surface_bg };
                let fg = if is_bw { theme.text_on_accent } else { theme.text_secondary };
                super::ui_draw::fill_rounded_rect(buffer, buf_w, bottom_limit, tx + b_pad, ty + b_pad, bw_w, bw_h, b_rad, bg);
                super::ui_draw::stroke_rounded_rect(buffer, buf_w, bottom_limit, tx + b_pad, ty + b_pad, bw_w, bw_h, b_rad, if is_bw { theme.accent } else { theme.border_subtle });
                let btw = super::ui_draw::measure_text("BW", badge_sz, true);
                super::ui_draw::draw_text_vcenter(buffer, buf_w, bottom_limit, tx + b_pad + ((bw_w as f32 - btw) * 0.5).round() as i32, ty + b_pad, bw_h, tx + b_pad + bw_w as i32, "BW", badge_sz, fg, true);
            }

            if show_badges
                && (tx + tw as i32 - rot_w as i32 - b_pad) >= (sidebar_w as i32)
                && ty >= (top_bars_h as i32)
                && (ty + b_pad + bw_h as i32) < (bottom_limit as i32)
            {
                let rx = tx + tw as i32 - rot_w as i32 - b_pad;
                let ry = ty + b_pad;
                let ic_sz = (12.0 * s).round().clamp(10.0, 22.0) as u32;
                super::ui_draw::fill_rounded_rect(buffer, buf_w, bottom_limit, rx, ry, rot_w, bw_h, b_rad, theme.surface_bg);
                super::ui_draw::stroke_rounded_rect(buffer, buf_w, bottom_limit, rx, ry, rot_w, bw_h, b_rad, theme.border_subtle);
                super::ui_draw::draw_icon(buffer, buf_w, bottom_limit, super::ui_draw::UiIcon::Rotate, rx + ((rot_w.saturating_sub(ic_sz)) / 2) as i32, ry + ((bw_h.saturating_sub(ic_sz)) / 2) as i32, ic_sz, theme.accent);
            }

            // Bottom-right checkmark badge when multi-selected
            if is_multi_selected {
                let chk_sz = (18.0 * s).round().clamp(16.0, 28.0) as u32;
                let cx = tx + tw as i32 - chk_sz as i32 - b_pad;
                let cy = ty + th as i32 - chk_sz as i32 - b_pad;
                if cx >= sidebar_w as i32 && cy >= top_bars_h as i32 && (cy + chk_sz as i32) < bottom_limit as i32 {
                    super::ui_draw::fill_rounded_rect(buffer, buf_w, bottom_limit, cx, cy, chk_sz, chk_sz, (chk_sz as f32) * 0.5, theme.accent);
                    let cw = super::ui_draw::measure_text("✓", badge_sz, true);
                    super::ui_draw::draw_text_vcenter(buffer, buf_w, bottom_limit, cx + ((chk_sz as f32 - cw) * 0.5).round() as i32, cy, chk_sz, cx + chk_sz as i32, "✓", badge_sz, theme.text_on_accent, true);
                }
            }

            // Crisp proportional page number centered below card
            let label = if self.outline.roman_end > 0 || self.outline.skip_pages > 0 {
                let logical = PdfEngine::format_logical_page_label_with_skip(
                    idx as usize,
                    self.outline.skip_pages,
                    self.outline.roman_end,
                );
                format!("{} ({})", logical, idx + 1)
            } else {
                format!("Page {}", idx + 1)
            };
            let lw = super::ui_draw::measure_text(&label, label_sz, is_selected);
            let lx = (tx + ((tw as f32 - lw) * 0.5).round() as i32).max(sidebar_w as i32);
            let ly = ty + (th as i32) + 6;
            if ly >= (top_bars_h as i32) && (ly as u32 + 16) < bottom_limit {
                let text_color = if is_selected { theme.accent } else { theme.text_secondary };
                super::ui_draw::draw_text_clipped(buffer, buf_w, bottom_limit, lx, ly, canvas_right as i32 - 4, &label, label_sz, text_color, is_selected);
            }
        }

        // Drag-to-reorder insertion indicator bar
        if let Some((src_idx, sx, sy)) = self.grid.drag_page {
            let (cx, cy) = self.cursor_pos;
            let dist = ((cx - sx).powi(2) + (cy - sy).powi(2)).sqrt();
            if dist > 6.0 {
                let target_idx = self.grid_drop_target_index(cx, cy, canvas_right, sidebar_w, top_bars_h);
                if target_idx != src_idx {
                    let (tx, ty, _tw, th) =
                        self.thumbnail_screen_rect(target_idx, canvas_right, sidebar_w, top_bars_h);
                    let bar_x = (tx - 10).max(sidebar_w as i32);
                    super::ui_draw::fill_rounded_rect(buffer, buf_w, bottom_limit, bar_x, ty - 4, 4, th + 8, 2.0, theme.accent);
                }
            }
        }

        // Floating multi-select batch toolbar when 2+ pages are selected
        self.draw_thumb_batch_bar(buffer, buf_w, buf_h, sidebar_w, status_bar_h, scale_factor);
    }

    // =========================================================================
    // Thumbnail Grid Right-Click Page Context Menu (#4)
    // =========================================================================

    fn thumb_context_menu_layout(
        &self,
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) -> Option<(ThumbContextMenuState, i32, i32, u32, u32, Vec<(i32, i32, u32, u32, ThumbContextHit)>)> {
        let st = self.grid.context_menu?;
        let s = sf as f32;
        let mw = (252.0 * s).round() as u32;
        let pad = (8.0 * s).round() as i32;
        let hdr_h = (26.0 * s).round() as u32;
        let row_h = (28.0 * s).round() as u32;
        let gap = (4.0 * s).round() as i32;
        let iw = mw.saturating_sub((pad * 2) as u32);
        // Header + blank count row + Before/After blank pills + divider + 6 actions + padding
        let mh = hdr_h + row_h * 8 + (gap as u32) * 3 + (14.0 * s).round() as u32;
        let mx = st.x.clamp(8, (buf_w as i32 - mw as i32 - 8).max(8));
        let my = st.y.clamp(8, (buf_h as i32 - mh as i32 - 8).max(8));

        let mut boxes = Vec::with_capacity(11);
        let ix = mx + pad;
        let mut cy = my + hdr_h as i32 + (5.0 * s).round() as i32;

        // Row 1: Blank Pages count stepper: "Blank Pages:" [ - ] N [ + ]
        let sm_w = (24.0 * s).round() as u32;
        let stepper_w = (82.0 * s).round() as u32;
        let plus_x = ix + iw as i32 - sm_w as i32;
        let minus_x = ix + iw as i32 - stepper_w as i32;
        let bh = (22.0 * s).round() as u32;
        let by = cy + ((row_h.saturating_sub(bh)) / 2) as i32;
        boxes.push((minus_x, by, sm_w, bh, ThumbContextHit::BlankCountMinus));
        boxes.push((plus_x, by, sm_w, bh, ThumbContextHit::BlankCountPlus));
        cy += row_h as i32 + gap;

        // Row 2: [ Insert Before ] [ Insert After ]
        let half_w = (iw.saturating_sub(gap as u32)) / 2;
        boxes.push((ix, cy, half_w, bh + 2, ThumbContextHit::InsertBlankBefore));
        boxes.push((ix + half_w as i32 + gap, cy, iw.saturating_sub(half_w + gap as u32), bh + 2, ThumbContextHit::InsertBlankAfter));
        cy += row_h as i32 + gap * 2;

        // Rows 3..8: Standard / Batch page operations
        for hit in [
            ThumbContextHit::InsertPdfBefore,
            ThumbContextHit::InsertPdfAfter,
            ThumbContextHit::RotateCw,
            ThumbContextHit::ConvertBw,
            ThumbContextHit::ExtractSelected,
            ThumbContextHit::DeletePage,
        ] {
            boxes.push((ix, cy, iw, row_h, hit));
            cy += row_h as i32;
        }

        Some((st, mx, my, mw, mh, boxes))
    }

    fn thumb_context_target_pages(&self, clicked_page: u16) -> Vec<u16> {
        if self.grid.selected_thumbs.len() > 1 && self.grid.selected_thumbs.contains(&clicked_page) {
            let mut v: Vec<u16> = self.grid.selected_thumbs.iter().copied().collect();
            v.sort_unstable();
            v
        } else {
            vec![clicked_page]
        }
    }

    #[inline(never)]
    pub(super) fn draw_thumb_context_menu(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) {
        let Some((st, mx, my, mw, mh, boxes)) = self.thumb_context_menu_layout(buf_w, buf_h, sf) else {
            return;
        };
        let theme = self.ui_theme();
        let s = sf as f32;
        let rad = (8.0 * s).clamp(5.0, 12.0);
        let pad = (8.0 * s).round() as i32;
        let hdr_h = (26.0 * s).round() as u32;
        let row_h = (28.0 * s).round() as u32;
        let lbl_sz = (10.5 * s).clamp(9.0, 18.0);
        let body_sz = (11.5 * s).clamp(10.0, 20.0);
        let p_rad = (4.5 * s).max(3.0);

        super::ui_draw::draw_soft_shadow(
            buffer, buf_w, buf_h, mx, my, mw, mh, rad,
            (12.0 * s).round() as i32, (4.0 * s).round() as i32,
            theme.shadow_rgb, theme.shadow_max_alpha,
        );
        super::ui_draw::fill_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, rad, theme.surface_bg);
        super::ui_draw::stroke_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, rad, theme.border_subtle);

        let targets = self.thumb_context_target_pages(st.page_idx);
        let batch_n = targets.len();
        let pnum = st.page_idx + 1;
        let hdr = if batch_n > 1 {
            format!("{batch_n} Selected Pages")
        } else {
            format!("Page {pnum} Actions")
        };
        super::ui_draw::draw_text_vcenter(
            buffer, buf_w, buf_h, mx + pad + 2, my, hdr_h, mx + mw as i32 - pad,
            &hdr, lbl_sz, theme.text_muted, true,
        );
        fill_rect_clipped(buffer, buf_w, buf_h, mx + 1, my + hdr_h as i32, mw.saturating_sub(2), 1, theme.divider);

        let find = |hit: ThumbContextHit| boxes.iter().copied().find(|b| b.4 == hit);

        // Blank count row
        if let (Some((mx1, my1, mw1, mh1, _)), Some((px1, py1, pw1, ph1, _))) = (
            find(ThumbContextHit::BlankCountMinus),
            find(ThumbContextHit::BlankCountPlus),
        ) {
            super::ui_draw::draw_text_vcenter(
                buffer, buf_w, buf_h, mx + pad + 2, my1, mh1, mx1 - 4,
                "Blank Pages:", body_sz, theme.text_primary, false,
            );
            for (rx, ry, rw, rh, hit, txt) in [
                (mx1, my1, mw1, mh1, ThumbContextHit::BlankCountMinus, "-"),
                (px1, py1, pw1, ph1, ThumbContextHit::BlankCountPlus, "+"),
            ] {
                let hov = self.hovered_widget == Some(UiHit::ThumbContext(hit));
                super::ui_draw::fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, p_rad, if hov { theme.hover_bg } else { theme.surface_elevated });
                super::ui_draw::stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, p_rad, theme.border_subtle);
                let tw = super::ui_draw::measure_text(txt, body_sz, true);
                super::ui_draw::draw_text_vcenter(buffer, buf_w, buf_h, rx + ((rw as f32 - tw) * 0.5).round() as i32, ry, rh, rx + rw as i32, txt, body_sz, theme.text_primary, true);
            }
            let cnt_txt = format!("{}", st.blank_count);
            let cw = super::ui_draw::measure_text(&cnt_txt, body_sz, true);
            let cx = mx1 + mw1 as i32 + (((px1 - (mx1 + mw1 as i32)) as f32 - cw) * 0.5).round() as i32;
            super::ui_draw::draw_text_vcenter(buffer, buf_w, buf_h, cx, my1, mh1, px1, &cnt_txt, body_sz, theme.accent, true);
        }

        // Insert Blank Before / After pill buttons
        for (hit, txt) in [
            (ThumbContextHit::InsertBlankBefore, format!("+ {} Before", st.blank_count)),
            (ThumbContextHit::InsertBlankAfter, format!("+ {} After", st.blank_count)),
        ] {
            if let Some((rx, ry, rw, rh, _)) = find(hit) {
                let hov = self.hovered_widget == Some(UiHit::ThumbContext(hit));
                super::ui_draw::fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, p_rad, if hov { theme.accent_soft_bg } else { theme.surface_elevated });
                super::ui_draw::stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, p_rad, if hov { theme.accent } else { theme.border_subtle });
                let tw = super::ui_draw::measure_text(&txt, lbl_sz, true);
                let fg = if hov { theme.accent_soft_fg } else { theme.text_primary };
                super::ui_draw::draw_text_vcenter(buffer, buf_w, buf_h, rx + ((rw as f32 - tw) * 0.5).round() as i32, ry, rh, rx + rw as i32 - 2, &txt, lbl_sz, fg, true);
            }
        }

        // Divider above action list
        if let Some((_, first_y, _, _, _)) = find(ThumbContextHit::InsertPdfBefore) {
            fill_rect_clipped(buffer, buf_w, buf_h, mx + 6, first_y - (4.0 * s).round() as i32, mw.saturating_sub(12), 1, theme.divider);
        }

        let can_delete = (self.total_pages() as usize) > batch_n;
        let rows: [(ThumbContextHit, String, bool, bool); 6] = [
            (ThumbContextHit::InsertPdfBefore, format!("Insert PDF(s) Before Page {pnum}..."), true, false),
            (ThumbContextHit::InsertPdfAfter, format!("Insert PDF(s) After Page {pnum}..."), true, false),
            (
                ThumbContextHit::RotateCw,
                if batch_n > 1 { format!("Rotate {batch_n} Pages 90°") } else { "Rotate 90° Clockwise".to_string() },
                true,
                false,
            ),
            (
                ThumbContextHit::ConvertBw,
                if batch_n > 1 { format!("Convert {batch_n} Pages to B/W") } else { "Convert Page to Black & White".to_string() },
                true,
                false,
            ),
            (
                ThumbContextHit::ExtractSelected,
                if batch_n > 1 { format!("Extract {batch_n} Pages to PDF...") } else { format!("Extract Page {pnum} to PDF...") },
                true,
                false,
            ),
            (
                ThumbContextHit::DeletePage,
                if batch_n > 1 { format!("Delete {batch_n} Selected Pages") } else { format!("Delete Page {pnum}") },
                can_delete,
                true,
            ),
        ];

        for (hit, label, enabled, danger) in rows {
            if let Some((rx, ry, rw, _rh, _)) = find(hit) {
                let hov = enabled && self.hovered_widget == Some(UiHit::ThumbContext(hit));
                if hov {
                    let bg = if danger { theme.danger_soft_bg } else { theme.hover_bg };
                    super::ui_draw::fill_rounded_rect(buffer, buf_w, buf_h, rx, ry + 1, rw, row_h.saturating_sub(2), p_rad, bg);
                }
                let fg = if !enabled {
                    theme.text_muted
                } else if danger {
                    theme.danger
                } else {
                    theme.text_primary
                };
                super::ui_draw::draw_text_vcenter(buffer, buf_w, buf_h, rx + 6, ry, row_h, rx + rw as i32 - 6, &label, body_sz, fg, danger && enabled);
            }
        }
    }

    pub(super) fn hit_test_thumb_context_menu(
        &self,
        mx: f64,
        my: f64,
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) -> Option<ThumbContextHit> {
        let (_, x, y, mw, mh, boxes) = self.thumb_context_menu_layout(buf_w, buf_h, sf)?;
        let ix = mx.round() as i32;
        let iy = my.round() as i32;
        if ix < x || ix >= x + mw as i32 || iy < y || iy >= y + mh as i32 {
            return None;
        }
        for (bx, by, bw, bh, hit) in boxes {
            if ix >= bx && ix < bx + bw as i32 && iy >= by && iy < by + bh as i32 {
                return Some(hit);
            }
        }
        Some(ThumbContextHit::InsideMenu)
    }

    pub(super) fn handle_thumb_context_click(&mut self, hit: ThumbContextHit) {
        let Some(st) = self.grid.context_menu else { return };
        let targets = self.thumb_context_target_pages(st.page_idx);
        match hit {
            ThumbContextHit::InsideMenu => return,
            ThumbContextHit::BlankCountMinus => {
                if let Some(m) = self.grid.context_menu.as_mut() {
                    m.blank_count = m.blank_count.saturating_sub(1).max(1);
                }
                self.request_redraw();
                return;
            }
            ThumbContextHit::BlankCountPlus => {
                if let Some(m) = self.grid.context_menu.as_mut() {
                    m.blank_count = (m.blank_count + 1).min(50);
                }
                self.request_redraw();
                return;
            }
            ThumbContextHit::InsertBlankBefore => {
                self.grid.context_menu = None;
                self.insert_blank_pages_at(st.page_idx, st.blank_count, true);
            }
            ThumbContextHit::InsertBlankAfter => {
                self.grid.context_menu = None;
                self.insert_blank_pages_at(st.page_idx + 1, st.blank_count, false);
            }
            ThumbContextHit::InsertPdfBefore => {
                self.grid.context_menu = None;
                self.open_insert_pdf_modal(true, st.page_idx);
            }
            ThumbContextHit::InsertPdfAfter => {
                self.grid.context_menu = None;
                self.open_insert_pdf_modal(false, st.page_idx);
            }
            ThumbContextHit::RotateCw => {
                self.grid.context_menu = None;
                if targets.len() > 1 {
                    self.batch_rotate_pages(&targets);
                } else {
                    self.rotate_page_clockwise(st.page_idx);
                }
            }
            ThumbContextHit::ConvertBw => {
                self.grid.context_menu = None;
                if targets.len() > 1 {
                    self.batch_convert_pages_bw(&targets);
                } else {
                    self.convert_page_to_bw_in_place(st.page_idx);
                }
            }
            ThumbContextHit::ExtractSelected => {
                self.grid.context_menu = None;
                self.pending_dialog = Some(PendingDialog::ExtractSelectedPages(targets));
                self.request_redraw();
            }
            ThumbContextHit::DeletePage => {
                self.grid.context_menu = None;
                if targets.len() > 1 {
                    self.batch_delete_pages(&targets);
                } else {
                    self.view.current_page_index = st.page_idx;
                    self.delete_current_page();
                }
            }
        }
    }

    // =========================================================================
    // Tier 1.5: Multi-Select Helpers, Floating Batch Bar & Batch Operations
    // =========================================================================

    /// Applies `Ctrl+Click` (toggle) or `Shift+Click` (contiguous range) multi-selection logic
    /// in Thumbnail Grid View.
    pub(super) fn select_thumbnail_with_modifiers(
        &mut self,
        page_idx: u16,
        ctrl_or_cmd: bool,
        shift: bool,
    ) {
        let total = self.total_pages();
        if total == 0 || page_idx >= total {
            return;
        }
        if shift {
            let anchor = self
                .grid.last_thumb_anchor
                .unwrap_or(self.view.current_page_index)
                .min(total - 1);
            let lo = anchor.min(page_idx);
            let hi = anchor.max(page_idx);
            if !ctrl_or_cmd {
                self.grid.selected_thumbs.clear();
            }
            for p in lo..=hi {
                self.grid.selected_thumbs.insert(p);
            }
        } else if ctrl_or_cmd {
            if self.grid.selected_thumbs.is_empty() && self.view.current_page_index != page_idx {
                self.grid.selected_thumbs.insert(self.view.current_page_index);
            }
            if !self.grid.selected_thumbs.remove(&page_idx) {
                self.grid.selected_thumbs.insert(page_idx);
            }
            self.grid.last_thumb_anchor = Some(page_idx);
        } else {
            self.grid.selected_thumbs.clear();
            self.grid.last_thumb_anchor = Some(page_idx);
        }
        self.view.current_page_index = page_idx;
    }

    fn thumb_batch_bar_layout(
        &self,
        buf_w: u32,
        buf_h: u32,
        sidebar_w: u32,
        status_bar_h: u32,
        sf: f64,
    ) -> Option<(i32, i32, u32, u32, Vec<(i32, i32, u32, u32, ThumbBatchHit)>)> {
        if self.view.view_mode != ViewMode::ThumbnailGrid || self.grid.selected_thumbs.len() < 2 {
            return None;
        }
        let s = sf as f32;
        let pad = (10.0 * s).round() as i32;
        let gap = (6.0 * s).round() as i32;
        let btn_h = (26.0 * s).round() as u32;
        let bar_h = (40.0 * s).round() as u32;
        let lbl_sz = (11.0 * s).clamp(9.5, 20.0);

        let count_lbl = format!("{} pages selected", self.grid.selected_thumbs.len());
        let count_w = (super::ui_draw::measure_text(&count_lbl, lbl_sz, true).ceil() as u32)
            + (12.0 * s).round() as u32;

        let btns: [(&str, ThumbBatchHit); 5] = [
            ("Rotate 90°", ThumbBatchHit::RotateSelected),
            ("B/W", ThumbBatchHit::BwSelected),
            ("Extract...", ThumbBatchHit::ExtractSelected),
            ("Delete", ThumbBatchHit::DeleteSelected),
            ("Clear", ThumbBatchHit::ClearSelection),
        ];
        let mut widths = Vec::with_capacity(btns.len());
        let mut btns_total_w = 0u32;
        for &(txt, _) in &btns {
            let bw = (super::ui_draw::measure_text(txt, lbl_sz, true).ceil() as u32)
                + (18.0 * s).round() as u32;
            widths.push(bw);
            btns_total_w += bw;
        }
        let bar_w = (pad as u32) * 2
            + count_w
            + btns_total_w
            + (gap as u32) * (btns.len() as u32);
        let canvas_right = self.canvas_right_px(buf_w, sf);
        let content_w = canvas_right.saturating_sub(sidebar_w);
        let bar_x = sidebar_w as i32 + ((content_w.saturating_sub(bar_w)) / 2) as i32;
        let bar_y = buf_h.saturating_sub(status_bar_h + bar_h + (14.0 * s).round() as u32) as i32;

        let mut hits = Vec::with_capacity(btns.len());
        let mut cx = bar_x + pad + count_w as i32 + gap;
        let by = bar_y + ((bar_h.saturating_sub(btn_h)) / 2) as i32;
        for ((_, hit), bw) in btns.iter().zip(widths.into_iter()) {
            hits.push((cx, by, bw, btn_h, *hit));
            cx += bw as i32 + gap;
        }
        Some((bar_x, bar_y, bar_w, bar_h, hits))
    }

    pub(super) fn draw_thumb_batch_bar(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        sidebar_w: u32,
        status_bar_h: u32,
        sf: f64,
    ) {
        let Some((bx, by, bw, bh, hits)) =
            self.thumb_batch_bar_layout(buf_w, buf_h, sidebar_w, status_bar_h, sf)
        else {
            return;
        };
        let theme = self.ui_theme();
        let s = sf as f32;
        let rad = (10.0 * s).max(6.0);
        let btn_rad = (6.0 * s).max(4.0);
        let lbl_sz = (11.0 * s).clamp(9.5, 20.0);

        super::ui_draw::draw_soft_shadow(
            buffer, buf_w, buf_h, bx, by, bw, bh, rad,
            14, 4, theme.shadow_rgb, theme.shadow_max_alpha,
        );
        super::ui_draw::fill_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, rad, theme.surface_bg);
        super::ui_draw::stroke_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, rad, theme.accent);

        let count_lbl = format!("{} pages selected", self.grid.selected_thumbs.len());
        super::ui_draw::draw_text_vcenter(
            buffer,
            buf_w,
            buf_h,
            bx + (12.0 * s).round() as i32,
            by,
            bh,
            bx + bw as i32,
            &count_lbl,
            lbl_sz,
            theme.accent,
            true,
        );

        let can_delete = (self.total_pages() as usize) > self.grid.selected_thumbs.len();
        for &(rx, ry, rw, rh, hit) in &hits {
            let hov = self.hovered_widget == Some(UiHit::ThumbBatch(hit));
            let (lbl, bg, fg, bdr) = match hit {
                ThumbBatchHit::RotateSelected => (
                    "Rotate 90°",
                    if hov { theme.hover_bg } else { theme.surface_elevated },
                    theme.text_primary,
                    theme.border_subtle,
                ),
                ThumbBatchHit::BwSelected => (
                    "B/W",
                    if hov { theme.hover_bg } else { theme.surface_elevated },
                    theme.text_primary,
                    theme.border_subtle,
                ),
                ThumbBatchHit::ExtractSelected => (
                    "Extract...",
                    if hov { theme.accent_hover } else { theme.accent },
                    theme.text_on_accent,
                    theme.accent,
                ),
                ThumbBatchHit::DeleteSelected => {
                    if !can_delete {
                        ("Delete", theme.surface_elevated, theme.text_muted, theme.border_subtle)
                    } else if hov {
                        ("Delete", theme.danger, theme.text_on_accent, theme.danger)
                    } else {
                        ("Delete", theme.danger_soft_bg, theme.danger, theme.danger)
                    }
                }
                ThumbBatchHit::ClearSelection => (
                    "Clear",
                    if hov { theme.hover_bg } else { theme.surface_elevated },
                    theme.text_secondary,
                    theme.border_subtle,
                ),
                ThumbBatchHit::InsideBar => continue,
            };
            super::ui_draw::fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, btn_rad, bg);
            super::ui_draw::stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, btn_rad, bdr);
            let tw = super::ui_draw::measure_text(lbl, lbl_sz, true);
            super::ui_draw::draw_text_vcenter(
                buffer,
                buf_w,
                buf_h,
                rx + ((rw as f32 - tw) * 0.5).round() as i32,
                ry,
                rh,
                rx + rw as i32,
                lbl,
                lbl_sz,
                fg,
                true,
            );
        }
    }

    pub(super) fn hit_test_thumb_batch_bar(
        &self,
        mx: f64,
        my: f64,
        buf_w: u32,
        buf_h: u32,
        sidebar_w: u32,
        status_bar_h: u32,
        sf: f64,
    ) -> Option<ThumbBatchHit> {
        let (bx, by, bw, bh, hits) =
            self.thumb_batch_bar_layout(buf_w, buf_h, sidebar_w, status_bar_h, sf)?;
        let ix = mx.round() as i32;
        let iy = my.round() as i32;
        if ix < bx || ix >= bx + bw as i32 || iy < by || iy >= by + bh as i32 {
            return None;
        }
        for (rx, ry, rw, rh, hit) in hits {
            if ix >= rx && ix < rx + rw as i32 && iy >= ry && iy < ry + rh as i32 {
                return Some(hit);
            }
        }
        Some(ThumbBatchHit::InsideBar)
    }

    pub(super) fn handle_thumb_batch_click(&mut self, hit: ThumbBatchHit) {
        let mut pages: Vec<u16> = self.grid.selected_thumbs.iter().copied().collect();
        pages.sort_unstable();
        if pages.is_empty() {
            return;
        }
        match hit {
            ThumbBatchHit::RotateSelected => self.batch_rotate_pages(&pages),
            ThumbBatchHit::BwSelected => self.batch_convert_pages_bw(&pages),
            ThumbBatchHit::ExtractSelected => {
                self.pending_dialog = Some(PendingDialog::ExtractSelectedPages(pages));
                self.request_redraw();
            }
            ThumbBatchHit::DeleteSelected => self.batch_delete_pages(&pages),
            ThumbBatchHit::ClearSelection => {
                self.grid.selected_thumbs.clear();
                self.request_redraw();
            }
            ThumbBatchHit::InsideBar => {}
        }
    }

    pub(super) fn batch_rotate_pages(&mut self, pages: &[u16]) {
        if pages.is_empty() || self.doc.is_none() {
            return;
        }
        self.push_undo_snapshot();
        let mut rotated = 0usize;
        if let Some(doc) = self.doc.as_mut() {
            for &p_idx in pages {
                if let Ok(mut page) = doc.pages_mut().get(p_idx) {
                    let next_rot = match page.rotation().unwrap_or(pdfium_render::prelude::PdfPageRenderRotation::None) {
                        pdfium_render::prelude::PdfPageRenderRotation::None => pdfium_render::prelude::PdfPageRenderRotation::Degrees90,
                        pdfium_render::prelude::PdfPageRenderRotation::Degrees90 => pdfium_render::prelude::PdfPageRenderRotation::Degrees180,
                        pdfium_render::prelude::PdfPageRenderRotation::Degrees180 => pdfium_render::prelude::PdfPageRenderRotation::Degrees270,
                        pdfium_render::prelude::PdfPageRenderRotation::Degrees270 => pdfium_render::prelude::PdfPageRenderRotation::None,
                    };
                    page.set_rotation(next_rot);
                    rotated += 1;
                }
            }
        }
        self.invalidate_page_caches();
        for &p_idx in pages {
            self.grid.thumbnail_cache.remove(&p_idx);
        }
        self.status_notice = Some(format!(
            "Rotated {rotated} selected page(s) by 90° (Ctrl+Z to undo)"
        ));
        self.update_title_bar();
        self.request_redraw();
    }

    pub(super) fn batch_convert_pages_bw(&mut self, pages: &[u16]) {
        if pages.is_empty() || self.doc.is_none() {
            return;
        }
        let Ok(mut bytes) = self.doc.as_ref().unwrap().save_to_bytes() else {
            self.status_notice = Some("Failed to serialize PDF for batch B/W".to_string());
            self.request_redraw();
            return;
        };
        self.push_undo_snapshot();
        let mut converted = 0usize;
        for &p_idx in pages {
            match self.engine.convert_page_to_bw(&bytes, p_idx) {
                Ok(next) => {
                    bytes = next;
                    self.history.bw_pages.insert(p_idx);
                    converted += 1;
                }
                Err(e) => {
                    self.status_notice = Some(format!("Batch B/W failed on page {}: {e}", p_idx + 1));
                    self.request_redraw();
                    return;
                }
            }
        }
        match self
            .engine
            .load_pdf_from_bytes_safe_with_password(bytes, self.history.pdf_password.as_deref())
        {
            Ok(new_doc) => {
                self.doc = Some(new_doc);
                self.invalidate_page_caches();
                for &p_idx in pages {
                    self.grid.thumbnail_cache.remove(&p_idx);
                }
                self.status_notice = Some(format!(
                    "Converted {converted} selected page(s) to Black & White (Ctrl+Z to undo)"
                ));
            }
            Err(e) => {
                self.status_notice = Some(format!("Batch B/W reload failed: {e}"));
            }
        }
        self.update_title_bar();
        self.request_redraw();
    }

    pub(super) fn batch_delete_pages(&mut self, pages: &[u16]) {
        let total = self.total_pages();
        if pages.is_empty() || total <= 1 {
            return;
        }
        let mut unique: Vec<u16> = pages.iter().copied().filter(|&p| p < total).collect();
        unique.sort_unstable();
        unique.dedup();
        if unique.len() >= total as usize {
            self.status_notice = Some("Cannot delete all pages — at least 1 page must remain".to_string());
            self.request_redraw();
            return;
        }
        self.push_undo_snapshot();
        let deleted_count = unique.len();
        if let Some(doc) = self.doc.as_mut() {
            for &p_idx in unique.iter().rev() {
                if let Ok(page) = doc.pages_mut().get(p_idx) {
                    let _ = page.delete();
                }
            }
        }
        let new_total = self.total_pages();
        let had_bookmarks = !self.outline.bookmarks.is_empty();
        // Remap bookmarks & bw_pages in descending order so each shift stays exact
        for &p_idx in unique.iter().rev() {
            let cur_total = self.total_pages() as usize;
            PdfEngine::remap_bookmarks_after_delete(
                &mut self.outline.bookmarks,
                p_idx as usize,
                cur_total,
                self.outline.skip_pages,
                self.outline.roman_end,
            );
            if had_bookmarks {
                self.outline.bookmarks_dirty = true;
            }
            let old_bw = std::mem::take(&mut self.history.bw_pages);
            for b in old_bw {
                if b < p_idx {
                    self.history.bw_pages.insert(b);
                } else if b > p_idx {
                    self.history.bw_pages.insert(b - 1);
                }
            }
        }
        self.grid.selected_thumbs.clear();
        self.grid.last_thumb_anchor = None;
        if self.view.current_page_index >= new_total && new_total > 0 {
            self.view.current_page_index = new_total - 1;
        }
        self.invalidate_page_caches();
        self.grid.thumbnail_cache.clear();
        self.status_notice = Some(format!(
            "Deleted {deleted_count} selected page(s) — {new_total} page(s) remaining (Ctrl+Z to undo)"
        ));
        self.update_title_bar();
        self.request_redraw();
    }
}
