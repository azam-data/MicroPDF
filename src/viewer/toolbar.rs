//! Customizable compact icon toolbar rendered inline beside the menus on the unified top bar,
//! plus the lightweight "Customize Toolbar..." checklist overlay.
//! Page navigation, page zoom, view modes, reading filter, fullscreen, and presentation live
//! centered on the Bottom View Bar (`bottom_bar.rs`).

use super::render::{blend_rect_rgba, fill_rect_clipped};
use super::state::*;
use super::ui_draw::*;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ToolbarItem {
    Sidebar = 0,
    Grid = 1,
    Open = 2,
    Save = 3,
    SaveAs = 4,
    Print = 5,
    Annotations = 6,
    EditTools = 7,
    Rotate = 8,
    Search = 9,
    UiScale = 10,
    ThemeToggle = 11,
}

impl ToolbarItem {
    pub const COUNT: usize = 12;

    pub const ALL: [ToolbarItem; Self::COUNT] = [
        ToolbarItem::Sidebar,
        ToolbarItem::Grid,
        ToolbarItem::Open,
        ToolbarItem::Save,
        ToolbarItem::SaveAs,
        ToolbarItem::Print,
        ToolbarItem::Annotations,
        ToolbarItem::EditTools,
        ToolbarItem::Rotate,
        ToolbarItem::Search,
        ToolbarItem::UiScale,
        ToolbarItem::ThemeToggle,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Sidebar => "sidebar",
            Self::Grid => "grid",
            Self::Open => "open",
            Self::Save => "save",
            Self::SaveAs => "save_as",
            Self::Print => "print",
            Self::Annotations => "annotations",
            Self::EditTools => "edit_tools",
            Self::Rotate => "rotate",
            Self::Search => "search",
            Self::UiScale => "ui_scale",
            Self::ThemeToggle => "theme",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Sidebar => "Bookmarks Sidebar (B)",
            Self::Grid => "Thumbnail Grid (Tab)",
            Self::Open => "Open Documents (O)",
            Self::Save => "Save PDF (S)",
            Self::SaveAs => "Save As... (Ctrl+Shift+S)",
            Self::Print => "Print Preview (Ctrl+P)",
            Self::Annotations => "Annotations (Highlight/Underline/Strike/Note/Pen/Text/Shapes)",
            Self::EditTools => "Edit Tools (Redact / Crop / Stamp)",
            Self::Rotate => "Rotate Page 90° (Ctrl+R)",
            Self::Search => "Find in the document (Ctrl+F)",
            Self::UiScale => "Zoom Interface (UI Scale - / % / +)",
            Self::ThemeToggle => "Light / Dark UI Toggle",
        }
    }

    pub fn from_key(s: &str) -> Option<Self> {
        let k = s.trim();
        if k.eq_ignore_ascii_case("tools") {
            return Some(Self::Annotations);
        }
        Self::ALL.into_iter().find(|item| item.key().eq_ignore_ascii_case(k))
    }

    pub fn default_enabled(self) -> bool {
        !matches!(self, Self::Sidebar | Self::Grid)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolbarConfig {
    pub enabled: [bool; ToolbarItem::COUNT],
}

impl Default for ToolbarConfig {
    fn default() -> Self {
        let mut enabled = [false; ToolbarItem::COUNT];
        for item in ToolbarItem::ALL {
            enabled[item as usize] = item.default_enabled();
        }
        Self { enabled }
    }
}

impl ToolbarConfig {
    pub fn is_enabled(&self, item: ToolbarItem) -> bool {
        self.enabled[item as usize]
    }

    pub fn toggle(&mut self, item: ToolbarItem) {
        let idx = item as usize;
        self.enabled[idx] = !self.enabled[idx];
    }

    pub fn to_ini_str(&self) -> String {
        let keys: Vec<&str> = ToolbarItem::ALL
            .into_iter()
            .filter(|&it| self.is_enabled(it))
            .map(ToolbarItem::key)
            .collect();
        if keys.is_empty() {
            "none".to_string()
        } else {
            keys.join(",")
        }
    }

    pub fn from_ini_str(s: &str) -> Self {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return Self::default();
        }
        if trimmed.eq_ignore_ascii_case("none") {
            return Self {
                enabled: [false; ToolbarItem::COUNT],
            };
        }
        let mut enabled = [false; ToolbarItem::COUNT];
        let mut any_matched = false;
        for part in trimmed.split(',') {
            if let Some(item) = ToolbarItem::from_key(part) {
                enabled[item as usize] = true;
                any_matched = true;
            }
        }
        if any_matched {
            Self { enabled }
        } else {
            Self::default()
        }
    }
}

/// Every clickable action exposed by the inline top toolbar.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ToolbarAction {
    ToggleSidebar,
    ToggleGrid,
    Open,
    Save,
    SaveAs,
    Print,
    ToolSelect,
    ToolHand,
    ToolHighlight,
    ToolUnderline,
    ToolStrikethrough,
    ToolStickyNote,
    ToolInkPen,
    ToolFreeText,
    ToolRectShape,
    ToolArrowShape,
    CycleAnnotationColor,
    ToolRedact,
    ToolCrop,
    ToolStamp,
    RotatePage,
    FindText,
    MdModePreview,
    MdModeSplit,
    MdModeEdit,
    MdSave,
    MdZoomOut,
    MdZoomReset,
    MdZoomIn,
    MdReload,
    MdExportPrint,
    ComicToggleRtl,
    ComicCycleLayout,
    ComicToggleCoverFirst,
    ComicCycleFit,
    ComicZoomOut,
    ComicZoomReset,
    ComicZoomIn,
    ComicReload,
    UiScaleDown,
    UiScaleReset,
    UiScaleUp,
    ToggleTheme,
}

impl ToolbarAction {
    pub fn tooltip(self) -> &'static str {
        match self {
            Self::ToggleSidebar => "Bookmarks / Pages Sidebar (B)",
            Self::ToggleGrid => "Thumbnail Grid (Tab)",
            Self::Open => "Open Documents (PDF / MD / LaTeX / EPUB / DOCX / CBZ) (O)",
            Self::Save => "Save (S / Ctrl+S)",
            Self::SaveAs => "Save As... (Ctrl+Shift+S)",
            Self::Print => "Print Preview / Export (Ctrl+P)",
            Self::ToolSelect => "Select Text Tool (default)",
            Self::ToolHand => "Hand Tool (click & drag to pan)",
            Self::ToolHighlight => "Highlight Text (drag across text)",
            Self::ToolUnderline => "Underline Text (drag across text)",
            Self::ToolStrikethrough => "Strikethrough Text (drag across text)",
            Self::ToolStickyNote => "Sticky Note / Comment (click on page)",
            Self::ToolInkPen => "Freehand Pen / Ink (drag to draw)",
            Self::ToolFreeText => "Text Box / FreeText (click on page)",
            Self::ToolRectShape => "Rectangle Shape (drag box)",
            Self::ToolArrowShape => "Arrow Shape (drag start to tip)",
            Self::CycleAnnotationColor => "Click to Cycle Annotation Color",
            Self::ToolRedact => "Black-Box Redact (drag area)",
            Self::ToolCrop => "Crop Page Area (drag area)",
            Self::ToolStamp => "Stamp Signature / Image (P)",
            Self::RotatePage => "Rotate Page 90° (Ctrl+R)",
            Self::FindText => "Find in the document (Ctrl+F)",
            Self::MdModePreview => "Preview Mode",
            Self::MdModeSplit => "Split Editor & Live Preview",
            Self::MdModeEdit => "Source Editor Mode",
            Self::MdSave => "Save Document (Ctrl+S)",
            Self::MdZoomOut => "Zoom Out (-)",
            Self::MdZoomReset => "Reset Zoom to 100% (0)",
            Self::MdZoomIn => "Zoom In (+)",
            Self::MdReload => "Reload File from Disk",
            Self::MdExportPrint => "Export to PDF / Word / EPUB or Print (Ctrl+P)",
            Self::ComicToggleRtl => "Toggle Reading Direction: LTR / RTL Manga (R)",
            Self::ComicCycleLayout => "Cycle Comic Layout: Single / 2-Page Spread / Vertical Strip (D = Single/2-Page)",
            Self::ComicToggleCoverFirst => "Keep First Page (Cover) Solo in 2-Page Spread",
            Self::ComicCycleFit => "Cycle Image Fit: Fit Page (F) / Fit Width (W) / Fit Height",
            Self::ComicZoomOut => "Zoom Out (-)",
            Self::ComicZoomReset => "Reset Zoom to 100% (0)",
            Self::ComicZoomIn => "Zoom In (+)",
            Self::ComicReload => "Reload Comic Archive from Disk",
            Self::UiScaleDown => "Shrink Interface Scale (-10%)",
            Self::UiScaleReset => "Reset Interface Scale to 100%",
            Self::UiScaleUp => "Enlarge Interface Scale (+10%)",
            Self::ToggleTheme => "Switch Light / Dark UI Theme",
        }
    }
}

#[derive(Clone)]
pub(super) struct ToolbarWidgetRect {
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) w: u32,
    pub(super) h: u32,
    pub(super) action: ToolbarAction,
    pub(super) icon: Option<UiIcon>,
    pub(super) label: Option<String>,
    pub(super) swatch_rgb: Option<u32>,
    pub(super) active: bool,
    pub(super) accent_dot: bool,
}

#[derive(Clone, Copy)]
pub(super) struct ToolbarSepX(pub(super) i32);

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum CustomizeHit {
    ToggleItem(ToolbarItem),
    ResetDefaults,
    Done,
    InsideModal,
}

impl<'a> PdfViewerApp<'a> {
    pub(super) fn compute_inline_toolbar_layout(
        &self,
        start_x: i32,
        buf_w: u32,
        bar_h: u32,
        sf: f64,
    ) -> (Vec<ToolbarWidgetRect>, Vec<ToolbarSepX>) {
        self.compute_inline_toolbar_layout_at(start_x, 0, buf_w, bar_h, true, true, sf)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn compute_inline_toolbar_layout_at(
        &self,
        start_x: i32,
        top_y: i32,
        buf_w: u32,
        bar_h: u32,
        reserve_window_controls: bool,
        include_right_chrome: bool,
        sf: f64,
    ) -> (Vec<ToolbarWidgetRect>, Vec<ToolbarSepX>) {
        if (!self.show_toolbar && include_right_chrome) || bar_h == 0 || buf_w < 200 {
            return (Vec::new(), Vec::new());
        }

        let s = sf as f32;
        let btn_h = (22.0 * s).round().clamp(16.0, ((bar_h as f32) - 4.0).max(16.0)) as u32;
        let btn_y = top_y + ((bar_h.saturating_sub(btn_h)) / 2) as i32;
        let sq_w = (23.0 * s).round().max(18.0) as u32;
        let gap = (2.0 * s).round().max(1.0) as i32;
        let sep_pad = (5.0 * s).round().max(3.0) as i32;
        let right_margin = (8.0 * s).round() as i32;
        let font_sz = (10.5 * s).clamp(8.5, 20.0);

        let mut widgets = Vec::with_capacity(24);
        let mut seps = Vec::with_capacity(6);
        let mut right_edge = (buf_w as i32)
            - right_margin
            - if reserve_window_controls {
                self.window_controls_width_px(sf)
            } else {
                0
            };

        if include_right_chrome {
            // Right-aligned Theme Toggle
            if self.toolbar_config.is_enabled(ToolbarItem::ThemeToggle) {
                let x = right_edge - (sq_w as i32);
                if x > start_x + 20 {
                    let ic = match self.ui_theme_mode {
                        super::theme::UiThemeMode::Light => UiIcon::Moon,
                        super::theme::UiThemeMode::Dark => UiIcon::Sun,
                    };
                    widgets.push(ToolbarWidgetRect {
                        x,
                        y: btn_y,
                        w: sq_w,
                        h: btn_h,
                        action: ToolbarAction::ToggleTheme,
                        icon: Some(ic),
                        label: None,
                        swatch_rgb: None,
                        active: false,
                        accent_dot: false,
                    });
                    right_edge = x - gap * 2;
                }
            }

            // Right-aligned UI Scale (Zoom Interface: A- / 100% / A+)
            if self.toolbar_config.is_enabled(ToolbarItem::UiScale) {
                let ui_txt = format!("UI {}%", (self.ui_scale * 100.0).round() as i32);
                let lbl_w = (measure_text(&ui_txt, font_sz, false).ceil() as u32 + (8.0 * s).round() as u32)
                    .max((46.0 * s).round() as u32);
                let mini_w = (20.0 * s).round().max(16.0) as u32;
                let total_ui_w = (mini_w * 2 + lbl_w) as i32 + gap * 2;
                if right_edge - total_ui_w > start_x + 40 {
                    let x_plus = right_edge - mini_w as i32;
                    let x_mid = x_plus - gap - lbl_w as i32;
                    let x_minus = x_mid - gap - mini_w as i32;
                    widgets.push(ToolbarWidgetRect {
                        x: x_minus,
                        y: btn_y,
                        w: mini_w,
                        h: btn_h,
                        action: ToolbarAction::UiScaleDown,
                        icon: Some(UiIcon::ZoomOut),
                        label: None,
                        swatch_rgb: None,
                        active: false,
                        accent_dot: false,
                    });
                    widgets.push(ToolbarWidgetRect {
                        x: x_mid,
                        y: btn_y,
                        w: lbl_w,
                        h: btn_h,
                        action: ToolbarAction::UiScaleReset,
                        icon: None,
                        label: Some(ui_txt),
                        swatch_rgb: None,
                        active: (self.ui_scale - 1.0).abs() > 0.01,
                        accent_dot: false,
                    });
                    widgets.push(ToolbarWidgetRect {
                        x: x_plus,
                        y: btn_y,
                        w: mini_w,
                        h: btn_h,
                        action: ToolbarAction::UiScaleUp,
                        icon: Some(UiIcon::ZoomIn),
                        label: None,
                        swatch_rgb: None,
                        active: false,
                        accent_dot: false,
                    });
                    right_edge = x_minus - gap * 2;
                }
            }
        }

        let max_left_x = right_edge - (6.0 * s).round() as i32;
        let mut cur_x = start_x + (4.0 * s).round() as i32;

        if cur_x + (sq_w as i32) > max_left_x {
            return (widgets, seps);
        }

        // Initial separator between `Help` menu and toolbar
        if include_right_chrome {
            seps.push(ToolbarSepX(cur_x));
            cur_x += sep_pad;
        }

        let push_sep = |cur_x: &mut i32, seps: &mut Vec<ToolbarSepX>, count_before: usize| {
            if count_before > 0 && *cur_x + sep_pad * 2 < max_left_x {
                *cur_x += sep_pad / 2;
                seps.push(ToolbarSepX(*cur_x));
                *cur_x += sep_pad;
            }
        };

        let try_push = |w_item: ToolbarWidgetRect, cur_x: &mut i32, widgets: &mut Vec<ToolbarWidgetRect>| -> bool {
            if *cur_x + (w_item.w as i32) <= max_left_x {
                let mut item = w_item;
                item.x = *cur_x;
                *cur_x += (item.w as i32) + gap;
                widgets.push(item);
                true
            } else {
                false
            }
        };

        let mk_ic = |action: ToolbarAction, icon: UiIcon, active: bool, accent_dot: bool| ToolbarWidgetRect {
            x: 0,
            y: btn_y,
            w: sq_w,
            h: btn_h,
            action,
            icon: Some(icon),
            label: None,
            swatch_rgb: None,
            active,
            accent_dot,
        };

        let distinct_epub = self.is_distinct_epub_mode();
        let distinct_comic = self.is_distinct_comic_mode();
        let is_comic = self.is_comic_tab();
        let distinct_reflowable = self.ui_skin.uses_distinct_style() && self.is_markdown_tab();

        // Group 1: Panels & File actions (Sidebar, Grid, Open, Save, SaveAs, Print)
        let mut g1 = 0usize;
        if self.toolbar_config.is_enabled(ToolbarItem::Sidebar) || distinct_epub || distinct_comic {
            if try_push(mk_ic(ToolbarAction::ToggleSidebar, UiIcon::Sidebar, self.show_bookmarks, false), &mut cur_x, &mut widgets) {
                g1 += 1;
            }
        }
        if self.toolbar_config.is_enabled(ToolbarItem::Grid) && !distinct_reflowable && !is_comic {
            if try_push(mk_ic(ToolbarAction::ToggleGrid, UiIcon::Grid, self.view.view_mode == ViewMode::ThumbnailGrid, false), &mut cur_x, &mut widgets) {
                g1 += 1;
            }
        }
        if self.toolbar_config.is_enabled(ToolbarItem::Open) {
            if try_push(mk_ic(ToolbarAction::Open, UiIcon::Open, false, false), &mut cur_x, &mut widgets) {
                g1 += 1;
            }
        }
        if self.toolbar_config.is_enabled(ToolbarItem::Save) && !distinct_epub && !is_comic {
            if try_push(mk_ic(ToolbarAction::Save, UiIcon::Save, self.history.has_unsaved_edits, self.history.has_unsaved_edits), &mut cur_x, &mut widgets) {
                g1 += 1;
            }
        }
        if self.toolbar_config.is_enabled(ToolbarItem::SaveAs) && !self.is_markdown_tab() && !is_comic {
            if try_push(mk_ic(ToolbarAction::SaveAs, UiIcon::SaveAs, false, false), &mut cur_x, &mut widgets) {
                g1 += 1;
            }
        }
        if self.toolbar_config.is_enabled(ToolbarItem::Print) && !self.is_markdown_tab() && !is_comic {
            if try_push(mk_ic(ToolbarAction::Print, UiIcon::Print, self.print_preview.is_some(), false), &mut cur_x, &mut widgets) {
                g1 += 1;
            }
        }

        let mk_pill = |action: ToolbarAction, label: String, w: u32, active: bool, accent_dot: bool| ToolbarWidgetRect {
            x: 0,
            y: btn_y,
            w,
            h: btn_h,
            action,
            icon: None,
            label: Some(label),
            swatch_rgb: None,
            active,
            accent_dot,
        };

        if self.is_markdown_tab() {
            // Contextual Document Section — active and visible ONLY for Markdown (.md), LaTeX (.tex), EPUB (.epub), and Word (.docx)
            let is_epub = Self::is_epub_path(&self.file_path);
            let is_word = Self::is_word_path(&self.file_path);
            let is_readonly_reflow = is_epub || is_word;

            push_sep(&mut cur_x, &mut seps, g1);
            let mut g_md = 0usize;
            if !is_readonly_reflow {
                let modes = [
                    (ToolbarAction::MdModePreview, "Preview", (52.0 * s).round() as u32, self.md_editor_mode == super::text_editor::MdEditorMode::Preview),
                    (ToolbarAction::MdModeSplit, "Split", (38.0 * s).round() as u32, self.md_editor_mode == super::text_editor::MdEditorMode::Split),
                    (ToolbarAction::MdModeEdit, "Edit", (36.0 * s).round() as u32, self.md_editor_mode == super::text_editor::MdEditorMode::Edit),
                ];
                for (act, lbl, pw, active) in modes {
                    if try_push(mk_pill(act, lbl.to_string(), pw, active, false), &mut cur_x, &mut widgets) {
                        g_md += 1;
                    }
                }
                push_sep(&mut cur_x, &mut seps, g_md);
            }

            if !distinct_epub {
                let z_pct = format!("{}%", (self.view.zoom_level * 100.0).round() as i32);
                let zbtn_w = (22.0 * s).round() as u32;
                let zlbl_w = (42.0 * s).round() as u32;
                let mut g_zoom = 0usize;
                for (act, lbl, pw) in [
                    (ToolbarAction::MdZoomOut, "-".to_string(), zbtn_w),
                    (ToolbarAction::MdZoomReset, z_pct, zlbl_w),
                    (ToolbarAction::MdZoomIn, "+".to_string(), zbtn_w),
                ] {
                    if try_push(mk_pill(act, lbl, pw, false, false), &mut cur_x, &mut widgets) {
                        g_zoom += 1;
                    }
                }
                push_sep(&mut cur_x, &mut seps, g_zoom);

                if !is_readonly_reflow && (self.history.has_unsaved_edits || self.md_editor_mode != super::text_editor::MdEditorMode::Preview) {
                    try_push(
                        mk_pill(ToolbarAction::MdSave, "Save".to_string(), (44.0 * s).round() as u32, self.history.has_unsaved_edits, self.history.has_unsaved_edits),
                        &mut cur_x,
                        &mut widgets,
                    );
                }
                try_push(
                    mk_pill(ToolbarAction::MdReload, "Reload".to_string(), (50.0 * s).round() as u32, false, false),
                    &mut cur_x,
                    &mut widgets,
                );
            }
            try_push(
                mk_pill(ToolbarAction::MdExportPrint, "Export / Print".to_string(), (90.0 * s).round() as u32, false, false),
                &mut cur_x,
                &mut widgets,
            );
            if self.toolbar_config.is_enabled(ToolbarItem::Search) {
                push_sep(&mut cur_x, &mut seps, 1);
                try_push(
                    mk_ic(ToolbarAction::FindText, UiIcon::Search, matches!(self.input_mode, InputMode::SearchText { .. }), false),
                    &mut cur_x,
                    &mut widgets,
                );
            }
        } else if is_comic {
            // Contextual Comic (.cbz) Section — RTL Manga, Layout, Cover 1st, Fit, Zoom, Reload
            push_sep(&mut cur_x, &mut seps, g1);
            let rtl_lbl = if self.comic.prefs.rtl_manga { "RTL" } else { "LTR" }.to_string();
            let layout_lbl = self.comic.prefs.layout_mode.short_label().to_string();
            let fit_lbl = self.comic.prefs.fit_mode.label().to_string();
            let mut g_comic = 0usize;
            for (act, lbl, pw, active) in [
                (ToolbarAction::ComicToggleRtl, rtl_lbl, (38.0 * s).round() as u32, self.comic.prefs.rtl_manga),
                (ToolbarAction::ComicCycleLayout, layout_lbl, (56.0 * s).round() as u32, self.comic.prefs.layout_mode != ComicLayoutMode::SinglePage),
                (ToolbarAction::ComicToggleCoverFirst, "Cover 1st".to_string(), (66.0 * s).round() as u32, self.comic.prefs.cover_first),
                (ToolbarAction::ComicCycleFit, fit_lbl, (62.0 * s).round() as u32, false),
            ] {
                if try_push(mk_pill(act, lbl, pw, active, false), &mut cur_x, &mut widgets) {
                    g_comic += 1;
                }
            }
            push_sep(&mut cur_x, &mut seps, g_comic);

            let z_pct = format!("{}%", (self.view.zoom_level * 100.0).round() as i32);
            let zbtn_w = (22.0 * s).round() as u32;
            let zlbl_w = (44.0 * s).round() as u32;
            let mut g_zoom = 0usize;
            for (act, lbl, pw) in [
                (ToolbarAction::ComicZoomOut, "-".to_string(), zbtn_w),
                (ToolbarAction::ComicZoomReset, z_pct, zlbl_w),
                (ToolbarAction::ComicZoomIn, "+".to_string(), zbtn_w),
            ] {
                if try_push(mk_pill(act, lbl, pw, false, false), &mut cur_x, &mut widgets) {
                    g_zoom += 1;
                }
            }
            push_sep(&mut cur_x, &mut seps, g_zoom);
            try_push(
                mk_pill(ToolbarAction::ComicReload, "Reload".to_string(), (50.0 * s).round() as u32, false, false),
                &mut cur_x,
                &mut widgets,
            );
        } else {
            // Group 2: Select + Full Annotations Suite + Color Swatch (PDF tabs only)
            let mut g2 = 0usize;
            if self.toolbar_config.is_enabled(ToolbarItem::Annotations) {
                push_sep(&mut cur_x, &mut seps, g1);
                let ann_btns = [
                    (ToolbarAction::ToolSelect, UiIcon::Select, self.mouse_mode == MouseMode::Select),
                    (ToolbarAction::ToolHand, UiIcon::Hand, self.mouse_mode == MouseMode::Hand),
                    (ToolbarAction::ToolHighlight, UiIcon::Highlight, self.mouse_mode == MouseMode::Highlight),
                    (ToolbarAction::ToolUnderline, UiIcon::Underline, self.mouse_mode == MouseMode::Underline),
                    (ToolbarAction::ToolStrikethrough, UiIcon::Strikethrough, self.mouse_mode == MouseMode::Strikethrough),
                    (ToolbarAction::ToolStickyNote, UiIcon::Note, self.mouse_mode == MouseMode::StickyNote),
                    (ToolbarAction::ToolInkPen, UiIcon::Pen, self.mouse_mode == MouseMode::InkPen),
                    (ToolbarAction::ToolFreeText, UiIcon::TextBox, self.mouse_mode == MouseMode::FreeText),
                    (ToolbarAction::ToolRectShape, UiIcon::RectShape, self.mouse_mode == MouseMode::RectShape),
                    (ToolbarAction::ToolArrowShape, UiIcon::ArrowShape, self.mouse_mode == MouseMode::ArrowShape),
                ];
                for (act, ic, active) in ann_btns {
                    if try_push(mk_ic(act, ic, active, false), &mut cur_x, &mut widgets) {
                        g2 += 1;
                    }
                }
                // Clickable Annotation Color Swatch button
                if try_push(
                    ToolbarWidgetRect {
                        x: 0,
                        y: btn_y,
                        w: sq_w,
                        h: btn_h,
                        action: ToolbarAction::CycleAnnotationColor,
                        icon: None,
                        label: None,
                        swatch_rgb: Some(self.annotation_color.u32_rgb()),
                        active: false,
                        accent_dot: false,
                    },
                    &mut cur_x,
                    &mut widgets,
                ) {
                    g2 += 1;
                }
            }

            // Group 3: Edit Tools (Redact, Crop, Stamp) + Rotate + Search
            let want_g3 = self.toolbar_config.is_enabled(ToolbarItem::EditTools)
                || self.toolbar_config.is_enabled(ToolbarItem::Rotate)
                || self.toolbar_config.is_enabled(ToolbarItem::Search);
            if want_g3 {
                push_sep(&mut cur_x, &mut seps, g1 + g2);
                if self.toolbar_config.is_enabled(ToolbarItem::EditTools) {
                    for (act, ic, active) in [
                        (ToolbarAction::ToolRedact, UiIcon::Redact, self.mouse_mode == MouseMode::Redact),
                        (ToolbarAction::ToolCrop, UiIcon::Crop, self.mouse_mode == MouseMode::Crop),
                        (ToolbarAction::ToolStamp, UiIcon::Stamp, self.mouse_mode == MouseMode::StampImage),
                    ] {
                        try_push(mk_ic(act, ic, active, false), &mut cur_x, &mut widgets);
                    }
                }
                if self.toolbar_config.is_enabled(ToolbarItem::Rotate) {
                    try_push(mk_ic(ToolbarAction::RotatePage, UiIcon::Rotate, false, false), &mut cur_x, &mut widgets);
                }
                if self.toolbar_config.is_enabled(ToolbarItem::Search) {
                    try_push(
                        mk_ic(ToolbarAction::FindText, UiIcon::Search, matches!(self.input_mode, InputMode::SearchText { .. }), false),
                        &mut cur_x,
                        &mut widgets,
                    );
                }
            }
        }

        (widgets, seps)
    }

    pub(super) fn toolbar_action_enabled(&self, action: ToolbarAction) -> bool {
        let is_md_doc = self.is_markdown_tab();
        let is_comic = self.is_comic_tab();
        let is_epub = is_md_doc && Self::is_epub_path(&self.file_path);
        let is_word = is_md_doc && Self::is_word_path(&self.file_path);
        let is_md_tex = is_md_doc && !is_epub && !is_word;
        let is_pdf = self.doc.is_some() && !is_md_doc && !is_comic;
        let has_any = is_pdf || is_md_doc || is_comic;
        match action {
            ToolbarAction::Open => true,
            ToolbarAction::ToggleSidebar => has_any,
            ToolbarAction::FindText => is_pdf || is_md_doc,
            ToolbarAction::ToggleGrid => is_pdf,
            ToolbarAction::Save => is_pdf || is_md_tex,
            ToolbarAction::SaveAs
            | ToolbarAction::Print
            | ToolbarAction::ToolSelect
            | ToolbarAction::ToolHand
            | ToolbarAction::ToolHighlight
            | ToolbarAction::ToolUnderline
            | ToolbarAction::ToolStrikethrough
            | ToolbarAction::ToolStickyNote
            | ToolbarAction::ToolInkPen
            | ToolbarAction::ToolFreeText
            | ToolbarAction::ToolRectShape
            | ToolbarAction::ToolArrowShape
            | ToolbarAction::CycleAnnotationColor
            | ToolbarAction::ToolRedact
            | ToolbarAction::ToolCrop
            | ToolbarAction::ToolStamp
            | ToolbarAction::RotatePage => is_pdf,
            ToolbarAction::MdModePreview
            | ToolbarAction::MdModeSplit
            | ToolbarAction::MdModeEdit
            | ToolbarAction::MdSave => is_md_tex,
            ToolbarAction::MdReload => is_md_tex || is_word,
            ToolbarAction::MdZoomOut
            | ToolbarAction::MdZoomReset
            | ToolbarAction::MdZoomIn
            | ToolbarAction::MdExportPrint => is_md_doc,
            ToolbarAction::ComicToggleRtl
            | ToolbarAction::ComicCycleLayout
            | ToolbarAction::ComicToggleCoverFirst
            | ToolbarAction::ComicCycleFit
            | ToolbarAction::ComicZoomOut
            | ToolbarAction::ComicZoomReset
            | ToolbarAction::ComicZoomIn
            | ToolbarAction::ComicReload => is_comic,
            ToolbarAction::UiScaleDown
            | ToolbarAction::UiScaleReset
            | ToolbarAction::UiScaleUp
            | ToolbarAction::ToggleTheme => true,
        }
    }

    pub(super) fn draw_inline_toolbar(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        start_x: i32,
        bar_h: u32,
        sf: f64,
    ) {
        self.draw_inline_toolbar_at(buffer, buf_w, buf_h, start_x, 0, bar_h, true, true, sf);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_inline_toolbar_at(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        start_x: i32,
        top_y: i32,
        bar_h: u32,
        reserve_window_controls: bool,
        include_right_chrome: bool,
        sf: f64,
    ) {
        let (widgets, seps) = self.compute_inline_toolbar_layout_at(
            start_x,
            top_y,
            buf_w,
            bar_h,
            reserve_window_controls,
            include_right_chrome,
            sf,
        );
        if widgets.is_empty() && seps.is_empty() {
            return;
        }
        let theme = self.ui_theme();
        let s = sf as f32;
        let icon_sz = (13.0 * s).round().clamp(10.0, 28.0) as u32;
        let font_sz = (10.5 * s).clamp(8.5, 20.0);
        let btn_rad = (4.5 * s).clamp(3.0, 8.0);

        let sep_h = (16.0 * s).round().max(10.0) as u32;
        let sep_y = top_y + ((bar_h.saturating_sub(sep_h)) / 2) as i32;
        for sep in &seps {
            fill_rect_clipped(buffer, buf_w, buf_h, sep.0, sep_y, 1, sep_h, theme.divider);
        }

        for w in &widgets {
            let enabled = self.toolbar_action_enabled(w.action);
            let is_hov = enabled && self.hovered_widget == Some(UiHit::Toolbar(w.action));
            let is_primary = w.action == ToolbarAction::MdExportPrint;
            let is_md_pill = matches!(
                w.action,
                ToolbarAction::MdModePreview
                    | ToolbarAction::MdModeSplit
                    | ToolbarAction::MdModeEdit
                    | ToolbarAction::MdSave
                    | ToolbarAction::MdZoomOut
                    | ToolbarAction::MdZoomReset
                    | ToolbarAction::MdZoomIn
                    | ToolbarAction::MdReload
            );
            if !enabled {
                if is_md_pill {
                    fill_rounded_rect(buffer, buf_w, buf_h, w.x, w.y, w.w, w.h, btn_rad, theme.surface_elevated);
                    stroke_rounded_rect(buffer, buf_w, buf_h, w.x, w.y, w.w, w.h, btn_rad, theme.border_subtle);
                }
            } else if is_primary {
                let bg = if is_hov { theme.accent_hover } else { theme.accent };
                fill_rounded_rect(buffer, buf_w, buf_h, w.x, w.y, w.w, w.h, btn_rad, bg);
            } else if w.active {
                fill_rounded_rect(buffer, buf_w, buf_h, w.x, w.y, w.w, w.h, btn_rad, theme.accent_soft_bg);
                stroke_rounded_rect(buffer, buf_w, buf_h, w.x, w.y, w.w, w.h, btn_rad, theme.accent);
            } else if is_hov {
                fill_rounded_rect(buffer, buf_w, buf_h, w.x, w.y, w.w, w.h, btn_rad, theme.hover_bg);
                if is_md_pill {
                    stroke_rounded_rect(buffer, buf_w, buf_h, w.x, w.y, w.w, w.h, btn_rad, theme.border_subtle);
                }
            } else if is_md_pill {
                fill_rounded_rect(buffer, buf_w, buf_h, w.x, w.y, w.w, w.h, btn_rad, theme.surface_elevated);
                stroke_rounded_rect(buffer, buf_w, buf_h, w.x, w.y, w.w, w.h, btn_rad, theme.border_subtle);
            }

            if let Some(swatch) = w.swatch_rgb {
                let cx = w.x as f32 + w.w as f32 * 0.5;
                let cy = w.y as f32 + w.h as f32 * 0.5;
                let r = (5.5 * s).clamp(4.0, 10.0);
                fill_circle_aa(buffer, buf_w, buf_h, cx, cy, r + 1.2, theme.input_border);
                fill_circle_aa(buffer, buf_w, buf_h, cx, cy, r, if enabled { swatch } else { theme.text_muted });
                continue;
            }

            let fg = if !enabled {
                theme.text_muted
            } else if is_primary {
                theme.text_on_accent
            } else if w.active {
                theme.accent_soft_fg
            } else if is_hov || is_md_pill {
                theme.text_primary
            } else {
                theme.text_secondary
            };

            if let Some(ic) = w.icon {
                let ix = w.x + ((w.w.saturating_sub(icon_sz)) / 2) as i32;
                let iy = w.y + ((w.h.saturating_sub(icon_sz)) / 2) as i32;
                draw_icon(buffer, buf_w, buf_h, ic, ix, iy, icon_sz, fg);
            } else if let Some(ref lbl) = w.label {
                let bold = enabled && (w.active || is_primary);
                let lw = measure_text(lbl, font_sz, bold);
                let tx = w.x + ((w.w as f32 - lw) * 0.5).round() as i32;
                draw_text_vcenter(buffer, buf_w, buf_h, tx, w.y, w.h, w.x + w.w as i32 - 2, lbl, font_sz, fg, bold);
            }

            if enabled && w.accent_dot {
                let dr = (2.5 * s).max(2.0);
                fill_circle_aa(
                    buffer,
                    buf_w,
                    buf_h,
                    (w.x + w.w as i32) as f32 - dr - 2.0,
                    w.y as f32 + dr + 2.0,
                    dr,
                    theme.accent,
                );
            }
        }
    }

    pub(super) fn hit_test_inline_toolbar(
        &self,
        mx: f64,
        my: f64,
        start_x: i32,
        buf_w: u32,
        bar_h: u32,
        sf: f64,
    ) -> Option<ToolbarAction> {
        self.hit_test_inline_toolbar_at(mx, my, start_x, 0, buf_w, bar_h, true, true, sf)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn hit_test_inline_toolbar_at(
        &self,
        mx: f64,
        my: f64,
        start_x: i32,
        top_y: i32,
        buf_w: u32,
        bar_h: u32,
        reserve_window_controls: bool,
        include_right_chrome: bool,
        sf: f64,
    ) -> Option<ToolbarAction> {
        if (!self.show_toolbar && include_right_chrome)
            || my < top_y as f64
            || my >= (top_y + bar_h as i32) as f64
        {
            return None;
        }
        let ix = mx.round() as i32;
        let iy = my.round() as i32;
        let (widgets, _) = self.compute_inline_toolbar_layout_at(
            start_x,
            top_y,
            buf_w,
            bar_h,
            reserve_window_controls,
            include_right_chrome,
            sf,
        );
        for w in widgets {
            if ix >= w.x && ix < w.x + w.w as i32 && iy >= w.y && iy < w.y + w.h as i32 {
                if self.toolbar_action_enabled(w.action) {
                    return Some(w.action);
                }
                return None;
            }
        }
        None
    }

    /// Returns the `(x, y, w, h)` screen rect of a top-toolbar button for anchoring floating tooltips.
    pub(super) fn toolbar_widget_rect(
        &self,
        action: ToolbarAction,
        start_x: i32,
        buf_w: u32,
        bar_h: u32,
        sf: f64,
    ) -> Option<(i32, i32, u32, u32)> {
        if !self.show_toolbar || bar_h == 0 {
            return None;
        }
        let (widgets, _) = self.compute_inline_toolbar_layout(start_x, buf_w, bar_h, sf);
        widgets
            .into_iter()
            .find(|w| w.action == action)
            .map(|w| (w.x, w.y, w.w, w.h))
    }

    pub(super) fn execute_toolbar_action(&mut self, action: ToolbarAction) {
        self.open_menu = None;
        self.active_note_popover = None;
        if !self.toolbar_action_enabled(action) {
            self.request_redraw();
            return;
        }
        match action {
            ToolbarAction::ToggleSidebar => {
                self.show_bookmarks = !self.show_bookmarks;
                self.invalidate_page_caches();
            }
            ToolbarAction::ToggleGrid => {
                self.toggle_view_mode();
            }
            ToolbarAction::Open => {
                self.pending_dialog = Some(PendingDialog::Open);
            }
            ToolbarAction::Save => {
                if self.is_markdown_tab() {
                    self.save_active_markdown();
                    return;
                }
                if self.doc.is_some() {
                    self.pending_dialog = Some(PendingDialog::Save);
                }
            }
            ToolbarAction::SaveAs => {
                if self.doc.is_some() {
                    self.pending_dialog = Some(PendingDialog::SaveAs);
                }
            }
            ToolbarAction::Print => {
                self.trigger_print();
                return;
            }
            ToolbarAction::ToolSelect => {
                self.mouse_mode = MouseMode::Select;
                self.hand_pan_drag_last = None;
                self.status_notice = Some("Mouse mode: Select Text".to_string());
            }
            ToolbarAction::ToolHand => {
                self.mouse_mode = MouseMode::Hand;
                self.hand_pan_drag_last = None;
                self.status_notice = Some("Mouse mode: Hand Tool (Click & drag to pan, Esc to return to Select)".to_string());
            }
            ToolbarAction::ToolHighlight => {
                self.mouse_mode = MouseMode::Highlight;
                self.status_notice = Some(format!(
                    "Annotate: Highlight ({}) — drag across text",
                    self.annotation_color.label()
                ));
            }
            ToolbarAction::ToolUnderline => {
                self.mouse_mode = MouseMode::Underline;
                self.status_notice = Some(format!(
                    "Annotate: Underline ({}) — drag across text",
                    self.annotation_color.label()
                ));
            }
            ToolbarAction::ToolStrikethrough => {
                self.mouse_mode = MouseMode::Strikethrough;
                self.status_notice = Some(format!(
                    "Annotate: Strikethrough ({}) — drag across text",
                    self.annotation_color.label()
                ));
            }
            ToolbarAction::ToolStickyNote => {
                self.mouse_mode = MouseMode::StickyNote;
                self.status_notice = Some(format!(
                    "Annotate: Sticky Note ({}) — click anywhere on page to place a note",
                    self.annotation_color.label()
                ));
            }
            ToolbarAction::ToolInkPen => {
                self.mouse_mode = MouseMode::InkPen;
                self.status_notice = Some(format!(
                    "Annotate: Freehand Pen ({}) — drag to draw",
                    self.annotation_color.label()
                ));
            }
            ToolbarAction::ToolFreeText => {
                self.mouse_mode = MouseMode::FreeText;
                self.status_notice = Some(format!(
                    "Annotate: Text Box ({}) — click anywhere on page to add text",
                    self.annotation_color.label()
                ));
            }
            ToolbarAction::ToolRectShape => {
                self.mouse_mode = MouseMode::RectShape;
                self.status_notice = Some(format!(
                    "Annotate: Rectangle ({}) — drag to draw box",
                    self.annotation_color.label()
                ));
            }
            ToolbarAction::ToolArrowShape => {
                self.mouse_mode = MouseMode::ArrowShape;
                self.status_notice = Some(format!(
                    "Annotate: Arrow ({}) — drag from tail to tip",
                    self.annotation_color.label()
                ));
            }
            ToolbarAction::CycleAnnotationColor => {
                self.annotation_color = self.annotation_color.next();
                self.status_notice = Some(format!(
                    "Annotation color: {}",
                    self.annotation_color.label()
                ));
            }
            ToolbarAction::ToolRedact => {
                self.mouse_mode = MouseMode::Redact;
                self.status_notice = Some("REDACT mode: drag across sensitive region".to_string());
            }
            ToolbarAction::ToolCrop => {
                self.mouse_mode = MouseMode::Crop;
                self.status_notice = Some("CROP mode: drag region to crop page".to_string());
            }
            ToolbarAction::ToolStamp => {
                if self.doc.is_some() {
                    self.open_stamp_manager_modal();
                }
            }
            ToolbarAction::RotatePage => {
                if self.doc.is_some() {
                    let p = self.view.current_page_index;
                    self.rotate_page_clockwise(p);
                }
            }
            ToolbarAction::FindText => {
                if self.doc.is_some() || self.is_markdown_tab() {
                    self.input_mode = InputMode::SearchText {
                        query_input: self.search.query.clone(),
                    };
                    self.search.bar_focused = true;
                }
            }
            ToolbarAction::MdModePreview => {
                self.md_editor_mode = super::text_editor::MdEditorMode::Preview;
                self.md_layout = None;
            }
            ToolbarAction::MdModeSplit => {
                if !Self::is_epub_path(&self.file_path) && !Self::is_word_path(&self.file_path) {
                    self.md_editor_mode = super::text_editor::MdEditorMode::Split;
                    self.ensure_md_editor_initialized();
                    self.md_layout = None;
                }
            }
            ToolbarAction::MdModeEdit => {
                if !Self::is_epub_path(&self.file_path) && !Self::is_word_path(&self.file_path) {
                    self.md_editor_mode = super::text_editor::MdEditorMode::Edit;
                    self.ensure_md_editor_initialized();
                }
            }
            ToolbarAction::MdSave => {
                self.save_active_markdown();
                return;
            }
            ToolbarAction::MdZoomOut => {
                self.view.zoom_level = (self.view.zoom_level - 0.1).clamp(0.6, 3.0);
                self.md_layout = None;
            }
            ToolbarAction::MdZoomReset => {
                self.view.zoom_level = 1.0;
                self.md_layout = None;
            }
            ToolbarAction::MdZoomIn => {
                self.view.zoom_level = (self.view.zoom_level + 0.1).clamp(0.6, 3.0);
                self.md_layout = None;
            }
            ToolbarAction::MdReload => {
                let _ = self.request_close_action(
                    super::doc_props_modal::PendingCloseAction::ReloadActiveMarkdown {
                        external_change: false,
                    },
                );
                return;
            }
            ToolbarAction::MdExportPrint => {
                self.open_markdown_export_modal();
                return;
            }
            ToolbarAction::ComicToggleRtl => {
                self.comic.prefs.rtl_manga = !self.comic.prefs.rtl_manga;
                self.save_session_to_ini();
                self.status_notice = Some(if self.comic.prefs.rtl_manga {
                    "Comic Reading Direction: Right-to-Left (Manga)".to_string()
                } else {
                    "Comic Reading Direction: Left-to-Right".to_string()
                });
            }
            ToolbarAction::ComicCycleLayout => {
                self.comic.prefs.layout_mode = self.comic.prefs.layout_mode.next();
                self.view.scroll_y = 0.0;
                self.view.pan_x = 0.0;
                self.save_session_to_ini();
                self.status_notice = Some(format!("Comic Layout: {}", self.comic.prefs.layout_mode.label()));
            }
            ToolbarAction::ComicToggleCoverFirst => {
                self.comic.prefs.cover_first = !self.comic.prefs.cover_first;
                self.save_session_to_ini();
                self.status_notice = Some(if self.comic.prefs.cover_first {
                    "Cover-First Pairing ON (Page 1 solo)".to_string()
                } else {
                    "Cover-First Pairing OFF".to_string()
                });
            }
            ToolbarAction::ComicCycleFit => {
                self.comic.prefs.fit_mode = self.comic.prefs.fit_mode.next();
                self.view.zoom_level = 1.0;
                self.view.scroll_y = 0.0;
                self.view.pan_x = 0.0;
                self.save_session_to_ini();
                self.status_notice = Some(format!("Comic Fit: {}", self.comic.prefs.fit_mode.label()));
            }
            ToolbarAction::ComicZoomOut => {
                self.view.zoom_level = (self.view.zoom_level * 0.85).clamp(0.25, 6.0);
                let pct = (self.view.zoom_level * 100.0).round() as u32;
                self.status_notice = Some(format!("Comic Zoom: {pct}%"));
            }
            ToolbarAction::ComicZoomReset => {
                self.view.zoom_level = 1.0;
                self.view.scroll_y = 0.0;
                self.view.pan_x = 0.0;
                self.status_notice = Some("Comic Zoom reset to 100%".to_string());
            }
            ToolbarAction::ComicZoomIn => {
                self.view.zoom_level = (self.view.zoom_level * 1.18).clamp(0.25, 6.0);
                let pct = (self.view.zoom_level * 100.0).round() as u32;
                self.status_notice = Some(format!("Comic Zoom: {pct}%"));
            }
            ToolbarAction::ComicReload => {
                self.reload_active_comic();
                return;
            }
            ToolbarAction::UiScaleDown => {
                self.adjust_ui_scale(-0.10);
                return;
            }
            ToolbarAction::UiScaleReset => {
                self.reset_ui_scale();
                return;
            }
            ToolbarAction::UiScaleUp => {
                self.adjust_ui_scale(0.10);
                return;
            }
            ToolbarAction::ToggleTheme => {
                self.toggle_ui_theme_mode();
            }
        }
        self.update_title_bar();
        self.request_redraw();
    }

    // -------------------------------------------------------------------------
    // "Customize Toolbar..." modal checklist card
    // -------------------------------------------------------------------------

    fn customize_modal_geometry(buf_w: u32, buf_h: u32, sf: f64) -> (i32, i32, u32, u32) {
        let s = sf as f32;
        let mw = ((420.0 * s).round() as u32).min(buf_w.saturating_sub(28));
        let row_h = (28.0 * s).round() as u32;
        let mh = ((108.0 * s).round() as u32 + row_h * ToolbarItem::COUNT as u32)
            .min(buf_h.saturating_sub(28));
        let mx = (buf_w.saturating_sub(mw) / 2) as i32;
        let my = (buf_h.saturating_sub(mh) / 2) as i32;
        (mx, my, mw, mh)
    }

    pub(super) fn draw_customize_toolbar_modal(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) {
        if !self.show_customize_toolbar {
            return;
        }
        let theme = self.ui_theme();
        let s = sf as f32;
        blend_rect_rgba(buffer, buf_w, buf_h, 0, 0, buf_w, buf_h, theme.modal_scrim);

        let (mx, my, mw, mh) = Self::customize_modal_geometry(buf_w, buf_h, sf);
        let rad = (10.0 * s).clamp(6.0, 16.0);
        draw_soft_shadow(
            buffer, buf_w, buf_h, mx, my, mw, mh, rad,
            (10.0 * s).round() as i32, (4.0 * s).round() as i32, theme.shadow_rgb, theme.shadow_max_alpha,
        );
        fill_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, rad, theme.surface_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, rad, theme.border_subtle);

        let pad = (16.0 * s).round() as i32;
        let title_sz = (14.5 * s).clamp(11.0, 32.0);
        let row_sz = (12.0 * s).clamp(10.0, 26.0);
        let row_h = (28.0 * s).round() as i32;

        draw_text(
            buffer, buf_w, buf_h,
            mx + pad, my + (14.0 * s).round() as i32,
            "Customize Top Toolbar",
            title_sz, theme.text_primary, true,
        );
        fill_rect_clipped(buffer, buf_w, buf_h, mx + 1, my + (42.0 * s).round() as i32, mw.saturating_sub(2), 1, theme.divider);

        let list_top = my + (50.0 * s).round() as i32;
        let cb_sz = (15.0 * s).round().clamp(12.0, 28.0) as u32;
        let check_ic = (11.0 * s).round().max(8.0) as u32;

        for (i, item) in ToolbarItem::ALL.iter().enumerate() {
            let ry = list_top + (i as i32) * row_h;
            if ry + row_h > my + mh as i32 - (44.0 * s).round() as i32 {
                break;
            }
            let is_hov = self.hovered_widget == Some(UiHit::Customize(CustomizeHit::ToggleItem(*item)));
            if is_hov {
                fill_rounded_rect(
                    buffer, buf_w, buf_h,
                    mx + (8.0 * s).round() as i32,
                    ry + 1,
                    mw.saturating_sub((16.0 * s).round() as u32),
                    (row_h - 2).max(1) as u32,
                    (5.0 * s).max(3.0),
                    theme.hover_bg,
                );
            }
            let checked = self.toolbar_config.is_enabled(*item);
            let cbx = mx + pad;
            let cby = ry + (row_h - cb_sz as i32) / 2;
            let cb_rad = (3.5 * s).clamp(2.5, 6.0);
            if checked {
                fill_rounded_rect(buffer, buf_w, buf_h, cbx, cby, cb_sz, cb_sz, cb_rad, theme.accent);
                draw_icon(
                    buffer, buf_w, buf_h, UiIcon::Check,
                    cbx + ((cb_sz.saturating_sub(check_ic)) / 2) as i32,
                    cby + ((cb_sz.saturating_sub(check_ic)) / 2) as i32,
                    check_ic, theme.text_on_accent,
                );
            } else {
                fill_rounded_rect(buffer, buf_w, buf_h, cbx, cby, cb_sz, cb_sz, cb_rad, theme.surface_bg);
                stroke_rounded_rect(buffer, buf_w, buf_h, cbx, cby, cb_sz, cb_sz, cb_rad, theme.input_border);
            }
            draw_text_vcenter(
                buffer, buf_w, buf_h,
                cbx + cb_sz as i32 + (10.0 * s).round() as i32,
                ry, row_h as u32,
                mx + mw as i32 - pad,
                item.label(), row_sz, theme.text_primary, false,
            );
        }

        // Footer buttons: Reset Defaults | Done
        let btn_h = (28.0 * s).round() as u32;
        let btn_y = my + mh as i32 - (40.0 * s).round() as i32;
        let reset_w = (112.0 * s).round() as u32;
        let done_w = (78.0 * s).round() as u32;
        let reset_x = mx + pad;
        let done_x = mx + mw as i32 - pad - done_w as i32;
        let btn_rad = (6.0 * s).clamp(4.0, 10.0);

        let r_hov = self.hovered_widget == Some(UiHit::Customize(CustomizeHit::ResetDefaults));
        fill_rounded_rect(buffer, buf_w, buf_h, reset_x, btn_y, reset_w, btn_h, btn_rad, if r_hov { theme.hover_bg } else { theme.surface_elevated });
        stroke_rounded_rect(buffer, buf_w, buf_h, reset_x, btn_y, reset_w, btn_h, btn_rad, theme.border_subtle);
        let r_lbl = "Reset Defaults";
        let rw = measure_text(r_lbl, row_sz, false);
        draw_text_vcenter(buffer, buf_w, buf_h, reset_x + ((reset_w as f32 - rw) * 0.5).round() as i32, btn_y, btn_h, reset_x + reset_w as i32, r_lbl, row_sz, theme.text_primary, false);

        let d_hov = self.hovered_widget == Some(UiHit::Customize(CustomizeHit::Done));
        fill_rounded_rect(buffer, buf_w, buf_h, done_x, btn_y, done_w, btn_h, btn_rad, if d_hov { theme.accent_hover } else { theme.accent });
        let d_lbl = "Done";
        let dw = measure_text(d_lbl, row_sz, true);
        draw_text_vcenter(buffer, buf_w, buf_h, done_x + ((done_w as f32 - dw) * 0.5).round() as i32, btn_y, btn_h, done_x + done_w as i32, d_lbl, row_sz, theme.text_on_accent, true);
    }

    pub(super) fn hit_test_customize_toolbar_modal(
        &self,
        mx_px: f64,
        my_px: f64,
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) -> Option<CustomizeHit> {
        if !self.show_customize_toolbar {
            return None;
        }
        let s = sf as f32;
        let (mx, my, mw, mh) = Self::customize_modal_geometry(buf_w, buf_h, sf);
        let ix = mx_px.round() as i32;
        let iy = my_px.round() as i32;
        if ix < mx || ix >= mx + mw as i32 || iy < my || iy >= my + mh as i32 {
            return None;
        }
        let pad = (16.0 * s).round() as i32;
        let btn_h = (28.0 * s).round() as i32;
        let btn_y = my + mh as i32 - (40.0 * s).round() as i32;
        let reset_w = (112.0 * s).round() as i32;
        let done_w = (78.0 * s).round() as i32;
        let reset_x = mx + pad;
        let done_x = mx + mw as i32 - pad - done_w;

        if iy >= btn_y && iy < btn_y + btn_h {
            if ix >= reset_x && ix < reset_x + reset_w {
                return Some(CustomizeHit::ResetDefaults);
            }
            if ix >= done_x && ix < done_x + done_w {
                return Some(CustomizeHit::Done);
            }
        }

        let list_top = my + (50.0 * s).round() as i32;
        let row_h = (28.0 * s).round() as i32;
        if iy >= list_top && iy < btn_y - 4 {
            let idx = ((iy - list_top) / row_h.max(1)) as usize;
            if let Some(&item) = ToolbarItem::ALL.get(idx) {
                return Some(CustomizeHit::ToggleItem(item));
            }
        }

        Some(CustomizeHit::InsideModal)
    }

    pub(super) fn handle_customize_toolbar_click(&mut self, hit: CustomizeHit) {
        match hit {
            CustomizeHit::ToggleItem(item) => {
                self.toolbar_config.toggle(item);
                self.show_toolbar = true;
                self.save_session_to_ini();
            }
            CustomizeHit::ResetDefaults => {
                self.toolbar_config = ToolbarConfig::default();
                self.show_toolbar = true;
                self.save_session_to_ini();
                self.status_notice = Some("Toolbar reset to defaults".to_string());
            }
            CustomizeHit::Done => {
                self.show_customize_toolbar = false;
            }
            CustomizeHit::InsideModal => {}
        }
        self.request_redraw();
    }
}
