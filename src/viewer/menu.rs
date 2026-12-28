//! Unified Top Menu + Inline Customizable Toolbar bar and shadowed rounded dropdown menus.

use super::render::fill_rect_clipped;
use super::state::*;
use super::ui_draw::*;

impl<'a> PdfViewerApp<'a> {
    /// Returns the horizontal `(x0, x1)` range of `cat` on the unified top bar.
    pub(super) fn menu_header_x_range(&self, cat: MenuCategory, sf: f64) -> (i32, i32) {
        let s = sf as f32;
        let font_sz = (12.0 * s).clamp(10.5, 26.0);
        let pad_x = (9.0 * s).round() as i32;
        let gap = (2.0 * s).round() as i32;
        let mut cur_x = self.menu_bar_left_inset_px(sf) + (4.0 * s).round() as i32;
        for c in MenuCategory::ALL {
            let tw = measure_text(c.label(), font_sz, false).ceil() as i32;
            let w = tw + pad_x * 2;
            if c == cat {
                return (cur_x, cur_x + w);
            }
            cur_x += w + gap;
        }
        (0, 0)
    }

    /// Returns the x coordinate immediately after the last menu header (`Help`), where the
    /// inline customizable icon toolbar begins.
    pub(super) fn toolbar_start_x(&self, sf: f64) -> i32 {
        let (_, help_x1) = self.menu_header_x_range(MenuCategory::Help, sf);
        help_x1 + (6.0 * sf as f32).round() as i32
    }

    /// Hit-tests the right-aligned custom window control buttons (Minimize / Maximize / Close)
    /// on Windows and Linux. Returns `None` on macOS or in fullscreen/presentation mode.
    pub(super) fn hit_test_window_control(
        &self,
        mx: f64,
        my: f64,
        buf_w: u32,
        menu_bar_h: u32,
        sf: f64,
    ) -> Option<WindowControlAction> {
        if !self.uses_custom_titlebar_controls() || menu_bar_h == 0 {
            return None;
        }
        let y = my as i32;
        if y < 0 || y >= menu_bar_h as i32 {
            return None;
        }
        let btn_w = (38.0 * sf).round() as i32;
        let close_x0 = buf_w as i32 - btn_w;
        let max_x0 = close_x0 - btn_w;
        let min_x0 = max_x0 - btn_w;
        let x = mx as i32;
        if x >= close_x0 && x < buf_w as i32 {
            Some(WindowControlAction::Close)
        } else if x >= max_x0 && x < close_x0 {
            Some(WindowControlAction::MaximizeRestore)
        } else if x >= min_x0 && x < max_x0 {
            Some(WindowControlAction::Minimize)
        } else {
            None
        }
    }

    /// Hit-tests the clickable MicroPDF app logo on the unified top bar.
    pub(super) fn hit_test_app_logo(
        &self,
        mx: f64,
        my: f64,
        menu_bar_h: u32,
        sf: f64,
    ) -> bool {
        let Some((x, y, sz)) = self.app_logo_rect_px(menu_bar_h, sf) else {
            return false;
        };
        let pad = (3.0 * sf).round() as i32;
        let ix = mx as i32;
        let iy = my as i32;
        ix >= x - pad && ix < x + sz as i32 + pad && iy >= y - pad && iy < y + sz as i32 + pad
    }

    /// Draws the real supersampled MicroPDF application logo on the unified top bar
    /// (clickable to return to the Landing Page).
    fn draw_app_logo(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        menu_bar_h: u32,
        scale_factor: f64,
    ) {
        let Some((x, y, sz)) = self.app_logo_rect_px(menu_bar_h, scale_factor) else {
            return;
        };
        let theme = self.ui_theme();
        let s = scale_factor as f32;
        if self.hovered_widget == Some(UiHit::AppLogo) {
            let pad = (3.0 * s).round() as i32;
            fill_rounded_rect(
                buffer,
                buf_w,
                buf_h,
                x - pad,
                y - pad,
                sz + (pad * 2) as u32,
                sz + (pad * 2) as u32,
                (5.0 * s).clamp(3.0, 8.0),
                theme.hover_bg,
            );
        }

        static LOGO_CACHE: std::sync::OnceLock<std::sync::Mutex<(u32, Vec<u8>)>> =
            std::sync::OnceLock::new();
        let cache = LOGO_CACHE.get_or_init(|| std::sync::Mutex::new((0, Vec::new())));
        let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if guard.0 != sz || guard.1.len() != (sz * sz * 4) as usize {
            guard.1 = crate::app_icon::render_app_icon_rgba(sz);
            guard.0 = sz;
        }
        let rgba = &guard.1;
        for dy in 0..sz {
            let py = y + dy as i32;
            if py < 0 || py >= buf_h as i32 {
                continue;
            }
            let row_off = (py as usize) * (buf_w as usize);
            let src_row = (dy as usize) * (sz as usize) * 4;
            for dx in 0..sz {
                let px = x + dx as i32;
                if px < 0 || px >= buf_w as i32 {
                    continue;
                }
                let si = src_row + (dx as usize) * 4;
                let a = rgba[si + 3] as u32;
                if a == 0 {
                    continue;
                }
                let fg = ((rgba[si] as u32) << 16)
                    | ((rgba[si + 1] as u32) << 8)
                    | (rgba[si + 2] as u32);
                let dst = &mut buffer[row_off + px as usize];
                *dst = if a >= 255 { fg } else { blend_pixel(*dst, fg, a) };
            }
        }
    }

    pub(super) fn draw_window_controls(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        menu_bar_h: u32,
        scale_factor: f64,
    ) {
        if !self.uses_custom_titlebar_controls() || menu_bar_h == 0 {
            return;
        }
        let theme = self.ui_theme();
        let s = scale_factor as f32;

        // Right: subtle vertical separator + Minimize / Maximize-Restore / Close buttons
        let btn_w = (38.0 * scale_factor).round() as i32;
        let close_x0 = buf_w as i32 - btn_w;
        let max_x0 = close_x0 - btn_w;
        let min_x0 = max_x0 - btn_w;
        let sep_x = min_x0 - (3.0 * s).round() as i32;
        let sep_h = menu_bar_h.saturating_sub((12.0 * s).round() as u32);
        let sep_y = ((menu_bar_h.saturating_sub(sep_h)) / 2) as i32;
        if sep_x > 0 && sep_h > 2 {
            fill_rect_clipped(buffer, buf_w, buf_h, sep_x, sep_y, 1, sep_h, theme.topbar_border);
        }

        let is_max = self.window.as_ref().is_some_and(|w| w.is_maximized());
        let btn_h = menu_bar_h.saturating_sub(1);
        let cy = (btn_h / 2) as i32;
        let glyph_w = (10.0 * s).round().max(8.0) as i32;
        let glyph_h = (9.0 * s).round().max(7.0) as i32;
        let stroke = (1.3 * s).clamp(1.1, 2.2);

        for (action, x0) in [
            (WindowControlAction::Minimize, min_x0),
            (WindowControlAction::MaximizeRestore, max_x0),
            (WindowControlAction::Close, close_x0),
        ] {
            let hov = self.hovered_widget == Some(UiHit::WindowControl(action));
            if hov {
                let bg = if action == WindowControlAction::Close {
                    0x00E8_1123
                } else {
                    theme.hover_bg
                };
                fill_rect_clipped(buffer, buf_w, buf_h, x0, 0, btn_w as u32, btn_h, bg);
            }
            let fg = if hov && action == WindowControlAction::Close {
                0x00FF_FFFF
            } else if hov {
                theme.text_primary
            } else {
                theme.text_secondary
            };
            let cx = x0 + btn_w / 2;
            match action {
                WindowControlAction::Minimize => {
                    let y0 = cy + (1.0 * s).round() as i32;
                    fill_rect_clipped(
                        buffer,
                        buf_w,
                        buf_h,
                        cx - glyph_w / 2,
                        y0,
                        glyph_w as u32,
                        stroke.round().max(1.0) as u32,
                        fg,
                    );
                }
                WindowControlAction::MaximizeRestore => {
                    if is_max {
                        let rw = (glyph_w - (2.0 * s).round() as i32).max(6) as u32;
                        let rh = (glyph_h - (2.0 * s).round() as i32).max(5) as u32;
                        let fx = cx - (rw as i32) / 2 - (1.0 * s).round() as i32;
                        let fy = cy - (rh as i32) / 2 + (1.0 * s).round() as i32;
                        let off = (2.0 * s).round().max(2.0) as i32;
                        // Back square (top-right)
                        stroke_rounded_rect(buffer, buf_w, buf_h, fx + off, fy - off, rw, rh, 1.0, fg);
                        // Front square (bottom-left)
                        let front_bg = if hov { theme.hover_bg } else { theme.topbar_bg };
                        fill_rect_clipped(buffer, buf_w, buf_h, fx, fy, rw, rh, front_bg);
                        stroke_rounded_rect(buffer, buf_w, buf_h, fx, fy, rw, rh, 1.0, fg);
                    } else {
                        stroke_rounded_rect(
                            buffer,
                            buf_w,
                            buf_h,
                            cx - glyph_w / 2,
                            cy - glyph_h / 2,
                            glyph_w as u32,
                            glyph_h as u32,
                            1.0,
                            fg,
                        );
                    }
                }
                WindowControlAction::Close => {
                    let half = (4.5 * s).max(3.5);
                    let fcx = cx as f32;
                    let fcy = cy as f32;
                    draw_line_aa(buffer, buf_w, buf_h, fcx - half, fcy - half, fcx + half, fcy + half, stroke, fg);
                    draw_line_aa(buffer, buf_w, buf_h, fcx + half, fcy - half, fcx - half, fcy + half, stroke, fg);
                }
            }
        }
    }

    #[inline(never)]
    pub(super) fn draw_menu_bar(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        menu_bar_h: u32,
        scale_factor: f64,
    ) {
        if menu_bar_h == 0 {
            return;
        }
        let theme = self.ui_theme();
        let s = scale_factor as f32;
        let font_sz = (12.0 * s).clamp(10.5, 26.0);
        let rad = (5.0 * s).clamp(3.0, 10.0);

        fill_rect_clipped(buffer, buf_w, buf_h, 0, 0, buf_w, menu_bar_h, theme.topbar_bg);
        fill_rect_clipped(
            buffer,
            buf_w,
            buf_h,
            0,
            menu_bar_h.saturating_sub(1) as i32,
            buf_w,
            1,
            theme.topbar_border,
        );

        let pill_h = (22.0 * s).round().clamp(18.0, (menu_bar_h.saturating_sub(6) as f32).max(18.0)) as u32;
        let pill_y = ((menu_bar_h.saturating_sub(pill_h)) / 2) as i32;

        for cat in MenuCategory::ALL {
            let (x0, x1) = self.menu_header_x_range(cat, scale_factor);
            let w = (x1 - x0).max(0) as u32;
            let is_open = self.open_menu == Some(cat);
            let is_hover = self.hovered_widget == Some(UiHit::MenuHeader(cat));
            let cat_enabled = match cat {
                MenuCategory::Page | MenuCategory::Tools => {
                    self.doc.is_some() && !self.is_markdown_tab() && !self.is_comic_tab()
                }
                _ => true,
            };
            if is_open {
                fill_rounded_rect(buffer, buf_w, buf_h, x0, pill_y, w, pill_h, rad, theme.accent_soft_bg);
            } else if is_hover {
                fill_rounded_rect(buffer, buf_w, buf_h, x0, pill_y, w, pill_h, rad, theme.hover_bg);
            }
            let fg = if is_open {
                theme.accent_soft_fg
            } else if !cat_enabled {
                theme.text_muted
            } else if is_hover {
                theme.text_primary
            } else {
                theme.text_secondary
            };
            let pad_x = (9.0 * s).round() as i32;
            draw_text_vcenter(
                buffer,
                buf_w,
                buf_h,
                x0 + pad_x,
                pill_y,
                pill_h,
                x1,
                cat.label(),
                font_sz,
                fg,
                is_open,
            );
        }

        // Inline customizable icon toolbar directly beside Help
        let tb_x = self.toolbar_start_x(scale_factor);
        self.draw_inline_toolbar(buffer, buf_w, buf_h, tb_x, menu_bar_h, scale_factor);

        // Clickable MicroPDF logo (left) + Window Controls (right on Windows/Linux)
        self.draw_app_logo(buffer, buf_w, buf_h, menu_bar_h, scale_factor);
        self.draw_window_controls(buffer, buf_w, buf_h, menu_bar_h, scale_factor);
    }

    pub(super) fn menu_item_enabled(&self, cat: MenuCategory, idx: usize) -> bool {
        let is_md_doc = self.is_markdown_tab();
        let is_comic = self.is_comic_tab();
        let is_epub = is_md_doc && Self::is_epub_path(&self.file_path);
        let is_word = is_md_doc && Self::is_word_path(&self.file_path);
        let is_md_tex = is_md_doc && !is_epub && !is_word;
        let is_pdf = self.doc.is_some() && !is_md_doc && !is_comic;
        let has_any = is_pdf || is_md_doc || is_comic;

        match cat {
            MenuCategory::File => match idx {
                0 | 1 | 2 | 11 => true,
                3 | 4 | 6 | 7 | 12 | 13 | 14 | 15 | 16 => is_pdf,
                5 => is_pdf || is_md_tex,
                8 | 9 | 10 => !self.tabs.is_empty(),
                _ => !self.recent_files.is_empty(),
            },
            MenuCategory::View => match idx {
                0 | 4 | 5 | 10..=12 | 14 => has_any,
                1 | 3 => is_pdf || is_comic,
                7 | 8 => is_pdf || is_md_doc,
                2 | 6 | 9 | 13 | 24 => is_pdf,
                17 => !is_comic,
                _ => true,
            },
            MenuCategory::Edit => match idx {
                0 | 1 => is_pdf || (is_md_tex && self.md_editor.is_some()),
                2 => is_pdf || is_md_tex || ((is_epub || is_word) && self.epub_selection_drag.is_some()),
                3 => is_pdf || is_md_doc,
                _ => is_pdf,
            },
            MenuCategory::Page => is_pdf,
            MenuCategory::Tools => idx == 9 || is_pdf,
            MenuCategory::Export => match idx {
                5 => is_pdf || is_md_tex || is_word,
                _ => is_pdf,
            },
            MenuCategory::Favorites => match idx {
                0 => true,
                1 => has_any,
                _ => !self.favorites.all_docs().is_empty(),
            },
            MenuCategory::Help => true,
        }
    }

    pub(super) fn menu_items_for_category(&self, cat: MenuCategory) -> Vec<String> {
        let mut list: Vec<String> = cat.items().iter().map(|s| (*s).to_string()).collect();
        if cat == MenuCategory::File {
            if self.is_markdown_tab()
                && !Self::is_epub_path(&self.file_path)
                && !Self::is_word_path(&self.file_path)
            {
                if let Some(slot) = list.get_mut(5) {
                    *slot = "Save Document  S".to_string();
                }
            }
            if self.recent_files.is_empty() {
                list.push("Recent: (none)".to_string());
            } else {
                for (idx, rpath) in self.recent_files.iter().take(MAX_RECENT_FILES).enumerate() {
                    let fname = rpath
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("document.pdf");
                    list.push(format!("Recent {}: {}", idx + 1, fname));
                }
            }
        } else if cat == MenuCategory::View {
            if let Some(slot) = list.get_mut(8) {
                *slot = if self.page_turn_anim_ms == 0 {
                    "Magazine Page-Turn Speed... (Off)".to_string()
                } else {
                    format!("Magazine Page-Turn Speed... ({} ms)", self.page_turn_anim_ms)
                };
            }
        } else if cat == MenuCategory::Favorites {
            let docs = self.favorites.all_docs();
            if docs.is_empty() {
                list.push("Saved Favorites: (none yet)".to_string());
            } else {
                for (title, _) in docs.into_iter().take(12) {
                    list.push(format!("★ {}", title));
                }
            }
        } else if cat == MenuCategory::Help {
            if let Some(slot) = list.get_mut(3) {
                *slot = format!("UI Skin: Docubench / Distinct / Classic ({})", self.ui_skin.label());
            }
        }
        list
    }

    pub(super) fn menu_item_checked(&self, cat: MenuCategory, idx: usize) -> bool {
        if !self.menu_item_enabled(cat, idx) {
            return false;
        }
        match (cat, idx) {
            (MenuCategory::File, 11) => self.encrypt_config,
            (MenuCategory::File, 16) => self.save_incremental,
            (MenuCategory::View, 0) => {
                if self.is_comic_tab() {
                    self.comic.prefs.fit_mode == ComicFitMode::FitPage
                } else {
                    self.effective_layout_mode() == ViewMode::FitPage && self.view.view_mode.is_page_view()
                }
            }
            (MenuCategory::View, 1) => {
                if self.is_comic_tab() {
                    self.comic.prefs.fit_mode == ComicFitMode::FitWidth
                } else {
                    self.effective_layout_mode() == ViewMode::FitWidth && self.view.view_mode.is_page_view()
                }
            }
            (MenuCategory::View, 2) => self.effective_layout_mode() == ViewMode::FitTextWidth && self.view.view_mode.is_page_view(),
            (MenuCategory::View, 3) => {
                if self.is_comic_tab() {
                    self.comic.prefs.layout_mode == ComicLayoutMode::TwoPageSpread
                } else {
                    self.effective_layout_mode() == ViewMode::TwoPageSpread && self.view.view_mode.is_page_view()
                }
            }
            (MenuCategory::View, 4) => {
                if self.is_comic_tab() {
                    self.comic.prefs.layout_mode == ComicLayoutMode::SinglePage
                } else {
                    self.effective_scroll_mode() == ScrollMode::SinglePage
                }
            }
            (MenuCategory::View, 5) => {
                if self.is_comic_tab() {
                    self.comic.prefs.layout_mode == ComicLayoutMode::VerticalStrip
                } else {
                    self.effective_scroll_mode() == ScrollMode::ContinuousVertical
                }
            }
            (MenuCategory::View, 6) => self.effective_scroll_mode() == ScrollMode::ContinuousHorizontal,
            (MenuCategory::View, 7) => self.effective_scroll_mode() == ScrollMode::MagazineBook,
            (MenuCategory::View, 9) => self.view.view_mode == ViewMode::TextView,
            (MenuCategory::View, 13) => self.view.view_mode == ViewMode::ThumbnailGrid,
            (MenuCategory::View, 14) => self.show_bookmarks,
            (MenuCategory::View, 16) => self.is_fullscreen && !self.is_presentation,
            (MenuCategory::View, 17) => self.is_presentation,
            (MenuCategory::View, 18) => self.show_toolbar,
            (MenuCategory::View, 23) => self.ui_theme_mode == super::theme::UiThemeMode::Dark,
            (MenuCategory::Edit, 4) => self.mouse_mode == MouseMode::Select,
            (MenuCategory::Edit, 5) => self.mouse_mode == MouseMode::Highlight,
            (MenuCategory::Edit, 6) => self.mouse_mode == MouseMode::Underline,
            (MenuCategory::Edit, 7) => self.mouse_mode == MouseMode::Strikethrough,
            (MenuCategory::Edit, 8) => self.mouse_mode == MouseMode::StickyNote,
            (MenuCategory::Edit, 9) => self.mouse_mode == MouseMode::InkPen,
            (MenuCategory::Edit, 10) => self.mouse_mode == MouseMode::FreeText,
            (MenuCategory::Edit, 11) => self.mouse_mode == MouseMode::RectShape,
            (MenuCategory::Edit, 12) => self.mouse_mode == MouseMode::ArrowShape,
            (MenuCategory::Edit, 14) => self.mouse_mode == MouseMode::Measure,
            (MenuCategory::Edit, 15) => self.mouse_mode == MouseMode::Redact,
            (MenuCategory::Edit, 16) => self.mouse_mode == MouseMode::Crop,
            (MenuCategory::Edit, 17) => self.mouse_mode == MouseMode::EditObject,
            (MenuCategory::Edit, 18) => self.mouse_mode == MouseMode::InsertImage,
            (MenuCategory::Edit, 19) => self.mouse_mode == MouseMode::CircleShape,
            (MenuCategory::Edit, 20) => self.mouse_mode == MouseMode::LineShape,
            (MenuCategory::Edit, 21) => self.mouse_mode == MouseMode::Whiteout,
            (MenuCategory::Edit, 22) => self.mouse_mode == MouseMode::AddLink,
            (MenuCategory::Edit, 24) => self.mouse_mode == MouseMode::AddFormText,
            (MenuCategory::Edit, 25) => self.mouse_mode == MouseMode::AddFormCheckbox,
            (MenuCategory::Help, 3) => self.ui_skin.uses_distinct_style(),
            (MenuCategory::Help, 4) => self.should_show_quran_landing(),
            (MenuCategory::Help, 6) => self.show_bottom_bar_in_home_and_quran,
            _ => false,
        }
    }

    /// Splits a menu label like `"Open PDF in Tab (O)"` into `("Open PDF in Tab", Some("O"))`
    /// so shortcuts can be cleanly right-aligned in the dropdown.
    fn split_label_and_shortcut(item: &str) -> (&str, Option<&str>) {
        if item.starts_with("Recent")
            || item.ends_with("(default)")
            || item.ends_with("(.txt)")
            || item.ends_with("(+10%)")
            || item.ends_with("(-10%)")
            || item.ends_with("(Ampara)")
        {
            return (item, None);
        }
        if let Some(open_idx) = item.rfind(" (") {
            if item.ends_with(')') && open_idx > 2 {
                let left = &item[..open_idx];
                let sc = &item[open_idx + 2..item.len() - 1];
                return (left, Some(sc));
            }
        }
        (item, None)
    }

    fn dropdown_geometry(
        &self,
        buf_w: u32,
        menu_bar_h: u32,
        cat: MenuCategory,
        sf: f64,
    ) -> (i32, i32, u32, u32, u32, Vec<String>) {
        let s = sf as f32;
        let items = self.menu_items_for_category(cat);
        let font_sz = (12.0 * s).clamp(10.5, 26.0);
        let sc_sz = (10.5 * s).clamp(9.0, 22.0);
        let row_h = (26.0 * s).round() as u32;
        let pad_v = (6.0 * s).round() as u32;

        let mut max_w = (190.0 * s).round();
        for item in &items {
            let (lbl, sc) = Self::split_label_and_shortcut(item);
            let lw = measure_text(lbl, font_sz, false);
            let sw = sc.map(|t| measure_text(t, sc_sz, false) + 22.0 * s).unwrap_or(0.0);
            max_w = max_w.max(lw + sw + 44.0 * s);
        }
        let drop_w = (max_w.ceil() as u32).min(buf_w.saturating_sub(12));
        let drop_h = (items.len() as u32) * row_h + pad_v * 2;
        let (hx0, _) = self.menu_header_x_range(cat, sf);
        let drop_x = hx0.min((buf_w as i32 - drop_w as i32 - 6).max(4));
        let drop_y = menu_bar_h as i32 + (2.0 * s).round() as i32;
        (drop_x, drop_y, drop_w, drop_h, row_h, items)
    }

    #[inline(never)]
    pub(super) fn draw_open_menu_dropdown(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        menu_bar_h: u32,
        cat: MenuCategory,
        scale_factor: f64,
    ) {
        let theme = self.ui_theme();
        let s = scale_factor as f32;
        let (drop_x, drop_y, drop_w, drop_h, row_h, items) =
            self.dropdown_geometry(buf_w, menu_bar_h, cat, scale_factor);
        if items.is_empty() {
            return;
        }
        let pad_v = (6.0 * s).round() as i32;
        let rad = (8.0 * s).clamp(5.0, 14.0);
        let font_sz = (12.0 * s).clamp(10.5, 26.0);
        let sc_sz = (10.5 * s).clamp(9.0, 22.0);

        draw_soft_shadow(
            buffer,
            buf_w,
            buf_h,
            drop_x,
            drop_y,
            drop_w,
            drop_h,
            rad,
            (10.0 * s).round() as i32,
            (4.0 * s).round() as i32,
            theme.shadow_rgb,
            theme.shadow_max_alpha,
        );
        fill_rounded_rect(buffer, buf_w, buf_h, drop_x, drop_y, drop_w, drop_h, rad, theme.surface_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, drop_x, drop_y, drop_w, drop_h, rad, theme.border_subtle);

        let file_base_len = MenuCategory::File.items().len();
        let ic_sz = (12.0 * s).round() as u32;
        let text_indent = (26.0 * s).round() as i32;

        for (idx, item_str) in items.iter().enumerate() {
            let ry = drop_y + pad_v + (idx as i32) * (row_h as i32);
            // Draw subtle group separators between logical menu sections
            if (cat == MenuCategory::File && (idx == 3 || idx == 5 || idx == 7 || idx == 11 || idx == file_base_len))
                || (cat == MenuCategory::View && (idx == 4 || idx == 10 || idx == 13 || idx == 16 || idx == 18))
                || (cat == MenuCategory::Edit && (idx == 4 || idx == 14))
                || (cat == MenuCategory::Page && (idx == 2 || idx == 5))
                || (cat == MenuCategory::Export && idx == 2)
                || (cat == MenuCategory::Help && idx == 3)
            {
                fill_rect_clipped(
                    buffer,
                    buf_w,
                    buf_h,
                    drop_x + (8.0 * s).round() as i32,
                    ry,
                    drop_w.saturating_sub((16.0 * s).round() as u32),
                    1,
                    theme.divider,
                );
            }

            let is_disabled = item_str == "Recent: (none)"
                || item_str == "Saved Favorites: (none yet)"
                || !self.menu_item_enabled(cat, idx);
            let hovered = !is_disabled && self.hovered_widget == Some(UiHit::MenuItem(idx));
            if hovered {
                fill_rounded_rect(
                    buffer,
                    buf_w,
                    buf_h,
                    drop_x + (5.0 * s).round() as i32,
                    ry + 1,
                    drop_w.saturating_sub((10.0 * s).round() as u32),
                    row_h.saturating_sub(2),
                    (5.0 * s).max(3.0),
                    theme.accent,
                );
            }

            let disabled_fg = ((theme.text_muted >> 1) & 0x007F_7F7F) + ((theme.surface_bg >> 1) & 0x007F_7F7F);
            let fg = if is_disabled {
                disabled_fg
            } else if hovered {
                theme.text_on_accent
            } else {
                theme.text_primary
            };
            let sc_fg = if is_disabled {
                disabled_fg
            } else if hovered {
                theme.text_on_accent
            } else {
                theme.text_muted
            };

            if self.menu_item_checked(cat, idx) {
                draw_icon(
                    buffer,
                    buf_w,
                    buf_h,
                    UiIcon::Check,
                    drop_x + (9.0 * s).round() as i32,
                    ry + ((row_h.saturating_sub(ic_sz)) / 2) as i32,
                    ic_sz,
                    if hovered { theme.text_on_accent } else { theme.accent },
                );
            }

            let (lbl, sc) = Self::split_label_and_shortcut(item_str);
            let sc_w = sc.map(|t| measure_text(t, sc_sz, false).ceil() as i32).unwrap_or(0);
            let right_pad = (12.0 * s).round() as i32;
            let lbl_max_x = drop_x + drop_w as i32 - right_pad - if sc_w > 0 { sc_w + 10 } else { 0 };
            let clipped_lbl = truncate_ellipsis(lbl, (lbl_max_x - (drop_x + text_indent)).max(16) as f32, font_sz, false);
            draw_text_vcenter(buffer, buf_w, buf_h, drop_x + text_indent, ry, row_h, lbl_max_x, &clipped_lbl, font_sz, fg, false);

            if let Some(sc_txt) = sc {
                draw_text_vcenter(
                    buffer,
                    buf_w,
                    buf_h,
                    drop_x + drop_w as i32 - right_pad - sc_w,
                    ry,
                    row_h,
                    drop_x + drop_w as i32 - 4,
                    sc_txt,
                    sc_sz,
                    sc_fg,
                    false,
                );
            }
        }
    }

    pub(super) fn hit_test_menu_bar_header(
        &self,
        mx: f64,
        my: f64,
        menu_bar_h: u32,
        scale_factor: f64,
    ) -> Option<MenuCategory> {
        let ix = mx.round() as i32;
        let iy = my.round() as i32;
        if iy < 0 || iy >= menu_bar_h as i32 {
            return None;
        }
        for cat in MenuCategory::ALL {
            let (x0, x1) = self.menu_header_x_range(cat, scale_factor);
            if ix >= x0 && ix < x1 {
                return Some(cat);
            }
        }
        None
    }

    pub(super) fn hit_test_open_menu_dropdown(
        &self,
        mx: f64,
        my: f64,
        buf_w: u32,
        menu_bar_h: u32,
        scale_factor: f64,
    ) -> Option<(MenuCategory, usize)> {
        let cat = self.open_menu?;
        let s = scale_factor as f32;
        let (drop_x, drop_y, drop_w, drop_h, row_h, items) =
            self.dropdown_geometry(buf_w, menu_bar_h, cat, scale_factor);
        let pad_v = (6.0 * s).round() as i32;
        let ix = mx.round() as i32;
        let iy = my.round() as i32;
        if ix < drop_x || ix >= drop_x + drop_w as i32 || iy < drop_y + pad_v || iy >= drop_y + drop_h as i32 - pad_v {
            return None;
        }
        let idx = ((iy - (drop_y + pad_v)) / row_h as i32) as usize;
        if idx < items.len() && self.menu_item_enabled(cat, idx) {
            Some((cat, idx))
        } else {
            None
        }
    }

    pub(super) fn execute_menu_item(&mut self, cat: MenuCategory, item_idx: usize) {
        self.open_menu = None;
        if !self.menu_item_enabled(cat, item_idx) {
            self.request_redraw();
            return;
        }
        match (cat, item_idx) {
            // File menu
            (MenuCategory::File, 0) => {
                self.pending_dialog = Some(PendingDialog::Open);
            }
            (MenuCategory::File, 1) => {
                self.open_create_pdf_from_images_modal();
                return;
            }
            (MenuCategory::File, 2) => {
                self.open_combine_modal();
                return;
            }
            (MenuCategory::File, 3) => {
                self.pending_dialog = Some(PendingDialog::ImportBookmarksTxt);
            }
            (MenuCategory::File, 4) => {
                self.open_document_properties_modal();
                return;
            }
            (MenuCategory::File, 5) => {
                if self.is_markdown_tab() {
                    self.save_active_markdown();
                    return;
                }
                self.pending_dialog = Some(PendingDialog::Save);
            }
            (MenuCategory::File, 6) => {
                if self.doc.is_some() {
                    self.pending_dialog = Some(PendingDialog::SaveAs);
                }
            }
            (MenuCategory::File, 7) => {
                self.trigger_print();
            }
            (MenuCategory::File, 8) => {
                if !self.tabs.is_empty() {
                    let _ = self.request_close_action(
                        super::doc_props_modal::PendingCloseAction::CloseTab(self.active_tab),
                    );
                    return;
                }
            }
            (MenuCategory::File, 9) => {
                let _ = self.request_close_action(
                    super::doc_props_modal::PendingCloseAction::CloseOtherTabs(self.active_tab),
                );
                return;
            }
            (MenuCategory::File, 10) => {
                let _ = self.request_close_action(
                    super::doc_props_modal::PendingCloseAction::CloseAllTabs,
                );
                return;
            }
            (MenuCategory::File, 11) => {
                self.encrypt_config = !self.encrypt_config;
                self.save_session_to_ini();
                self.status_notice = Some(if self.encrypt_config {
                    "Obfuscated micropdf.ini enabled (portable scrambling; MicroPDF opens it automatically)".to_string()
                } else {
                    "Plain-text micropdf.ini enabled".to_string()
                });
                self.update_title_bar();
                self.request_redraw();
            }
            (MenuCategory::File, 12) => {
                if let Some(doc) = self.doc.as_ref() {
                    let meta = doc.metadata();
                    let get = |t: pdfium_render::prelude::PdfDocumentMetadataTagType| {
                        meta.get(t).map(|v| v.value().trim().to_string()).unwrap_or_default()
                    };
                    let prefill = format!(
                        "{} | {} | {} | {}",
                        get(pdfium_render::prelude::PdfDocumentMetadataTagType::Title),
                        get(pdfium_render::prelude::PdfDocumentMetadataTagType::Author),
                        get(pdfium_render::prelude::PdfDocumentMetadataTagType::Subject),
                        get(pdfium_render::prelude::PdfDocumentMetadataTagType::Keywords),
                    );
                    self.input_mode = InputMode::EditMetadataPrompt { input: prefill };
                    self.status_notice = Some(
                        "Edit Metadata (Title | Author | Subject | Keywords) and press Enter".to_string(),
                    );
                }
            }
            (MenuCategory::File, 13) => {
                if self.doc.is_some() {
                    if self.ui_skin.is_docubench() {
                        self.open_inspector_panel(super::inspector::InspectorPanel::Security(
                            super::inspector::SecurityInspectorState {
                                focus: super::inspector::SecurityFieldFocus::Password,
                                ..Default::default()
                            },
                        ));
                    } else {
                        self.input_mode = InputMode::EncryptPdfPrompt {
                            password_input: String::new(),
                            allow_print: true,
                            allow_copy: false,
                            allow_modify: false,
                        };
                        self.status_notice = Some(
                            "Protect PDF (AES-256): type open password, F2/F3/F4 toggle Print/Copy/Edit, Enter saves copy"
                                .to_string(),
                        );
                    }
                }
            }
            (MenuCategory::File, 14) => {
                if let Some(doc) = self.doc.as_ref() {
                    let bytes_res = if !self.file_path.as_os_str().is_empty() && self.file_path.exists() {
                        std::fs::read(&self.file_path).ok()
                    } else {
                        doc.save_to_bytes().ok()
                    };
                    if let Some(bytes) = bytes_res {
                        let sigs = crate::pdf_security::inspect_pdf_signatures(&bytes);
                        if sigs.is_empty() {
                            self.status_notice = Some(
                                "Digital Signatures: No signature dictionaries found in this PDF".to_string(),
                            );
                        } else {
                            let summary: Vec<String> = sigs
                                .iter()
                                .map(|s| {
                                    let status = s.crypto_status.status_label(s.covers_whole_file);
                                    let rsn = if s.reason.is_empty() { String::new() } else { format!(" — {}", s.reason) };
                                    let dt = if s.date.is_empty() { String::new() } else { format!(" · {}", s.date) };
                                    format!("{} [{} | {}{}{}]", s.signer_name, status, s.sub_filter, rsn, dt)
                                })
                                .collect();
                            let valid_count = sigs
                                .iter()
                                .filter(|s| s.byte_range_ok && s.crypto_status.is_crypto_valid())
                                .count();
                            self.status_notice = Some(format!(
                                "Signatures ({}/{} valid): {}",
                                valid_count,
                                sigs.len(),
                                summary.join("; ")
                            ));
                        }
                    }
                }
            }
            (MenuCategory::File, 15) => {
                self.save_incremental = !self.save_incremental;
                self.status_notice = Some(if self.save_incremental {
                    "Save Mode: Incremental (append-only; preserves original bytes & signatures)"
                        .to_string()
                } else {
                    "Save Mode: Full Rewrite (compact file size)".to_string()
                });
            }
            (MenuCategory::File, 16) => {
                if self.doc.is_some() {
                    if self.ui_skin.is_docubench() {
                        self.pdf_mode = PdfWorkspaceMode::Tools;
                        self.open_inspector_panel(super::inspector::InspectorPanel::Security(
                            super::inspector::SecurityInspectorState::default(),
                        ));
                    } else if let Some(p12_path) = rfd::FileDialog::new()
                        .set_title("Choose PKCS#12 Signing Certificate (.pfx / .p12)")
                        .add_filter("PKCS#12 Certificate", &["p12", "pfx"])
                        .pick_file()
                    {
                        self.input_mode = InputMode::SignPdfPassphrasePrompt {
                            p12_path,
                            passphrase_input: String::new(),
                        };
                        self.status_notice = Some(
                            "Sign PDF (.pfx/.p12): enter certificate passphrase and press Enter to save signed copy"
                                .to_string(),
                        );
                    }
                }
            }
            (MenuCategory::File, idx) if idx >= MenuCategory::File.items().len() => {
                let recent_idx = idx - MenuCategory::File.items().len();
                if let Some(rpath) = self.recent_files.get(recent_idx).cloned() {
                    let fname = rpath
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("document.pdf")
                        .to_string();
                    let res = if !self.has_any_document() {
                        self.load_document(rpath)
                    } else {
                        self.open_document_in_new_tab(rpath)
                    };
                    if let Err(e) = res {
                        self.status_notice = Some(format!("Failed to open recent '{fname}': {e}"));
                    }
                }
            }

            // View menu
            (MenuCategory::View, 0) => {
                if self.is_comic_tab() {
                    self.comic.prefs.fit_mode = ComicFitMode::FitPage;
                    self.view.zoom_level = 1.0;
                    self.view.scroll_y = 0.0;
                    self.view.pan_x = 0.0;
                    self.save_session_to_ini();
                    self.status_notice = Some("Comic Fit: Fit Page".to_string());
                } else {
                    self.set_view_mode(ViewMode::FitPage);
                }
            }
            (MenuCategory::View, 1) => {
                if self.is_comic_tab() {
                    self.comic.prefs.fit_mode = ComicFitMode::FitWidth;
                    self.view.zoom_level = 1.0;
                    self.view.scroll_y = 0.0;
                    self.view.pan_x = 0.0;
                    self.save_session_to_ini();
                    self.status_notice = Some("Comic Fit: Fit Width".to_string());
                } else {
                    self.set_view_mode(ViewMode::FitWidth);
                }
            }
            (MenuCategory::View, 2) => self.set_view_mode(ViewMode::FitTextWidth),
            (MenuCategory::View, 3) => {
                if self.is_comic_tab() {
                    self.comic.prefs.layout_mode = ComicLayoutMode::TwoPageSpread;
                    self.view.scroll_y = 0.0;
                    self.view.pan_x = 0.0;
                    self.save_session_to_ini();
                    self.status_notice = Some("Comic Layout: 2-Page Spread".to_string());
                } else {
                    self.set_view_mode(ViewMode::TwoPageSpread);
                }
            }
            (MenuCategory::View, 4) => {
                if self.is_comic_tab() {
                    self.comic.prefs.layout_mode = ComicLayoutMode::SinglePage;
                    self.view.scroll_y = 0.0;
                    self.view.pan_x = 0.0;
                    self.save_session_to_ini();
                    self.status_notice = Some("Comic Layout: Single Page".to_string());
                    self.update_title_bar();
                    self.request_redraw();
                    return;
                }
                self.set_scroll_mode(ScrollMode::SinglePage);
                return;
            }
            (MenuCategory::View, 5) => {
                if self.is_comic_tab() {
                    self.comic.prefs.layout_mode = ComicLayoutMode::VerticalStrip;
                    self.view.scroll_y = 0.0;
                    self.view.pan_x = 0.0;
                    self.save_session_to_ini();
                    self.status_notice = Some("Comic Layout: Vertical Strip".to_string());
                    self.update_title_bar();
                    self.request_redraw();
                    return;
                }
                self.set_scroll_mode(ScrollMode::ContinuousVertical);
                return;
            }
            (MenuCategory::View, 6) => {
                self.set_scroll_mode(ScrollMode::ContinuousHorizontal);
                return;
            }
            (MenuCategory::View, 7) => {
                self.set_scroll_mode(ScrollMode::MagazineBook);
                return;
            }
            (MenuCategory::View, 8) => {
                self.input_mode = InputMode::PageTurnSpeed {
                    input: self.page_turn_anim_ms.to_string(),
                };
            }
            (MenuCategory::View, 9) => {
                if self.view.view_mode == ViewMode::TextView {
                    self.set_view_mode(self.view.last_page_view_mode);
                } else {
                    self.set_view_mode(ViewMode::TextView);
                }
            }
            (MenuCategory::View, 10) => self.zoom_by_step(1.25),
            (MenuCategory::View, 11) => self.zoom_by_step(0.8),
            (MenuCategory::View, 12) => self.reset_zoom(),
            (MenuCategory::View, 13) => self.toggle_view_mode(),
            (MenuCategory::View, 14) => {
                self.show_bookmarks = !self.show_bookmarks;
                self.invalidate_page_caches();
                self.status_notice = Some(if self.show_bookmarks {
                    "Bookmarks Sidebar ON".to_string()
                } else {
                    "Bookmarks Sidebar OFF".to_string()
                });
            }
            (MenuCategory::View, 15) => {
                self.set_reading_filter(self.reading_filter.next());
                return;
            }
            (MenuCategory::View, 16) => self.toggle_fullscreen(),
            (MenuCategory::View, 17) => {
                if self.is_presentation {
                    self.exit_presentation_or_fullscreen();
                } else {
                    self.enter_presentation_mode();
                }
            }
            (MenuCategory::View, 18) => {
                self.show_toolbar = !self.show_toolbar;
                self.save_session_to_ini();
                self.status_notice = Some(if self.show_toolbar {
                    "Toolbar shown beside menus".to_string()
                } else {
                    "Toolbar hidden (re-enable via View -> Show Toolbar)".to_string()
                });
            }
            (MenuCategory::View, 19) => {
                if self.ui_skin.is_docubench() {
                    self.show_preferences_modal = true;
                } else {
                    self.show_customize_toolbar = true;
                }
            }
            (MenuCategory::View, 20) => {
                self.adjust_ui_scale(0.10);
                return;
            }
            (MenuCategory::View, 21) => {
                self.adjust_ui_scale(-0.10);
                return;
            }
            (MenuCategory::View, 22) => {
                self.reset_ui_scale();
                return;
            }
            (MenuCategory::View, 23) => {
                self.toggle_ui_theme_mode();
            }
            (MenuCategory::View, 24) => {
                self.open_pdf_layers_modal();
            }

            // Edit menu
            (MenuCategory::Edit, 0) => self.perform_undo(),
            (MenuCategory::Edit, 1) => self.perform_redo(),
            (MenuCategory::Edit, 2) => self.copy_selected_text_to_clipboard(),
            (MenuCategory::Edit, 3) => {
                self.open_find_ui();
                return;
            }
            (MenuCategory::Edit, 4) => {
                self.mouse_mode = MouseMode::Select;
                self.status_notice = Some(
                    "Mouse Mode: Select Text (Drag or double-click text, Ctrl/Cmd+C to copy)"
                        .to_string(),
                );
            }
            (MenuCategory::Edit, 5) => {
                self.mouse_mode = MouseMode::Highlight;
                self.status_notice = Some(format!(
                    "Annotate: Highlight ({}) — drag across text",
                    self.annotation_color.label()
                ));
            }
            (MenuCategory::Edit, 6) => {
                self.mouse_mode = MouseMode::Underline;
                self.status_notice = Some(format!(
                    "Annotate: Underline ({}) — drag across text",
                    self.annotation_color.label()
                ));
            }
            (MenuCategory::Edit, 7) => {
                self.mouse_mode = MouseMode::Strikethrough;
                self.status_notice = Some(format!(
                    "Annotate: Strikethrough ({}) — drag across text",
                    self.annotation_color.label()
                ));
            }
            (MenuCategory::Edit, 8) => {
                self.mouse_mode = MouseMode::StickyNote;
                self.status_notice = Some(format!(
                    "Annotate: Sticky Note ({}) — click page to place note",
                    self.annotation_color.label()
                ));
            }
            (MenuCategory::Edit, 9) => {
                self.mouse_mode = MouseMode::InkPen;
                self.status_notice = Some(format!(
                    "Annotate: Freehand Pen ({}) — drag to draw",
                    self.annotation_color.label()
                ));
            }
            (MenuCategory::Edit, 10) => {
                self.mouse_mode = MouseMode::FreeText;
                self.status_notice = Some(format!(
                    "Annotate: Text Box ({}) — click page to add text",
                    self.annotation_color.label()
                ));
            }
            (MenuCategory::Edit, 11) => {
                self.mouse_mode = MouseMode::RectShape;
                self.status_notice = Some(format!(
                    "Annotate: Rectangle ({}) — drag box",
                    self.annotation_color.label()
                ));
            }
            (MenuCategory::Edit, 12) => {
                self.mouse_mode = MouseMode::ArrowShape;
                self.status_notice = Some(format!(
                    "Annotate: Arrow ({}) — drag start to tip",
                    self.annotation_color.label()
                ));
            }
            (MenuCategory::Edit, 13) => {
                self.annotation_color = self.annotation_color.next();
                self.status_notice = Some(format!(
                    "Annotation color: {}",
                    self.annotation_color.label()
                ));
            }
            (MenuCategory::Edit, 14) => {
                self.mouse_mode = MouseMode::Measure;
                self.last_measurement = None;
                self.status_notice = Some(
                    "Measure Tool: Drag between any two points on a page to measure length, area & angle (Esc exits)"
                        .to_string(),
                );
            }
            (MenuCategory::Edit, 15) => {
                self.mouse_mode = MouseMode::Redact;
                self.status_notice = Some(
                    "Mouse Mode: Black-Box Redact (Drag red box to permanently purge & black out)"
                        .to_string(),
                );
            }
            (MenuCategory::Edit, 16) => {
                self.mouse_mode = MouseMode::Crop;
                self.status_notice = Some(
                    "Mouse Mode: Crop Page Area (Drag green box to crop page)".to_string(),
                );
            }
            (MenuCategory::Edit, 17) => {
                self.enter_object_edit_mode();
            }
            (MenuCategory::Edit, 18) => {
                self.start_insert_image_mode();
            }
            (MenuCategory::Edit, 19) => {
                self.mouse_mode = MouseMode::CircleShape;
                self.status_notice = Some(
                    "Annotate: Circle / Ellipse (Drag to draw an oval or circle; Esc exits)"
                        .to_string(),
                );
            }
            (MenuCategory::Edit, 20) => {
                self.mouse_mode = MouseMode::LineShape;
                self.status_notice = Some(
                    "Annotate: Straight Line (Drag to draw; hold Shift to snap 45°; Esc exits)"
                        .to_string(),
                );
            }
            (MenuCategory::Edit, 21) => {
                self.mouse_mode = MouseMode::Whiteout;
                self.status_notice = Some(
                    "WHITEOUT & TYPE OVER (Visual cover-up — not Redaction): Drag over area to cover & type replacement (Esc exits)"
                        .to_string(),
                );
            }
            (MenuCategory::Edit, 22) => {
                self.mouse_mode = MouseMode::AddLink;
                self.status_notice = Some(
                    "Add Link: Drag a box over any text/area to attach a URL or Page Jump (Esc exits)"
                        .to_string(),
                );
            }
            (MenuCategory::Edit, 23) => {
                let next = if self.annotation_stroke_width < 1.5 {
                    2.0
                } else if self.annotation_stroke_width < 2.8 {
                    3.5
                } else if self.annotation_stroke_width < 4.2 {
                    5.0
                } else if self.annotation_stroke_width < 5.5 {
                    6.0
                } else if self.annotation_stroke_width < 7.0 {
                    8.0
                } else if self.annotation_stroke_width < 9.0 {
                    10.0
                } else if self.annotation_stroke_width < 11.0 {
                    12.0
                } else {
                    1.0
                };
                self.annotation_stroke_width = next;
                self.status_notice = Some(format!(
                    "Annotation stroke width: {:.1} pt (applies to Pen, Rectangle, Circle, Arrow, Line)",
                    next
                ));
            }
            (MenuCategory::Edit, 24) => {
                self.mouse_mode = MouseMode::AddFormText;
                self.status_notice = Some(
                    "Form Builder: Drag a box to place a fillable Text Field (Esc exits)".to_string(),
                );
            }
            (MenuCategory::Edit, 25) => {
                self.mouse_mode = MouseMode::AddFormCheckbox;
                self.status_notice = Some(
                    "Form Builder: Drag a box to place a fillable Checkbox (Esc exits)".to_string(),
                );
            }

            // Page menu
            (MenuCategory::Page, 0) => {
                self.input_mode = InputMode::JumpToPage {
                    input: String::new(),
                };
            }
            (MenuCategory::Page, 1) => {
                let target = if self.view.view_mode == ViewMode::ThumbnailGrid {
                    self.grid.hovered_thumb.unwrap_or(self.view.current_page_index)
                } else {
                    self.view.current_page_index
                };
                self.rotate_page_clockwise(target);
            }
            (MenuCategory::Page, 2) => {
                self.open_deskew_bar();
                return;
            }
            (MenuCategory::Page, 3) => self.insert_blank_page_after_current(),
            (MenuCategory::Page, 4) => self.insert_blank_page_before_current(),
            (MenuCategory::Page, 5) => {
                let target = if self.view.view_mode == ViewMode::ThumbnailGrid {
                    self.grid.hovered_thumb.unwrap_or(self.view.current_page_index)
                } else {
                    self.view.current_page_index
                };
                self.open_insert_pdf_modal(false, target);
                return;
            }
            (MenuCategory::Page, 6) => self.delete_current_page(),
            (MenuCategory::Page, 7) => {
                let target = if self.view.view_mode == ViewMode::ThumbnailGrid {
                    self.grid.hovered_thumb.unwrap_or(self.view.current_page_index)
                } else {
                    self.view.current_page_index
                };
                self.convert_page_to_bw_in_place(target);
            }
            (MenuCategory::Page, 8) => self.reset_current_page_crop(),

            // Tools menu
            (MenuCategory::Tools, 0) => {
                self.open_page_number_modal();
                return;
            }
            (MenuCategory::Tools, 1) => {
                self.open_header_footer_modal();
                return;
            }
            (MenuCategory::Tools, 2) => {
                self.open_watermark_modal();
                return;
            }
            (MenuCategory::Tools, 3) => {
                self.open_stamp_manager_modal();
                return;
            }
            (MenuCategory::Tools, 4) => {
                self.input_mode = InputMode::SplitRange {
                    input: String::new(),
                };
            }
            (MenuCategory::Tools, 5) => {
                self.open_split_pages_modal();
                return;
            }
            (MenuCategory::Tools, 6) => {
                if self.doc.is_some() {
                    self.pending_dialog = Some(PendingDialog::PickComparePdf);
                } else {
                    self.status_notice = Some("Open a PDF first before starting Compare Mode".to_string());
                }
            }
            (MenuCategory::Tools, 7) => self.flatten_and_unlock_current_pdf(),
            (MenuCategory::Tools, 8) => self.open_optimize_prompt(),
            (MenuCategory::Tools, 9) => {
                self.open_batch_optimize_modal();
                return;
            }
            (MenuCategory::Tools, 10) => {
                self.open_ocr_modal();
                return;
            }
            (MenuCategory::Tools, 11) => {
                self.start_ocr_snip_mode();
                return;
            }
            (MenuCategory::Tools, 12) => {
                self.export_annotations_summary_dialog();
            }
            (MenuCategory::Tools, 13) => {
                self.open_scrape_inspector();
                return;
            }

            // Export menu
            (MenuCategory::Export, 0) => {
                if self.doc.is_some() {
                    self.pending_dialog = Some(PendingDialog::ExportDocx);
                } else {
                    self.status_notice = Some("Open a PDF first to export to Word (.docx)".to_string());
                }
            }
            (MenuCategory::Export, 1) => {
                self.open_excel_export_modal();
                return;
            }
            (MenuCategory::Export, 2) => {
                if self.doc.is_some() {
                    self.pending_dialog = Some(PendingDialog::ExportMarkdown);
                } else {
                    self.status_notice = Some("Open a PDF first to export to Markdown (.md)".to_string());
                }
            }
            (MenuCategory::Export, 3) => {
                if self.doc.is_some() {
                    self.pending_dialog = Some(PendingDialog::ExportLatex);
                } else {
                    self.status_notice = Some("Open a PDF first to export to LaTeX (.tex)".to_string());
                }
            }
            (MenuCategory::Export, 4) => {
                self.open_export_images_modal();
                return;
            }
            (MenuCategory::Export, 5) => {
                if self.is_markdown_tab() {
                    self.pending_dialog = Some(PendingDialog::ExportMdEpub);
                } else if self.doc.is_some() {
                    self.pending_dialog = Some(PendingDialog::ExportEpub);
                } else {
                    self.status_notice = Some("Open a PDF, Markdown, LaTeX, or Word file first to export as EPUB".to_string());
                }
            }

            // Favorites menu
            (MenuCategory::Favorites, 0) => {
                self.open_favorites_modal();
                return;
            }
            (MenuCategory::Favorites, 1) => {
                self.star_current_document(None);
                return;
            }
            (MenuCategory::Favorites, idx) if idx >= MenuCategory::Favorites.items().len() => {
                let fav_idx = idx - MenuCategory::Favorites.items().len();
                let docs = self.favorites.all_docs();
                if let Some((fname, path)) = docs.get(fav_idx).cloned() {
                    let res = if !self.has_any_document() {
                        self.load_document(path)
                    } else {
                        self.open_document_in_new_tab(path)
                    };
                    if let Err(e) = res {
                        self.status_notice = Some(format!("Failed to open favorite '{fname}': {e}"));
                    }
                }
            }

            // Help menu
            (MenuCategory::Help, 0) => {
                self.open_user_guide_modal();
                return;
            }
            (MenuCategory::Help, 1) => {
                self.show_help_overlay = !self.show_help_overlay;
                self.show_bookmark_format_overlay = false;
                self.show_about_overlay = false;
                self.user_guide_modal = None;
            }
            (MenuCategory::Help, 2) => {
                self.show_bookmark_format_overlay = !self.show_bookmark_format_overlay;
                self.show_help_overlay = false;
                self.show_about_overlay = false;
                self.user_guide_modal = None;
            }
            (MenuCategory::Help, 3) => {
                let next = self.ui_skin.toggle();
                self.set_ui_skin(next);
                self.status_notice = Some(format!("UI Skin: {}", self.ui_skin.label()));
            }
            (MenuCategory::Help, 4) => {
                self.landing_page_mode = self.landing_page_mode.toggle();
                self.showing_today_tab = false;
                self.showing_landing_tab = true;
                if self.landing_page_mode == LandingPageMode::QuranAmpara {
                    self.ensure_quran_loaded();
                } else {
                    self.drop_quran_if_unused();
                }
                self.save_session_to_ini();
                self.status_notice = Some(format!("Landing Page: {}", self.landing_page_mode.label()));
            }
            (MenuCategory::Help, 5) => {
                self.open_vault_password_modal();
                return;
            }
            (MenuCategory::Help, 6) => {
                self.show_bottom_bar_in_home_and_quran = !self.show_bottom_bar_in_home_and_quran;
                self.save_session_to_ini();
                self.status_notice = Some(if self.show_bottom_bar_in_home_and_quran {
                    "Bottom Bar in Today & Quran: Shown".to_string()
                } else {
                    "Bottom Bar in Today & Quran: Hidden".to_string()
                });
            }
            (MenuCategory::Help, 7) => {
                self.show_about_overlay = !self.show_about_overlay;
                self.show_help_overlay = false;
                self.show_bookmark_format_overlay = false;
                self.user_guide_modal = None;
            }
            _ => {}
        }
        self.update_title_bar();
        self.request_redraw();
    }
}
