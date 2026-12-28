//! Keyboard-driven Command Palette (`Ctrl+Shift+P` / `Cmd+Shift+P`).
//!
//! - Zero idle RAM: `command_palette: Option<CommandPaletteState>` allocates nothing when closed.
//! - Dynamically harvests all commands from `MenuCategory::ALL` (preserving exact context-aware
//!   enablement, labels, and shortcut badges) plus open-tab switching entries.
//! - Pure-Rust CPU rendered directly into the `softbuffer` pixel slice using `ui_draw.rs`.

use super::render::blend_rect_rgba;
use super::state::{MenuCategory, PdfViewerApp};
use super::ui_draw::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PaletteAction {
    MenuItem(MenuCategory, usize),
    SwitchTab(usize),
    SetSkin(super::theme::UiSkin),
    OpenPreferences,
    OpenStartHub,
    OpenToday,
    OpenQuran,
    LockVault,
    UnlockVault,
    NewMarkdown,
    NewLatex,
    DataScrape,
    RestoreCrashRecovery,
    DismissCrashRecovery,
    ToggleCrashRecovery,
}

#[derive(Clone, Debug)]
pub(super) struct PaletteEntry {
    pub(super) category: &'static str,
    pub(super) label: String,
    pub(super) shortcut: String,
    pub(super) enabled: bool,
    pub(super) action: PaletteAction,
}

#[derive(Clone, Debug)]
pub(super) struct CommandPaletteState {
    pub(super) query: String,
    pub(super) all_entries: Vec<PaletteEntry>,
    pub(super) filtered: Vec<usize>,
    pub(super) selected: usize,
    pub(super) scroll: usize,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum PaletteHit {
    Row(usize),
    InsideModal,
}

const MAX_VISIBLE_ROWS: usize = 10;

/// Splits a menu string like `"Save Document  Ctrl+S"` into `("Save Document", "Ctrl+S")`.
fn split_label_and_shortcut(raw: &str) -> (String, String) {
    if let Some(pos) = raw.rfind("  ") {
        let left = raw[..pos].trim();
        let right = raw[pos + 2..].trim();
        if !left.is_empty() && !right.is_empty() && right.len() <= 24 {
            return (left.to_string(), right.to_string());
        }
    }
    (raw.trim().to_string(), String::new())
}

/// Scores how well `entry` matches `query_lower`. Higher is better; `None` means no match.
fn score_entry(entry: &PaletteEntry, query_lower: &str) -> Option<i32> {
    if query_lower.is_empty() {
        return Some(if entry.enabled { 100 } else { 0 });
    }
    let label_l = entry.label.to_ascii_lowercase();
    let cat_l = entry.category.to_ascii_lowercase();
    let sc_l = entry.shortcut.to_ascii_lowercase();
    let combined = format!("{cat_l} {label_l} {sc_l}");

    let mut score = if label_l.starts_with(query_lower) {
        400
    } else if label_l.contains(query_lower) {
        300
    } else if combined.contains(query_lower) {
        240
    } else {
        // Multi-token AND match (e.g. "pdf word" -> "Export: Export to Word (.docx)")
        let tokens: Vec<&str> = query_lower.split_whitespace().collect();
        if tokens.len() > 1 && tokens.iter().all(|t| combined.contains(t)) {
            220
        } else {
            // Ordered subsequence fuzzy match against combined text
            let mut needle = query_lower.chars().filter(|c| !c.is_whitespace());
            let mut cur = needle.next();
            let mut matched_chars = 0i32;
            for ch in combined.chars() {
                if Some(ch) == cur {
                    matched_chars += 1;
                    cur = needle.next();
                    if cur.is_none() {
                        break;
                    }
                }
            }
            if cur.is_none() && matched_chars > 0 {
                120 + matched_chars.min(40)
            } else {
                return None;
            }
        }
    };

    if entry.enabled {
        score += 500;
    }
    // Prefer shorter, more direct matches on ties
    score -= (entry.label.len() as i32).min(60) / 4;
    Some(score)
}

impl CommandPaletteState {
    pub(super) fn refilter(&mut self) {
        let q = self.query.trim().to_ascii_lowercase();
        let mut scored: Vec<(i32, usize)> = self
            .all_entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| score_entry(e, &q).map(|s| (s, i)))
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        self.filtered = scored.into_iter().map(|(_, i)| i).collect();
        if self.filtered.is_empty() {
            self.selected = 0;
            self.scroll = 0;
        } else {
            self.selected = self.selected.min(self.filtered.len() - 1);
            self.ensure_selected_visible();
        }
    }

    pub(super) fn ensure_selected_visible(&mut self) {
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + MAX_VISIBLE_ROWS {
            self.scroll = self.selected + 1 - MAX_VISIBLE_ROWS;
        }
        let max_scroll = self.filtered.len().saturating_sub(MAX_VISIBLE_ROWS);
        self.scroll = self.scroll.min(max_scroll);
    }
}

impl<'a> PdfViewerApp<'a> {
    pub(super) fn open_command_palette(&mut self) {
        if self.command_palette.is_some() {
            self.command_palette = None;
            self.request_redraw();
            return;
        }
        self.close_all_popovers();
        let mut all_entries = Vec::new();

        // 1. Harvest all menu commands dynamically from MenuCategory::ALL
        for cat in MenuCategory::ALL {
            let cat_name = cat.label();
            let items = self.menu_items_for_category(cat);
            for (idx, raw) in items.into_iter().enumerate() {
                if raw.starts_with("Recent: (none)") || raw.starts_with("Saved Favorites: (none") {
                    continue;
                }
                let (label, shortcut) = split_label_and_shortcut(&raw);
                let enabled = self.menu_item_enabled(cat, idx);
                all_entries.push(PaletteEntry {
                    category: cat_name,
                    label,
                    shortcut,
                    enabled,
                    action: PaletteAction::MenuItem(cat, idx),
                });
            }
        }

        // 2. Include open-tab switcher entries when multiple tabs are open
        if self.tabs.len() > 1 {
            for (idx, tab) in self.tabs.iter().enumerate() {
                let name = tab
                    .file_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Untitled");
                let suffix = if idx == self.active_tab { " (active)" } else { "" };
                all_entries.push(PaletteEntry {
                    category: "Tab",
                    label: format!("Switch to: {name}{suffix}"),
                    shortcut: String::new(),
                    enabled: true,
                    action: PaletteAction::SwitchTab(idx),
                });
            }
        }

        // 3. Docubench quick actions (new files, skin picker, Preferences, navigation, Vault stealth)
        all_entries.push(PaletteEntry {
            category: "File",
            label: "New Markdown (.md)...".to_string(),
            shortcut: String::new(),
            enabled: true,
            action: PaletteAction::NewMarkdown,
        });
        all_entries.push(PaletteEntry {
            category: "File",
            label: "New LaTeX (.tex)...".to_string(),
            shortcut: String::new(),
            enabled: true,
            action: PaletteAction::NewLatex,
        });
        all_entries.push(PaletteEntry {
            category: "Tools",
            label: "Data Scrape (Recipe Book)...".to_string(),
            shortcut: String::new(),
            enabled: self.doc.is_some(),
            action: PaletteAction::DataScrape,
        });
        all_entries.push(PaletteEntry {
            category: "Prefs",
            label: "Open Preferences...".to_string(),
            shortcut: String::new(),
            enabled: true,
            action: PaletteAction::OpenPreferences,
        });
        if !self.pending_recovery.is_empty() {
            all_entries.push(PaletteEntry {
                category: "File",
                label: format!(
                    "Restore Crash Recovery ({} document(s))",
                    self.pending_recovery.len()
                ),
                shortcut: String::new(),
                enabled: true,
                action: PaletteAction::RestoreCrashRecovery,
            });
            all_entries.push(PaletteEntry {
                category: "File",
                label: "Dismiss Crash Recovery Snapshots".to_string(),
                shortcut: String::new(),
                enabled: true,
                action: PaletteAction::DismissCrashRecovery,
            });
        }
        all_entries.push(PaletteEntry {
            category: "Prefs",
            label: format!(
                "Crash-Recovery Autosave: {} (Toggle)",
                if self.crash_recovery_enabled { "ON" } else { "OFF" }
            ),
            shortcut: String::new(),
            enabled: true,
            action: PaletteAction::ToggleCrashRecovery,
        });
        for skin in super::theme::UiSkin::ALL {
            all_entries.push(PaletteEntry {
                category: "Skin",
                label: format!("Switch UI Skin to {}", skin.label()),
                shortcut: String::new(),
                enabled: true,
                action: PaletteAction::SetSkin(skin),
            });
        }
        all_entries.push(PaletteEntry {
            category: "Go",
            label: "Open Start Hub".to_string(),
            shortcut: String::new(),
            enabled: true,
            action: PaletteAction::OpenStartHub,
        });
        if self.vault.unlocked {
            all_entries.push(PaletteEntry {
                category: "Go",
                label: "Open Today View".to_string(),
                shortcut: String::new(),
                enabled: true,
                action: PaletteAction::OpenToday,
            });
            all_entries.push(PaletteEntry {
                category: "Go",
                label: "Open Quran View".to_string(),
                shortcut: String::new(),
                enabled: true,
                action: PaletteAction::OpenQuran,
            });
            all_entries.push(PaletteEntry {
                category: "Vault",
                label: "Lock Personal / Stealth".to_string(),
                shortcut: String::new(),
                enabled: true,
                action: PaletteAction::LockVault,
            });
        } else {
            all_entries.push(PaletteEntry {
                category: "Vault",
                label: "Unlock Personal / Vault...".to_string(),
                shortcut: String::new(),
                enabled: true,
                action: PaletteAction::UnlockVault,
            });
        }

        let mut st = CommandPaletteState {
            query: String::new(),
            all_entries,
            filtered: Vec::new(),
            selected: 0,
            scroll: 0,
        };
        st.refilter();
        self.command_palette = Some(st);
        self.request_redraw();
    }

    pub(super) fn execute_palette_selection(&mut self, filtered_idx: usize) {
        let action = self
            .command_palette
            .as_ref()
            .and_then(|st| st.filtered.get(filtered_idx).copied())
            .and_then(|entry_idx| self.command_palette.as_ref()?.all_entries.get(entry_idx))
            .filter(|e| e.enabled)
            .map(|e| e.action.clone());

        let Some(act) = action else {
            return;
        };
        self.command_palette = None;
        match act {
            PaletteAction::MenuItem(cat, idx) => self.execute_menu_item(cat, idx),
            PaletteAction::SwitchTab(idx) => {
                if idx < self.tabs.len() {
                    self.showing_today_tab = false;
                    self.showing_quran_tab = false;
                    self.showing_landing_tab = false;
                    self.switch_to_tab(idx);
                }
            }
            PaletteAction::SetSkin(skin) => self.set_ui_skin(skin),
            PaletteAction::OpenPreferences => {
                self.show_preferences_modal = true;
                self.prefs_skin_dropdown_open = false;
                self.prefs_startup_dropdown_open = false;
            }
            PaletteAction::OpenStartHub => {
                self.showing_today_tab = false;
                self.showing_quran_tab = false;
                self.showing_landing_tab = true;
                self.drop_quran_if_unused();
                self.update_title_bar();
            }
            PaletteAction::OpenToday => {
                if self.vault.unlocked {
                    self.showing_today_tab = true;
                    self.showing_quran_tab = false;
                    self.showing_landing_tab = false;
                    self.drop_quran_if_unused();
                    self.update_title_bar();
                }
            }
            PaletteAction::OpenQuran => {
                if self.vault.unlocked {
                    self.showing_today_tab = false;
                    self.showing_quran_tab = true;
                    self.showing_landing_tab = false;
                    self.ensure_quran_loaded();
                    self.update_title_bar();
                }
            }
            PaletteAction::LockVault => {
                self.lock_vault_now();
                self.status_notice = Some("Personal workspace locked & hidden".to_string());
                self.update_title_bar();
            }
            PaletteAction::UnlockVault => {
                self.open_vault_password_modal();
            }
            PaletteAction::NewMarkdown => {
                self.pending_dialog = Some(super::state::PendingDialog::NewMarkdownFile);
            }
            PaletteAction::NewLatex => {
                self.pending_dialog = Some(super::state::PendingDialog::NewLatexFile);
            }
            PaletteAction::DataScrape => {
                self.open_scrape_inspector();
            }
            PaletteAction::RestoreCrashRecovery => {
                self.restore_pending_recovery();
            }
            PaletteAction::DismissCrashRecovery => {
                self.dismiss_pending_recovery();
            }
            PaletteAction::ToggleCrashRecovery => {
                self.crash_recovery_enabled = !self.crash_recovery_enabled;
                if !self.crash_recovery_enabled {
                    crate::recovery::dismiss_stale_recovery_snapshots(
                        &self.recovery_dir,
                        Some(&self.recovery_session_id),
                    );
                }
                self.save_session_to_ini();
                self.status_notice = Some(if self.crash_recovery_enabled {
                    "Crash-Recovery Autosave: ON (saves dirty tabs every 60s to micropdf_recovery/)"
                        .to_string()
                } else {
                    "Crash-Recovery Autosave: OFF (existing snapshots cleared)".to_string()
                });
            }
        }
        self.request_redraw();
    }

    fn layout_command_palette(
        &self,
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        sf: f64,
    ) -> Option<(i32, i32, u32, u32, i32, u32, Vec<(i32, i32, u32, u32, usize)>)> {
        let st = self.command_palette.as_ref()?;
        let s = sf as f32;
        let mw = ((560.0 * s).round() as u32).min(buf_w.saturating_sub(32)).max(300);
        let pad = (12.0 * s).round() as i32;
        let input_h = (36.0 * s).round() as u32;
        let row_h = (32.0 * s).round() as u32;
        let footer_h = (26.0 * s).round() as u32;
        let visible_rows = st.filtered.len().clamp(1, MAX_VISIBLE_ROWS);
        let list_h = row_h * visible_rows as u32;
        let mh = (pad as u32 * 2 + input_h + (8.0 * s).round() as u32 + list_h + footer_h)
            .min(buf_h.saturating_sub(top_bars_h + 24));
        let mx = ((buf_w.saturating_sub(mw)) / 2) as i32;
        let my = (top_bars_h as i32 + (18.0 * s).round() as i32)
            .min((buf_h.saturating_sub(mh) / 2) as i32)
            .max(12);
        let list_y = my + pad + input_h as i32 + (8.0 * s).round() as i32;

        let mut rows = Vec::new();
        let end = (st.scroll + MAX_VISIBLE_ROWS).min(st.filtered.len());
        for (vis_i, f_idx) in (st.scroll..end).enumerate() {
            let ry = list_y + vis_i as i32 * row_h as i32;
            if ry + row_h as i32 > my + mh as i32 - footer_h as i32 {
                break;
            }
            rows.push((mx + pad, ry, mw.saturating_sub((pad * 2) as u32), row_h, f_idx));
        }
        Some((mx, my, mw, mh, list_y, input_h, rows))
    }

    #[inline(never)]
    pub(super) fn draw_command_palette(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        sf: f64,
    ) {
        let Some(ref st) = self.command_palette else {
            return;
        };
        let Some((mx, my, mw, mh, list_y, input_h, rows)) =
            self.layout_command_palette(buf_w, buf_h, top_bars_h, sf)
        else {
            return;
        };
        let theme = self.ui_theme();
        let s = sf as f32;
        let pad = (12.0 * s).round() as i32;
        let rad = (12.0 * s).clamp(8.0, 16.0);
        let body_sz = (12.5 * s).clamp(11.0, 20.0);
        let small_sz = (10.5 * s).clamp(9.5, 16.0);
        let tiny_sz = (9.5 * s).clamp(8.5, 14.0);

        blend_rect_rgba(buffer, buf_w, buf_h, 0, 0, buf_w, buf_h, theme.modal_scrim);
        draw_soft_shadow(
            buffer,
            buf_w,
            buf_h,
            mx,
            my,
            mw,
            mh,
            rad,
            (18.0 * s).round() as i32,
            (6.0 * s).round() as i32,
            theme.shadow_rgb,
            theme.shadow_max_alpha,
        );
        fill_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, rad, theme.surface_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, rad, theme.border_subtle);

        // Search input box
        let ix = mx + pad;
        let iy = my + pad;
        let iw = mw.saturating_sub((pad * 2) as u32);
        fill_rounded_rect(buffer, buf_w, buf_h, ix, iy, iw, input_h, (7.0 * s).max(5.0), theme.input_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, ix, iy, iw, input_h, (7.0 * s).max(5.0), theme.input_focus_border);

        let ic_sz = (14.0 * s).round() as u32;
        draw_icon(
            buffer,
            buf_w,
            buf_h,
            UiIcon::Search,
            ix + (10.0 * s).round() as i32,
            iy + ((input_h.saturating_sub(ic_sz)) / 2) as i32,
            ic_sz,
            theme.text_muted,
        );

        let count_lbl = format!("{} / {}", st.filtered.len(), st.all_entries.len());
        let count_w = measure_text(&count_lbl, small_sz, false);
        let count_x = ix + iw as i32 - count_w.round() as i32 - (10.0 * s).round() as i32;
        draw_text_vcenter(
            buffer,
            buf_w,
            buf_h,
            count_x,
            iy,
            input_h,
            ix + iw as i32 - 6,
            &count_lbl,
            small_sz,
            theme.text_muted,
            false,
        );

        let text_x = ix + (30.0 * s).round() as i32;
        let text_max_x = (count_x - (8.0 * s).round() as i32).max(text_x + 40);
        if st.query.is_empty() {
            draw_text_vcenter(
                buffer,
                buf_w,
                buf_h,
                text_x,
                iy,
                input_h,
                text_max_x,
                "Type a command or tab name...",
                body_sz,
                theme.text_muted,
                false,
            );
        } else {
            let disp = format!("{}|", st.query);
            draw_text_vcenter(
                buffer,
                buf_w,
                buf_h,
                text_x,
                iy,
                input_h,
                text_max_x,
                &disp,
                body_sz,
                theme.text_primary,
                false,
            );
        }

        // Command rows
        if st.filtered.is_empty() {
            draw_text_vcenter(
                buffer,
                buf_w,
                buf_h,
                mx + pad + (8.0 * s).round() as i32,
                list_y,
                (32.0 * s).round() as u32,
                mx + mw as i32 - pad,
                "No matching commands",
                body_sz,
                theme.text_muted,
                false,
            );
        } else {
            for (rx, ry, rw, rh, f_idx) in rows {
                let Some(&entry_idx) = st.filtered.get(f_idx) else {
                    continue;
                };
                let entry = &st.all_entries[entry_idx];
                let is_sel = f_idx == st.selected;
                if is_sel {
                    fill_rounded_rect(
                        buffer,
                        buf_w,
                        buf_h,
                        rx,
                        ry + 1,
                        rw,
                        rh.saturating_sub(2),
                        (6.0 * s).max(4.0),
                        if entry.enabled { theme.accent_soft_bg } else { theme.hover_bg },
                    );
                }

                // Category badge pill
                let cat_w = (measure_text(entry.category, tiny_sz, true) + 12.0 * s).round() as u32;
                let cat_h = (18.0 * s).round() as u32;
                let cat_x = rx + (8.0 * s).round() as i32;
                let cat_y = ry + ((rh.saturating_sub(cat_h)) / 2) as i32;
                fill_rounded_rect(
                    buffer,
                    buf_w,
                    buf_h,
                    cat_x,
                    cat_y,
                    cat_w,
                    cat_h,
                    (4.0 * s).max(3.0),
                    theme.surface_elevated,
                );
                stroke_rounded_rect(
                    buffer,
                    buf_w,
                    buf_h,
                    cat_x,
                    cat_y,
                    cat_w,
                    cat_h,
                    (4.0 * s).max(3.0),
                    theme.border_subtle,
                );
                let ctw = measure_text(entry.category, tiny_sz, true);
                draw_text_vcenter(
                    buffer,
                    buf_w,
                    buf_h,
                    cat_x + ((cat_w as f32 - ctw) * 0.5).round() as i32,
                    cat_y,
                    cat_h,
                    cat_x + cat_w as i32,
                    entry.category,
                    tiny_sz,
                    if entry.enabled { theme.accent } else { theme.text_muted },
                    true,
                );

                // Optional right-aligned shortcut keycap
                let mut label_max_x = rx + rw as i32 - (10.0 * s).round() as i32;
                if !entry.shortcut.is_empty() {
                    let sc_w = (measure_text(&entry.shortcut, tiny_sz, false) + 12.0 * s).round() as u32;
                    let sc_h = (18.0 * s).round() as u32;
                    let sc_x = rx + rw as i32 - sc_w as i32 - (8.0 * s).round() as i32;
                    let sc_y = ry + ((rh.saturating_sub(sc_h)) / 2) as i32;
                    fill_rounded_rect(
                        buffer,
                        buf_w,
                        buf_h,
                        sc_x,
                        sc_y,
                        sc_w,
                        sc_h,
                        (4.0 * s).max(3.0),
                        theme.surface_elevated,
                    );
                    stroke_rounded_rect(
                        buffer,
                        buf_w,
                        buf_h,
                        sc_x,
                        sc_y,
                        sc_w,
                        sc_h,
                        (4.0 * s).max(3.0),
                        theme.border_subtle,
                    );
                    let stw = measure_text(&entry.shortcut, tiny_sz, false);
                    draw_text_vcenter(
                        buffer,
                        buf_w,
                        buf_h,
                        sc_x + ((sc_w as f32 - stw) * 0.5).round() as i32,
                        sc_y,
                        sc_h,
                        sc_x + sc_w as i32,
                        &entry.shortcut,
                        tiny_sz,
                        theme.text_muted,
                        false,
                    );
                    label_max_x = sc_x - (8.0 * s).round() as i32;
                }

                // Command title
                let lx = cat_x + cat_w as i32 + (10.0 * s).round() as i32;
                let max_lw = (label_max_x - lx).max(40) as f32;
                let clipped = truncate_ellipsis(&entry.label, max_lw, body_sz, is_sel && entry.enabled);
                draw_text_vcenter(
                    buffer,
                    buf_w,
                    buf_h,
                    lx,
                    ry,
                    rh,
                    label_max_x,
                    &clipped,
                    body_sz,
                    if entry.enabled { theme.text_primary } else { theme.text_muted },
                    is_sel && entry.enabled,
                );
            }
        }

        // Footer hint strip
        let footer_h = (26.0 * s).round() as u32;
        let fy = my + mh as i32 - footer_h as i32;
        draw_text_vcenter(
            buffer,
            buf_w,
            buf_h,
            mx + pad + (4.0 * s).round() as i32,
            fy,
            footer_h,
            mx + mw as i32 - pad,
            "Up/Down Navigate  ·  Enter Run  ·  Esc Close  ·  Ctrl+K / Ctrl+Shift+P Toggle",
            tiny_sz,
            theme.text_muted,
            false,
        );
    }

    pub(super) fn hit_test_command_palette(
        &self,
        mx: f64,
        my: f64,
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        sf: f64,
    ) -> Option<PaletteHit> {
        let (x, y, w, h, _, _, rows) =
            self.layout_command_palette(buf_w, buf_h, top_bars_h, sf)?;
        let ix = mx.round() as i32;
        let iy = my.round() as i32;
        for (rx, ry, rw, rh, f_idx) in rows {
            if ix >= rx && ix < rx + rw as i32 && iy >= ry && iy < ry + rh as i32 {
                return Some(PaletteHit::Row(f_idx));
            }
        }
        if ix >= x && ix < x + w as i32 && iy >= y && iy < y + h as i32 {
            return Some(PaletteHit::InsideModal);
        }
        None
    }

    pub(super) fn handle_command_palette_wheel(&mut self, delta_y: f32) -> bool {
        let Some(ref mut st) = self.command_palette else {
            return false;
        };
        let max_scroll = st.filtered.len().saturating_sub(MAX_VISIBLE_ROWS);
        if delta_y < 0.0 {
            st.scroll = (st.scroll + 2).min(max_scroll);
        } else if delta_y > 0.0 {
            st.scroll = st.scroll.saturating_sub(2);
        }
        self.request_redraw();
        true
    }

    pub(super) fn handle_command_palette_key(&mut self, event: &winit::event::KeyEvent) -> bool {
        use winit::keyboard::{Key, NamedKey};
        if self.command_palette.is_none() {
            return false;
        }
        if event.state != winit::event::ElementState::Pressed {
            return true;
        }
        // Ctrl/Cmd+Shift+P toggles closed
        if (self.cmd_or_ctrl_pressed || self.ctrl_pressed)
            && matches!(&event.logical_key, Key::Character(s) if s.eq_ignore_ascii_case("p") && (self.shift_pressed || s.as_str() == "P"))
        {
            self.command_palette = None;
            self.request_redraw();
            return true;
        }
        // Ctrl/Cmd+V paste into query
        if (self.cmd_or_ctrl_pressed || self.ctrl_pressed)
            && matches!(&event.logical_key, Key::Character(s) if s.eq_ignore_ascii_case("v"))
        {
            if let Ok(clip) = Self::read_text_from_os_clipboard() {
                let clean: String = clip.chars().filter(|c| !c.is_control()).take(64).collect();
                if let Some(ref mut st) = self.command_palette {
                    st.query.push_str(&clean);
                    st.selected = 0;
                    st.refilter();
                }
                self.request_redraw();
            }
            return true;
        }

        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                self.command_palette = None;
                self.request_redraw();
            }
            Key::Named(NamedKey::Enter) => {
                let sel = self.command_palette.as_ref().map(|s| s.selected).unwrap_or(0);
                self.execute_palette_selection(sel);
            }
            Key::Named(NamedKey::ArrowDown) => {
                if let Some(ref mut st) = self.command_palette {
                    if !st.filtered.is_empty() {
                        st.selected = (st.selected + 1) % st.filtered.len();
                        st.ensure_selected_visible();
                    }
                }
                self.request_redraw();
            }
            Key::Named(NamedKey::ArrowUp) => {
                if let Some(ref mut st) = self.command_palette {
                    if !st.filtered.is_empty() {
                        st.selected = if st.selected == 0 {
                            st.filtered.len() - 1
                        } else {
                            st.selected - 1
                        };
                        st.ensure_selected_visible();
                    }
                }
                self.request_redraw();
            }
            Key::Named(NamedKey::PageDown) => {
                if let Some(ref mut st) = self.command_palette {
                    if !st.filtered.is_empty() {
                        st.selected = (st.selected + MAX_VISIBLE_ROWS).min(st.filtered.len() - 1);
                        st.ensure_selected_visible();
                    }
                }
                self.request_redraw();
            }
            Key::Named(NamedKey::PageUp) => {
                if let Some(ref mut st) = self.command_palette {
                    st.selected = st.selected.saturating_sub(MAX_VISIBLE_ROWS);
                    st.ensure_selected_visible();
                }
                self.request_redraw();
            }
            Key::Named(NamedKey::Home) => {
                if let Some(ref mut st) = self.command_palette {
                    st.selected = 0;
                    st.ensure_selected_visible();
                }
                self.request_redraw();
            }
            Key::Named(NamedKey::End) => {
                if let Some(ref mut st) = self.command_palette {
                    if !st.filtered.is_empty() {
                        st.selected = st.filtered.len() - 1;
                        st.ensure_selected_visible();
                    }
                }
                self.request_redraw();
            }
            Key::Named(NamedKey::Backspace) => {
                if let Some(ref mut st) = self.command_palette {
                    if self.cmd_or_ctrl_pressed || self.ctrl_pressed {
                        st.query.clear();
                    } else {
                        st.query.pop();
                    }
                    st.selected = 0;
                    st.refilter();
                }
                self.request_redraw();
            }
            _ => {
                if !self.cmd_or_ctrl_pressed && !self.ctrl_pressed && !self.alt_pressed {
                    if let Some(txt) = &event.text {
                        let clean: String = txt.chars().filter(|c| !c.is_control()).collect();
                        if !clean.is_empty() {
                            if let Some(ref mut st) = self.command_palette {
                                if st.query.chars().count() < 64 {
                                    st.query.push_str(&clean);
                                    st.selected = 0;
                                    st.refilter();
                                }
                            }
                            self.request_redraw();
                        }
                    }
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_command_palette_scoring_and_shortcut_split() {
        let (lbl, sc) = split_label_and_shortcut("Save Document  Ctrl+S");
        assert_eq!(lbl, "Save Document");
        assert_eq!(sc, "Ctrl+S");

        let (lbl2, sc2) = split_label_and_shortcut("About MicroPDF");
        assert_eq!(lbl2, "About MicroPDF");
        assert_eq!(sc2, "");

        let e_word = PaletteEntry {
            category: "Export",
            label: "Export to Word (.docx)...".to_string(),
            shortcut: String::new(),
            enabled: true,
            action: PaletteAction::MenuItem(MenuCategory::Export, 0),
        };
        let e_disabled = PaletteEntry {
            category: "Export",
            label: "Export to Word (.docx)...".to_string(),
            shortcut: String::new(),
            enabled: false,
            action: PaletteAction::MenuItem(MenuCategory::Export, 0),
        };
        assert!(score_entry(&e_word, "export word").is_some());
        assert!(score_entry(&e_word, "ewd").is_some());
        assert!(score_entry(&e_word, "word").unwrap() > score_entry(&e_disabled, "word").unwrap());
    }

    #[test]
    fn test_command_palette_open_filter_render_and_execute() {
        let Ok(engine) = crate::engine::PdfEngine::new() else {
            return;
        };
        let mut app = PdfViewerApp::new(&engine, None).expect("init empty app");
        app.open_command_palette();
        assert!(app.command_palette.is_some());
        assert!(app.has_blocking_modal());

        // Filter for "About MicroPDF" and verify it ranks first and executes cleanly
        if let Some(ref mut st) = app.command_palette {
            assert!(st.all_entries.len() > 20, "Palette should harvest menu commands");
            st.query = "About MicroPDF".to_string();
            st.refilter();
            assert!(!st.filtered.is_empty());
            let top = &st.all_entries[st.filtered[0]];
            assert!(top.label.contains("About MicroPDF"));
        }

        // Render in both Light and Dark themes without panic
        let mut buf = vec![0u32; 1280 * 720];
        app.ui_theme_mode = crate::viewer::theme::UiThemeMode::Light;
        app.draw_command_palette(&mut buf, 1280, 720, 64, 1.0);
        app.ui_theme_mode = crate::viewer::theme::UiThemeMode::Dark;
        app.draw_command_palette(&mut buf, 1280, 720, 64, 1.0);

        // Executing selected "About MicroPDF" closes palette and opens About overlay
        app.execute_palette_selection(0);
        assert!(app.command_palette.is_none());
        assert!(app.show_about_overlay);
    }
}
