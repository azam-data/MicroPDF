//! Unified Screen & Modal Event Dispatcher (`src/viewer/screen.rs`, A1).
//!
//! Centralizes routing for the self-contained non-document screens (`Today`,
//! `QuranLanding`, `ClassicLanding`) and their modals (`VaultModal`,
//! `PrayerSettingsModal`, `MarkFinishedModal`), keeping `window_event` and
//! `render_to_window` free of per-screen branching.

use winit::event::{ElementState, MouseButton};

use super::state::{PdfViewerApp, QuranHit, QuranSplitter, UiHit};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum ActiveScreen {
    Today,
    QuranLanding,
    ClassicLanding,
    Document,
}

impl<'a> PdfViewerApp<'a> {
    pub(super) fn active_screen(&self) -> ActiveScreen {
        if self.showing_today_tab && self.vault.unlocked {
            ActiveScreen::Today
        } else if self.showing_quran_tab && (!self.ui_skin.is_docubench() || self.vault.unlocked) {
            ActiveScreen::QuranLanding
        } else if self.is_showing_landing_page() {
            if !self.ui_skin.is_docubench() && self.should_show_quran_landing() {
                ActiveScreen::QuranLanding
            } else {
                ActiveScreen::ClassicLanding
            }
        } else {
            ActiveScreen::Document
        }
    }

    /// Routes mouse-wheel scrolling to the active non-document screen (`Today` or `QuranLanding`).
    /// Returns `true` if the event was handled.
    pub(super) fn dispatch_screen_wheel(&mut self, dy: f32) -> bool {
        let Some(w) = self.window.as_ref() else {
            return false;
        };
        let sz = w.inner_size();
        let win_w = sz.width.max(1);
        let win_h = sz.height.max(1);
        let sf = self.effective_scale_factor(w.scale_factor());
        if self.today.todo_modal.is_some() {
            return self.handle_todo_modal_wheel(self.cursor_pos.0, self.cursor_pos.1, dy, win_w, win_h, sf);
        }
        let screen = self.active_screen();
        if !matches!(screen, ActiveScreen::Today | ActiveScreen::QuranLanding) {
            return false;
        }
        let top_bars_h = self.top_bars_height_px(sf).min(win_h.saturating_sub(32));
        let status_bar_h = self
            .status_bar_height_px(sf)
            .min(win_h.saturating_sub(top_bars_h));
        match screen {
            ActiveScreen::Today => self.handle_today_wheel(
                self.cursor_pos.0,
                self.cursor_pos.1,
                dy,
                win_w,
                win_h,
                top_bars_h,
                status_bar_h,
                sf,
            ),
            ActiveScreen::QuranLanding => self.handle_quran_wheel(
                self.cursor_pos.0,
                self.cursor_pos.1,
                dy,
                win_w,
                win_h,
                top_bars_h,
                status_bar_h,
                sf,
            ),
            _ => false,
        }
    }

    /// Routes active pointer drags owned by `QuranLanding` or `Today`.
    /// Returns `true` if an active drag consumed the cursor move.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn dispatch_screen_drag(
        &mut self,
        px: f64,
        py: f64,
        win_w: u32,
        win_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) -> bool {
        if let Some(splitter) = self.quran.drag_splitter {
            self.handle_quran_splitter_drag(
                splitter,
                px,
                py,
                win_w,
                win_h,
                top_bars_h,
                status_bar_h,
                sf,
            );
            return true;
        }
        if self.today.card_colors_modal.as_ref().is_some_and(|m| m.dragging_wheel) {
            self.update_card_color_from_wheel(px, py, win_w, win_h, sf, false);
            return true;
        }
        if let Some(card_idx) = self.today.drag_resize {
            self.handle_today_resize_drag(card_idx, py, sf);
            return true;
        }
        if let Some(col_idx) = self.today.drag_col_resize {
            self.handle_today_col_resize_drag(col_idx, px, win_w, sf);
            return true;
        }
        false
    }

    /// Releases any active drag owned by `QuranLanding` or `Today` on mouse-up.
    /// Returns `true` if a screen drag was active and released.
    pub(super) fn release_screen_drags(&mut self) -> bool {
        if let Some(ref mut cm) = self.today.card_colors_modal {
            if cm.dragging_wheel {
                cm.dragging_wheel = false;
                self.save_vault();
                self.request_redraw();
                return true;
            }
        }
        if self.quran.drag_splitter.is_some() {
            self.quran.drag_splitter = None;
            self.request_redraw();
            return true;
        }
        if self.today.drag_resize.is_some() || self.today.drag_col_resize.is_some() {
            self.today.drag_resize = None;
            self.today.drag_col_resize = None;
            self.save_vault();
            self.request_redraw();
            return true;
        }
        false
    }

    /// Routes mouse clicks to blocking screen modals (`CommandPalette`, `VaultModal`, `PrayerSettingsModal`, `MarkFinishedModal`).
    /// Returns `true` if one of those modals is open and consumed the event.
    pub(super) fn dispatch_screen_modal_click(
        &mut self,
        state: ElementState,
        button: MouseButton,
        win_w: u32,
        win_h: u32,
        top_bars_h: u32,
        sf: f64,
    ) -> bool {
        if self.command_palette.is_some() {
            if state == ElementState::Pressed && button == MouseButton::Left {
                match self.hit_test_command_palette(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    win_h,
                    top_bars_h,
                    sf,
                ) {
                    Some(super::command_palette::PaletteHit::Row(f_idx)) => {
                        self.execute_palette_selection(f_idx);
                    }
                    Some(super::command_palette::PaletteHit::InsideModal) => {}
                    None => {
                        self.command_palette = None;
                        self.request_redraw();
                    }
                }
            }
            return true;
        }
        if self.vault.modal.is_some() {
            if state == ElementState::Pressed && button == MouseButton::Left {
                if let Some(hit) = self.hit_test_vault_modal(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    win_h,
                    sf,
                ) {
                    self.handle_vault_modal_click(hit);
                }
            }
            return true;
        }
        if self.today.prayer_modal.is_some() {
            if state == ElementState::Pressed && button == MouseButton::Left {
                match self.hit_test_prayer_modal(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    win_h,
                    sf,
                ) {
                    Some(hit) => self.handle_prayer_modal_click(hit),
                    None => {
                        self.today.prayer_modal = None;
                        self.request_redraw();
                    }
                }
            }
            return true;
        }
        if self.today.hydration_modal.is_some() {
            if state == ElementState::Pressed && button == MouseButton::Left {
                match self.hit_test_hydration_modal(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    win_h,
                    sf,
                ) {
                    Some(hit) => self.handle_hydration_modal_click(hit),
                    None => {
                        self.today.hydration_modal = None;
                        self.request_redraw();
                    }
                }
            }
            return true;
        }
        if self.today.card_colors_modal.is_some() {
            if state == ElementState::Released && button == MouseButton::Left {
                if let Some(ref mut cm) = self.today.card_colors_modal {
                    if cm.dragging_wheel {
                        cm.dragging_wheel = false;
                        self.save_vault();
                        self.request_redraw();
                    }
                }
            } else if state == ElementState::Pressed && button == MouseButton::Left {
                match self.hit_test_card_colors_modal(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    win_h,
                    sf,
                ) {
                    Some(hit) => self.handle_card_colors_modal_click(
                        hit,
                        self.cursor_pos.0,
                        self.cursor_pos.1,
                        win_w,
                        win_h,
                        sf,
                    ),
                    None => {
                        self.today.card_colors_modal = None;
                        self.request_redraw();
                    }
                }
            }
            return true;
        }
        if self.today.mark_finished_modal.is_some() {
            if state == ElementState::Pressed && button == MouseButton::Left {
                match self.hit_test_mark_finished_modal(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    win_h,
                    sf,
                ) {
                    Some(hit) => self.handle_mark_finished_click(hit),
                    None => {
                        self.today.mark_finished_modal = None;
                        self.request_redraw();
                    }
                }
            }
            return true;
        }
        if self.today.todo_modal.is_some() {
            if state == ElementState::Pressed && button == MouseButton::Left {
                self.handle_todo_modal_click_at(
                    self.cursor_pos.0,
                    self.cursor_pos.1,
                    win_w,
                    win_h,
                    sf,
                );
            }
            return true;
        }
        false
    }

    /// Routes mouse clicks to the active non-document screen (`Today`, `QuranLanding`, or `ClassicLanding`).
    /// Returns `true` if a non-document screen is active and consumed the event.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn dispatch_screen_click(
        &mut self,
        state: ElementState,
        button: MouseButton,
        win_w: u32,
        win_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) -> bool {
        match self.active_screen() {
            ActiveScreen::Today => {
                if state == ElementState::Pressed && button == MouseButton::Left {
                    self.handle_today_click_at(
                        self.cursor_pos.0,
                        self.cursor_pos.1,
                        win_w,
                        win_h,
                        top_bars_h,
                        status_bar_h,
                        sf,
                    );
                }
                true
            }
            ActiveScreen::QuranLanding => {
                if state == ElementState::Pressed && button == MouseButton::Left {
                    self.update_quran_active_pane_hover(
                        self.cursor_pos.0,
                        self.cursor_pos.1,
                        win_w,
                        win_h,
                        top_bars_h,
                        status_bar_h,
                        sf,
                    );
                    match self.hit_test_quran_landing(
                        self.cursor_pos.0,
                        self.cursor_pos.1,
                        win_w,
                        win_h,
                        top_bars_h,
                        status_bar_h,
                        sf,
                    ) {
                        Some(UiHit::Quran(qh)) => {
                            self.handle_quran_click(qh);
                            if let QuranHit::DragScrollbar(target) = qh {
                                self.handle_quran_splitter_drag(
                                    QuranSplitter::Scrollbar(target),
                                    self.cursor_pos.0,
                                    self.cursor_pos.1,
                                    win_w,
                                    win_h,
                                    top_bars_h,
                                    status_bar_h,
                                    sf,
                                );
                            }
                        }
                        Some(UiHit::Overlay(oh)) => self.handle_overlay_click(oh),
                        _ => {
                            if self.quran.dropdown_open {
                                self.quran.dropdown_open = false;
                                self.request_redraw();
                            }
                        }
                    }
                }
                true
            }
            ActiveScreen::ClassicLanding => {
                if state == ElementState::Pressed && button == MouseButton::Left {
                    if self.ui_skin.is_docubench() {
                        if let Some(sh) = self.hit_test_start_hub(
                            self.cursor_pos.0,
                            self.cursor_pos.1,
                            win_w,
                            win_h,
                            top_bars_h,
                            status_bar_h,
                            sf,
                        ) {
                            self.handle_start_hub_click(sh);
                        }
                    } else if let Some(oh) = self.hit_test_welcome(
                        self.cursor_pos.0,
                        self.cursor_pos.1,
                        win_w,
                        win_h,
                        top_bars_h,
                        status_bar_h,
                        sf,
                    ) {
                        self.handle_overlay_click(oh);
                    }
                }
                true
            }
            ActiveScreen::Document => false,
        }
    }

    /// Routes keyboard events to screen modals (`CommandPalette`, `Vault`, `MarkFinished`, `Prayer`)
    /// and active non-document screens (`Today`, `QuranLanding`). Returns `true` if handled.
    pub(super) fn dispatch_screen_key(&mut self, event: &winit::event::KeyEvent) -> bool {
        if self.handle_command_palette_key(event) {
            return true;
        }
        // Global `Ctrl/Cmd+Shift+P` or `Ctrl/Cmd+K` opens Command Palette from any screen when no modal blocks it
        if event.state == ElementState::Pressed
            && !self.has_blocking_modal()
            && (self.cmd_or_ctrl_pressed || self.ctrl_pressed)
            && !self.alt_pressed
            && matches!(
                &event.logical_key,
                winit::keyboard::Key::Character(s)
                    if (s.eq_ignore_ascii_case("p") && (self.shift_pressed || s.as_str() == "P"))
                        || (s.eq_ignore_ascii_case("k") && !self.shift_pressed && s.as_str() != "K")
            )
        {
            self.open_command_palette();
            return true;
        }
        if self.handle_vault_modal_key(event) {
            return true;
        }
        if self.handle_mark_finished_key(event) {
            return true;
        }
        if self.handle_todo_modal_key(event) {
            return true;
        }
        if self.today.prayer_modal.is_some() {
            if event.state == ElementState::Pressed
                && matches!(
                    event.logical_key,
                    winit::keyboard::Key::Named(winit::keyboard::NamedKey::Escape)
                )
            {
                self.today.prayer_modal = None;
                self.request_redraw();
            }
            return true;
        }
        if self.handle_hydration_modal_key(event) {
            return true;
        }
        if self.handle_card_colors_modal_key(event) {
            return true;
        }
        match self.active_screen() {
            ActiveScreen::Today => self.handle_today_key(event),
            ActiveScreen::QuranLanding if !self.has_blocking_modal() => {
                if let Some(w) = self.window.as_ref() {
                    let sz = w.inner_size();
                    let win_w = sz.width.max(1);
                    let win_h = sz.height.max(1);
                    let sf = self.effective_scale_factor(w.scale_factor());
                    let top_bars_h = self.top_bars_height_px(sf).min(win_h.saturating_sub(32));
                    let status_bar_h = self
                        .status_bar_height_px(sf)
                        .min(win_h.saturating_sub(top_bars_h));
                    return self.handle_quran_key(event, win_w, win_h, top_bars_h, status_bar_h, sf);
                }
                false
            }
            _ => false,
        }
    }

    /// Renders the active non-document screen (`Today`, `QuranLanding`, or `ClassicLanding`).
    /// Returns `true` if a non-document screen was drawn, `false` when a document tab should draw.
    #[inline(never)]
    pub(super) fn draw_active_non_doc_screen(
        &self,
        buffer: &mut [u32],
        width: u32,
        height: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        scale_factor: f64,
    ) -> bool {
        match self.active_screen() {
            ActiveScreen::Today => {
                self.draw_today_page(buffer, width, height, top_bars_h, status_bar_h, scale_factor);
                true
            }
            ActiveScreen::QuranLanding => {
                self.draw_quran_landing(
                    buffer,
                    width,
                    height,
                    top_bars_h,
                    status_bar_h,
                    scale_factor,
                );
                true
            }
            ActiveScreen::ClassicLanding => {
                if self.ui_skin.is_docubench() {
                    self.draw_start_hub(
                        buffer,
                        width,
                        height,
                        top_bars_h,
                        status_bar_h,
                        scale_factor,
                    );
                } else {
                    self.draw_welcome_screen(
                        buffer,
                        width,
                        height,
                        top_bars_h,
                        status_bar_h,
                        scale_factor,
                    );
                }
                true
            }
            ActiveScreen::Document => false,
        }
    }

    /// Renders screen modals (`PrayerSettingsModal`, `MarkFinishedModal`, `TodoModalState`, `VaultModal`, `CommandPalette`).
    #[inline(never)]
    pub(super) fn draw_screen_modals(
        &self,
        buffer: &mut [u32],
        width: u32,
        height: u32,
        top_bars_h: u32,
        scale_factor: f64,
    ) {
        if self.today.prayer_modal.is_some() {
            self.draw_prayer_modal(buffer, width, height, scale_factor);
        }
        if self.today.hydration_modal.is_some() {
            self.draw_hydration_modal(buffer, width, height, scale_factor);
        }
        if self.today.card_colors_modal.is_some() {
            self.draw_card_colors_modal(buffer, width, height, scale_factor);
        }
        if self.today.mark_finished_modal.is_some() {
            self.draw_mark_finished_modal(buffer, width, height, scale_factor);
        }
        if self.today.todo_modal.is_some() {
            self.draw_todo_modal(buffer, width, height, scale_factor);
        }
        if self.vault.modal.is_some() {
            self.draw_vault_modal(buffer, width, height, scale_factor);
        }
        if self.command_palette.is_some() {
            self.draw_command_palette(buffer, width, height, top_bars_h, scale_factor);
        }
    }
}
