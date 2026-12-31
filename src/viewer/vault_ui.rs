//! Encrypted Vault UI & Stealth Password Flow (`src/viewer/vault_ui.rs`).
//!
//! - Stores `micropdf_vault.enc` right next to `micropdf.ini` (portable-first).
//! - On startup when a vault exists, prompts for password.
//! - **Stealth behavior**: if the password is wrong or cancelled, NEVER displays
//!   "wrong password"; instead silently hides the pinned `Today` tab and opens
//!   the clean Classic Landing Page (without the Quran widget).

use super::render::blend_rect_rgba;
use super::state::*;
use super::ui_draw::*;
use crate::vault::{
    VaultData, derive_vault_key_new, load_vault_from_path, save_vault_to_path,
};
use std::path::PathBuf;

impl<'a> PdfViewerApp<'a> {
    pub(super) fn portable_vault_path(&self) -> PathBuf {
        let ini = self.portable_session_ini_path();
        if let Some(parent) = ini.parent() {
            if !parent.as_os_str().is_empty() {
                return parent.join("micropdf_vault.enc");
            }
        }
        PathBuf::from("micropdf_vault.enc")
    }

    pub(super) fn fallback_vault_path() -> PathBuf {
        let ini = Self::fallback_os_config_ini_path();
        if let Some(parent) = ini.parent() {
            return parent.join("micropdf_vault.enc");
        }
        PathBuf::from("micropdf_vault.enc")
    }

    pub(super) fn resolve_existing_vault_path(&self) -> Option<PathBuf> {
        let p = self.portable_vault_path();
        let fb = Self::fallback_vault_path();
        let p_exists = p.is_file();
        let fb_exists = fb != p && fb.is_file();
        match (p_exists, fb_exists) {
            (true, true) => {
                let p_mt = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
                let fb_mt = std::fs::metadata(&fb).and_then(|m| m.modified()).ok();
                if fb_mt > p_mt {
                    Some(fb)
                } else {
                    Some(p)
                }
            }
            (true, false) => Some(p),
            (false, true) => Some(fb),
            (false, false) => None,
        }
    }

    pub(super) fn init_vault_on_startup(&mut self, no_cli_doc: bool) {
        if self.custom_session_ini_path.is_some() {
            return;
        }
        self.vault.unlocked = false;
        self.vault.stealth_hidden = true;
        self.showing_today_tab = false;
        self.showing_quran_tab = false;
        self.vault_unlock_target_quran = false;
        if !self.ui_skin.is_docubench() {
            self.landing_page_mode = LandingPageMode::Classic;
            return;
        }
        if no_cli_doc
            && matches!(self.startup_view, StartupView::Today | StartupView::Quran)
            && self.resolve_existing_vault_path().is_some()
        {
            self.vault_unlock_target_quran = self.startup_view == StartupView::Quran;
            self.open_vault_password_modal();
        }
    }

    pub(super) fn save_vault(&mut self) -> bool {
        let Some(ref key) = self.vault.key else {
            return false;
        };
        self.vault.data.revision = self.vault.data.revision.saturating_add(1);
        let primary = self.portable_vault_path();
        let fallback = Self::fallback_vault_path();
        match save_vault_to_path(&primary, &self.vault.data, key) {
            Ok(()) => {
                self.vault.save_error = None;
                if fallback != primary && fallback.is_file() {
                    let _ = std::fs::remove_file(&fallback);
                }
                true
            }
            Err(primary_err) => match save_vault_to_path(&fallback, &self.vault.data, key) {
                Ok(()) => {
                    self.vault.save_error = None;
                    true
                }
                Err(fallback_err) => {
                    let msg = format!(
                        "Today data could not be saved ({primary_err}; fallback: {fallback_err})"
                    );
                    self.vault.save_error = Some(msg.clone());
                    self.status_notice = Some(msg);
                    self.request_redraw();
                    false
                }
            },
        }
    }

    pub(super) fn lock_vault_now(&mut self) {
        self.vault.key = None;
        self.vault.data = VaultData::default();
        self.vault.unlocked = false;
        self.vault.stealth_hidden = true;
        self.vault.save_error = None;
        self.showing_today_tab = false;
        self.showing_quran_tab = false;
        self.showing_landing_tab = false;
        self.vault_unlock_target_quran = false;
        self.today.reset_on_lock();
        self.quran.release_surahs();
        self.request_redraw();
    }

    pub(super) fn open_vault_password_modal(&mut self) {
        if self.vault.unlocked {
            self.vault.modal = Some(VaultModalState {
                mode: VaultModalMode::Manage,
                current_pw: String::new(),
                field1: String::new(),
                field2: String::new(),
                active_field: 0,
                show_chars: false,
                status_msg: None,
            });
        } else if self.resolve_existing_vault_path().is_some() {
            self.vault.modal = Some(VaultModalState {
                mode: VaultModalMode::Unlock,
                current_pw: String::new(),
                field1: String::new(),
                field2: String::new(),
                active_field: 0,
                show_chars: false,
                status_msg: None,
            });
        } else {
            self.vault.modal = Some(VaultModalState {
                mode: VaultModalMode::Setup,
                current_pw: String::new(),
                field1: String::new(),
                field2: String::new(),
                active_field: 0,
                show_chars: false,
                status_msg: None,
            });
        }
        self.request_redraw();
    }

    fn apply_pending_finished_epub(&mut self) {
        if let Some(bk) = self.vault.pending_finished_epub.take() {
            let title = bk.title.clone();
            self.vault.data.finished_epubs.insert(0, bk);
            self.save_vault();
            self.status_notice = Some(format!("Marked '{title}' as Finished in Today's logbook"));
        }
    }

    fn submit_vault_modal(&mut self) {
        let Some(modal) = self.vault.modal.clone() else {
            return;
        };
        match modal.mode {
            VaultModalMode::Setup => {
                if modal.field1.chars().count() < 6 {
                    if let Some(ref mut m) = self.vault.modal {
                        m.status_msg = Some("Use at least 6 characters.".to_string());
                    }
                    self.request_redraw();
                    return;
                }
                if modal.field1 != modal.field2 {
                    if let Some(ref mut m) = self.vault.modal {
                        m.status_msg = Some("Passwords do not match.".to_string());
                    }
                    self.request_redraw();
                    return;
                }
                if let Ok(key) = derive_vault_key_new(&modal.field1) {
                    self.vault.key = Some(key);
                    self.vault.unlocked = true;
                    self.vault.stealth_hidden = false;
                    self.vault.setup_dismissed = false;
                    let stay_in_book = self.vault.pending_finished_epub.is_some();
                    if stay_in_book {
                        self.apply_pending_finished_epub();
                    } else if self.vault_unlock_target_quran {
                        self.vault_unlock_target_quran = false;
                        self.showing_quran_tab = true;
                        self.showing_today_tab = false;
                        self.showing_landing_tab = false;
                        self.ensure_quran_loaded();
                        self.status_notice = Some("Encrypted personal vault created".to_string());
                    } else {
                        self.showing_today_tab = true;
                        self.showing_quran_tab = false;
                        self.showing_landing_tab = false;
                        self.status_notice = Some("Encrypted Today vault created".to_string());
                    }
                    self.save_vault();
                    self.save_session_to_ini();
                    self.vault.modal = None;
                }
            }
            VaultModalMode::Unlock => {
                let primary = self.portable_vault_path();
                let fallback = Self::fallback_vault_path();
                let mut best: Option<(VaultData, crate::vault::VaultKey)> = None;
                let mut candidates = Vec::new();
                if primary.is_file() {
                    candidates.push(primary);
                }
                if fallback.is_file() && !candidates.contains(&fallback) {
                    candidates.push(fallback);
                }
                for p in candidates {
                    if let Ok((data, key)) = load_vault_from_path(&p, &modal.field1) {
                        let replace = best
                            .as_ref()
                            .is_none_or(|(prev, _)| data.revision >= prev.revision);
                        if replace {
                            best = Some((data, key));
                        }
                    }
                }
                if let Some((data, key)) = best {
                    self.today.scratch_last_saved = data.scratchpad.clone();
                    self.today.pomodoro_muted = data.pomodoro_muted;
                    self.vault.data = data;
                    self.vault.key = Some(key);
                    self.vault.unlocked = true;
                    self.vault.stealth_hidden = false;
                    self.vault.save_error = None;
                    let stay_in_book = self.vault.pending_finished_epub.is_some();
                    if stay_in_book {
                        self.apply_pending_finished_epub();
                    } else if self.vault_unlock_target_quran {
                        self.vault_unlock_target_quran = false;
                        self.showing_quran_tab = true;
                        self.showing_today_tab = false;
                        self.showing_landing_tab = false;
                        self.ensure_quran_loaded();
                    } else {
                        self.showing_today_tab = true;
                        self.showing_quran_tab = false;
                        self.showing_landing_tab = false;
                    }
                    self.vault.modal = None;
                    self.request_redraw();
                    return;
                }
                self.vault.key = None;
                self.vault.data = VaultData::default();
                self.vault.unlocked = false;
                self.vault.stealth_hidden = true;
                self.showing_today_tab = false;
                self.showing_quran_tab = false;
                if self.vault.stealth_on_wrong_pw
                    || (self.ui_skin.is_docubench()
                        && self.startup_view != StartupView::StartHub
                        && !self.has_any_document())
                {
                    // Stealth Mode / startup fallback: silently close without error message.
                    // Preserve `pending_finished_epub` so the user can retry later.
                    self.vault.modal = None;
                    self.vault_unlock_target_quran = false;
                } else if let Some(ref mut m) = self.vault.modal {
                    m.field1.clear();
                    m.status_msg = Some("Incorrect password. Please try again.".to_string());
                }
            }
            VaultModalMode::Manage => {
                let verified = self
                    .vault
                    .key
                    .as_ref()
                    .is_some_and(|k| k.verify_password(&modal.current_pw));
                if !verified {
                    if let Some(ref mut m) = self.vault.modal {
                        m.current_pw.clear();
                        m.active_field = 0;
                        m.status_msg = Some("Current password is incorrect.".to_string());
                    }
                    self.request_redraw();
                    return;
                }
                if modal.field1.chars().count() < 6 {
                    if let Some(ref mut m) = self.vault.modal {
                        m.status_msg = Some("New password must be at least 6 characters.".to_string());
                    }
                    self.request_redraw();
                    return;
                }
                if modal.field1 != modal.field2 {
                    if let Some(ref mut m) = self.vault.modal {
                        m.status_msg = Some("New passwords do not match.".to_string());
                    }
                    self.request_redraw();
                    return;
                }
                if let Ok(new_key) = derive_vault_key_new(&modal.field1) {
                    let old_key = self.vault.key.replace(new_key);
                    if self.save_vault() {
                        self.vault.modal = None;
                        self.status_notice = Some("Today vault password updated".to_string());
                    } else {
                        self.vault.key = old_key;
                        if let Some(ref mut m) = self.vault.modal {
                            m.status_msg = Some(
                                self.vault
                                    .save_error
                                    .clone()
                                    .unwrap_or_else(|| "Failed to save vault with new password.".to_string()),
                            );
                        }
                    }
                }
            }
            VaultModalMode::ConfirmReset => {}
        }
        self.request_redraw();
    }

    fn layout_vault_modal(
        &self,
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) -> ((i32, i32, u32, u32), Vec<(i32, i32, u32, u32, VaultModalHit)>) {
        let s = sf as f32;
        let mw = ((440.0 * s).round() as u32).min(buf_w.saturating_sub(32));
        let mode = self.vault.modal.as_ref().map(|m| m.mode).unwrap_or(VaultModalMode::Unlock);
        let mh = match mode {
            VaultModalMode::Setup => (316.0 * s).round() as u32,
            VaultModalMode::Unlock => (212.0 * s).round() as u32,
            VaultModalMode::Manage => (380.0 * s).round() as u32,
            VaultModalMode::ConfirmReset => (195.0 * s).round() as u32,
        }
        .min(buf_h.saturating_sub(32));

        let mx = ((buf_w.saturating_sub(mw)) / 2) as i32;
        let my = ((buf_h.saturating_sub(mh)) / 2) as i32;
        let pad = (20.0 * s).round() as i32;
        let iw = mw.saturating_sub((pad * 2) as u32);
        let fh = (30.0 * s).round() as u32;
        let mut hits = Vec::new();

        match mode {
            VaultModalMode::Setup => {
                let y1 = my + (74.0 * s).round() as i32;
                let y2 = y1 + fh as i32 + (24.0 * s).round() as i32;
                let mask_w = (48.0 * s).round() as u32;
                hits.push((mx + pad, y1, iw.saturating_sub(mask_w + 6), fh, VaultModalHit::Field(0)));
                hits.push((mx + pad + iw as i32 - mask_w as i32, y1, mask_w, fh, VaultModalHit::ToggleMask));
                hits.push((mx + pad, y2, iw, fh, VaultModalHit::Field(1)));

                let stealth_y = y2 + fh as i32 + (12.0 * s).round() as i32;
                let stealth_h = (22.0 * s).round() as u32;
                hits.push((mx + pad, stealth_y, iw, stealth_h, VaultModalHit::ToggleStealth));

                let btn_h = (30.0 * s).round() as u32;
                let by = my + mh as i32 - pad - btn_h as i32;
                let bw = (112.0 * s).round() as u32;
                hits.push((mx + pad + iw as i32 - bw as i32, by, bw, btn_h, VaultModalHit::Submit));
                let sw = (106.0 * s).round() as u32;
                hits.push((mx + pad, by, sw, btn_h, VaultModalHit::CancelOrSkip));
            }
            VaultModalMode::Manage => {
                let y0 = my + (74.0 * s).round() as i32;
                let y1 = y0 + fh as i32 + (22.0 * s).round() as i32;
                let y2 = y1 + fh as i32 + (22.0 * s).round() as i32;
                let mask_w = (48.0 * s).round() as u32;
                hits.push((mx + pad, y0, iw.saturating_sub(mask_w + 6), fh, VaultModalHit::Field(0)));
                hits.push((mx + pad + iw as i32 - mask_w as i32, y0, mask_w, fh, VaultModalHit::ToggleMask));
                hits.push((mx + pad, y1, iw, fh, VaultModalHit::Field(1)));
                hits.push((mx + pad, y2, iw, fh, VaultModalHit::Field(2)));

                let stealth_y = y2 + fh as i32 + (12.0 * s).round() as i32;
                let stealth_h = (22.0 * s).round() as u32;
                hits.push((mx + pad, stealth_y, iw, stealth_h, VaultModalHit::ToggleStealth));

                let btn_h = (30.0 * s).round() as u32;
                let by = my + mh as i32 - pad - btn_h as i32;
                let bw = (112.0 * s).round() as u32;
                hits.push((mx + pad + iw as i32 - bw as i32, by, bw, btn_h, VaultModalHit::Submit));
                let lw = (88.0 * s).round() as u32;
                let rw = (88.0 * s).round() as u32;
                hits.push((mx + pad, by, lw, btn_h, VaultModalHit::LockNow));
                hits.push((mx + pad + lw as i32 + 8, by, rw, btn_h, VaultModalHit::RequestReset));
            }
            VaultModalMode::Unlock => {
                let y1 = my + (76.0 * s).round() as i32;
                let mask_w = (48.0 * s).round() as u32;
                hits.push((mx + pad, y1, iw.saturating_sub(mask_w + 6), fh, VaultModalHit::Field(0)));
                hits.push((mx + pad + iw as i32 - mask_w as i32, y1, mask_w, fh, VaultModalHit::ToggleMask));

                let btn_h = (30.0 * s).round() as u32;
                let by = my + mh as i32 - pad - btn_h as i32;
                let bw = (100.0 * s).round() as u32;
                hits.push((mx + pad + iw as i32 - bw as i32, by, bw, btn_h, VaultModalHit::Submit));
                hits.push((mx + pad, by, (86.0 * s).round() as u32, btn_h, VaultModalHit::CancelOrSkip));
            }
            VaultModalMode::ConfirmReset => {
                let btn_h = (30.0 * s).round() as u32;
                let by = my + mh as i32 - pad - btn_h as i32;
                let bw = (128.0 * s).round() as u32;
                hits.push((mx + pad + iw as i32 - bw as i32, by, bw, btn_h, VaultModalHit::ConfirmResetYes));
                hits.push((mx + pad, by, (90.0 * s).round() as u32, btn_h, VaultModalHit::Close));
            }
        }

        ((mx, my, mw, mh), hits)
    }

    #[inline(never)]
    pub(super) fn draw_vault_modal(&self, buffer: &mut [u32], buf_w: u32, buf_h: u32, sf: f64) {
        let Some(ref modal) = self.vault.modal else {
            return;
        };
        let theme = self.ui_theme();
        let s = sf as f32;
        blend_rect_rgba(buffer, buf_w, buf_h, 0, 0, buf_w, buf_h, theme.modal_scrim);

        let ((mx, my, mw, mh), hits) = self.layout_vault_modal(buf_w, buf_h, sf);
        let rad = (12.0 * s).clamp(8.0, 16.0);
        draw_soft_shadow(buffer, buf_w, buf_h, mx, my, mw, mh, rad, (14.0 * s).round() as i32, (4.0 * s).round() as i32, theme.shadow_rgb, theme.shadow_max_alpha);
        fill_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, rad, theme.surface_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, rad, theme.border_subtle);

        let pad = (20.0 * s).round() as i32;
        let title_sz = (16.0 * s).clamp(13.0, 26.0);
        let sub_sz = (12.5 * s).clamp(11.5, 20.0);
        let lbl_sz = (12.0 * s).clamp(11.0, 18.0);

        let (title, subtitle) = match modal.mode {
            VaultModalMode::Setup => (
                "Set Password for Today Tab",
                "Encrypts your diary, todos, habits & bookmarks with Argon2id (min 6 chars).",
            ),
            VaultModalMode::Unlock => (
                "Unlock Today Tab",
                "Enter your password to open your encrypted personal workspace.",
            ),
            VaultModalMode::Manage => (
                "Today Tab Password & Vault",
                "Change your vault password (min 6 chars), lock immediately, or reset.",
            ),
            VaultModalMode::ConfirmReset => (
                "Reset Encrypted Vault?",
                "This permanently deletes micropdf_vault.enc and cannot be undone.",
            ),
        };

        draw_text(buffer, buf_w, buf_h, mx + pad, my + (18.0 * s).round() as i32, title, title_sz, theme.text_primary, true);
        draw_text_clipped(buffer, buf_w, buf_h, mx + pad, my + (42.0 * s).round() as i32, mx + mw as i32 - pad, subtitle, sub_sz, theme.text_secondary, false);

        for &(rx, ry, rw, rh, hit) in &hits {
            let hov = self.hovered_widget == Some(UiHit::VaultModal(hit));
            match hit {
                VaultModalHit::Field(idx) => {
                    let active = modal.active_field == idx;
                    let lbl = match (modal.mode, idx) {
                        (VaultModalMode::Manage, 0) => "Current Password",
                        (VaultModalMode::Manage, 1) => "New Password",
                        (VaultModalMode::Manage, 2) => "Confirm New Password",
                        (_, 0) => "Password",
                        _ => "Confirm Password",
                    };
                    draw_text(buffer, buf_w, buf_h, rx, ry - (18.0 * s).round() as i32, lbl, lbl_sz, theme.text_secondary, false);
                    fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, (6.0 * s).max(4.0), theme.input_bg);
                    stroke_rounded_rect(
                        buffer, buf_w, buf_h, rx, ry, rw, rh, (6.0 * s).max(4.0),
                        if active { theme.input_focus_border } else { theme.input_border },
                    );
                    let raw = match (modal.mode, idx) {
                        (VaultModalMode::Manage, 0) => &modal.current_pw,
                        (VaultModalMode::Manage, 1) => &modal.field1,
                        (VaultModalMode::Manage, _) => &modal.field2,
                        (_, 0) => &modal.field1,
                        _ => &modal.field2,
                    };
                    let shown = if modal.show_chars {
                        raw.clone()
                    } else {
                        "•".repeat(raw.chars().count())
                    };
                    let disp = if active { format!("{shown}|") } else { shown };
                    draw_text_vcenter(buffer, buf_w, buf_h, rx + 8, ry, rh, rx + rw as i32 - 8, &disp, sub_sz, theme.text_primary, false);
                }
                VaultModalHit::ToggleMask => {
                    fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, (6.0 * s).max(4.0), if hov { theme.hover_bg } else { theme.surface_elevated });
                    stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, (6.0 * s).max(4.0), theme.border_subtle);
                    let lbl = if modal.show_chars { "Hide" } else { "Show" };
                    let lw = measure_text(lbl, sub_sz, false);
                    draw_text_vcenter(buffer, buf_w, buf_h, rx + ((rw as f32 - lw) * 0.5).round() as i32, ry, rh, rx + rw as i32, lbl, sub_sz, theme.text_primary, false);
                }
                VaultModalHit::ToggleStealth => {
                    let cb_sz = (14.0 * s).round() as u32;
                    let cb_y = ry + ((rh.saturating_sub(cb_sz)) / 2) as i32;
                    let on = self.vault.stealth_on_wrong_pw;
                    fill_rounded_rect(
                        buffer,
                        buf_w,
                        buf_h,
                        rx,
                        cb_y,
                        cb_sz,
                        cb_sz,
                        (3.0 * s).max(2.0),
                        if on { theme.accent } else if hov { theme.hover_bg } else { theme.input_bg },
                    );
                    stroke_rounded_rect(
                        buffer,
                        buf_w,
                        buf_h,
                        rx,
                        cb_y,
                        cb_sz,
                        cb_sz,
                        (3.0 * s).max(2.0),
                        if on { theme.accent } else { theme.input_border },
                    );
                    if on {
                        draw_icon(buffer, buf_w, buf_h, UiIcon::Check, rx + 2, cb_y + 2, cb_sz.saturating_sub(4), theme.text_on_accent);
                    }
                    let lbl = "Stealth mode: silently close & hide Today on wrong password";
                    draw_text_vcenter(
                        buffer,
                        buf_w,
                        buf_h,
                        rx + cb_sz as i32 + (8.0 * s).round() as i32,
                        ry,
                        rh,
                        rx + rw as i32,
                        lbl,
                        lbl_sz,
                        theme.text_primary,
                        false,
                    );
                }
                VaultModalHit::Submit => {
                    fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, (6.0 * s).max(4.0), if hov { theme.accent_hover } else { theme.accent });
                    let lbl = match modal.mode {
                        VaultModalMode::Setup => "Set Password",
                        VaultModalMode::Unlock => "Open",
                        VaultModalMode::Manage => "Update",
                        VaultModalMode::ConfirmReset => "Confirm",
                    };
                    let lw = measure_text(lbl, sub_sz, true);
                    draw_text_vcenter(buffer, buf_w, buf_h, rx + ((rw as f32 - lw) * 0.5).round() as i32, ry, rh, rx + rw as i32, lbl, sub_sz, theme.text_on_accent, true);
                }
                VaultModalHit::CancelOrSkip | VaultModalHit::Close => {
                    fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, (6.0 * s).max(4.0), if hov { theme.hover_bg } else { theme.surface_elevated });
                    stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, (6.0 * s).max(4.0), theme.border_subtle);
                    let lbl = if modal.mode == VaultModalMode::Setup { "Skip for Now" } else { "Cancel" };
                    let lw = measure_text(lbl, sub_sz, false);
                    draw_text_vcenter(buffer, buf_w, buf_h, rx + ((rw as f32 - lw) * 0.5).round() as i32, ry, rh, rx + rw as i32, lbl, sub_sz, theme.text_primary, false);
                }
                VaultModalHit::LockNow => {
                    fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, (6.0 * s).max(4.0), if hov { theme.hover_bg } else { theme.surface_elevated });
                    stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, (6.0 * s).max(4.0), theme.border_subtle);
                    let lw = measure_text("Lock Now", sub_sz, false);
                    draw_text_vcenter(buffer, buf_w, buf_h, rx + ((rw as f32 - lw) * 0.5).round() as i32, ry, rh, rx + rw as i32, "Lock Now", sub_sz, theme.text_primary, false);
                }
                VaultModalHit::RequestReset => {
                    fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, (6.0 * s).max(4.0), theme.danger_soft_bg);
                    let lw = measure_text("Reset Vault", sub_sz, false);
                    draw_text_vcenter(buffer, buf_w, buf_h, rx + ((rw as f32 - lw) * 0.5).round() as i32, ry, rh, rx + rw as i32, "Reset Vault", sub_sz, theme.danger, false);
                }
                VaultModalHit::ConfirmResetYes => {
                    fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, (6.0 * s).max(4.0), theme.danger);
                    let lw = measure_text("Delete Vault", sub_sz, true);
                    draw_text_vcenter(buffer, buf_w, buf_h, rx + ((rw as f32 - lw) * 0.5).round() as i32, ry, rh, rx + rw as i32, "Delete Vault", sub_sz, theme.text_on_accent, true);
                }
            }
        }

        if modal.mode == VaultModalMode::Setup {
            draw_text_clipped(
                buffer,
                buf_w,
                buf_h,
                mx + pad,
                my + mh as i32 - (82.0 * s).round() as i32,
                mx + mw as i32 - pad,
                "No password recovery — if forgotten, Today data cannot be opened.",
                (11.5 * s).clamp(11.0, 16.0),
                theme.text_secondary,
                false,
            );
        }
        if let Some(ref msg) = modal.status_msg {
            draw_text_clipped(buffer, buf_w, buf_h, mx + pad, my + mh as i32 - (62.0 * s).round() as i32, mx + mw as i32 - pad, msg, lbl_sz, theme.danger, false);
        }
    }

    pub(super) fn hit_test_vault_modal(&self, mx: f64, my: f64, buf_w: u32, buf_h: u32, sf: f64) -> Option<VaultModalHit> {
        if self.vault.modal.is_none() {
            return None;
        }
        let (_, hits) = self.layout_vault_modal(buf_w, buf_h, sf);
        for (x, y, w, h, hit) in hits {
            if mx >= x as f64 && mx < (x + w as i32) as f64 && my >= y as f64 && my < (y + h as i32) as f64 {
                return Some(hit);
            }
        }
        None
    }

    pub(super) fn handle_vault_modal_click(&mut self, hit: VaultModalHit) {
        match hit {
            VaultModalHit::Field(idx) => {
                if let Some(ref mut m) = self.vault.modal {
                    m.active_field = idx;
                }
            }
            VaultModalHit::ToggleMask => {
                if let Some(ref mut m) = self.vault.modal {
                    m.show_chars = !m.show_chars;
                }
            }
            VaultModalHit::ToggleStealth => {
                self.vault.stealth_on_wrong_pw = !self.vault.stealth_on_wrong_pw;
                self.save_session_to_ini();
            }
            VaultModalHit::Submit => {
                self.submit_vault_modal();
                return;
            }
            VaultModalHit::CancelOrSkip => {
                if let Some(ref m) = self.vault.modal {
                    match m.mode {
                        VaultModalMode::Setup => {
                            self.vault.setup_dismissed = true;
                            self.save_session_to_ini();
                        }
                        VaultModalMode::Unlock => {
                            self.vault.unlocked = false;
                            self.vault.stealth_hidden = true;
                            self.showing_today_tab = false;
                            self.vault_unlock_target_quran = false;
                        }
                        _ => {}
                    }
                }
                self.vault.modal = None;
            }
            VaultModalHit::LockNow => {
                self.vault.modal = None;
                self.lock_vault_now();
                return;
            }
            VaultModalHit::RequestReset => {
                if let Some(ref mut m) = self.vault.modal {
                    m.mode = VaultModalMode::ConfirmReset;
                    m.status_msg = None;
                }
            }
            VaultModalHit::ConfirmResetYes => {
                let p = self.portable_vault_path();
                let _ = std::fs::remove_file(&p);
                let fb = Self::fallback_vault_path();
                let _ = std::fs::remove_file(&fb);
                self.vault.modal = None;
                self.lock_vault_now();
                self.vault.stealth_hidden = false;
                self.status_notice = Some("Vault deleted. Set a new password in Help -> Open Today View / Password...".to_string());
                return;
            }
            VaultModalHit::Close => {
                self.vault.modal = None;
            }
        }
        self.request_redraw();
    }

    pub(super) fn handle_vault_modal_key(&mut self, event: &winit::event::KeyEvent) -> bool {
        use winit::keyboard::{Key, NamedKey};
        let Some(ref mut modal) = self.vault.modal else {
            return false;
        };
        if event.state != winit::event::ElementState::Pressed {
            return true;
        }
        fn active_target(m: &mut VaultModalState) -> &mut String {
            match (m.mode, m.active_field) {
                (VaultModalMode::Manage, 0) => &mut m.current_pw,
                (VaultModalMode::Manage, 1) => &mut m.field1,
                (VaultModalMode::Manage, _) => &mut m.field2,
                (_, 0) => &mut m.field1,
                _ => &mut m.field2,
            }
        }
        if self.cmd_or_ctrl_pressed || self.ctrl_pressed {
            if let Key::Character(ch) = &event.logical_key {
                if ch.eq_ignore_ascii_case("v") {
                    if let Ok(clip) = Self::read_text_from_os_clipboard() {
                        let clean: String = clip.chars().filter(|c| !c.is_control()).collect();
                        if !clean.is_empty() {
                            let target = active_target(modal);
                            let avail = 128usize.saturating_sub(target.len());
                            for c in clean.chars() {
                                if target.len() + c.len_utf8() > target.len().saturating_add(avail) || target.len() >= 128 {
                                    break;
                                }
                                target.push(c);
                            }
                            modal.status_msg = None;
                            self.request_redraw();
                        }
                    }
                    return true;
                }
            }
        }
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                self.handle_vault_modal_click(VaultModalHit::CancelOrSkip);
                return true;
            }
            Key::Named(NamedKey::Enter) => {
                self.submit_vault_modal();
                return true;
            }
            Key::Named(NamedKey::Tab) => {
                match modal.mode {
                    VaultModalMode::Setup => {
                        modal.active_field = if modal.active_field == 0 { 1 } else { 0 };
                        self.request_redraw();
                    }
                    VaultModalMode::Manage => {
                        modal.active_field = (modal.active_field + 1) % 3;
                        self.request_redraw();
                    }
                    _ => {}
                }
                return true;
            }
            Key::Named(NamedKey::Backspace) => {
                active_target(modal).pop();
                modal.status_msg = None;
                self.request_redraw();
                return true;
            }
            _ => {
                if !self.cmd_or_ctrl_pressed && !self.ctrl_pressed && !self.alt_pressed {
                    if let Some(txt) = &event.text {
                        let clean: String = txt.chars().filter(|c| !c.is_control()).collect();
                        if !clean.is_empty() {
                            let target = active_target(modal);
                            if target.len() < 128 {
                                target.push_str(&clean);
                            }
                            modal.status_msg = None;
                            self.request_redraw();
                            return true;
                        }
                    }
                }
            }
        }
        true
    }
}
