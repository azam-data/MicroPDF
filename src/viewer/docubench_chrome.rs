//! Docubench 5-zone adaptive chrome (Phase 1):
//! - Row 1 (`30px`): `≡` App Menu, strict-stealth pinned `Today` & `Quran`, document tabs,
//!   `+` Start Hub, `Search & Tools (Ctrl+K)`, `UI 100% ▾` popover, Light/Dark toggle, OS controls.
//! - Row 2 (`32px`, documents only): transitional inline toolbar (upgraded to 5-mode strip in Phase 2).
//! - Cascading `≡` App Menu popover (all 9 categories + Vault Lock/Unlock).
//! - `UI 100%` popover (interface scale + 3-way `UiSkin` dropdown).
//! - Centered `Preferences` modal (unified settings replacing `Customize Toolbar...` in Docubench).
//!
//! Zero idle RAM: all layout rectangles are computed on the stack during draw / hit-test.

use super::render::{blend_rect_rgba, fill_rect_clipped};
use super::screen::ActiveScreen;
use super::state::{MenuCategory, PdfViewerApp, StartHubHeroSize, StartHubVAlign, StartupView, UiHit, WindowControlAction};
use super::theme::{UiSkin, UiThemeMode};
use super::ui_draw::*;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum DocubenchRow1Hit {
    AppMenuToggle,
    TodayTab,
    QuranTab,
    TabScrollLeft,
    TabScrollRight,
    Tab(usize),
    TabFavorite(usize),
    TabClose(usize),
    NewTabHub,
    TabListToggle,
    CommandPalette,
    UiScaleToggle,
    ThemeToggle,
    #[allow(dead_code)]
    WindowControl(WindowControlAction),
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub(super) enum DocubenchAppCategory {
    #[default]
    File,
    Edit,
    View,
    Page,
    Tools,
    Export,
    Favorites,
    Preferences,
    Help,
}

impl DocubenchAppCategory {
    pub(super) const ALL: [Self; 9] = [
        Self::File,
        Self::Edit,
        Self::View,
        Self::Page,
        Self::Tools,
        Self::Export,
        Self::Favorites,
        Self::Preferences,
        Self::Help,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::File => "File",
            Self::Edit => "Edit",
            Self::View => "View",
            Self::Page => "Page",
            Self::Tools => "Tools",
            Self::Export => "Export",
            Self::Favorites => "Favorites",
            Self::Preferences => "Preferences",
            Self::Help => "Help",
        }
    }

    pub(super) fn to_menu_category(self) -> Option<MenuCategory> {
        match self {
            Self::File => Some(MenuCategory::File),
            Self::Edit => Some(MenuCategory::Edit),
            Self::View => Some(MenuCategory::View),
            Self::Page => Some(MenuCategory::Page),
            Self::Tools => Some(MenuCategory::Tools),
            Self::Export => Some(MenuCategory::Export),
            Self::Favorites => Some(MenuCategory::Favorites),
            Self::Preferences => None,
            Self::Help => Some(MenuCategory::Help),
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum AppMenuHit {
    CommandPalette,
    Category(DocubenchAppCategory),
    SubItem(MenuCategory, usize),
    PrefSkin(UiSkin),
    PrefToggleTheme,
    PrefToggleBottomBar,
    PrefToggleIncremental,
    PrefToggleEncryptIni,
    OpenPreferences,
    VaultUnlockOrManage,
    VaultLockStealth,
    InsideMenu,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum UiScalePopoverHit {
    ScaleDown,
    ScaleUp,
    ScaleReset,
    SkinDropdownToggle,
    SkinOption(UiSkin),
    OpenPreferences,
    InsidePopover,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum PreferencesHit {
    SkinDropdownToggle,
    SkinOption(UiSkin),
    ThemeMode(UiThemeMode),
    ScaleDown,
    ScaleUp,
    ScaleReset,
    ScaleDropdownToggle,
    ScalePreset(u16),
    MenubarDown,
    MenubarUp,
    MenubarReset,
    MenubarDropdownToggle,
    MenubarPreset(u16),
    StartupDropdownToggle,
    StartupOption(StartupView),
    StartHubHero(StartHubHeroSize),
    StartHubVAlign(StartHubVAlign),
    ToggleBottomBarTodayQuran,
    ToggleIncrementalSave,
    ToggleEncryptConfig,
    PageTurnSpeed(u64),
    Close,
    InsideModal,
}

#[derive(Clone, Debug)]
struct Row1Layout {
    menu_btn: (i32, i32, u32, u32),
    today_tab: Option<(i32, i32, u32, u32)>,
    quran_tab: Option<(i32, i32, u32, u32)>,
    left_sep_x: Option<i32>,
    overflowing: bool,
    vis_start: usize,
    vis_end: usize,
    tab_w: u32,
    tab_y: i32,
    tab_h: u32,
    tab_gap: i32,
    strip_x: i32,
    left_arr: (i32, i32, u32, u32),
    right_arr: (i32, i32, u32, u32),
    plus_btn: (i32, i32, u32, u32),
    list_btn: Option<(i32, i32, u32, u32)>,
    cmd_btn: Option<(i32, i32, u32, u32)>,
    ui_btn: Option<(i32, i32, u32, u32)>,
    theme_btn: Option<(i32, i32, u32, u32)>,
}

fn pt_in(px: i32, py: i32, r: (i32, i32, u32, u32)) -> bool {
    px >= r.0 && px < r.0 + r.2 as i32 && py >= r.1 && py < r.1 + r.3 as i32
}

fn split_menu_shortcut(item: &str) -> (&str, Option<&str>) {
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

impl<'a> PdfViewerApp<'a> {
    fn docubench_row1_left_inset_px(sf: f64) -> i32 {
        #[cfg(target_os = "macos")]
        {
            (74.0 * sf).round() as i32
        }
        #[cfg(not(target_os = "macos"))]
        {
            (6.0 * sf).round() as i32
        }
    }

    fn docubench_row1_layout(&self, buf_w: u32, bar_h: u32, sf: f64) -> Row1Layout {
        let s = sf as f32;
        let btn_h = (22.0 * s).round().clamp(18.0, (bar_h.saturating_sub(6) as f32).max(18.0)) as u32;
        let btn_y = ((bar_h.saturating_sub(btn_h)) / 2) as i32;
        let gap = (4.0 * s).round() as i32;
        let font_sz = (11.0 * s).clamp(9.5, 18.0);

        let left_inset = Self::docubench_row1_left_inset_px(sf);
        let menu_w = (28.0 * s).round() as u32;
        let menu_btn = (left_inset, btn_y, menu_w, btn_h);
        let mut lx = left_inset + menu_w as i32 + (6.0 * s).round() as i32;

        let tab_y = (3.0 * s).round() as i32;
        let tab_h = bar_h.saturating_sub((3.0 * s).round() as u32);
        let (today_tab, quran_tab, left_sep_x) = if self.vault.unlocked {
            let pw = (64.0 * s).round() as u32;
            let t = (lx, tab_y, pw, tab_h);
            lx += pw as i32 + (5.0 * s).round() as i32;
            let sep = lx;
            lx += (6.0 * s).round() as i32;
            (Some(t), None, Some(sep))
        } else {
            (None, None, None)
        };

        // Right-aligned utilities cluster (before window controls on Win/Linux)
        let mut rx = buf_w as i32 - self.window_controls_width_px(sf) - (6.0 * s).round() as i32;
        let theme_w = (24.0 * s).round() as u32;
        let theme_btn = if rx - theme_w as i32 > lx + 40 {
            rx -= theme_w as i32;
            let r = (rx, btn_y, theme_w, btn_h);
            rx -= gap;
            Some(r)
        } else {
            None
        };

        let ui_lbl = format!("UI {}% ▾", (self.ui_scale * 100.0).round() as i32);
        let ui_w = (measure_text(&ui_lbl, font_sz, false).ceil() as u32 + (14.0 * s).round() as u32)
            .max((62.0 * s).round() as u32);
        let ui_btn = if rx - ui_w as i32 > lx + 60 {
            rx -= ui_w as i32;
            let r = (rx, btn_y, ui_w, btn_h);
            rx -= gap;
            Some(r)
        } else {
            None
        };

        // `Search & Tools (Ctrl+K)` pill is intentionally hidden in Row 1 to avoid confusion
        // with document search; `Ctrl+K` / `Ctrl+Shift+P` and `≡ -> Search & Tools...` remain active.
        let cmd_btn: Option<(i32, i32, u32, u32)> = None;

        // Reserve optional `N ▾` overflow list button when tabs > 1
        let list_btn = if self.tabs.len() > 1 {
            let lbl = format!("{} ▾", self.tabs.len());
            let lw = (measure_text(&lbl, (10.0 * s).clamp(9.0, 16.0), true).ceil() as u32 + (12.0 * s).round() as u32)
                .max((34.0 * s).round() as u32);
            if rx - lw as i32 > lx + 30 {
                rx -= lw as i32;
                let r = (rx, btn_y, lw, btn_h);
                rx -= gap;
                Some(r)
            } else {
                None
            }
        } else {
            None
        };

        let plus_w = (24.0 * s).round() as u32;
        let arr_w = (18.0 * s).round() as u32;
        let tab_gap = (3.0 * s).round() as i32;
        let vis_tabs = self.visible_tab_indices();
        let num_tabs = vis_tabs.len();
        let min_tab_w = (96.0 * s).round() as u32;
        let max_tab_w = (188.0 * s).round() as u32;

        let strip_budget = (rx - lx - plus_w as i32 - 4).max(0) as u32;
        let needed_at_min = if num_tabs == 0 {
            0
        } else {
            (num_tabs as u32) * min_tab_w + (num_tabs.saturating_sub(1) as u32) * (tab_gap as u32)
        };
        let overflowing = num_tabs > 1 && needed_at_min > strip_budget;

        let (strip_x, strip_avail, left_arr, right_arr) = if overflowing {
            let la = (lx, btn_y, arr_w, btn_h);
            let sx = lx + arr_w as i32 + 2;
            let sa = strip_budget.saturating_sub(arr_w * 2 + 6).max(min_tab_w.min(strip_budget));
            let ra = (sx + sa as i32 + 2, btn_y, arr_w, btn_h);
            (sx, sa, la, ra)
        } else {
            (lx, strip_budget, (-100, 0, 0, 0), (-100, 0, 0, 0))
        };

        let (tab_w, vis_count) = if num_tabs == 0 {
            (0, 0)
        } else if overflowing {
            let vc = ((strip_avail + tab_gap as u32) / (min_tab_w + tab_gap as u32)).max(1) as usize;
            let tw = ((strip_avail.saturating_sub((vc.saturating_sub(1) as u32) * (tab_gap as u32))) / (vc as u32))
                .clamp(min_tab_w.min(strip_avail), max_tab_w);
            (tw, vc.min(num_tabs))
        } else {
            let tw = ((strip_avail.saturating_sub((num_tabs.saturating_sub(1) as u32) * (tab_gap as u32))) / (num_tabs as u32))
                .clamp(min_tab_w.min(strip_avail), max_tab_w);
            (tw, num_tabs)
        };

        let vis_start = if overflowing {
            self.tab_scroll_offset.min(num_tabs.saturating_sub(vis_count))
        } else {
            0
        };
        let vis_end = (vis_start + vis_count).min(num_tabs);

        let plus_x = if overflowing {
            (right_arr.0 + right_arr.2 as i32 + 4).min(rx - plus_w as i32)
        } else if num_tabs == 0 {
            lx
        } else {
            let end_tabs = strip_x + ((vis_end - vis_start) as i32) * (tab_w as i32 + tab_gap);
            (end_tabs + 2).min(rx - plus_w as i32)
        };
        let plus_btn = (plus_x.max(lx), btn_y, plus_w, btn_h);

        Row1Layout {
            menu_btn,
            today_tab,
            quran_tab,
            left_sep_x,
            overflowing,
            vis_start,
            vis_end,
            tab_w,
            tab_y,
            tab_h,
            tab_gap,
            strip_x,
            left_arr,
            right_arr,
            plus_btn,
            list_btn,
            cmd_btn,
            ui_btn,
            theme_btn,
        }
    }

    #[inline(never)]
    pub(super) fn draw_docubench_row1(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        row1_h: u32,
        sf: f64,
    ) {
        if row1_h == 0 {
            return;
        }
        let theme = self.ui_theme();
        let s = sf as f32;
        let lay = self.docubench_row1_layout(buf_w, row1_h, sf);
        let font_sz = (11.0 * s).clamp(9.5, 18.0);
        let small_sz = (10.0 * s).clamp(8.5, 16.0);
        let rad = (5.0 * s).clamp(3.0, 8.0);
        let tab_rad = (6.0 * s).clamp(4.0, 10.0);
        let screen = self.active_screen();

        fill_rect_clipped(buffer, buf_w, buf_h, 0, 0, buf_w, row1_h, theme.tabbar_bg);
        fill_rect_clipped(
            buffer,
            buf_w,
            buf_h,
            0,
            row1_h.saturating_sub(1) as i32,
            buf_w,
            1,
            theme.topbar_border,
        );

        // `≡` App Menu button
        let menu_hov = self.hovered_widget == Some(UiHit::DocubenchRow1(DocubenchRow1Hit::AppMenuToggle));
        let mb = lay.menu_btn;
        if self.app_menu_open {
            fill_rounded_rect(buffer, buf_w, buf_h, mb.0, mb.1, mb.2, mb.3, rad, theme.accent_soft_bg);
            stroke_rounded_rect(buffer, buf_w, buf_h, mb.0, mb.1, mb.2, mb.3, rad, theme.accent);
        } else if menu_hov {
            fill_rounded_rect(buffer, buf_w, buf_h, mb.0, mb.1, mb.2, mb.3, rad, theme.hover_bg);
        }
        let bar_col = if self.app_menu_open { theme.accent_soft_fg } else { theme.text_primary };
        let bar_w = (12.0 * s).round().max(9.0) as u32;
        let bar_x = mb.0 + ((mb.2.saturating_sub(bar_w)) / 2) as i32;
        let mid_y = mb.1 + (mb.3 / 2) as i32;
        let bar_off = (4.0 * s).round().max(3.0) as i32;
        for dy in [-bar_off, 0, bar_off] {
            fill_rect_clipped(buffer, buf_w, buf_h, bar_x, mid_y + dy, bar_w, (1.5 * s).round().max(1.0) as u32, bar_col);
        }

        // Strict-stealth pinned `Today` & `Quran` tabs (visible only when Vault is unlocked)
        let draw_pinned = |buf: &mut [u32], rect: (i32, i32, u32, u32), label: &str, dot_col: u32, active: bool, hit: DocubenchRow1Hit| {
            let hov = self.hovered_widget == Some(UiHit::DocubenchRow1(hit));
            if active {
                fill_top_rounded_rect(buf, buf_w, buf_h, rect.0, rect.1, rect.2, rect.3, tab_rad, theme.tab_active_bg);
                stroke_rounded_rect(buf, buf_w, buf_h, rect.0, rect.1, rect.2, rect.3.saturating_sub(1), tab_rad, theme.tab_active_border);
                fill_rect_clipped(buf, buf_w, buf_h, rect.0 + 1, rect.1 + rect.3 as i32 - 2, rect.2.saturating_sub(2), 2, theme.tab_active_bg);
                fill_rounded_rect(buf, buf_w, buf_h, rect.0 + 6, rect.1, rect.2.saturating_sub(12), 2, 1.0, dot_col);
            } else if hov {
                fill_top_rounded_rect(buf, buf_w, buf_h, rect.0, rect.1 + 1, rect.2, rect.3.saturating_sub(2), tab_rad, theme.tab_hover_bg);
            }
            let dr = (3.2 * s).clamp(2.5, 4.5);
            fill_circle_aa(buf, buf_w, buf_h, rect.0 as f32 + 11.0 * s, rect.1 as f32 + rect.3 as f32 * 0.5, dr, dot_col);
            let fg = if active { theme.text_primary } else { theme.text_secondary };
            draw_text_vcenter(buf, buf_w, buf_h, rect.0 + (19.0 * s).round() as i32, rect.1, rect.3, rect.0 + rect.2 as i32 - 4, label, font_sz, fg, active);
        };
        if let Some(t) = lay.today_tab {
            draw_pinned(buffer, t, "Today", theme.accent, matches!(screen, ActiveScreen::Today | ActiveScreen::QuranLanding), DocubenchRow1Hit::TodayTab);
        }
        if let Some(q) = lay.quran_tab {
            draw_pinned(buffer, q, "Quran", 0x000D_9488, screen == ActiveScreen::QuranLanding, DocubenchRow1Hit::QuranTab);
        }
        if let Some(sep_x) = lay.left_sep_x {
            fill_rect_clipped(buffer, buf_w, buf_h, sep_x, (6.0 * s).round() as i32, 1, row1_h.saturating_sub((12.0 * s).round() as u32), theme.divider);
        }

        // Scroll arrows when tabs overflow
        let vis_tabs = self.visible_tab_indices();
        if lay.overflowing {
            let ic = (10.0 * s).round() as u32;
            let can_l = lay.vis_start > 0;
            let can_r = lay.vis_end < vis_tabs.len();
            if can_l && self.hovered_widget == Some(UiHit::DocubenchRow1(DocubenchRow1Hit::TabScrollLeft)) {
                fill_rounded_rect(buffer, buf_w, buf_h, lay.left_arr.0, lay.left_arr.1, lay.left_arr.2, lay.left_arr.3, 4.0, theme.hover_bg);
            }
            draw_icon(buffer, buf_w, buf_h, UiIcon::ChevronLeft, lay.left_arr.0 + ((lay.left_arr.2.saturating_sub(ic)) / 2) as i32, lay.left_arr.1 + ((lay.left_arr.3.saturating_sub(ic)) / 2) as i32, ic, if can_l { theme.text_primary } else { theme.text_muted });
            if can_r && self.hovered_widget == Some(UiHit::DocubenchRow1(DocubenchRow1Hit::TabScrollRight)) {
                fill_rounded_rect(buffer, buf_w, buf_h, lay.right_arr.0, lay.right_arr.1, lay.right_arr.2, lay.right_arr.3, 4.0, theme.hover_bg);
            }
            draw_icon(buffer, buf_w, buf_h, UiIcon::ChevronRight, lay.right_arr.0 + ((lay.right_arr.2.saturating_sub(ic)) / 2) as i32, lay.right_arr.1 + ((lay.right_arr.3.saturating_sub(ic)) / 2) as i32, ic, if can_r { theme.text_primary } else { theme.text_muted });
        }

        // Document tabs
        let is_dark = self.ui_theme_mode == UiThemeMode::Dark;
        let close_sz = (15.0 * s).round() as u32;
        let close_ic = (9.0 * s).round() as u32;
        let star_ic = (10.0 * s).round() as u32;
        let doc_ic_sz = (13.0 * s).round().clamp(11.0, 20.0) as u32;
        let mut cur_x = lay.strip_x;
        for vis_pos in lay.vis_start..lay.vis_end {
            let idx = vis_tabs[vis_pos];
            let is_active = screen == ActiveScreen::Document && idx == self.active_tab;
            let is_tab_hov = matches!(
                self.hovered_widget,
                Some(UiHit::DocubenchRow1(DocubenchRow1Hit::Tab(i)))
                    | Some(UiHit::DocubenchRow1(DocubenchRow1Hit::TabFavorite(i)))
                    | Some(UiHit::DocubenchRow1(DocubenchRow1Hit::TabClose(i))) if i == idx
            );
            let is_fav_hov = self.hovered_widget == Some(UiHit::DocubenchRow1(DocubenchRow1Hit::TabFavorite(idx)));
            let is_close_hov = self.hovered_widget == Some(UiHit::DocubenchRow1(DocubenchRow1Hit::TabClose(idx)));

            if is_active {
                fill_top_rounded_rect(buffer, buf_w, buf_h, cur_x, lay.tab_y, lay.tab_w, lay.tab_h, tab_rad, theme.tab_active_bg);
                stroke_rounded_rect(buffer, buf_w, buf_h, cur_x, lay.tab_y, lay.tab_w, lay.tab_h.saturating_sub(1), tab_rad, theme.tab_active_border);
                fill_rect_clipped(buffer, buf_w, buf_h, cur_x + 1, lay.tab_y + lay.tab_h as i32 - 2, lay.tab_w.saturating_sub(2), 2, theme.tab_active_bg);
                fill_rounded_rect(buffer, buf_w, buf_h, cur_x + 6, lay.tab_y, lay.tab_w.saturating_sub(12), 2, 1.0, theme.accent);
            } else if is_tab_hov {
                fill_top_rounded_rect(buffer, buf_w, buf_h, cur_x, lay.tab_y + 1, lay.tab_w, lay.tab_h.saturating_sub(2), tab_rad, theme.tab_hover_bg);
            }

            let is_dirty = if idx == self.active_tab {
                self.history.has_unsaved_edits
            } else {
                self.tabs.get(idx).map(|t| t.history.has_unsaved_edits).unwrap_or(false)
            };
            let tab_path = if idx == self.active_tab {
                &self.file_path
            } else {
                &self.tabs[idx].file_path
            };
            let is_starred = !tab_path.as_os_str().is_empty() && self.favorites.is_starred(tab_path);
            let is_loading = if idx == self.active_tab {
                self.bg_jobs.active_loading_job_id.is_some()
            } else {
                self.tabs.get(idx).and_then(|t| t.loading_job_id).is_some()
            };
            let base_name = if idx == self.active_tab {
                self.filename_display()
            } else {
                self.tabs[idx]
                    .file_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("document.pdf")
                    .to_string()
            };
            let fname = if is_loading { format!("Loading {base_name}...") } else { base_name };

            let mut tx = cur_x + (6.0 * s).round() as i32;
            if is_dirty {
                let dr = (2.8 * s).clamp(2.2, 4.0);
                fill_circle_aa(buffer, buf_w, buf_h, tx as f32 + dr, lay.tab_y as f32 + lay.tab_h as f32 * 0.5, dr, theme.accent);
                tx += (dr * 2.0 + 4.0 * s).round() as i32;
            }
            let close_x = cur_x + lay.tab_w as i32 - close_sz as i32 - (4.0 * s).round() as i32;
            let close_y = lay.tab_y + ((lay.tab_h.saturating_sub(close_sz)) / 2) as i32;
            let star_x = close_x - close_sz as i32 - 1;
            let label_right = star_x - 2;
            if tx + doc_ic_sz as i32 + 3 <= label_right {
                draw_doc_type_icon(buffer, buf_w, buf_h, self.tab_doc_kind(idx), tx, lay.tab_y + ((lay.tab_h.saturating_sub(doc_ic_sz)) / 2) as i32, doc_ic_sz, is_dark);
                tx += doc_ic_sz as i32 + (4.0 * s).round() as i32;
            }
            let lbl = truncate_ellipsis(&fname, (label_right - tx).max(12) as f32, font_sz, is_active);
            draw_text_vcenter(buffer, buf_w, buf_h, tx, lay.tab_y, lay.tab_h, label_right, &lbl, font_sz, if is_active { theme.text_primary } else { theme.text_secondary }, is_active);

            if is_fav_hov {
                fill_rounded_rect(buffer, buf_w, buf_h, star_x, close_y, close_sz, close_sz, (close_sz as f32) * 0.5, theme.hover_bg);
            }
            draw_icon(buffer, buf_w, buf_h, UiIcon::Star, star_x + ((close_sz.saturating_sub(star_ic)) / 2) as i32, close_y + ((close_sz.saturating_sub(star_ic)) / 2) as i32, star_ic, if is_starred { 0x00F5_9E0B } else if is_fav_hov { theme.accent } else { theme.text_muted });

            if is_close_hov {
                fill_rounded_rect(buffer, buf_w, buf_h, close_x, close_y, close_sz, close_sz, (close_sz as f32) * 0.5, theme.danger_soft_bg);
            }
            draw_icon(buffer, buf_w, buf_h, UiIcon::Close, close_x + ((close_sz.saturating_sub(close_ic)) / 2) as i32, close_y + ((close_sz.saturating_sub(close_ic)) / 2) as i32, close_ic, if is_close_hov { theme.danger } else { theme.text_muted });

            cur_x += lay.tab_w as i32 + lay.tab_gap;
        }

        // `+` Start Hub tab button
        let pb = lay.plus_btn;
        let p_active = screen == ActiveScreen::ClassicLanding;
        let p_hov = self.hovered_widget == Some(UiHit::DocubenchRow1(DocubenchRow1Hit::NewTabHub));
        if p_active {
            fill_rounded_rect(buffer, buf_w, buf_h, pb.0, pb.1, pb.2, pb.3, rad, theme.accent_soft_bg);
            stroke_rounded_rect(buffer, buf_w, buf_h, pb.0, pb.1, pb.2, pb.3, rad, theme.accent);
        } else if p_hov {
            fill_rounded_rect(buffer, buf_w, buf_h, pb.0, pb.1, pb.2, pb.3, rad, theme.hover_bg);
        }
        let pic = (11.0 * s).round() as u32;
        draw_icon(buffer, buf_w, buf_h, UiIcon::Plus, pb.0 + ((pb.2.saturating_sub(pic)) / 2) as i32, pb.1 + ((pb.3.saturating_sub(pic)) / 2) as i32, pic, if p_active || p_hov { theme.accent } else { theme.text_secondary });

        // `N ▾` All-Tabs overflow list button
        if let Some(lb) = lay.list_btn {
            let l_hov = self.hovered_widget == Some(UiHit::DocubenchRow1(DocubenchRow1Hit::TabListToggle)) || self.show_tab_list_popover;
            if l_hov || lay.overflowing {
                fill_rounded_rect(buffer, buf_w, buf_h, lb.0, lb.1, lb.2, lb.3, rad, if self.show_tab_list_popover { theme.accent_soft_bg } else if l_hov { theme.hover_bg } else { theme.surface_elevated });
                stroke_rounded_rect(buffer, buf_w, buf_h, lb.0, lb.1, lb.2, lb.3, rad, if self.show_tab_list_popover { theme.accent } else { theme.border_subtle });
            }
            let lbl = format!("{} ▾", self.tabs.len());
            let lw = measure_text(&lbl, small_sz, true);
            draw_text_vcenter(buffer, buf_w, buf_h, lb.0 + ((lb.2 as f32 - lw) * 0.5).round() as i32, lb.1, lb.3, lb.0 + lb.2 as i32, &lbl, small_sz, if self.show_tab_list_popover { theme.accent_soft_fg } else { theme.text_secondary }, true);
        }

        // `Search & Tools Ctrl+K` pill
        if let Some(cb) = lay.cmd_btn {
            let c_hov = self.hovered_widget == Some(UiHit::DocubenchRow1(DocubenchRow1Hit::CommandPalette));
            fill_rounded_rect(buffer, buf_w, buf_h, cb.0, cb.1, cb.2, cb.3, rad, if c_hov { theme.surface_elevated } else { theme.input_bg });
            stroke_rounded_rect(buffer, buf_w, buf_h, cb.0, cb.1, cb.2, cb.3, rad, if c_hov { theme.accent } else { theme.input_border });
            let sic = (11.5 * s).round() as u32;
            draw_icon(buffer, buf_w, buf_h, UiIcon::Search, cb.0 + (7.0 * s).round() as i32, cb.1 + ((cb.3.saturating_sub(sic)) / 2) as i32, sic, theme.text_muted);
            if cb.2 as f32 >= 110.0 * s {
                let kbd_txt = "Ctrl+K";
                let kw = measure_text(kbd_txt, (9.5 * s).clamp(8.5, 13.0), false);
                let kx = cb.0 + cb.2 as i32 - (kw + 8.0 * s).round() as i32 - (4.0 * s).round() as i32;
                let ky = cb.1 + (3.0 * s).round() as i32;
                let kh = cb.3.saturating_sub((6.0 * s).round() as u32);
                let k_w = (kw + 8.0 * s).round() as u32;
                fill_rounded_rect(buffer, buf_w, buf_h, kx, ky, k_w, kh, 3.0, theme.tabbar_bg);
                stroke_rounded_rect(buffer, buf_w, buf_h, kx, ky, k_w, kh, 3.0, theme.border_subtle);
                draw_text_vcenter(buffer, buf_w, buf_h, kx + (4.0 * s).round() as i32, ky, kh, kx + k_w as i32, kbd_txt, (9.5 * s).clamp(8.5, 13.0), theme.text_muted, false);
                draw_text_vcenter(buffer, buf_w, buf_h, cb.0 + (22.0 * s).round() as i32, cb.1, cb.3, kx - 4, "Search & Tools", small_sz, theme.text_muted, false);
            }
        }

        // `UI 100% ▾` popover button
        if let Some(ub) = lay.ui_btn {
            let u_hov = self.hovered_widget == Some(UiHit::DocubenchRow1(DocubenchRow1Hit::UiScaleToggle));
            fill_rounded_rect(buffer, buf_w, buf_h, ub.0, ub.1, ub.2, ub.3, rad, if self.show_ui_scale_popover { theme.accent_soft_bg } else if u_hov { theme.hover_bg } else { theme.surface_bg });
            stroke_rounded_rect(buffer, buf_w, buf_h, ub.0, ub.1, ub.2, ub.3, rad, if self.show_ui_scale_popover { theme.accent } else { theme.border_subtle });
            let lbl = format!("UI {}% ▾", (self.ui_scale * 100.0).round() as i32);
            let lw = measure_text(&lbl, small_sz, self.show_ui_scale_popover);
            draw_text_vcenter(buffer, buf_w, buf_h, ub.0 + ((ub.2 as f32 - lw) * 0.5).round() as i32, ub.1, ub.3, ub.0 + ub.2 as i32, &lbl, small_sz, if self.show_ui_scale_popover { theme.accent_soft_fg } else { theme.text_secondary }, self.show_ui_scale_popover);
        }

        // Light / Dark theme toggle
        if let Some(tb) = lay.theme_btn {
            let t_hov = self.hovered_widget == Some(UiHit::DocubenchRow1(DocubenchRow1Hit::ThemeToggle));
            if t_hov {
                fill_rounded_rect(buffer, buf_w, buf_h, tb.0, tb.1, tb.2, tb.3, rad, theme.hover_bg);
            }
            let ic = if is_dark { UiIcon::Sun } else { UiIcon::Moon };
            let ic_sz = (12.5 * s).round() as u32;
            draw_icon(buffer, buf_w, buf_h, ic, tb.0 + ((tb.2.saturating_sub(ic_sz)) / 2) as i32, tb.1 + ((tb.3.saturating_sub(ic_sz)) / 2) as i32, ic_sz, if t_hov { theme.text_primary } else { theme.text_secondary });
        }

        self.draw_window_controls(buffer, buf_w, buf_h, row1_h, sf);
    }

    pub(super) fn hit_test_docubench_row1(
        &self,
        mx: f64,
        my: f64,
        buf_w: u32,
        row1_h: u32,
        sf: f64,
    ) -> Option<DocubenchRow1Hit> {
        let ix = mx.round() as i32;
        let iy = my.round() as i32;
        if iy < 0 || iy >= row1_h as i32 {
            return None;
        }
        let lay = self.docubench_row1_layout(buf_w, row1_h, sf);
        if pt_in(ix, iy, lay.menu_btn) {
            return Some(DocubenchRow1Hit::AppMenuToggle);
        }
        if lay.today_tab.is_some_and(|r| pt_in(ix, iy, r)) {
            return Some(DocubenchRow1Hit::TodayTab);
        }
        if lay.quran_tab.is_some_and(|r| pt_in(ix, iy, r)) {
            return Some(DocubenchRow1Hit::QuranTab);
        }
        if lay.cmd_btn.is_some_and(|r| pt_in(ix, iy, r)) {
            return Some(DocubenchRow1Hit::CommandPalette);
        }
        if lay.ui_btn.is_some_and(|r| pt_in(ix, iy, r)) {
            return Some(DocubenchRow1Hit::UiScaleToggle);
        }
        if lay.theme_btn.is_some_and(|r| pt_in(ix, iy, r)) {
            return Some(DocubenchRow1Hit::ThemeToggle);
        }
        if lay.list_btn.is_some_and(|r| pt_in(ix, iy, r)) {
            return Some(DocubenchRow1Hit::TabListToggle);
        }
        if pt_in(ix, iy, lay.plus_btn) {
            return Some(DocubenchRow1Hit::NewTabHub);
        }
        if lay.overflowing {
            if pt_in(ix, iy, lay.left_arr) {
                return Some(DocubenchRow1Hit::TabScrollLeft);
            }
            if pt_in(ix, iy, lay.right_arr) {
                return Some(DocubenchRow1Hit::TabScrollRight);
            }
        }
        let s = sf as f32;
        let close_sz = (15.0 * s).round() as i32;
        let vis_tabs = self.visible_tab_indices();
        let mut cur_x = lay.strip_x;
        for vis_pos in lay.vis_start..lay.vis_end {
            let idx = vis_tabs[vis_pos];
            if ix >= cur_x && ix < cur_x + lay.tab_w as i32 {
                let close_x = cur_x + lay.tab_w as i32 - close_sz - (4.0 * s).round() as i32;
                let star_x = close_x - close_sz - 1;
                if ix >= close_x {
                    return Some(DocubenchRow1Hit::TabClose(idx));
                } else if ix >= star_x {
                    return Some(DocubenchRow1Hit::TabFavorite(idx));
                } else {
                    return Some(DocubenchRow1Hit::Tab(idx));
                }
            }
            cur_x += lay.tab_w as i32 + lay.tab_gap;
        }
        None
    }

    pub(super) fn handle_docubench_row1_click(&mut self, hit: DocubenchRow1Hit) {
        match hit {
            DocubenchRow1Hit::AppMenuToggle => {
                let next = !self.app_menu_open;
                self.close_all_popovers();
                self.app_menu_open = next;
                self.request_redraw();
            }
            DocubenchRow1Hit::TodayTab => {
                if self.vault.unlocked {
                    self.close_all_popovers();
                    self.showing_today_tab = true;
                    self.showing_quran_tab = false;
                    self.showing_landing_tab = false;
                    self.drop_quran_if_unused();
                    self.update_title_bar();
                    self.request_redraw();
                }
            }
            DocubenchRow1Hit::QuranTab => {
                if self.vault.unlocked {
                    self.close_all_popovers();
                    self.showing_today_tab = false;
                    self.showing_quran_tab = true;
                    self.showing_landing_tab = false;
                    self.ensure_quran_loaded();
                    self.update_title_bar();
                    self.request_redraw();
                }
            }
            DocubenchRow1Hit::TabScrollLeft => self.scroll_tab_strip(-1),
            DocubenchRow1Hit::TabScrollRight => self.scroll_tab_strip(1),
            DocubenchRow1Hit::Tab(idx) => {
                self.close_all_popovers();
                self.switch_to_tab(idx);
            }
            DocubenchRow1Hit::TabFavorite(idx) => {
                if idx != self.active_tab && idx < self.tabs.len() {
                    self.switch_to_tab(idx);
                }
                self.open_favorites_modal();
            }
            DocubenchRow1Hit::TabClose(idx) => {
                if !self.tabs.is_empty() {
                    let _ = self.request_close_action(
                        super::doc_props_modal::PendingCloseAction::CloseTab(idx),
                    );
                }
            }
            DocubenchRow1Hit::NewTabHub => {
                self.close_all_popovers();
                self.showing_today_tab = false;
                self.showing_quran_tab = false;
                self.showing_landing_tab = true;
                self.drop_quran_if_unused();
                self.update_title_bar();
                self.request_redraw();
            }
            DocubenchRow1Hit::TabListToggle => {
                let next = !self.show_tab_list_popover;
                self.close_all_popovers();
                self.show_tab_list_popover = next;
                self.tab_list_scroll = 0;
                self.request_redraw();
            }
            DocubenchRow1Hit::CommandPalette => {
                self.open_command_palette();
            }
            DocubenchRow1Hit::UiScaleToggle => {
                let next = !self.show_ui_scale_popover;
                self.close_all_popovers();
                self.show_ui_scale_popover = next;
                self.ui_scale_skin_dropdown_open = false;
                self.request_redraw();
            }
            DocubenchRow1Hit::ThemeToggle => {
                self.toggle_ui_theme_mode();
                self.request_redraw();
            }
            DocubenchRow1Hit::WindowControl(_) => {}
        }
    }

    // -------------------------------------------------------------------------
    // Cascading `≡` App Menu Popover (9 Categories + Vault Stealth)
    // -------------------------------------------------------------------------

    fn app_menu_submenu_items(&self, cat: MenuCategory) -> Vec<(usize, String)> {
        let raw = self.menu_items_for_category(cat);
        let mut out = Vec::with_capacity(raw.len());
        for (idx, mut label) in raw.into_iter().enumerate() {
            if cat == MenuCategory::Help && idx == 4 {
                // Hide legacy Landing Page Classic/Quran toggle inside Docubench
                continue;
            }
            if cat == MenuCategory::View && idx == 19 {
                label = "Preferences...".to_string();
            }
            if cat == MenuCategory::Help && idx == 3 {
                label = "UI Skin & Preferences...".to_string();
            }
            out.push((idx, label));
        }
        out
    }

    fn app_menu_geometry(
        &self,
        buf_w: u32,
        buf_h: u32,
        row1_h: u32,
        sf: f64,
    ) -> ((i32, i32, u32, u32), (i32, i32, u32, u32), u32, u32, u32) {
        let s = sf as f32;
        let left_w = (188.0 * s).round() as u32;
        let right_w = (292.0 * s).round() as u32;
        let cat_row_h = (25.0 * s).round() as u32;
        let sub_row_h = (23.0 * s).round() as u32;
        let pad_v = (6.0 * s).round() as u32;

        let vault_rows = if self.vault.unlocked { 2u32 } else { 1u32 };
        let left_h = pad_v * 2 + (1 + 9 + vault_rows) * cat_row_h + (12.0 * s).round() as u32;
        let sub_count = match self.app_menu_category.to_menu_category() {
            Some(mc) => self.app_menu_submenu_items(mc).len() as u32,
            None => 8,
        };
        let right_h = pad_v * 2 + sub_count.max(1) * sub_row_h;

        let lx = Self::docubench_row1_left_inset_px(sf).min((buf_w as i32 - left_w as i32 - 6).max(4));
        let ly = row1_h as i32 + (2.0 * s).round() as i32;
        let rx = if lx + left_w as i32 + right_w as i32 + 6 <= buf_w as i32 {
            lx + left_w as i32 + (3.0 * s).round() as i32
        } else {
            (lx - right_w as i32 - 3).max(4)
        };
        let max_ry = (buf_h as i32 - right_h as i32 - 6).max(row1_h as i32 + 2);
        let ry = ly.min(max_ry);
        ((lx, ly, left_w, left_h), (rx, ry, right_w, right_h), cat_row_h, sub_row_h, pad_v)
    }

    #[inline(never)]
    pub(super) fn draw_docubench_app_menu(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        row1_h: u32,
        sf: f64,
    ) {
        if !self.app_menu_open {
            return;
        }
        let theme = self.ui_theme();
        let s = sf as f32;
        let (left_r, right_r, cat_rh, sub_rh, pad_v) = self.app_menu_geometry(buf_w, buf_h, row1_h, sf);
        let rad = (8.0 * s).clamp(5.0, 12.0);
        let font_sz = (11.5 * s).clamp(10.0, 18.0);
        let sc_sz = (10.0 * s).clamp(8.5, 15.0);
        let ic_sz = (11.0 * s).round() as u32;

        // Left pane
        draw_soft_shadow(buffer, buf_w, buf_h, left_r.0, left_r.1, left_r.2, left_r.3, rad, (10.0 * s).round() as i32, (4.0 * s).round() as i32, theme.shadow_rgb, theme.shadow_max_alpha);
        fill_rounded_rect(buffer, buf_w, buf_h, left_r.0, left_r.1, left_r.2, left_r.3, rad, theme.surface_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, left_r.0, left_r.1, left_r.2, left_r.3, rad, theme.border_subtle);

        let mut cy = left_r.1 + pad_v as i32;
        let cmd_hov = self.hovered_widget == Some(UiHit::AppMenu(AppMenuHit::CommandPalette));
        if cmd_hov {
            fill_rounded_rect(buffer, buf_w, buf_h, left_r.0 + 5, cy + 1, left_r.2 - 10, cat_rh - 2, 4.0, theme.accent);
        }
        draw_icon(buffer, buf_w, buf_h, UiIcon::Search, left_r.0 + 10, cy + ((cat_rh.saturating_sub(ic_sz)) / 2) as i32, ic_sz, if cmd_hov { theme.text_on_accent } else { theme.accent });
        draw_text_vcenter(buffer, buf_w, buf_h, left_r.0 + 26, cy, cat_rh, left_r.0 + left_r.2 as i32 - 8, "Search & Tools...", font_sz, if cmd_hov { theme.text_on_accent } else { theme.text_primary }, true);
        cy += cat_rh as i32 + (3.0 * s).round() as i32;
        fill_rect_clipped(buffer, buf_w, buf_h, left_r.0 + 8, cy, left_r.2 - 16, 1, theme.divider);
        cy += (3.0 * s).round() as i32;

        for cat in DocubenchAppCategory::ALL {
            let active = self.app_menu_category == cat;
            let hov = self.hovered_widget == Some(UiHit::AppMenu(AppMenuHit::Category(cat)));
            if active || hov {
                fill_rounded_rect(buffer, buf_w, buf_h, left_r.0 + 5, cy + 1, left_r.2 - 10, cat_rh - 2, 4.0, if active { theme.accent_soft_bg } else { theme.hover_bg });
            }
            let fg = if active { theme.accent_soft_fg } else { theme.text_primary };
            draw_text_vcenter(buffer, buf_w, buf_h, left_r.0 + 12, cy, cat_rh, left_r.0 + left_r.2 as i32 - 22, cat.label(), font_sz, fg, active);
            draw_icon(buffer, buf_w, buf_h, UiIcon::ChevronRight, left_r.0 + left_r.2 as i32 - 18, cy + ((cat_rh.saturating_sub(10)) / 2) as i32, 10, if active { theme.accent } else { theme.text_muted });
            cy += cat_rh as i32;
        }

        cy += (3.0 * s).round() as i32;
        fill_rect_clipped(buffer, buf_w, buf_h, left_r.0 + 8, cy, left_r.2 - 16, 1, theme.divider);
        cy += (3.0 * s).round() as i32;

        if self.vault.unlocked {
            let lock_hov = self.hovered_widget == Some(UiHit::AppMenu(AppMenuHit::VaultLockStealth));
            if lock_hov {
                fill_rounded_rect(buffer, buf_w, buf_h, left_r.0 + 5, cy + 1, left_r.2 - 10, cat_rh - 2, 4.0, theme.danger_soft_bg);
            }
            draw_text_vcenter(buffer, buf_w, buf_h, left_r.0 + 12, cy, cat_rh, left_r.0 + left_r.2 as i32 - 8, "Lock Personal / Stealth", font_sz, theme.danger, true);
            cy += cat_rh as i32;
            let mg_hov = self.hovered_widget == Some(UiHit::AppMenu(AppMenuHit::VaultUnlockOrManage));
            if mg_hov {
                fill_rounded_rect(buffer, buf_w, buf_h, left_r.0 + 5, cy + 1, left_r.2 - 10, cat_rh - 2, 4.0, theme.hover_bg);
            }
            draw_text_vcenter(buffer, buf_w, buf_h, left_r.0 + 12, cy, cat_rh, left_r.0 + left_r.2 as i32 - 8, "Manage Vault Password...", font_sz, theme.text_secondary, false);
        } else {
            let ul_hov = self.hovered_widget == Some(UiHit::AppMenu(AppMenuHit::VaultUnlockOrManage));
            if ul_hov {
                fill_rounded_rect(buffer, buf_w, buf_h, left_r.0 + 5, cy + 1, left_r.2 - 10, cat_rh - 2, 4.0, theme.accent);
            }
            draw_text_vcenter(buffer, buf_w, buf_h, left_r.0 + 12, cy, cat_rh, left_r.0 + left_r.2 as i32 - 8, "Unlock Personal / Vault...", font_sz, if ul_hov { theme.text_on_accent } else { theme.accent }, true);
        }

        // Right cascading submenu pane
        draw_soft_shadow(buffer, buf_w, buf_h, right_r.0, right_r.1, right_r.2, right_r.3, rad, (10.0 * s).round() as i32, (4.0 * s).round() as i32, theme.shadow_rgb, theme.shadow_max_alpha);
        fill_rounded_rect(buffer, buf_w, buf_h, right_r.0, right_r.1, right_r.2, right_r.3, rad, theme.surface_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, right_r.0, right_r.1, right_r.2, right_r.3, rad, theme.border_subtle);

        let mut ry = right_r.1 + pad_v as i32;
        if let Some(mc) = self.app_menu_category.to_menu_category() {
            for (orig_idx, item_str) in self.app_menu_submenu_items(mc) {
                let disabled = item_str == "Recent: (none)"
                    || item_str == "Saved Favorites: (none yet)"
                    || !self.menu_item_enabled(mc, orig_idx);
                let hov = !disabled && self.hovered_widget == Some(UiHit::AppMenu(AppMenuHit::SubItem(mc, orig_idx)));
                if hov {
                    fill_rounded_rect(buffer, buf_w, buf_h, right_r.0 + 5, ry + 1, right_r.2 - 10, sub_rh - 2, 4.0, theme.accent);
                }
                let disabled_fg = ((theme.text_muted >> 1) & 0x007F_7F7F) + ((theme.surface_bg >> 1) & 0x007F_7F7F);
                let fg = if disabled { disabled_fg } else if hov { theme.text_on_accent } else { theme.text_primary };
                let sc_fg = if disabled { disabled_fg } else if hov { theme.text_on_accent } else { theme.text_muted };
                let checked = self.menu_item_checked(mc, orig_idx);
                if checked {
                    draw_icon(buffer, buf_w, buf_h, UiIcon::Check, right_r.0 + 8, ry + ((sub_rh.saturating_sub(ic_sz)) / 2) as i32, ic_sz, if hov { theme.text_on_accent } else { theme.accent });
                }
                let (lbl, sc) = split_menu_shortcut(&item_str);
                let sc_w = sc.map(|t| measure_text(t, sc_sz, false).ceil() as i32).unwrap_or(0);
                let lbl_max = right_r.0 + right_r.2 as i32 - 10 - if sc_w > 0 { sc_w + 8 } else { 0 };
                let clipped = truncate_ellipsis(lbl, (lbl_max - (right_r.0 + 24)).max(16) as f32, font_sz, false);
                draw_text_vcenter(buffer, buf_w, buf_h, right_r.0 + 24, ry, sub_rh, lbl_max, &clipped, font_sz, fg, false);
                if let Some(sc_t) = sc {
                    draw_text_vcenter(buffer, buf_w, buf_h, right_r.0 + right_r.2 as i32 - 10 - sc_w, ry, sub_rh, right_r.0 + right_r.2 as i32 - 4, sc_t, sc_sz, sc_fg, false);
                }
                ry += sub_rh as i32;
            }
        } else {
            let prefs_rows: [(AppMenuHit, &str, bool); 8] = [
                (AppMenuHit::PrefSkin(UiSkin::Docubench), "Skin: Docubench (Default)", self.ui_skin == UiSkin::Docubench),
                (AppMenuHit::PrefSkin(UiSkin::Distinct), "Skin: Distinct (Legacy Chrome)", self.ui_skin == UiSkin::Distinct),
                (AppMenuHit::PrefSkin(UiSkin::Classic), "Skin: Classic (Neutral Slate)", self.ui_skin == UiSkin::Classic),
                (AppMenuHit::PrefToggleTheme, "Dark UI Theme", self.ui_theme_mode == UiThemeMode::Dark),
                (AppMenuHit::PrefToggleBottomBar, "Bottom Bar in Today & Quran", self.show_bottom_bar_in_home_and_quran),
                (AppMenuHit::PrefToggleIncremental, "Incremental PDF Save", self.save_incremental),
                (AppMenuHit::PrefToggleEncryptIni, "Obfuscate micropdf.ini", self.encrypt_config),
                (AppMenuHit::OpenPreferences, "Open All Preferences...", false),
            ];
            for (hit, lbl, checked) in prefs_rows {
                let hov = self.hovered_widget == Some(UiHit::AppMenu(hit));
                if hov {
                    fill_rounded_rect(buffer, buf_w, buf_h, right_r.0 + 5, ry + 1, right_r.2 - 10, sub_rh - 2, 4.0, theme.accent);
                }
                if checked {
                    draw_icon(buffer, buf_w, buf_h, UiIcon::Check, right_r.0 + 8, ry + ((sub_rh.saturating_sub(ic_sz)) / 2) as i32, ic_sz, if hov { theme.text_on_accent } else { theme.accent });
                }
                let bold = matches!(hit, AppMenuHit::OpenPreferences);
                let fg = if hov { theme.text_on_accent } else if bold { theme.accent } else { theme.text_primary };
                draw_text_vcenter(buffer, buf_w, buf_h, right_r.0 + 24, ry, sub_rh, right_r.0 + right_r.2 as i32 - 8, lbl, font_sz, fg, bold);
                ry += sub_rh as i32;
            }
        }
    }

    pub(super) fn hit_test_docubench_app_menu(
        &self,
        mx: f64,
        my: f64,
        buf_w: u32,
        buf_h: u32,
        row1_h: u32,
        sf: f64,
    ) -> Option<AppMenuHit> {
        if !self.app_menu_open {
            return None;
        }
        let s = sf as f32;
        let ix = mx.round() as i32;
        let iy = my.round() as i32;
        let (left_r, right_r, cat_rh, sub_rh, pad_v) = self.app_menu_geometry(buf_w, buf_h, row1_h, sf);

        if pt_in(ix, iy, left_r) {
            let mut cy = left_r.1 + pad_v as i32;
            if iy >= cy && iy < cy + cat_rh as i32 {
                return Some(AppMenuHit::CommandPalette);
            }
            cy += cat_rh as i32 + (6.0 * s).round() as i32;
            for cat in DocubenchAppCategory::ALL {
                if iy >= cy && iy < cy + cat_rh as i32 {
                    return Some(AppMenuHit::Category(cat));
                }
                cy += cat_rh as i32;
            }
            cy += (6.0 * s).round() as i32;
            if self.vault.unlocked {
                if iy >= cy && iy < cy + cat_rh as i32 {
                    return Some(AppMenuHit::VaultLockStealth);
                }
                cy += cat_rh as i32;
                if iy >= cy && iy < cy + cat_rh as i32 {
                    return Some(AppMenuHit::VaultUnlockOrManage);
                }
            } else if iy >= cy && iy < cy + cat_rh as i32 {
                return Some(AppMenuHit::VaultUnlockOrManage);
            }
            return Some(AppMenuHit::InsideMenu);
        }

        if pt_in(ix, iy, right_r) {
            let ry0 = right_r.1 + pad_v as i32;
            if iy >= ry0 {
                let row = ((iy - ry0) / sub_rh as i32) as usize;
                if let Some(mc) = self.app_menu_category.to_menu_category() {
                    let items = self.app_menu_submenu_items(mc);
                    if let Some(&(orig_idx, _)) = items.get(row) {
                        if self.menu_item_enabled(mc, orig_idx) {
                            return Some(AppMenuHit::SubItem(mc, orig_idx));
                        }
                    }
                } else {
                    let map = [
                        AppMenuHit::PrefSkin(UiSkin::Docubench),
                        AppMenuHit::PrefSkin(UiSkin::Distinct),
                        AppMenuHit::PrefSkin(UiSkin::Classic),
                        AppMenuHit::PrefToggleTheme,
                        AppMenuHit::PrefToggleBottomBar,
                        AppMenuHit::PrefToggleIncremental,
                        AppMenuHit::PrefToggleEncryptIni,
                        AppMenuHit::OpenPreferences,
                    ];
                    if let Some(&hit) = map.get(row) {
                        return Some(hit);
                    }
                }
            }
            return Some(AppMenuHit::InsideMenu);
        }
        None
    }

    pub(super) fn execute_app_menu_hit(&mut self, hit: AppMenuHit) {
        match hit {
            AppMenuHit::InsideMenu => {}
            AppMenuHit::CommandPalette => {
                self.app_menu_open = false;
                self.open_command_palette();
            }
            AppMenuHit::Category(cat) => {
                self.app_menu_category = cat;
                if cat == DocubenchAppCategory::Preferences {
                    self.app_menu_open = false;
                    self.show_preferences_modal = true;
                    self.prefs_skin_dropdown_open = false;
                    self.prefs_startup_dropdown_open = false;
                }
                self.request_redraw();
            }
            AppMenuHit::SubItem(mc, orig_idx) => {
                self.app_menu_open = false;
                if mc == MenuCategory::Help && orig_idx == 3 {
                    self.show_preferences_modal = true;
                    self.request_redraw();
                } else {
                    self.execute_menu_item(mc, orig_idx);
                }
            }
            AppMenuHit::PrefSkin(skin) => self.set_ui_skin(skin),
            AppMenuHit::PrefToggleTheme => {
                self.toggle_ui_theme_mode();
                self.request_redraw();
            }
            AppMenuHit::PrefToggleBottomBar => {
                self.show_bottom_bar_in_home_and_quran = !self.show_bottom_bar_in_home_and_quran;
                self.save_session_to_ini();
                self.request_redraw();
            }
            AppMenuHit::PrefToggleIncremental => {
                self.save_incremental = !self.save_incremental;
                self.request_redraw();
            }
            AppMenuHit::PrefToggleEncryptIni => {
                self.encrypt_config = !self.encrypt_config;
                self.save_session_to_ini();
                self.request_redraw();
            }
            AppMenuHit::OpenPreferences => {
                self.app_menu_open = false;
                self.show_preferences_modal = true;
                self.prefs_skin_dropdown_open = false;
                self.prefs_startup_dropdown_open = false;
                self.request_redraw();
            }
            AppMenuHit::VaultUnlockOrManage => {
                self.app_menu_open = false;
                self.open_vault_password_modal();
            }
            AppMenuHit::VaultLockStealth => {
                self.app_menu_open = false;
                self.lock_vault_now();
                self.status_notice = Some("Personal workspace locked & hidden".to_string());
                self.update_title_bar();
                self.request_redraw();
            }
        }
    }

    // -------------------------------------------------------------------------
    // `UI 100%` Popover (Scale + 3-Way Skin Dropdown)
    // -------------------------------------------------------------------------

    fn ui_scale_popover_rect(&self, buf_w: u32, row1_h: u32, sf: f64) -> (i32, i32, u32, u32) {
        let s = sf as f32;
        let pw = (240.0 * s).round() as u32;
        let extra = if self.ui_scale_skin_dropdown_open { (74.0 * s).round() as u32 } else { 0 };
        let ph = (156.0 * s).round() as u32 + extra;
        let right = buf_w as i32 - self.window_controls_width_px(sf) - (30.0 * s).round() as i32;
        let px = (right - pw as i32).max(8);
        let py = row1_h as i32 + (4.0 * s).round() as i32;
        (px, py, pw, ph)
    }

    #[inline(never)]
    pub(super) fn draw_ui_scale_popover(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        row1_h: u32,
        sf: f64,
    ) {
        if !self.show_ui_scale_popover {
            return;
        }
        let theme = self.ui_theme();
        let s = sf as f32;
        let (px, py, pw, ph) = self.ui_scale_popover_rect(buf_w, row1_h, sf);
        let rad = (8.0 * s).clamp(5.0, 12.0);
        let pad = (12.0 * s).round() as i32;
        let lbl_sz = (10.5 * s).clamp(9.5, 16.0);
        let body_sz = (11.5 * s).clamp(10.0, 17.0);

        draw_soft_shadow(buffer, buf_w, buf_h, px, py, pw, ph, rad, (12.0 * s).round() as i32, (4.0 * s).round() as i32, theme.shadow_rgb, theme.shadow_max_alpha);
        fill_rounded_rect(buffer, buf_w, buf_h, px, py, pw, ph, rad, theme.surface_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, px, py, pw, ph, rad, theme.border_subtle);

        let mut cy = py + pad;
        draw_text(buffer, buf_w, buf_h, px + pad, cy, "INTERFACE SCALE", lbl_sz, theme.text_muted, true);
        cy += (18.0 * s).round() as i32;
        let bh = (24.0 * s).round() as u32;
        let iw = pw - (pad * 2) as u32;
        let btn_w = (30.0 * s).round() as u32;
        let rst_w = (54.0 * s).round() as u32;
        let val_w = iw.saturating_sub(btn_w * 2 + rst_w + 12);
        let rects = [
            ((px + pad, cy, btn_w, bh), UiScalePopoverHit::ScaleDown, "-"),
            ((px + pad + btn_w as i32 + 4, cy, val_w, bh), UiScalePopoverHit::InsidePopover, ""),
            ((px + pad + btn_w as i32 + val_w as i32 + 8, cy, btn_w, bh), UiScalePopoverHit::ScaleUp, "+"),
            ((px + pad + iw as i32 - rst_w as i32, cy, rst_w, bh), UiScalePopoverHit::ScaleReset, "Reset"),
        ];
        for (r, hit, txt) in rects {
            let hov = self.hovered_widget == Some(UiHit::UiScalePopover(hit)) && hit != UiScalePopoverHit::InsidePopover;
            fill_rounded_rect(buffer, buf_w, buf_h, r.0, r.1, r.2, r.3, 4.0, if hov { theme.hover_bg } else { theme.surface_elevated });
            stroke_rounded_rect(buffer, buf_w, buf_h, r.0, r.1, r.2, r.3, 4.0, theme.border_subtle);
            let show = if txt.is_empty() {
                format!("{}%", (self.ui_scale * 100.0).round() as i32)
            } else {
                txt.to_string()
            };
            let tw = measure_text(&show, body_sz, txt.is_empty());
            draw_text_vcenter(buffer, buf_w, buf_h, r.0 + ((r.2 as f32 - tw) * 0.5).round() as i32, r.1, r.3, r.0 + r.2 as i32, &show, body_sz, theme.text_primary, txt.is_empty());
        }
        cy += bh as i32 + (10.0 * s).round() as i32;
        fill_rect_clipped(buffer, buf_w, buf_h, px + pad, cy, iw, 1, theme.divider);
        cy += (8.0 * s).round() as i32;

        draw_text(buffer, buf_w, buf_h, px + pad, cy, "UI SKIN", lbl_sz, theme.text_muted, true);
        cy += (16.0 * s).round() as i32;
        let dd_r = (px + pad, cy, iw, bh);
        let dd_hov = self.hovered_widget == Some(UiHit::UiScalePopover(UiScalePopoverHit::SkinDropdownToggle));
        fill_rounded_rect(buffer, buf_w, buf_h, dd_r.0, dd_r.1, dd_r.2, dd_r.3, 4.0, if dd_hov { theme.hover_bg } else { theme.input_bg });
        stroke_rounded_rect(buffer, buf_w, buf_h, dd_r.0, dd_r.1, dd_r.2, dd_r.3, 4.0, if self.ui_scale_skin_dropdown_open { theme.accent } else { theme.input_border });
        draw_text_vcenter(buffer, buf_w, buf_h, dd_r.0 + 8, dd_r.1, dd_r.3, dd_r.0 + dd_r.2 as i32 - 20, self.ui_skin.label(), body_sz, theme.text_primary, true);
        draw_icon(buffer, buf_w, buf_h, UiIcon::ChevronDown, dd_r.0 + dd_r.2 as i32 - 17, dd_r.1 + ((dd_r.3.saturating_sub(10)) / 2) as i32, 10, theme.text_muted);
        cy += bh as i32 + 2;

        if self.ui_scale_skin_dropdown_open {
            for skin in UiSkin::ALL {
                let opt_r = (px + pad, cy, iw, (22.0 * s).round() as u32);
                let hov = self.hovered_widget == Some(UiHit::UiScalePopover(UiScalePopoverHit::SkinOption(skin)));
                let act = self.ui_skin == skin;
                fill_rounded_rect(buffer, buf_w, buf_h, opt_r.0, opt_r.1, opt_r.2, opt_r.3, 4.0, if hov { theme.accent } else if act { theme.accent_soft_bg } else { theme.surface_elevated });
                draw_text_vcenter(buffer, buf_w, buf_h, opt_r.0 + 10, opt_r.1, opt_r.3, opt_r.0 + opt_r.2 as i32 - 8, skin.label(), body_sz, if hov { theme.text_on_accent } else if act { theme.accent_soft_fg } else { theme.text_primary }, act);
                cy += opt_r.3 as i32 + 2;
            }
        }
        cy += (6.0 * s).round() as i32;
        let pref_r = (px + pad, cy, iw, bh);
        let p_hov = self.hovered_widget == Some(UiHit::UiScalePopover(UiScalePopoverHit::OpenPreferences));
        fill_rounded_rect(buffer, buf_w, buf_h, pref_r.0, pref_r.1, pref_r.2, pref_r.3, 4.0, if p_hov { theme.accent } else { theme.accent_soft_bg });
        let p_lbl = "All Preferences...";
        let pw_t = measure_text(p_lbl, body_sz, true);
        draw_text_vcenter(buffer, buf_w, buf_h, pref_r.0 + ((pref_r.2 as f32 - pw_t) * 0.5).round() as i32, pref_r.1, pref_r.3, pref_r.0 + pref_r.2 as i32, p_lbl, body_sz, if p_hov { theme.text_on_accent } else { theme.accent_soft_fg }, true);
    }

    pub(super) fn hit_test_ui_scale_popover(
        &self,
        mx: f64,
        my: f64,
        buf_w: u32,
        row1_h: u32,
        sf: f64,
    ) -> Option<UiScalePopoverHit> {
        if !self.show_ui_scale_popover {
            return None;
        }
        let s = sf as f32;
        let ix = mx.round() as i32;
        let iy = my.round() as i32;
        let (px, py, pw, ph) = self.ui_scale_popover_rect(buf_w, row1_h, sf);
        if !pt_in(ix, iy, (px, py, pw, ph)) {
            return None;
        }
        let pad = (12.0 * s).round() as i32;
        let mut cy = py + pad + (18.0 * s).round() as i32;
        let bh = (24.0 * s).round() as u32;
        let iw = pw - (pad * 2) as u32;
        let btn_w = (30.0 * s).round() as u32;
        let rst_w = (54.0 * s).round() as u32;
        let val_w = iw.saturating_sub(btn_w * 2 + rst_w + 12);
        if pt_in(ix, iy, (px + pad, cy, btn_w, bh)) {
            return Some(UiScalePopoverHit::ScaleDown);
        }
        if pt_in(ix, iy, (px + pad + btn_w as i32 + val_w as i32 + 8, cy, btn_w, bh)) {
            return Some(UiScalePopoverHit::ScaleUp);
        }
        if pt_in(ix, iy, (px + pad + iw as i32 - rst_w as i32, cy, rst_w, bh)) {
            return Some(UiScalePopoverHit::ScaleReset);
        }
        cy += bh as i32 + (34.0 * s).round() as i32;
        if pt_in(ix, iy, (px + pad, cy, iw, bh)) {
            return Some(UiScalePopoverHit::SkinDropdownToggle);
        }
        cy += bh as i32 + 2;
        if self.ui_scale_skin_dropdown_open {
            for skin in UiSkin::ALL {
                let opt_h = (22.0 * s).round() as u32;
                if pt_in(ix, iy, (px + pad, cy, iw, opt_h)) {
                    return Some(UiScalePopoverHit::SkinOption(skin));
                }
                cy += opt_h as i32 + 2;
            }
        }
        cy += (6.0 * s).round() as i32;
        if pt_in(ix, iy, (px + pad, cy, iw, bh)) {
            return Some(UiScalePopoverHit::OpenPreferences);
        }
        Some(UiScalePopoverHit::InsidePopover)
    }

    pub(super) fn execute_ui_scale_popover_hit(&mut self, hit: UiScalePopoverHit) {
        match hit {
            UiScalePopoverHit::InsidePopover => {}
            UiScalePopoverHit::ScaleDown => self.adjust_ui_scale(-0.10),
            UiScalePopoverHit::ScaleUp => self.adjust_ui_scale(0.10),
            UiScalePopoverHit::ScaleReset => self.reset_ui_scale(),
            UiScalePopoverHit::SkinDropdownToggle => {
                self.ui_scale_skin_dropdown_open = !self.ui_scale_skin_dropdown_open;
                self.request_redraw();
            }
            UiScalePopoverHit::SkinOption(skin) => {
                self.ui_scale_skin_dropdown_open = false;
                self.set_ui_skin(skin);
            }
            UiScalePopoverHit::OpenPreferences => {
                self.show_ui_scale_popover = false;
                self.ui_scale_skin_dropdown_open = false;
                self.show_preferences_modal = true;
                self.prefs_skin_dropdown_open = false;
                self.prefs_startup_dropdown_open = false;
                self.request_redraw();
            }
        }
    }

    // -------------------------------------------------------------------------
    // Centered `Preferences` Modal (500 x 448 logical px)
    // -------------------------------------------------------------------------

    fn preferences_modal_rect(buf_w: u32, buf_h: u32, sf: f64) -> (i32, i32, u32, u32) {
        let s = sf as f32;
        let mw = ((500.0 * s).round() as u32).min(buf_w.saturating_sub(28));
        let mh = ((544.0 * s).round() as u32).min(buf_h.saturating_sub(28));
        (((buf_w.saturating_sub(mw)) / 2) as i32, ((buf_h.saturating_sub(mh)) / 2) as i32, mw, mh)
    }

    fn prefs_row_control_rect(mx: i32, mw: u32, ry: i32, rh: u32, ctrl_w: u32, pad: i32) -> (i32, i32, u32, u32) {
        let ch = rh.saturating_sub(10).max(22);
        let cy = ry + ((rh.saturating_sub(ch)) / 2) as i32;
        (mx + mw as i32 - pad - ctrl_w as i32, cy, ctrl_w, ch)
    }

    #[inline(never)]
    pub(super) fn draw_preferences_modal(&self, buffer: &mut [u32], buf_w: u32, buf_h: u32, sf: f64) {
        if !self.show_preferences_modal {
            return;
        }
        let theme = self.ui_theme();
        let s = sf as f32;
        blend_rect_rgba(buffer, buf_w, buf_h, 0, 0, buf_w, buf_h, theme.modal_scrim);

        let (mx, my, mw, mh) = Self::preferences_modal_rect(buf_w, buf_h, sf);
        let rad = (12.0 * s).clamp(8.0, 16.0);
        let pad = (22.0 * s).round() as i32;
        let title_sz = (16.0 * s).clamp(13.0, 24.0);
        let sub_sz = (11.5 * s).clamp(10.0, 16.0);
        let lbl_sz = (12.0 * s).clamp(10.5, 17.0);
        let btn_sz = (11.0 * s).clamp(9.5, 16.0);

        draw_soft_shadow(buffer, buf_w, buf_h, mx, my, mw, mh, rad, (16.0 * s).round() as i32, (6.0 * s).round() as i32, theme.shadow_rgb, theme.shadow_max_alpha);
        fill_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, rad, theme.surface_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, rad, theme.border_subtle);

        draw_text(buffer, buf_w, buf_h, mx + pad, my + (16.0 * s).round() as i32, "Preferences", title_sz, theme.text_primary, true);
        draw_text(buffer, buf_w, buf_h, mx + pad, my + (38.0 * s).round() as i32, "Configure shell skin, startup view, appearance & PDF saving.", sub_sz, theme.text_muted, false);

        // Close `×` button
        let x_sz = (24.0 * s).round() as u32;
        let x_r = (mx + mw as i32 - pad - x_sz as i32, my + (16.0 * s).round() as i32, x_sz, x_sz);
        if self.hovered_widget == Some(UiHit::PreferencesModal(PreferencesHit::Close)) {
            fill_rounded_rect(buffer, buf_w, buf_h, x_r.0, x_r.1, x_r.2, x_r.3, 6.0, theme.hover_bg);
        }
        draw_icon(buffer, buf_w, buf_h, UiIcon::Close, x_r.0 + 6, x_r.1 + 6, x_sz.saturating_sub(12), theme.text_secondary);

        let div_y = my + (62.0 * s).round() as i32;
        fill_rect_clipped(buffer, buf_w, buf_h, mx + 1, div_y, mw.saturating_sub(2), 1, theme.divider);

        let row_h = (37.0 * s).round() as u32;
        let ctrl_w = (196.0 * s).round() as u32;
        let mut ry = div_y + (8.0 * s).round() as i32;

        // Helper for toggle switch
        let draw_toggle = |buf: &mut [u32], on: bool, hov: bool, ry_i: i32| {
            let sw = (42.0 * s).round() as u32;
            let sh = (22.0 * s).round() as u32;
            let r = Self::prefs_row_control_rect(mx, mw, ry_i, row_h, sw, pad);
            let tr = (r.0, r.1 + ((r.3.saturating_sub(sh)) / 2) as i32, sw, sh);
            fill_rounded_rect(buf, buf_w, buf_h, tr.0, tr.1, tr.2, tr.3, sh as f32 * 0.5, if on { theme.accent } else if hov { theme.input_border } else { theme.tabbar_bg });
            stroke_rounded_rect(buf, buf_w, buf_h, tr.0, tr.1, tr.2, tr.3, sh as f32 * 0.5, if on { theme.accent } else { theme.border_subtle });
            let kr = (sh as f32 * 0.5) - 3.0;
            let kx = if on { tr.0 as f32 + tr.2 as f32 - sh as f32 * 0.5 } else { tr.0 as f32 + sh as f32 * 0.5 };
            fill_circle_aa(buf, buf_w, buf_h, kx, tr.1 as f32 + sh as f32 * 0.5, kr.max(4.0), 0x00FF_FFFF);
        };

        // Row 0: UI Skin Dropdown
        draw_text_vcenter(buffer, buf_w, buf_h, mx + pad, ry, row_h, mx + mw as i32 - pad - ctrl_w as i32 - 8, "UI Skin", lbl_sz, theme.text_primary, false);
        let skin_r = Self::prefs_row_control_rect(mx, mw, ry, row_h, ctrl_w, pad);
        fill_rounded_rect(buffer, buf_w, buf_h, skin_r.0, skin_r.1, skin_r.2, skin_r.3, 5.0, theme.input_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, skin_r.0, skin_r.1, skin_r.2, skin_r.3, 5.0, if self.prefs_skin_dropdown_open { theme.accent } else { theme.input_border });
        draw_text_vcenter(buffer, buf_w, buf_h, skin_r.0 + 10, skin_r.1, skin_r.3, skin_r.0 + skin_r.2 as i32 - 22, self.ui_skin.label(), btn_sz, theme.text_primary, true);
        draw_icon(buffer, buf_w, buf_h, UiIcon::ChevronDown, skin_r.0 + skin_r.2 as i32 - 18, skin_r.1 + ((skin_r.3.saturating_sub(10)) / 2) as i32, 10, theme.text_muted);
        ry += row_h as i32;

        // Row 1: Startup Workspace Dropdown
        draw_text_vcenter(buffer, buf_w, buf_h, mx + pad, ry, row_h, mx + mw as i32 - pad - ctrl_w as i32 - 8, "Startup Workspace", lbl_sz, theme.text_primary, false);
        let st_r = Self::prefs_row_control_rect(mx, mw, ry, row_h, ctrl_w, pad);
        fill_rounded_rect(buffer, buf_w, buf_h, st_r.0, st_r.1, st_r.2, st_r.3, 5.0, theme.input_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, st_r.0, st_r.1, st_r.2, st_r.3, 5.0, if self.prefs_startup_dropdown_open { theme.accent } else { theme.input_border });
        draw_text_vcenter(buffer, buf_w, buf_h, st_r.0 + 10, st_r.1, st_r.3, st_r.0 + st_r.2 as i32 - 22, self.startup_view.label(), btn_sz, theme.text_primary, true);
        draw_icon(buffer, buf_w, buf_h, UiIcon::ChevronDown, st_r.0 + st_r.2 as i32 - 18, st_r.1 + ((st_r.3.saturating_sub(10)) / 2) as i32, 10, theme.text_muted);
        ry += row_h as i32;

        // Row 2: Appearance Theme
        draw_text_vcenter(buffer, buf_w, buf_h, mx + pad, ry, row_h, mx + mw as i32 - pad - ctrl_w as i32 - 8, "Appearance Theme", lbl_sz, theme.text_primary, false);
        let th_r = Self::prefs_row_control_rect(mx, mw, ry, row_h, ctrl_w, pad);
        let half = th_r.2 / 2;
        for (i, mode) in [UiThemeMode::Light, UiThemeMode::Dark].iter().enumerate() {
            let sr = (th_r.0 + (i as u32 * half) as i32, th_r.1, half.saturating_sub(2), th_r.3);
            let act = self.ui_theme_mode == *mode;
            fill_rounded_rect(buffer, buf_w, buf_h, sr.0, sr.1, sr.2, sr.3, 5.0, if act { theme.accent } else { theme.surface_elevated });
            stroke_rounded_rect(buffer, buf_w, buf_h, sr.0, sr.1, sr.2, sr.3, 5.0, if act { theme.accent } else { theme.border_subtle });
            let tw = measure_text(mode.label(), btn_sz, act);
            draw_text_vcenter(buffer, buf_w, buf_h, sr.0 + ((sr.2 as f32 - tw) * 0.5).round() as i32, sr.1, sr.3, sr.0 + sr.2 as i32, mode.label(), btn_sz, if act { theme.text_on_accent } else { theme.text_primary }, act);
        }
        ry += row_h as i32;

        // Row 3: Landing Page Alignment (Top | Center)
        draw_text_vcenter(buffer, buf_w, buf_h, mx + pad, ry, row_h, mx + mw as i32 - pad - ctrl_w as i32 - 8, "Landing Page Alignment", lbl_sz, theme.text_primary, false);
        let va_r = Self::prefs_row_control_rect(mx, mw, ry, row_h, ctrl_w, pad);
        let va_half = va_r.2 / 2;
        for (i, align) in StartHubVAlign::ALL.iter().enumerate() {
            let sr = (va_r.0 + (i as u32 * va_half) as i32, va_r.1, va_half.saturating_sub(2), va_r.3);
            let act = self.start_hub_valign == *align;
            fill_rounded_rect(buffer, buf_w, buf_h, sr.0, sr.1, sr.2, sr.3, 5.0, if act { theme.accent } else { theme.surface_elevated });
            stroke_rounded_rect(buffer, buf_w, buf_h, sr.0, sr.1, sr.2, sr.3, 5.0, if act { theme.accent } else { theme.border_subtle });
            let tw = measure_text(align.label(), btn_sz, act);
            draw_text_vcenter(buffer, buf_w, buf_h, sr.0 + ((sr.2 as f32 - tw) * 0.5).round() as i32, sr.1, sr.3, sr.0 + sr.2 as i32, align.label(), btn_sz, if act { theme.text_on_accent } else { theme.text_primary }, act);
        }
        ry += row_h as i32;

        // Row 4: Start Hub Banner Height
        draw_text_vcenter(buffer, buf_w, buf_h, mx + pad, ry, row_h, mx + mw as i32 - pad - ctrl_w as i32 - 8, "Start Hub Banner", lbl_sz, theme.text_primary, false);
        let hb_r = Self::prefs_row_control_rect(mx, mw, ry, row_h, ctrl_w, pad);
        let hb_seg_w = (hb_r.2.saturating_sub(4)) / 3;
        for (i, sz) in StartHubHeroSize::ALL.iter().enumerate() {
            let sr = (hb_r.0 + (i as u32 * (hb_seg_w + 2)) as i32, hb_r.1, hb_seg_w, hb_r.3);
            let act = self.start_hub_hero_size == *sz;
            fill_rounded_rect(buffer, buf_w, buf_h, sr.0, sr.1, sr.2, sr.3, 4.0, if act { theme.accent } else { theme.surface_elevated });
            stroke_rounded_rect(buffer, buf_w, buf_h, sr.0, sr.1, sr.2, sr.3, 4.0, if act { theme.accent } else { theme.border_subtle });
            let tw = measure_text(sz.label(), btn_sz, act);
            draw_text_vcenter(buffer, buf_w, buf_h, sr.0 + ((sr.2 as f32 - tw) * 0.5).round() as i32, sr.1, sr.3, sr.0 + sr.2 as i32, sz.label(), btn_sz, if act { theme.text_on_accent } else { theme.text_primary }, act);
        }
        ry += row_h as i32;

        // Row 5: Page-Turn Speed
        draw_text_vcenter(buffer, buf_w, buf_h, mx + pad, ry, row_h, mx + mw as i32 - pad - ctrl_w as i32 - 8, "Page-Turn Speed", lbl_sz, theme.text_primary, false);
        let sp_r = Self::prefs_row_control_rect(mx, mw, ry, row_h, ctrl_w, pad);
        let speeds = [(0u64, "Off"), (250, "250"), (450, "450"), (750, "750")];
        let seg_w = (sp_r.2.saturating_sub(6)) / 4;
        for (i, (ms, lbl)) in speeds.iter().enumerate() {
            let sr = (sp_r.0 + (i as u32 * (seg_w + 2)) as i32, sp_r.1, seg_w, sp_r.3);
            let act = self.page_turn_anim_ms == *ms;
            fill_rounded_rect(buffer, buf_w, buf_h, sr.0, sr.1, sr.2, sr.3, 4.0, if act { theme.accent } else { theme.surface_elevated });
            stroke_rounded_rect(buffer, buf_w, buf_h, sr.0, sr.1, sr.2, sr.3, 4.0, if act { theme.accent } else { theme.border_subtle });
            let tw = measure_text(lbl, btn_sz, act);
            draw_text_vcenter(buffer, buf_w, buf_h, sr.0 + ((sr.2 as f32 - tw) * 0.5).round() as i32, sr.1, sr.3, sr.0 + sr.2 as i32, lbl, btn_sz, if act { theme.text_on_accent } else { theme.text_primary }, act);
        }
        ry += row_h as i32;

        // Row 6: UI Font Size (text-only 100%–200% dropdown + - / + / Reset)
        draw_text_vcenter(buffer, buf_w, buf_h, mx + pad, ry, row_h, mx + mw as i32 - pad - ctrl_w as i32 - 8, "UI Font Size", lbl_sz, theme.text_primary, false);
        let sc_r = Self::prefs_row_control_rect(mx, mw, ry, row_h, ctrl_w, pad);
        let bw = (28.0 * s).round() as u32;
        let rw_rst = (46.0 * s).round() as u32;
        let vw = sc_r.2.saturating_sub(bw * 2 + rw_rst + 12);
        let sc_dd_r = (sc_r.0 + bw as i32 + 4, sc_r.1, vw, sc_r.3);
        let pct = format!("{}%", (self.ui_font_scale * 100.0).round() as i32);
        for (r, hit, txt) in [
            ((sc_r.0, sc_r.1, bw, sc_r.3), PreferencesHit::ScaleDown, "-"),
            ((sc_r.0 + bw as i32 + vw as i32 + 8, sc_r.1, bw, sc_r.3), PreferencesHit::ScaleUp, "+"),
            ((sc_r.0 + sc_r.2 as i32 - rw_rst as i32, sc_r.1, rw_rst, sc_r.3), PreferencesHit::ScaleReset, "Reset"),
        ] {
            let hov = self.hovered_widget == Some(UiHit::PreferencesModal(hit));
            fill_rounded_rect(buffer, buf_w, buf_h, r.0, r.1, r.2, r.3, 4.0, if hov { theme.hover_bg } else { theme.surface_elevated });
            stroke_rounded_rect(buffer, buf_w, buf_h, r.0, r.1, r.2, r.3, 4.0, theme.border_subtle);
            let tw = measure_text(txt, btn_sz, false);
            draw_text_vcenter(buffer, buf_w, buf_h, r.0 + ((r.2 as f32 - tw) * 0.5).round() as i32, r.1, r.3, r.0 + r.2 as i32, txt, btn_sz, theme.text_primary, false);
        }
        let sc_dd_hov = self.hovered_widget == Some(UiHit::PreferencesModal(PreferencesHit::ScaleDropdownToggle));
        fill_rounded_rect(buffer, buf_w, buf_h, sc_dd_r.0, sc_dd_r.1, sc_dd_r.2, sc_dd_r.3, 4.0, if sc_dd_hov { theme.hover_bg } else { theme.input_bg });
        stroke_rounded_rect(buffer, buf_w, buf_h, sc_dd_r.0, sc_dd_r.1, sc_dd_r.2, sc_dd_r.3, 4.0, if self.prefs_scale_dropdown_open { theme.accent } else { theme.input_border });
        draw_text_vcenter(buffer, buf_w, buf_h, sc_dd_r.0 + 6, sc_dd_r.1, sc_dd_r.3, sc_dd_r.0 + sc_dd_r.2 as i32 - 16, &pct, btn_sz, theme.text_primary, true);
        draw_icon(buffer, buf_w, buf_h, UiIcon::ChevronDown, sc_dd_r.0 + sc_dd_r.2 as i32 - 14, sc_dd_r.1 + ((sc_dd_r.3.saturating_sub(9)) / 2) as i32, 9, theme.text_muted);
        ry += row_h as i32;

        // Row 7: Menubar Height (100%–200% dropdown + - / + / Reset)
        draw_text_vcenter(buffer, buf_w, buf_h, mx + pad, ry, row_h, mx + mw as i32 - pad - ctrl_w as i32 - 8, "Menubar Height", lbl_sz, theme.text_primary, false);
        let mb_r = Self::prefs_row_control_rect(mx, mw, ry, row_h, ctrl_w, pad);
        let mb_dd_r = (mb_r.0 + bw as i32 + 4, mb_r.1, vw, mb_r.3);
        let mb_pct = format!("{}%", (self.menubar_height_scale * 100.0).round() as i32);
        for (r, hit, txt) in [
            ((mb_r.0, mb_r.1, bw, mb_r.3), PreferencesHit::MenubarDown, "-"),
            ((mb_r.0 + bw as i32 + vw as i32 + 8, mb_r.1, bw, mb_r.3), PreferencesHit::MenubarUp, "+"),
            ((mb_r.0 + mb_r.2 as i32 - rw_rst as i32, mb_r.1, rw_rst, mb_r.3), PreferencesHit::MenubarReset, "Reset"),
        ] {
            let hov = self.hovered_widget == Some(UiHit::PreferencesModal(hit));
            fill_rounded_rect(buffer, buf_w, buf_h, r.0, r.1, r.2, r.3, 4.0, if hov { theme.hover_bg } else { theme.surface_elevated });
            stroke_rounded_rect(buffer, buf_w, buf_h, r.0, r.1, r.2, r.3, 4.0, theme.border_subtle);
            let tw = measure_text(txt, btn_sz, false);
            draw_text_vcenter(buffer, buf_w, buf_h, r.0 + ((r.2 as f32 - tw) * 0.5).round() as i32, r.1, r.3, r.0 + r.2 as i32, txt, btn_sz, theme.text_primary, false);
        }
        let mb_dd_hov = self.hovered_widget == Some(UiHit::PreferencesModal(PreferencesHit::MenubarDropdownToggle));
        fill_rounded_rect(buffer, buf_w, buf_h, mb_dd_r.0, mb_dd_r.1, mb_dd_r.2, mb_dd_r.3, 4.0, if mb_dd_hov { theme.hover_bg } else { theme.input_bg });
        stroke_rounded_rect(buffer, buf_w, buf_h, mb_dd_r.0, mb_dd_r.1, mb_dd_r.2, mb_dd_r.3, 4.0, if self.prefs_menubar_dropdown_open { theme.accent } else { theme.input_border });
        draw_text_vcenter(buffer, buf_w, buf_h, mb_dd_r.0 + 6, mb_dd_r.1, mb_dd_r.3, mb_dd_r.0 + mb_dd_r.2 as i32 - 16, &mb_pct, btn_sz, theme.text_primary, true);
        draw_icon(buffer, buf_w, buf_h, UiIcon::ChevronDown, mb_dd_r.0 + mb_dd_r.2 as i32 - 14, mb_dd_r.1 + ((mb_dd_r.3.saturating_sub(9)) / 2) as i32, 9, theme.text_muted);
        ry += row_h as i32;

        // Row 8: Bottom Bar in Today & Quran
        draw_text_vcenter(buffer, buf_w, buf_h, mx + pad, ry, row_h, mx + mw as i32 - pad - 56, "Bottom Bar in Today & Quran", lbl_sz, theme.text_primary, false);
        draw_toggle(buffer, self.show_bottom_bar_in_home_and_quran, self.hovered_widget == Some(UiHit::PreferencesModal(PreferencesHit::ToggleBottomBarTodayQuran)), ry);
        ry += row_h as i32;

        // Row 9: Incremental PDF Save
        draw_text_vcenter(buffer, buf_w, buf_h, mx + pad, ry, row_h, mx + mw as i32 - pad - 56, "Incremental PDF Save (Keep Sigs)", lbl_sz, theme.text_primary, false);
        draw_toggle(buffer, self.save_incremental, self.hovered_widget == Some(UiHit::PreferencesModal(PreferencesHit::ToggleIncrementalSave)), ry);
        ry += row_h as i32;

        // Row 10: Obfuscate micropdf.ini
        draw_text_vcenter(buffer, buf_w, buf_h, mx + pad, ry, row_h, mx + mw as i32 - pad - 56, "Obfuscate micropdf.ini", lbl_sz, theme.text_primary, false);
        draw_toggle(buffer, self.encrypt_config, self.hovered_widget == Some(UiHit::PreferencesModal(PreferencesHit::ToggleEncryptConfig)), ry);

        // Footer Done button
        let f_bh = (30.0 * s).round() as u32;
        let f_bw = (92.0 * s).round() as u32;
        let done_r = (mx + mw as i32 - pad - f_bw as i32, my + mh as i32 - (16.0 * s).round() as i32 - f_bh as i32, f_bw, f_bh);
        fill_rect_clipped(buffer, buf_w, buf_h, mx + 1, done_r.1 - (10.0 * s).round() as i32, mw.saturating_sub(2), 1, theme.divider);
        fill_rounded_rect(buffer, buf_w, buf_h, done_r.0, done_r.1, done_r.2, done_r.3, 6.0, theme.accent);
        let d_tw = measure_text("Done", btn_sz, true);
        draw_text_vcenter(buffer, buf_w, buf_h, done_r.0 + ((done_r.2 as f32 - d_tw) * 0.5).round() as i32, done_r.1, done_r.3, done_r.0 + done_r.2 as i32, "Done", btn_sz, theme.text_on_accent, true);

        // Draw open dropdown menus LAST so they paint cleanly on top of lower rows!
        if self.prefs_skin_dropdown_open {
            let opt_h = (25.0 * s).round() as u32;
            let dd_y = skin_r.1 + skin_r.3 as i32 + 2;
            let dd_h = opt_h * 3 + 6;
            draw_soft_shadow(buffer, buf_w, buf_h, skin_r.0, dd_y, skin_r.2, dd_h, 6.0, 8, 3, theme.shadow_rgb, theme.shadow_max_alpha);
            fill_rounded_rect(buffer, buf_w, buf_h, skin_r.0, dd_y, skin_r.2, dd_h, 6.0, theme.surface_bg);
            stroke_rounded_rect(buffer, buf_w, buf_h, skin_r.0, dd_y, skin_r.2, dd_h, 6.0, theme.accent);
            for (i, skin) in UiSkin::ALL.iter().enumerate() {
                let or = (skin_r.0 + 3, dd_y + 3 + (i as u32 * opt_h) as i32, skin_r.2 - 6, opt_h);
                let hov = self.hovered_widget == Some(UiHit::PreferencesModal(PreferencesHit::SkinOption(*skin)));
                let act = self.ui_skin == *skin;
                if hov || act {
                    fill_rounded_rect(buffer, buf_w, buf_h, or.0, or.1, or.2, or.3, 4.0, if hov { theme.accent } else { theme.accent_soft_bg });
                }
                draw_text_vcenter(buffer, buf_w, buf_h, or.0 + 8, or.1, or.3, or.0 + or.2 as i32 - 6, skin.label(), btn_sz, if hov { theme.text_on_accent } else if act { theme.accent_soft_fg } else { theme.text_primary }, act);
            }
        }
        if self.prefs_scale_dropdown_open {
            const SCALE_PRESETS: [u16; 6] = [100, 110, 125, 150, 175, 200];
            let opt_h = (24.0 * s).round() as u32;
            let dd_w = sc_dd_r.2.max((88.0 * s).round() as u32);
            let dd_y = sc_dd_r.1 + sc_dd_r.3 as i32 + 2;
            let dd_h = opt_h * (SCALE_PRESETS.len() as u32) + 6;
            draw_soft_shadow(buffer, buf_w, buf_h, sc_dd_r.0, dd_y, dd_w, dd_h, 6.0, 8, 3, theme.shadow_rgb, theme.shadow_max_alpha);
            fill_rounded_rect(buffer, buf_w, buf_h, sc_dd_r.0, dd_y, dd_w, dd_h, 6.0, theme.surface_bg);
            stroke_rounded_rect(buffer, buf_w, buf_h, sc_dd_r.0, dd_y, dd_w, dd_h, 6.0, theme.accent);
            let cur_pct = (self.ui_font_scale * 100.0).round() as u16;
            for (i, &p) in SCALE_PRESETS.iter().enumerate() {
                let or = (sc_dd_r.0 + 3, dd_y + 3 + (i as u32 * opt_h) as i32, dd_w - 6, opt_h);
                let hov = self.hovered_widget == Some(UiHit::PreferencesModal(PreferencesHit::ScalePreset(p)));
                let act = cur_pct == p;
                if hov || act {
                    fill_rounded_rect(buffer, buf_w, buf_h, or.0, or.1, or.2, or.3, 4.0, if hov { theme.accent } else { theme.accent_soft_bg });
                }
                let lbl = format!("{p}%");
                draw_text_vcenter(buffer, buf_w, buf_h, or.0 + 8, or.1, or.3, or.0 + or.2 as i32 - 6, &lbl, btn_sz, if hov { theme.text_on_accent } else if act { theme.accent_soft_fg } else { theme.text_primary }, act);
            }
        }
        if self.prefs_menubar_dropdown_open {
            const MENUBAR_PRESETS: [u16; 6] = [100, 110, 125, 150, 175, 200];
            let opt_h = (24.0 * s).round() as u32;
            let dd_w = mb_dd_r.2.max((88.0 * s).round() as u32);
            let dd_y = mb_dd_r.1 + mb_dd_r.3 as i32 + 2;
            let dd_h = opt_h * (MENUBAR_PRESETS.len() as u32) + 6;
            draw_soft_shadow(buffer, buf_w, buf_h, mb_dd_r.0, dd_y, dd_w, dd_h, 6.0, 8, 3, theme.shadow_rgb, theme.shadow_max_alpha);
            fill_rounded_rect(buffer, buf_w, buf_h, mb_dd_r.0, dd_y, dd_w, dd_h, 6.0, theme.surface_bg);
            stroke_rounded_rect(buffer, buf_w, buf_h, mb_dd_r.0, dd_y, dd_w, dd_h, 6.0, theme.accent);
            let cur_pct = (self.menubar_height_scale * 100.0).round() as u16;
            for (i, &p) in MENUBAR_PRESETS.iter().enumerate() {
                let or = (mb_dd_r.0 + 3, dd_y + 3 + (i as u32 * opt_h) as i32, dd_w - 6, opt_h);
                let hov = self.hovered_widget == Some(UiHit::PreferencesModal(PreferencesHit::MenubarPreset(p)));
                let act = cur_pct == p;
                if hov || act {
                    fill_rounded_rect(buffer, buf_w, buf_h, or.0, or.1, or.2, or.3, 4.0, if hov { theme.accent } else { theme.accent_soft_bg });
                }
                let lbl = format!("{p}%");
                draw_text_vcenter(buffer, buf_w, buf_h, or.0 + 8, or.1, or.3, or.0 + or.2 as i32 - 6, &lbl, btn_sz, if hov { theme.text_on_accent } else if act { theme.accent_soft_fg } else { theme.text_primary }, act);
            }
        }
        if self.prefs_startup_dropdown_open {
            let opt_h = (25.0 * s).round() as u32;
            let dd_y = st_r.1 + st_r.3 as i32 + 2;
            let dd_h = opt_h * 3 + 6;
            draw_soft_shadow(buffer, buf_w, buf_h, st_r.0, dd_y, st_r.2, dd_h, 6.0, 8, 3, theme.shadow_rgb, theme.shadow_max_alpha);
            fill_rounded_rect(buffer, buf_w, buf_h, st_r.0, dd_y, st_r.2, dd_h, 6.0, theme.surface_bg);
            stroke_rounded_rect(buffer, buf_w, buf_h, st_r.0, dd_y, st_r.2, dd_h, 6.0, theme.accent);
            for (i, sv) in StartupView::ALL.iter().enumerate() {
                let or = (st_r.0 + 3, dd_y + 3 + (i as u32 * opt_h) as i32, st_r.2 - 6, opt_h);
                let hov = self.hovered_widget == Some(UiHit::PreferencesModal(PreferencesHit::StartupOption(*sv)));
                let act = self.startup_view == *sv;
                if hov || act {
                    fill_rounded_rect(buffer, buf_w, buf_h, or.0, or.1, or.2, or.3, 4.0, if hov { theme.accent } else { theme.accent_soft_bg });
                }
                draw_text_vcenter(buffer, buf_w, buf_h, or.0 + 8, or.1, or.3, or.0 + or.2 as i32 - 6, sv.label(), btn_sz, if hov { theme.text_on_accent } else if act { theme.accent_soft_fg } else { theme.text_primary }, act);
            }
        }
    }

    pub(super) fn hit_test_preferences_modal(
        &self,
        mx: f64,
        my: f64,
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) -> Option<PreferencesHit> {
        if !self.show_preferences_modal {
            return None;
        }
        let s = sf as f32;
        let ix = mx.round() as i32;
        let iy = my.round() as i32;
        let (mx0, my0, mw, mh) = Self::preferences_modal_rect(buf_w, buf_h, sf);
        if !pt_in(ix, iy, (mx0, my0, mw, mh)) {
            return None;
        }
        let pad = (22.0 * s).round() as i32;
        let div_y = my0 + (62.0 * s).round() as i32;
        let row_h = (37.0 * s).round() as u32;
        let ctrl_w = (196.0 * s).round() as u32;
        let ry0 = div_y + (8.0 * s).round() as i32;
        let skin_r = Self::prefs_row_control_rect(mx0, mw, ry0, row_h, ctrl_w, pad);
        let st_r = Self::prefs_row_control_rect(mx0, mw, ry0 + (row_h as i32), row_h, ctrl_w, pad);
        let sc_r = Self::prefs_row_control_rect(mx0, mw, ry0 + (row_h as i32) * 6, row_h, ctrl_w, pad);
        let bw = (28.0 * s).round() as u32;
        let rw_rst = (46.0 * s).round() as u32;
        let vw = sc_r.2.saturating_sub(bw * 2 + rw_rst + 12);
        let sc_dd_r = (sc_r.0 + bw as i32 + 4, sc_r.1, vw, sc_r.3);
        let mb_r = Self::prefs_row_control_rect(mx0, mw, ry0 + (row_h as i32) * 7, row_h, ctrl_w, pad);
        let mb_dd_r = (mb_r.0 + bw as i32 + 4, mb_r.1, vw, mb_r.3);

        // Open dropdown hit-tests have top priority
        if self.prefs_skin_dropdown_open {
            let opt_h = (25.0 * s).round() as u32;
            let dd_y = skin_r.1 + skin_r.3 as i32 + 2;
            for (i, skin) in UiSkin::ALL.iter().enumerate() {
                let or = (skin_r.0 + 3, dd_y + 3 + (i as u32 * opt_h) as i32, skin_r.2 - 6, opt_h);
                if pt_in(ix, iy, or) {
                    return Some(PreferencesHit::SkinOption(*skin));
                }
            }
        }
        if self.prefs_startup_dropdown_open {
            let opt_h = (25.0 * s).round() as u32;
            let dd_y = st_r.1 + st_r.3 as i32 + 2;
            for (i, sv) in StartupView::ALL.iter().enumerate() {
                let or = (st_r.0 + 3, dd_y + 3 + (i as u32 * opt_h) as i32, st_r.2 - 6, opt_h);
                if pt_in(ix, iy, or) {
                    return Some(PreferencesHit::StartupOption(*sv));
                }
            }
        }
        if self.prefs_scale_dropdown_open {
            const SCALE_PRESETS: [u16; 6] = [100, 110, 125, 150, 175, 200];
            let opt_h = (24.0 * s).round() as u32;
            let dd_w = sc_dd_r.2.max((88.0 * s).round() as u32);
            let dd_y = sc_dd_r.1 + sc_dd_r.3 as i32 + 2;
            for (i, &p) in SCALE_PRESETS.iter().enumerate() {
                let or = (sc_dd_r.0 + 3, dd_y + 3 + (i as u32 * opt_h) as i32, dd_w - 6, opt_h);
                if pt_in(ix, iy, or) {
                    return Some(PreferencesHit::ScalePreset(p));
                }
            }
        }
        if self.prefs_menubar_dropdown_open {
            const MENUBAR_PRESETS: [u16; 6] = [100, 110, 125, 150, 175, 200];
            let opt_h = (24.0 * s).round() as u32;
            let dd_w = mb_dd_r.2.max((88.0 * s).round() as u32);
            let dd_y = mb_dd_r.1 + mb_dd_r.3 as i32 + 2;
            for (i, &p) in MENUBAR_PRESETS.iter().enumerate() {
                let or = (mb_dd_r.0 + 3, dd_y + 3 + (i as u32 * opt_h) as i32, dd_w - 6, opt_h);
                if pt_in(ix, iy, or) {
                    return Some(PreferencesHit::MenubarPreset(p));
                }
            }
        }

        let x_sz = (24.0 * s).round() as u32;
        let x_r = (mx0 + mw as i32 - pad - x_sz as i32, my0 + (16.0 * s).round() as i32, x_sz, x_sz);
        if pt_in(ix, iy, x_r) {
            return Some(PreferencesHit::Close);
        }
        let f_bh = (30.0 * s).round() as u32;
        let f_bw = (92.0 * s).round() as u32;
        let done_r = (mx0 + mw as i32 - pad - f_bw as i32, my0 + mh as i32 - (16.0 * s).round() as i32 - f_bh as i32, f_bw, f_bh);
        if pt_in(ix, iy, done_r) {
            return Some(PreferencesHit::Close);
        }

        // Row 0: UI Skin
        if pt_in(ix, iy, skin_r) {
            return Some(PreferencesHit::SkinDropdownToggle);
        }
        // Row 1: Startup Workspace
        if pt_in(ix, iy, st_r) {
            return Some(PreferencesHit::StartupDropdownToggle);
        }
        // Row 2: Appearance Theme
        let th_r = Self::prefs_row_control_rect(mx0, mw, ry0 + (row_h as i32) * 2, row_h, ctrl_w, pad);
        let half = th_r.2 / 2;
        if pt_in(ix, iy, (th_r.0, th_r.1, half, th_r.3)) {
            return Some(PreferencesHit::ThemeMode(UiThemeMode::Light));
        }
        if pt_in(ix, iy, (th_r.0 + half as i32, th_r.1, half, th_r.3)) {
            return Some(PreferencesHit::ThemeMode(UiThemeMode::Dark));
        }
        // Row 3: Landing Page Alignment
        let va_r = Self::prefs_row_control_rect(mx0, mw, ry0 + (row_h as i32) * 3, row_h, ctrl_w, pad);
        let va_half = va_r.2 / 2;
        if pt_in(ix, iy, (va_r.0, va_r.1, va_half, va_r.3)) {
            return Some(PreferencesHit::StartHubVAlign(StartHubVAlign::Top));
        }
        if pt_in(ix, iy, (va_r.0 + va_half as i32, va_r.1, va_half, va_r.3)) {
            return Some(PreferencesHit::StartHubVAlign(StartHubVAlign::Center));
        }
        // Row 4: Start Hub Banner
        let hb_r = Self::prefs_row_control_rect(mx0, mw, ry0 + (row_h as i32) * 4, row_h, ctrl_w, pad);
        let hb_seg_w = (hb_r.2.saturating_sub(4)) / 3;
        for (i, sz) in StartHubHeroSize::ALL.iter().enumerate() {
            if pt_in(ix, iy, (hb_r.0 + (i as u32 * (hb_seg_w + 2)) as i32, hb_r.1, hb_seg_w, hb_r.3)) {
                return Some(PreferencesHit::StartHubHero(*sz));
            }
        }
        // Row 5: Page-Turn Speed
        let sp_r = Self::prefs_row_control_rect(mx0, mw, ry0 + (row_h as i32) * 5, row_h, ctrl_w, pad);
        let seg_w = (sp_r.2.saturating_sub(6)) / 4;
        for (i, ms) in [0u64, 250, 450, 750].iter().enumerate() {
            if pt_in(ix, iy, (sp_r.0 + (i as u32 * (seg_w + 2)) as i32, sp_r.1, seg_w, sp_r.3)) {
                return Some(PreferencesHit::PageTurnSpeed(*ms));
            }
        }
        // Row 6: UI Font Size
        if pt_in(ix, iy, (sc_r.0, sc_r.1, bw, sc_r.3)) {
            return Some(PreferencesHit::ScaleDown);
        }
        if pt_in(ix, iy, sc_dd_r) {
            return Some(PreferencesHit::ScaleDropdownToggle);
        }
        if pt_in(ix, iy, (sc_r.0 + bw as i32 + vw as i32 + 8, sc_r.1, bw, sc_r.3)) {
            return Some(PreferencesHit::ScaleUp);
        }
        if pt_in(ix, iy, (sc_r.0 + sc_r.2 as i32 - rw_rst as i32, sc_r.1, rw_rst, sc_r.3)) {
            return Some(PreferencesHit::ScaleReset);
        }
        // Row 7: Menubar Height
        if pt_in(ix, iy, (mb_r.0, mb_r.1, bw, mb_r.3)) {
            return Some(PreferencesHit::MenubarDown);
        }
        if pt_in(ix, iy, mb_dd_r) {
            return Some(PreferencesHit::MenubarDropdownToggle);
        }
        if pt_in(ix, iy, (mb_r.0 + bw as i32 + vw as i32 + 8, mb_r.1, bw, mb_r.3)) {
            return Some(PreferencesHit::MenubarUp);
        }
        if pt_in(ix, iy, (mb_r.0 + mb_r.2 as i32 - rw_rst as i32, mb_r.1, rw_rst, mb_r.3)) {
            return Some(PreferencesHit::MenubarReset);
        }
        // Rows 8-10: Toggles
        let tg_w = (54.0 * s).round() as u32;
        for (row_i, hit) in [
            (8, PreferencesHit::ToggleBottomBarTodayQuran),
            (9, PreferencesHit::ToggleIncrementalSave),
            (10, PreferencesHit::ToggleEncryptConfig),
        ] {
            let rr = Self::prefs_row_control_rect(mx0, mw, ry0 + (row_h as i32) * row_i, row_h, tg_w, pad);
            if pt_in(ix, iy, rr) {
                return Some(hit);
            }
        }
        Some(PreferencesHit::InsideModal)
    }

    pub(super) fn execute_preferences_hit(&mut self, hit: PreferencesHit) {
        match hit {
            PreferencesHit::InsideModal => {
                self.prefs_skin_dropdown_open = false;
                self.prefs_scale_dropdown_open = false;
                self.prefs_menubar_dropdown_open = false;
                self.prefs_startup_dropdown_open = false;
                self.request_redraw();
            }
            PreferencesHit::SkinDropdownToggle => {
                self.prefs_scale_dropdown_open = false;
                self.prefs_menubar_dropdown_open = false;
                self.prefs_startup_dropdown_open = false;
                self.prefs_skin_dropdown_open = !self.prefs_skin_dropdown_open;
                self.request_redraw();
            }
            PreferencesHit::SkinOption(skin) => {
                self.prefs_skin_dropdown_open = false;
                self.set_ui_skin(skin);
            }
            PreferencesHit::ThemeMode(mode) => {
                if self.ui_theme_mode != mode {
                    self.toggle_ui_theme_mode();
                    self.request_redraw();
                }
            }
            PreferencesHit::ScaleDown => {
                self.prefs_scale_dropdown_open = false;
                self.prefs_menubar_dropdown_open = false;
                self.adjust_ui_font_scale(-0.10);
            }
            PreferencesHit::ScaleUp => {
                self.prefs_scale_dropdown_open = false;
                self.prefs_menubar_dropdown_open = false;
                self.adjust_ui_font_scale(0.10);
            }
            PreferencesHit::ScaleReset => {
                self.prefs_scale_dropdown_open = false;
                self.prefs_menubar_dropdown_open = false;
                self.reset_ui_font_scale();
            }
            PreferencesHit::ScaleDropdownToggle => {
                self.prefs_skin_dropdown_open = false;
                self.prefs_menubar_dropdown_open = false;
                self.prefs_startup_dropdown_open = false;
                self.prefs_scale_dropdown_open = !self.prefs_scale_dropdown_open;
                self.request_redraw();
            }
            PreferencesHit::ScalePreset(pct) => {
                self.prefs_scale_dropdown_open = false;
                self.set_ui_font_scale((pct as f32) / 100.0);
            }
            PreferencesHit::MenubarDown => {
                self.prefs_scale_dropdown_open = false;
                self.prefs_menubar_dropdown_open = false;
                self.adjust_menubar_height_scale(-0.10);
            }
            PreferencesHit::MenubarUp => {
                self.prefs_scale_dropdown_open = false;
                self.prefs_menubar_dropdown_open = false;
                self.adjust_menubar_height_scale(0.10);
            }
            PreferencesHit::MenubarReset => {
                self.prefs_scale_dropdown_open = false;
                self.prefs_menubar_dropdown_open = false;
                self.reset_menubar_height_scale();
            }
            PreferencesHit::MenubarDropdownToggle => {
                self.prefs_skin_dropdown_open = false;
                self.prefs_scale_dropdown_open = false;
                self.prefs_startup_dropdown_open = false;
                self.prefs_menubar_dropdown_open = !self.prefs_menubar_dropdown_open;
                self.request_redraw();
            }
            PreferencesHit::MenubarPreset(pct) => {
                self.prefs_menubar_dropdown_open = false;
                self.set_menubar_height_scale((pct as f32) / 100.0);
            }
            PreferencesHit::StartupDropdownToggle => {
                self.prefs_skin_dropdown_open = false;
                self.prefs_scale_dropdown_open = false;
                self.prefs_menubar_dropdown_open = false;
                self.prefs_startup_dropdown_open = !self.prefs_startup_dropdown_open;
                self.request_redraw();
            }
            PreferencesHit::StartupOption(sv) => {
                self.prefs_startup_dropdown_open = false;
                self.startup_view = sv;
                self.save_session_to_ini();
                self.status_notice = Some(format!("Startup Workspace: {}", sv.label()));
                self.request_redraw();
            }
            PreferencesHit::StartHubHero(sz) => {
                self.start_hub_hero_size = sz;
                self.save_session_to_ini();
                self.status_notice = Some(format!("Start Hub Banner: {}", sz.label()));
                self.request_redraw();
            }
            PreferencesHit::StartHubVAlign(align) => {
                self.start_hub_valign = align;
                self.save_session_to_ini();
                self.status_notice = Some(format!("Landing Page Alignment: {}", align.label()));
                self.request_redraw();
            }
            PreferencesHit::ToggleBottomBarTodayQuran => {
                self.show_bottom_bar_in_home_and_quran = !self.show_bottom_bar_in_home_and_quran;
                self.save_session_to_ini();
                self.request_redraw();
            }
            PreferencesHit::ToggleIncrementalSave => {
                self.save_incremental = !self.save_incremental;
                self.request_redraw();
            }
            PreferencesHit::ToggleEncryptConfig => {
                self.encrypt_config = !self.encrypt_config;
                self.save_session_to_ini();
                self.request_redraw();
            }
            PreferencesHit::PageTurnSpeed(ms) => {
                self.page_turn_anim_ms = ms;
                self.save_session_to_ini();
                self.request_redraw();
            }
            PreferencesHit::Close => {
                self.show_preferences_modal = false;
                self.prefs_skin_dropdown_open = false;
                self.prefs_scale_dropdown_open = false;
                self.prefs_menubar_dropdown_open = false;
                self.prefs_startup_dropdown_open = false;
                self.request_redraw();
            }
        }
    }
}
