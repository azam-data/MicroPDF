//! Today View modal dialogs: Prayer Location & Mazhab Settings, Log Finished Book (R4),
//! and Full-Screen Task Details Modal.

use super::home_page::{
    draw_centered_label, draw_editable_multiline, draw_editable_singleline, draw_scrollbar,
    hit_test_multiline_cursor, hit_test_singleline_cursor, hsv_to_rgb_u32, move_cursor_vertical,
    parse_ymd, pt_in, today_card_bg_color, TODAY_CARD_NAMES,
};
use super::state::{
    CardColorsModalHit, HydrationModalHit, MarkFinishedHit, PdfViewerApp, PrayerModalHit,
    TodoModalField, TodoModalHit, TodoModalState,
};
use super::ui_draw::{
    blend_pixel, draw_icon, draw_star_icon, draw_text, draw_text_clipped, draw_text_vcenter,
    fill_rounded_rect, fill_rounded_rect_alpha, measure_text, stroke_rounded_rect,
    truncate_ellipsis, FontFamily, TextStyle, UiIcon,
};
use crate::prayer_times::{
    cities_for_country, format_tz_offset, format_ymd, local_now_civil, unique_countries,
};
use crate::vault::{
    add_days_ymd, parse_ymd_strict, CalcMethod, FinishedEpub, Mazhab, TodoItem, TodoPriority,
    TodoRecurrence, TodoSubtask,
};

impl<'a> PdfViewerApp<'a> {
    // --- Prayer Location & Mazhab Modal ---

    const PRAYER_DD_MAX_VISIBLE: usize = 7;

    fn layout_prayer_modal(
        &self,
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) -> ((i32, i32, u32, u32), Vec<(i32, i32, u32, u32, PrayerModalHit)>) {
        let s = sf as f32;
        let mw = ((470.0 * s).round() as u32).min(buf_w.saturating_sub(32));
        let mh = (344.0 * s).round() as u32;
        let mx = ((buf_w.saturating_sub(mw)) / 2) as i32;
        let my = ((buf_h.saturating_sub(mh)) / 2) as i32;
        let pad = (20.0 * s).round() as i32;
        let arrow_w = (28.0 * s).round() as u32;
        let row_h = (28.0 * s).round() as u32;

        let mut hits = Vec::new();
        let y_country = my + (54.0 * s).round() as i32;
        let y_city = y_country + (40.0 * s).round() as i32;
        let y_mazhab = y_city + (44.0 * s).round() as i32;
        let y_method = y_mazhab + (42.0 * s).round() as i32;
        let y_dst = y_method + (38.0 * s).round() as i32;

        let right_edge = mx + mw as i32 - pad;
        let dd_x = mx + pad + (84.0 * s).round() as i32;
        let dd_w = (right_edge - dd_x).max(140) as u32;

        // Open dropdown popup items are pushed FIRST so hit-testing gives them top z-order.
        if let Some(ref pm) = self.today.prayer_modal {
            if let Some(which) = pm.open_dropdown {
                let countries = unique_countries();
                let item_count = if which == 0 {
                    countries.len()
                } else {
                    let country = countries[pm.country_idx % countries.len()];
                    cities_for_country(country).len()
                };
                let visible = item_count.min(Self::PRAYER_DD_MAX_VISIBLE);
                let max_scroll = item_count.saturating_sub(visible);
                let scroll = pm.dropdown_scroll.min(max_scroll);
                let item_h = (25.0 * s).round() as u32;
                let anchor_y = if which == 0 { y_country } else { y_city } + row_h as i32 + 2;
                for vi in 0..visible {
                    let idx = scroll + vi;
                    let iy = anchor_y + (vi as i32) * (item_h as i32);
                    let hit = if which == 0 {
                        PrayerModalHit::SelectCountry(idx)
                    } else {
                        PrayerModalHit::SelectCity(idx)
                    };
                    hits.push((dd_x, iy, dd_w, item_h, hit));
                }
            }
        }

        hits.push((dd_x, y_country, dd_w, row_h, PrayerModalHit::CountryDropdown));
        hits.push((dd_x, y_city, dd_w, row_h, PrayerModalHit::CityDropdown));

        let mz_w = ((mw as i32 - pad * 2 - 8) / 2).max(100) as u32;
        hits.push((mx + pad, y_mazhab, mz_w, row_h, PrayerModalHit::MazhabShafi));
        hits.push((mx + pad + mz_w as i32 + 8, y_mazhab, mz_w, row_h, PrayerModalHit::MazhabHanafi));

        hits.push((right_edge - arrow_w as i32 * 2 - 6, y_method, arrow_w, row_h, PrayerModalHit::MethodPrev));
        hits.push((right_edge - arrow_w as i32, y_method, arrow_w, row_h, PrayerModalHit::MethodNext));

        let dst_w = (mw as i32 - pad * 2).max(120) as u32;
        hits.push((mx + pad, y_dst, dst_w, row_h, PrayerModalHit::ToggleDst));

        let btn_y = my + mh as i32 - pad - (30.0 * s).round() as i32;
        hits.push((mx + pad, btn_y, (90.0 * s).round() as u32, (30.0 * s).round() as u32, PrayerModalHit::Close));
        hits.push((right_edge - (100.0 * s).round() as i32, btn_y, (100.0 * s).round() as u32, (30.0 * s).round() as u32, PrayerModalHit::Save));

        ((mx, my, mw, mh), hits)
    }

    #[inline(never)]
    pub(super) fn draw_prayer_modal(&self, buffer: &mut [u32], buf_w: u32, buf_h: u32, sf: f64) {
        let Some(ref pm) = self.today.prayer_modal else {
            return;
        };
        let theme = self.ui_theme();
        let s = sf as f32;
        let scrim_rgb = (theme.modal_scrim.0 << 16) | (theme.modal_scrim.1 << 8) | theme.modal_scrim.2;
        fill_rounded_rect_alpha(buffer, buf_w, buf_h, 0, 0, buf_w, buf_h, 0.0, scrim_rgb, theme.modal_scrim.3);
        let ((mx, my, mw, mh), hits) = self.layout_prayer_modal(buf_w, buf_h, sf);
        let rad = (12.0 * s).clamp(8.0, 16.0);
        fill_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, rad, theme.surface_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, rad, theme.border_subtle);

        let pad = (20.0 * s).round() as i32;
        let row_h = (28.0 * s).round() as u32;
        let sub_sz = (11.5 * s).clamp(10.0, 20.0);
        draw_text_clipped(buffer, buf_w, buf_h, mx + pad, my + (16.0 * s).round() as i32, mx + mw as i32 - pad, "Prayer Location & Mazhab", (15.0 * s).clamp(12.0, 24.0), theme.text_primary, true);

        let countries = unique_countries();
        let country = countries[pm.country_idx % countries.len()];
        let cities = cities_for_country(country);
        let preset = cities[pm.city_idx % cities.len()];

        let y_country = my + (54.0 * s).round() as i32;
        let y_city = y_country + (40.0 * s).round() as i32;
        let y_mazhab = y_city + (44.0 * s).round() as i32;
        let y_method = y_mazhab + (42.0 * s).round() as i32;
        let y_dst = y_method + (38.0 * s).round() as i32;

        draw_text_vcenter(buffer, buf_w, buf_h, mx + pad, y_country, row_h, mx + pad + (80.0 * s).round() as i32, "Country", sub_sz, theme.text_secondary, true);
        draw_text_vcenter(buffer, buf_w, buf_h, mx + pad, y_city, row_h, mx + pad + (80.0 * s).round() as i32, "City", sub_sz, theme.text_secondary, true);
        draw_text_vcenter(buffer, buf_w, buf_h, mx + pad, y_method, row_h, mx + mw as i32 - pad - (72.0 * s).round() as i32, &format!("Method: {}", pm.method.label()), sub_sz, theme.text_primary, false);

        let dst_on = crate::prayer_times::effective_dst_active(preset.tz_offset_min, pm.dst_mode);
        let eff_tz = preset.tz_offset_min + if dst_on { 60 } else { 0 };
        let confirm = format!(
            "Location: {}, {} ({:.2}°, {:.2}° · {}{})",
            preset.city,
            preset.country,
            preset.lat,
            preset.lon,
            format_tz_offset(eff_tz),
            if dst_on { " DST" } else { "" },
        );
        draw_text_clipped(buffer, buf_w, buf_h, mx + pad, y_dst + (36.0 * s).round() as i32, mx + mw as i32 - pad, &confirm, (10.5 * s).max(9.5), theme.accent, true);

        let ic_sz = (12.0 * s).round() as u32;
        for &(rx, ry, rw, rh, hit) in &hits {
            if matches!(hit, PrayerModalHit::SelectCountry(_) | PrayerModalHit::SelectCity(_)) {
                continue; // Drawn last on top of modal
            }
            match hit {
                PrayerModalHit::CountryDropdown | PrayerModalHit::CityDropdown => {
                    let is_open = (hit == PrayerModalHit::CountryDropdown && pm.open_dropdown == Some(0))
                        || (hit == PrayerModalHit::CityDropdown && pm.open_dropdown == Some(1));
                    fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0 * s, theme.surface_elevated);
                    stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0 * s, if is_open { theme.accent } else { theme.border_subtle });
                    let val_txt = if hit == PrayerModalHit::CountryDropdown { country } else { preset.city };
                    draw_text_vcenter(buffer, buf_w, buf_h, rx + (10.0 * s).round() as i32, ry, rh, rx + rw as i32 - (26.0 * s).round() as i32, val_txt, sub_sz, theme.text_primary, true);
                    draw_icon(buffer, buf_w, buf_h, UiIcon::ChevronDown, rx + rw as i32 - (18.0 * s).round() as i32, ry + ((rh - ic_sz) / 2) as i32, ic_sz, theme.text_secondary);
                }
                PrayerModalHit::MethodPrev => {
                    fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0, theme.surface_elevated);
                    stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0, theme.border_subtle);
                    draw_icon(buffer, buf_w, buf_h, UiIcon::ChevronLeft, rx + ((rw - ic_sz) / 2) as i32, ry + ((rh - ic_sz) / 2) as i32, ic_sz, theme.text_primary);
                }
                PrayerModalHit::MethodNext => {
                    fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0, theme.surface_elevated);
                    stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0, theme.border_subtle);
                    draw_icon(buffer, buf_w, buf_h, UiIcon::ChevronRight, rx + ((rw - ic_sz) / 2) as i32, ry + ((rh - ic_sz) / 2) as i32, ic_sz, theme.text_primary);
                }
                _ => {
                    let active = matches!(
                        (hit, pm.mazhab),
                        (PrayerModalHit::MazhabShafi, Mazhab::Shafi) | (PrayerModalHit::MazhabHanafi, Mazhab::Hanafi)
                    ) || (hit == PrayerModalHit::ToggleDst && dst_on);
                    let is_save = hit == PrayerModalHit::Save;
                    let bg = if is_save || active { theme.accent } else { theme.surface_elevated };
                    let fg = if is_save || active { theme.text_on_accent } else { theme.text_primary };
                    fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0, bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0, if is_save || active { theme.accent } else { theme.border_subtle });
                    let lbl = match hit {
                        PrayerModalHit::MazhabShafi => "Shafi / Standard",
                        PrayerModalHit::MazhabHanafi => "Hanafi",
                        PrayerModalHit::ToggleDst => match pm.dst_mode {
                            crate::vault::DstMode::Auto => {
                                if dst_on {
                                    "Daylight Saving: Auto (OS · +1h)"
                                } else {
                                    "Daylight Saving: Auto (OS · OFF)"
                                }
                            }
                            crate::vault::DstMode::On => "Daylight Saving: Manual ON (+1h)",
                            crate::vault::DstMode::Off => "Daylight Saving: Manual OFF",
                        },
                        PrayerModalHit::Save => "Save",
                        _ => "Cancel",
                    };
                    draw_centered_label(buffer, buf_w, buf_h, rx, ry, rw, rh, lbl, sub_sz, fg, is_save || active);
                }
            }
        }

        // Floating Country / City dropdown overlay (rendered last on top)
        if let Some(which) = pm.open_dropdown {
            self.draw_prayer_dropdown_overlay(
                buffer,
                buf_w,
                buf_h,
                sf,
                &hits,
                which,
                &countries,
                &cities,
                pm.country_idx,
                pm.city_idx,
                pm.dropdown_scroll,
                sub_sz,
            );
        }
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn draw_prayer_dropdown_overlay(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        sf: f64,
        hits: &[(i32, i32, u32, u32, PrayerModalHit)],
        which: u8,
        countries: &[&str],
        cities: &[&crate::prayer_times::CityPreset],
        country_idx: usize,
        city_idx: usize,
        dropdown_scroll: usize,
        sub_sz: f32,
    ) {
        let theme = self.ui_theme();
        let s = sf as f32;
        let mut first: Option<(i32, i32, u32, u32)> = None;
        let mut last_bottom: i32 = 0;
        for &(rx, ry, rw, rh, hit) in hits {
            if matches!(hit, PrayerModalHit::SelectCountry(_) | PrayerModalHit::SelectCity(_)) {
                if first.is_none() {
                    first = Some((rx, ry, rw, rh));
                }
                last_bottom = ry + rh as i32;
            }
        }
        let Some((fx, fy, fw, fh)) = first else {
            return;
        };
        let pop_x = fx;
        let pop_y = fy - 2;
        let pop_w = fw;
        let pop_h = (last_bottom - pop_y + 2).max(24) as u32;
        fill_rounded_rect(buffer, buf_w, buf_h, pop_x, pop_y, pop_w, pop_h, 8.0 * s, theme.surface_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, pop_x, pop_y, pop_w, pop_h, 8.0 * s, theme.accent);

        let total_items = if which == 0 { countries.len() } else { cities.len() };
        let sb_w = if total_items > Self::PRAYER_DD_MAX_VISIBLE { (10.0 * s).round() as i32 } else { 0 };
        let sel_idx = if which == 0 {
            country_idx % countries.len().max(1)
        } else {
            city_idx % cities.len().max(1)
        };

        for &(rx, ry, rw, rh, hit) in hits {
            let idx = match hit {
                PrayerModalHit::SelectCountry(i) | PrayerModalHit::SelectCity(i) => i,
                _ => continue,
            };
            let lbl = if which == 0 {
                countries.get(idx).copied().unwrap_or("")
            } else {
                cities.get(idx).map(|c| c.city).unwrap_or("")
            };
            let is_sel = idx == sel_idx;
            let is_hov = pt_in(self.cursor_pos.0, self.cursor_pos.1, rx, ry, rw, rh);
            if is_sel || is_hov {
                fill_rounded_rect(
                    buffer,
                    buf_w,
                    buf_h,
                    rx + 3,
                    ry + 1,
                    rw.saturating_sub((6 + sb_w) as u32),
                    rh.saturating_sub(2),
                    5.0 * s,
                    if is_sel { theme.accent_soft_bg } else { theme.surface_elevated },
                );
            }
            draw_text_vcenter(
                buffer,
                buf_w,
                buf_h,
                rx + (10.0 * s).round() as i32,
                ry,
                rh,
                rx + rw as i32 - sb_w - 6,
                lbl,
                sub_sz,
                if is_sel { theme.accent } else { theme.text_primary },
                is_sel,
            );
        }

        if total_items > Self::PRAYER_DD_MAX_VISIBLE {
            let item_h = fh as f32;
            draw_scrollbar(
                buffer,
                buf_w,
                buf_h,
                pop_x + 2,
                pop_y + 3,
                pop_w.saturating_sub(4),
                pop_h.saturating_sub(6),
                dropdown_scroll as f32 * item_h,
                total_items as f32 * item_h,
                theme.surface_elevated,
                theme.text_secondary,
            );
        }
    }

    pub(super) fn hit_test_prayer_modal(&self, mx: f64, my: f64, buf_w: u32, buf_h: u32, sf: f64) -> Option<PrayerModalHit> {
        if self.today.prayer_modal.is_none() {
            return None;
        }
        let ((card_x, card_y, card_w, card_h), hits) = self.layout_prayer_modal(buf_w, buf_h, sf);
        if let Some(hit) = hits.into_iter().find_map(|(x, y, w, h, hit)| {
            if pt_in(mx, my, x, y, w, h) { Some(hit) } else { None }
        }) {
            return Some(hit);
        }
        if pt_in(mx, my, card_x, card_y, card_w, card_h) {
            Some(PrayerModalHit::InsideModal)
        } else {
            None
        }
    }

    pub(super) fn handle_prayer_modal_click(&mut self, hit: PrayerModalHit) {
        let Some(ref mut pm) = self.today.prayer_modal else {
            return;
        };
        let countries = unique_countries();
        match hit {
            PrayerModalHit::InsideModal => {
                pm.open_dropdown = None;
            }
            PrayerModalHit::CountryDropdown => {
                if pm.open_dropdown == Some(0) {
                    pm.open_dropdown = None;
                } else {
                    pm.open_dropdown = Some(0);
                    let max_scroll = countries.len().saturating_sub(Self::PRAYER_DD_MAX_VISIBLE);
                    pm.dropdown_scroll = pm.country_idx.saturating_sub(2).min(max_scroll);
                }
            }
            PrayerModalHit::CityDropdown => {
                if pm.open_dropdown == Some(1) {
                    pm.open_dropdown = None;
                } else {
                    let country = countries[pm.country_idx % countries.len()];
                    let cities = cities_for_country(country);
                    pm.open_dropdown = Some(1);
                    let max_scroll = cities.len().saturating_sub(Self::PRAYER_DD_MAX_VISIBLE);
                    pm.dropdown_scroll = pm.city_idx.saturating_sub(2).min(max_scroll);
                }
            }
            PrayerModalHit::SelectCountry(idx) => {
                if idx < countries.len() {
                    pm.country_idx = idx;
                    pm.city_idx = 0;
                    pm.method = cities_for_country(countries[pm.country_idx])[0].default_method;
                }
                pm.open_dropdown = None;
            }
            PrayerModalHit::SelectCity(idx) => {
                let cities = cities_for_country(countries[pm.country_idx % countries.len()]);
                if idx < cities.len() {
                    pm.city_idx = idx;
                }
                pm.open_dropdown = None;
            }
            PrayerModalHit::MazhabShafi => {
                pm.open_dropdown = None;
                pm.mazhab = Mazhab::Shafi;
            }
            PrayerModalHit::MazhabHanafi => {
                pm.open_dropdown = None;
                pm.mazhab = Mazhab::Hanafi;
            }
            PrayerModalHit::MethodPrev => {
                pm.open_dropdown = None;
                let idx = CalcMethod::ALL.iter().position(|&m| m == pm.method).unwrap_or(0);
                pm.method = CalcMethod::ALL[if idx == 0 { CalcMethod::ALL.len() - 1 } else { idx - 1 }];
            }
            PrayerModalHit::MethodNext => {
                pm.open_dropdown = None;
                let idx = CalcMethod::ALL.iter().position(|&m| m == pm.method).unwrap_or(0);
                pm.method = CalcMethod::ALL[(idx + 1) % CalcMethod::ALL.len()];
            }
            PrayerModalHit::ToggleDst => {
                pm.open_dropdown = None;
                pm.dst_mode = pm.dst_mode.next();
            }
            PrayerModalHit::Save => {
                let cities = cities_for_country(countries[pm.country_idx % countries.len()]);
                let preset = cities[pm.city_idx % cities.len()];
                self.vault.data.prayer.country = preset.country.to_string();
                self.vault.data.prayer.city = preset.city.to_string();
                self.vault.data.prayer.lat = preset.lat;
                self.vault.data.prayer.lon = preset.lon;
                self.vault.data.prayer.tz_offset_min = preset.tz_offset_min;
                self.vault.data.prayer.dst_mode = pm.dst_mode;
                self.vault.data.prayer.mazhab = pm.mazhab;
                self.vault.data.prayer.method = pm.method;
                self.today.prayer_modal = None;
                self.save_vault();
                self.request_redraw();
                return;
            }
            PrayerModalHit::Close => {
                self.today.prayer_modal = None;
            }
        }
        self.request_redraw();
    }

    pub(super) fn handle_prayer_modal_wheel(&mut self, dy: f32) -> bool {
        let Some(ref mut pm) = self.today.prayer_modal else {
            return false;
        };
        if let Some(which) = pm.open_dropdown {
            let countries = unique_countries();
            let total = if which == 0 {
                countries.len()
            } else {
                cities_for_country(countries[pm.country_idx % countries.len()]).len()
            };
            let max_scroll = total.saturating_sub(Self::PRAYER_DD_MAX_VISIBLE);
            let step = if dy < 0.0 { 2isize } else if dy > 0.0 { -2isize } else { 0 };
            pm.dropdown_scroll = (pm.dropdown_scroll as isize + step).clamp(0, max_scroll as isize) as usize;
            self.request_redraw();
        }
        true
    }

    pub(super) fn handle_prayer_modal_key(&mut self, event: &winit::event::KeyEvent) -> bool {
        if self.today.prayer_modal.is_none() {
            return false;
        }
        if event.state != winit::event::ElementState::Pressed {
            return true;
        }
        use winit::keyboard::{Key, NamedKey};
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                if let Some(ref mut pm) = self.today.prayer_modal {
                    if pm.open_dropdown.is_some() {
                        pm.open_dropdown = None;
                        self.request_redraw();
                        return true;
                    }
                }
                self.today.prayer_modal = None;
                self.request_redraw();
            }
            Key::Named(NamedKey::ArrowDown) => {
                let _ = self.handle_prayer_modal_wheel(-1.0);
            }
            Key::Named(NamedKey::ArrowUp) => {
                let _ = self.handle_prayer_modal_wheel(1.0);
            }
            _ => {}
        }
        true
    }

    // --- Hydration Daily Goal Settings Modal ---

    fn layout_hydration_modal(
        &self,
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) -> ((i32, i32, u32, u32), Vec<(i32, i32, u32, u32, HydrationModalHit)>) {
        let s = sf as f32;
        let mw = ((340.0 * s).round() as u32).min(buf_w.saturating_sub(32));
        let mh = (224.0 * s).round() as u32;
        let mx = ((buf_w.saturating_sub(mw)) / 2) as i32;
        let my = ((buf_h.saturating_sub(mh)) / 2) as i32;
        let pad = (20.0 * s).round() as i32;
        let mut hits = Vec::new();

        // Stepper row: [-] [ 8 glasses ] [+]
        let step_y = my + (64.0 * s).round() as i32;
        let step_h = (36.0 * s).round() as u32;
        let btn_w = (44.0 * s).round() as u32;
        let inner_w = mw.saturating_sub((pad * 2) as u32);
        hits.push((mx + pad, step_y, btn_w, step_h, HydrationModalHit::Minus));
        hits.push((
            mx + pad + inner_w as i32 - btn_w as i32,
            step_y,
            btn_w,
            step_h,
            HydrationModalHit::Plus,
        ));

        // Quick preset pills: 6, 8, 10, 12, 16
        let presets: [u8; 5] = [6, 8, 10, 12, 16];
        let py = step_y + step_h as i32 + (14.0 * s).round() as i32;
        let ph = (28.0 * s).round() as u32;
        let pgap = (6.0 * s).round() as i32;
        let pw = (inner_w.saturating_sub((pgap * 4) as u32) / 5).max(32);
        for (i, &val) in presets.iter().enumerate() {
            let px = mx + pad + (i as i32) * (pw as i32 + pgap);
            hits.push((px, py, pw, ph, HydrationModalHit::Preset(val)));
        }

        // Bottom actions: Cancel / Save
        let by = my + mh as i32 - pad - (30.0 * s).round() as i32;
        let bh = (30.0 * s).round() as u32;
        let save_w = (88.0 * s).round() as u32;
        let cancel_w = (76.0 * s).round() as u32;
        hits.push((
            mx + mw as i32 - pad - save_w as i32,
            by,
            save_w,
            bh,
            HydrationModalHit::Save,
        ));
        hits.push((
            mx + mw as i32 - pad - save_w as i32 - (8.0 * s).round() as i32 - cancel_w as i32,
            by,
            cancel_w,
            bh,
            HydrationModalHit::Cancel,
        ));

        ((mx, my, mw, mh), hits)
    }

    pub(super) fn draw_hydration_modal(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) {
        let Some(ref hm) = self.today.hydration_modal else {
            return;
        };
        let theme = self.ui_theme();
        let s = sf as f32;
        let pad = (20.0 * s).round() as i32;
        fill_rounded_rect_alpha(buffer, buf_w, buf_h, 0, 0, buf_w, buf_h, 0.0, 0x0000_0000, 128);

        let ((mx, my, mw, mh), hits) = self.layout_hydration_modal(buf_w, buf_h, sf);
        fill_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, 12.0 * s, theme.surface_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, 12.0 * s, theme.border_subtle);

        draw_text_clipped(
            buffer,
            buf_w,
            buf_h,
            mx + pad,
            my + (16.0 * s).round() as i32,
            mx + mw as i32 - pad,
            "Hydration Daily Goal",
            (15.0 * s).max(13.0),
            theme.text_primary,
            true,
        );
        draw_text_clipped(
            buffer,
            buf_w,
            buf_h,
            mx + pad,
            my + (37.0 * s).round() as i32,
            mx + mw as i32 - pad,
            "Set target glasses per day (1–24)",
            (11.0 * s).max(10.0),
            theme.text_muted,
            false,
        );

        let accent_water = 0x000E_A5E9;
        let step_y = my + (64.0 * s).round() as i32;
        let step_h = (36.0 * s).round() as u32;
        let btn_w = (44.0 * s).round() as u32;
        let val_x = mx + pad + btn_w as i32 + (8.0 * s).round() as i32;
        let val_w = mw
            .saturating_sub((pad * 2) as u32)
            .saturating_sub(btn_w * 2 + (16.0 * s).round() as u32);
        fill_rounded_rect(buffer, buf_w, buf_h, val_x, step_y, val_w, step_h, 8.0 * s, theme.canvas_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, val_x, step_y, val_w, step_h, 8.0 * s, theme.border_subtle);
        let goal_lbl = if hm.goal == 1 {
            "1 glass / day".to_string()
        } else {
            format!("{} glasses / day", hm.goal)
        };
        draw_centered_label(
            buffer,
            buf_w,
            buf_h,
            val_x,
            step_y,
            val_w,
            step_h,
            &goal_lbl,
            (14.0 * s).max(12.0),
            theme.text_primary,
            true,
        );

        for &(hx, hy, hw, hh, hit) in &hits {
            match hit {
                HydrationModalHit::Minus => {
                    fill_rounded_rect(buffer, buf_w, buf_h, hx, hy, hw, hh, 8.0 * s, theme.hover_bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, hx, hy, hw, hh, 8.0 * s, theme.border_subtle);
                    draw_centered_label(buffer, buf_w, buf_h, hx, hy, hw, hh, "-", (17.0 * s).max(14.0), theme.text_primary, true);
                }
                HydrationModalHit::Plus => {
                    fill_rounded_rect(buffer, buf_w, buf_h, hx, hy, hw, hh, 8.0 * s, theme.hover_bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, hx, hy, hw, hh, 8.0 * s, theme.border_subtle);
                    draw_centered_label(buffer, buf_w, buf_h, hx, hy, hw, hh, "+", (17.0 * s).max(14.0), theme.text_primary, true);
                }
                HydrationModalHit::Preset(v) => {
                    let active = hm.goal == v;
                    fill_rounded_rect(
                        buffer,
                        buf_w,
                        buf_h,
                        hx,
                        hy,
                        hw,
                        hh,
                        6.0 * s,
                        if active { accent_water } else { theme.hover_bg },
                    );
                    if !active {
                        stroke_rounded_rect(buffer, buf_w, buf_h, hx, hy, hw, hh, 6.0 * s, theme.border_subtle);
                    }
                    let lbl = format!("{v}");
                    draw_centered_label(
                        buffer,
                        buf_w,
                        buf_h,
                        hx,
                        hy,
                        hw,
                        hh,
                        &lbl,
                        (11.5 * s).max(10.0),
                        if active { 0x00FF_FFFF } else { theme.text_primary },
                        active,
                    );
                }
                HydrationModalHit::Save => {
                    fill_rounded_rect(buffer, buf_w, buf_h, hx, hy, hw, hh, 7.0 * s, accent_water);
                    draw_centered_label(buffer, buf_w, buf_h, hx, hy, hw, hh, "Save", (12.0 * s).max(10.5), 0x00FF_FFFF, true);
                }
                HydrationModalHit::Cancel => {
                    fill_rounded_rect(buffer, buf_w, buf_h, hx, hy, hw, hh, 7.0 * s, theme.hover_bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, hx, hy, hw, hh, 7.0 * s, theme.border_subtle);
                    draw_centered_label(buffer, buf_w, buf_h, hx, hy, hw, hh, "Cancel", (12.0 * s).max(10.5), theme.text_primary, false);
                }
                HydrationModalHit::InsideModal => {}
            }
        }
    }

    pub(super) fn hit_test_hydration_modal(
        &self,
        mx: f64,
        my: f64,
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) -> Option<HydrationModalHit> {
        if self.today.hydration_modal.is_none() {
            return None;
        }
        let ((card_x, card_y, card_w, card_h), hits) = self.layout_hydration_modal(buf_w, buf_h, sf);
        for &(x, y, w, h, hit) in &hits {
            if pt_in(mx, my, x, y, w, h) {
                return Some(hit);
            }
        }
        if pt_in(mx, my, card_x, card_y, card_w, card_h) {
            return Some(HydrationModalHit::InsideModal);
        }
        None
    }

    pub(super) fn handle_hydration_modal_click(&mut self, hit: HydrationModalHit) {
        if matches!(hit, HydrationModalHit::InsideModal) {
            return;
        }
        let Some(ref mut hm) = self.today.hydration_modal else {
            return;
        };
        match hit {
            HydrationModalHit::Minus => {
                hm.goal = hm.goal.saturating_sub(1).max(1);
            }
            HydrationModalHit::Plus => {
                hm.goal = (hm.goal + 1).min(24);
            }
            HydrationModalHit::Preset(v) => {
                hm.goal = v.clamp(1, 24);
            }
            HydrationModalHit::Save => {
                let goal = hm.goal.clamp(1, 24);
                self.vault.data.water_goal = goal;
                self.today.hydration_modal = None;
                self.save_vault();
                self.status_notice = Some(format!("Hydration daily goal set to {goal} glasses"));
                self.request_redraw();
                return;
            }
            HydrationModalHit::Cancel | HydrationModalHit::InsideModal => {
                self.today.hydration_modal = None;
            }
        }
        self.request_redraw();
    }

    pub(super) fn handle_hydration_modal_key(&mut self, event: &winit::event::KeyEvent) -> bool {
        if self.today.hydration_modal.is_none() {
            return false;
        }
        if event.state != winit::event::ElementState::Pressed {
            return true;
        }
        use winit::keyboard::{Key, NamedKey};
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                self.today.hydration_modal = None;
                self.request_redraw();
            }
            Key::Named(NamedKey::Enter) => {
                self.handle_hydration_modal_click(HydrationModalHit::Save);
            }
            Key::Named(NamedKey::ArrowLeft | NamedKey::ArrowDown) => {
                self.handle_hydration_modal_click(HydrationModalHit::Minus);
            }
            Key::Named(NamedKey::ArrowRight | NamedKey::ArrowUp) => {
                self.handle_hydration_modal_click(HydrationModalHit::Plus);
            }
            _ => {}
        }
        true
    }

    // --- Today Card Background Colors Modal (9-Card Picker + CPU HSV Color Wheel) ---

    fn layout_card_colors_modal(
        &self,
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) -> (
        (i32, i32, u32, u32),
        (i32, i32, u32),
        Vec<(i32, i32, u32, u32, CardColorsModalHit)>,
    ) {
        let s = sf as f32;
        let mw = ((540.0 * s).round() as u32).min(buf_w.saturating_sub(32));
        let mh = ((412.0 * s).round() as u32).min(buf_h.saturating_sub(32));
        let mx = ((buf_w.saturating_sub(mw)) / 2) as i32;
        let my = ((buf_h.saturating_sub(mh)) / 2) as i32;
        let pad = (20.0 * s).round() as i32;

        let mut hits = Vec::with_capacity(16);
        let list_x = mx + pad;
        let list_y = my + (64.0 * s).round() as i32;
        let list_w = ((188.0 * s).round() as u32).min(mw.saturating_sub((pad * 2 + 180) as u32).max(120));
        let row_h = (28.0 * s).round() as u32;
        let row_gap = (4.0 * s).round() as i32;
        for idx in 0..9usize {
            let ry = list_y + (idx as i32) * (row_h as i32 + row_gap);
            hits.push((list_x, ry, list_w, row_h, CardColorsModalHit::SelectCard(idx)));
        }

        let right_x = list_x + list_w as i32 + (18.0 * s).round() as i32;
        let right_w = (mx + mw as i32 - pad - right_x).max(140) as u32;
        let wheel_d = ((184.0 * s).round() as u32).min(right_w.saturating_sub(12)).max(110);
        let wheel_x = right_x + ((right_w.saturating_sub(wheel_d)) / 2) as i32;
        let wheel_y = list_y + (6.0 * s).round() as i32;
        hits.push((wheel_x, wheel_y, wheel_d, wheel_d, CardColorsModalHit::Wheel));

        let btn_h = (30.0 * s).round() as u32;
        let btn_y = my + mh as i32 - pad - btn_h as i32;
        let rst_card_w = (118.0 * s).round() as u32;
        let rst_all_w = (100.0 * s).round() as u32;
        let done_w = (88.0 * s).round() as u32;
        hits.push((mx + pad, btn_y, rst_card_w, btn_h, CardColorsModalHit::ResetCard));
        hits.push((
            mx + pad + rst_card_w as i32 + (8.0 * s).round() as i32,
            btn_y,
            rst_all_w,
            btn_h,
            CardColorsModalHit::ResetAll,
        ));
        hits.push((
            mx + mw as i32 - pad - done_w as i32,
            btn_y,
            done_w,
            btn_h,
            CardColorsModalHit::Done,
        ));

        ((mx, my, mw, mh), (wheel_x, wheel_y, wheel_d), hits)
    }

    #[inline(never)]
    pub(super) fn draw_card_colors_modal(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) {
        let Some(ref cm) = self.today.card_colors_modal else {
            return;
        };
        let theme = self.ui_theme();
        let dark = super::theme::DashboardPalette::is_dark(self.reading_filter, self.ui_theme_mode);
        let s = sf as f32;
        let scrim_rgb =
            (theme.modal_scrim.0 << 16) | (theme.modal_scrim.1 << 8) | theme.modal_scrim.2;
        fill_rounded_rect_alpha(
            buffer,
            buf_w,
            buf_h,
            0,
            0,
            buf_w,
            buf_h,
            0.0,
            scrim_rgb,
            theme.modal_scrim.3,
        );

        let ((mx, my, mw, mh), (wx, wy, wd), hits) = self.layout_card_colors_modal(buf_w, buf_h, sf);
        let rad = (12.0 * s).clamp(8.0, 16.0);
        fill_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, rad, theme.surface_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, rad, theme.border_subtle);

        let pad = (20.0 * s).round() as i32;
        let title_sz = (15.5 * s).clamp(13.0, 22.0);
        let sub_sz = (11.0 * s).clamp(9.5, 16.0);
        let row_sz = (11.5 * s).clamp(10.0, 17.0);

        draw_text_clipped(
            buffer,
            buf_w,
            buf_h,
            mx + pad,
            my + (16.0 * s).round() as i32,
            mx + mw as i32 - pad,
            "Today Card Background Colors",
            title_sz,
            theme.text_primary,
            true,
        );
        draw_text_clipped(
            buffer,
            buf_w,
            buf_h,
            mx + pad,
            my + (37.0 * s).round() as i32,
            mx + mw as i32 - pad,
            "Pick any hue — MicroPDF automatically uses a soft pastel tint (adapts to Dark mode).",
            sub_sz,
            theme.text_secondary,
            false,
        );

        // 9-card selector list on left
        let sel_idx = cm.selected_card.min(8);
        for &(rx, ry, rw, rh, hit) in &hits {
            if let CardColorsModalHit::SelectCard(idx) = hit {
                let selected = idx == sel_idx;
                fill_rounded_rect(
                    buffer,
                    buf_w,
                    buf_h,
                    rx,
                    ry,
                    rw,
                    rh,
                    7.0 * s,
                    if selected { theme.accent_soft_bg } else { theme.surface_elevated },
                );
                stroke_rounded_rect(
                    buffer,
                    buf_w,
                    buf_h,
                    rx,
                    ry,
                    rw,
                    rh,
                    7.0 * s,
                    if selected { theme.accent } else { theme.border_subtle },
                );
                let sw_sz = (14.0 * s).round() as u32;
                let sw_x = rx + (8.0 * s).round() as i32;
                let sw_y = ry + ((rh as i32 - sw_sz as i32) / 2);
                let sw_col = today_card_bg_color(
                    self.vault.data.card_tints[idx],
                    if dark { 0x0021_1F1C } else { 0x00FF_FFFF },
                    dark,
                );
                fill_rounded_rect(buffer, buf_w, buf_h, sw_x, sw_y, sw_sz, sw_sz, (sw_sz as f32) * 0.5, sw_col);
                stroke_rounded_rect(buffer, buf_w, buf_h, sw_x, sw_y, sw_sz, sw_sz, (sw_sz as f32) * 0.5, theme.border_subtle);
                draw_text_vcenter(
                    buffer,
                    buf_w,
                    buf_h,
                    sw_x + sw_sz as i32 + (8.0 * s).round() as i32,
                    ry,
                    rh,
                    rx + rw as i32 - 6,
                    TODAY_CARD_NAMES[idx],
                    row_sz,
                    if selected { theme.accent } else { theme.text_primary },
                    selected,
                );
            }
        }

        // CPU-rendered HSV Color Wheel (zero idle RAM when closed)
        let radius = (wd as f32) * 0.5;
        let wcx = wx as f32 + radius;
        let wcy = wy as f32 + radius;
        let y_min = wy.max(0);
        let y_max = (wy + wd as i32).min(buf_h as i32);
        let x_min = wx.max(0);
        let x_max = (wx + wd as i32).min(buf_w as i32);
        for py in y_min..y_max {
            let dy = (py as f32 + 0.5) - wcy;
            let row_off = (py as usize) * (buf_w as usize);
            for px in x_min..x_max {
                let dx = (px as f32 + 0.5) - wcx;
                let dist = (dx * dx + dy * dy).sqrt();
                if dist <= radius {
                    let sat = (dist / radius).min(1.0);
                    let mut hue = dy.atan2(dx).to_degrees();
                    if hue < 0.0 {
                        hue += 360.0;
                    }
                    let col = hsv_to_rgb_u32(hue, sat, 1.0);
                    let edge_alpha = ((radius - dist).clamp(0.0, 1.0) * 255.0).round() as u32;
                    let idx = row_off + px as usize;
                    buffer[idx] = if edge_alpha >= 254 {
                        col
                    } else {
                        blend_pixel(buffer[idx], col, edge_alpha)
                    };
                }
            }
        }
        stroke_rounded_rect(buffer, buf_w, buf_h, wx, wy, wd, wd, radius, theme.border_subtle);

        // Selection cursor dot on wheel
        if let Some((hue, sat_pct)) = self.vault.data.card_tints[sel_idx] {
            let rad_ang = (hue as f32).to_radians();
            let dist = ((sat_pct.min(100) as f32) / 100.0) * (radius - 2.0).max(1.0);
            let kx = (wcx + rad_ang.cos() * dist).round() as i32;
            let ky = (wcy + rad_ang.sin() * dist).round() as i32;
            let kr = (6.0 * s).round().max(4.0) as i32;
            fill_rounded_rect(buffer, buf_w, buf_h, kx - kr, ky - kr, (kr * 2) as u32, (kr * 2) as u32, kr as f32, 0x00FF_FFFF);
            stroke_rounded_rect(buffer, buf_w, buf_h, kx - kr, ky - kr, (kr * 2) as u32, (kr * 2) as u32, kr as f32, 0x0011_1111);
        }

        // Light & Dark live preview boxes under the wheel
        let prev_y = wy + wd as i32 + (14.0 * s).round() as i32;
        let prev_h = (34.0 * s).round() as u32;
        let right_x = mx + pad + ((188.0 * s).round() as i32) + (18.0 * s).round() as i32;
        let right_w = (mx + mw as i32 - pad - right_x).max(120) as u32;
        let p_gap = (8.0 * s).round() as i32;
        let pw_each = ((right_w as i32 - p_gap) / 2).max(56) as u32;
        let cur_tint = self.vault.data.card_tints[sel_idx];
        let light_prev = today_card_bg_color(cur_tint, 0x00FF_FFFF, false);
        let dark_prev = today_card_bg_color(cur_tint, 0x0021_1F1C, true);
        fill_rounded_rect(buffer, buf_w, buf_h, right_x, prev_y, pw_each, prev_h, 8.0 * s, light_prev);
        stroke_rounded_rect(buffer, buf_w, buf_h, right_x, prev_y, pw_each, prev_h, 8.0 * s, theme.border_subtle);
        draw_centered_label(buffer, buf_w, buf_h, right_x, prev_y, pw_each, prev_h, "Light Shade", sub_sz, 0x001C_1917, true);
        let dx2 = right_x + pw_each as i32 + p_gap;
        fill_rounded_rect(buffer, buf_w, buf_h, dx2, prev_y, pw_each, prev_h, 8.0 * s, dark_prev);
        stroke_rounded_rect(buffer, buf_w, buf_h, dx2, prev_y, pw_each, prev_h, 8.0 * s, theme.border_subtle);
        draw_centered_label(buffer, buf_w, buf_h, dx2, prev_y, pw_each, prev_h, "Dark Shade", sub_sz, 0x00F5_F2EB, true);

        draw_centered_label(
            buffer,
            buf_w,
            buf_h,
            right_x,
            prev_y + prev_h as i32 + (8.0 * s).round() as i32,
            right_w,
            (20.0 * s).round() as u32,
            "Click or drag on the wheel to tint",
            (10.0 * s).clamp(9.0, 14.0),
            theme.text_secondary,
            false,
        );

        // Footer buttons
        for &(rx, ry, rw, rh, hit) in &hits {
            match hit {
                CardColorsModalHit::ResetCard => {
                    fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 7.0 * s, theme.surface_elevated);
                    stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 7.0 * s, theme.border_subtle);
                    draw_centered_label(buffer, buf_w, buf_h, rx, ry, rw, rh, "Reset Card", row_sz, theme.text_primary, true);
                }
                CardColorsModalHit::ResetAll => {
                    fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 7.0 * s, theme.surface_elevated);
                    stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 7.0 * s, theme.border_subtle);
                    draw_centered_label(buffer, buf_w, buf_h, rx, ry, rw, rh, "Reset All", row_sz, theme.text_primary, true);
                }
                CardColorsModalHit::Done => {
                    fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 7.0 * s, theme.accent);
                    draw_centered_label(buffer, buf_w, buf_h, rx, ry, rw, rh, "Done", row_sz, theme.text_on_accent, true);
                }
                _ => {}
            }
        }
    }

    pub(super) fn hit_test_card_colors_modal(
        &self,
        px: f64,
        py: f64,
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) -> Option<CardColorsModalHit> {
        if self.today.card_colors_modal.is_none() {
            return None;
        }
        let ((card_x, card_y, card_w, card_h), (wx, wy, wd), hits) =
            self.layout_card_colors_modal(buf_w, buf_h, sf);
        let r = wd as f64 * 0.5;
        let dx = px - (wx as f64 + r);
        let dy = py - (wy as f64 + r);
        if dx * dx + dy * dy <= r * r {
            return Some(CardColorsModalHit::Wheel);
        }
        for (rx, ry, rw, rh, hit) in hits {
            if hit != CardColorsModalHit::Wheel && pt_in(px, py, rx, ry, rw, rh) {
                return Some(hit);
            }
        }
        if pt_in(px, py, card_x, card_y, card_w, card_h) {
            Some(CardColorsModalHit::InsideModal)
        } else {
            None
        }
    }

    pub(super) fn update_card_color_from_wheel(
        &mut self,
        px: f64,
        py: f64,
        buf_w: u32,
        buf_h: u32,
        sf: f64,
        save_now: bool,
    ) {
        let Some(sel_idx) = self.today.card_colors_modal.as_ref().map(|m| m.selected_card.min(8))
        else {
            return;
        };
        let (_, (wx, wy, wd), _) = self.layout_card_colors_modal(buf_w, buf_h, sf);
        let r = (wd as f64 * 0.5).max(1.0);
        let dx = px - (wx as f64 + r);
        let dy = py - (wy as f64 + r);
        let dist = (dx * dx + dy * dy).sqrt().min(r);
        let mut hue = dy.atan2(dx).to_degrees();
        if hue < 0.0 {
            hue += 360.0;
        }
        let hue_u16 = (hue.round() as u16) % 360;
        let sat_u8 = ((dist / r) * 100.0).round().clamp(0.0, 100.0) as u8;
        self.vault.data.card_tints[sel_idx] = Some((hue_u16, sat_u8));
        if save_now {
            self.save_vault();
        }
        self.request_redraw();
    }

    pub(super) fn handle_card_colors_modal_click(
        &mut self,
        hit: CardColorsModalHit,
        px: f64,
        py: f64,
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) {
        match hit {
            CardColorsModalHit::SelectCard(idx) => {
                if let Some(ref mut cm) = self.today.card_colors_modal {
                    cm.selected_card = idx.min(8);
                }
                self.request_redraw();
            }
            CardColorsModalHit::Wheel => {
                if let Some(ref mut cm) = self.today.card_colors_modal {
                    cm.dragging_wheel = true;
                }
                self.update_card_color_from_wheel(px, py, buf_w, buf_h, sf, true);
            }
            CardColorsModalHit::ResetCard => {
                if let Some(sel) = self.today.card_colors_modal.as_ref().map(|m| m.selected_card.min(8)) {
                    self.vault.data.card_tints[sel] = None;
                    self.save_vault();
                    self.request_redraw();
                }
            }
            CardColorsModalHit::ResetAll => {
                self.vault.data.card_tints = [None; 9];
                self.save_vault();
                self.request_redraw();
            }
            CardColorsModalHit::Done => {
                self.today.card_colors_modal = None;
                self.request_redraw();
            }
            CardColorsModalHit::InsideModal => {}
        }
    }

    pub(super) fn handle_card_colors_modal_key(&mut self, event: &winit::event::KeyEvent) -> bool {
        if self.today.card_colors_modal.is_none() {
            return false;
        }
        if event.state != winit::event::ElementState::Pressed {
            return true;
        }
        use winit::keyboard::{Key, NamedKey};
        match &event.logical_key {
            Key::Named(NamedKey::Escape | NamedKey::Enter) => {
                self.today.card_colors_modal = None;
                self.request_redraw();
            }
            Key::Named(NamedKey::ArrowUp) => {
                if let Some(ref mut cm) = self.today.card_colors_modal {
                    cm.selected_card = cm.selected_card.saturating_sub(1);
                }
                self.request_redraw();
            }
            Key::Named(NamedKey::ArrowDown) => {
                if let Some(ref mut cm) = self.today.card_colors_modal {
                    cm.selected_card = (cm.selected_card + 1).min(8);
                }
                self.request_redraw();
            }
            _ => {}
        }
        true
    }

    // --- Log Finished Book Modal (7 Editable Fields + Clickable 1-5 Star Rating) ---

    fn layout_mark_finished_modal(
        &self,
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) -> ((i32, i32, u32, u32), Vec<(i32, i32, u32, u32, MarkFinishedHit)>) {
        let s = sf as f32;
        let rail_w = self.format_rail_width_px(sf);
        let avail_w = buf_w.saturating_sub(rail_w);
        let mw = ((480.0 * s).round() as u32).min(avail_w.saturating_sub(32));
        let mh = (348.0 * s).round() as u32;
        let mx = rail_w as i32 + ((avail_w.saturating_sub(mw)) / 2) as i32;
        let my = ((buf_h.saturating_sub(mh)) / 2) as i32;
        let pad = (20.0 * s).round() as i32;
        let inner_w = mw.saturating_sub((pad * 2) as u32);
        let fh = (28.0 * s).round() as u32;
        let gap = (10.0 * s).round() as i32;

        // Row 1: Book Name (full width)
        let y_title = my + (66.0 * s).round() as i32;
        // Row 2: Author + Genre (2 cols)
        let y_ag = my + (124.0 * s).round() as i32;
        let half_w = ((inner_w as i32 - gap) / 2).max(80) as u32;
        // Row 3: Total Pages + Finished Date + Finished Time (3 cols)
        let y_pdt = my + (182.0 * s).round() as i32;
        let third_w = ((inner_w as i32 - gap * 2) / 3).max(60) as u32;
        // Row 4: Clickable 1-5 Stars
        let y_stars = my + (238.0 * s).round() as i32;
        let star_box = (26.0 * s).round() as u32;
        let sx0 = mx + pad + (62.0 * s).round() as i32;
        // Bottom action buttons
        let by = my + mh as i32 - pad - (30.0 * s).round() as i32;

        let mut hits = vec![
            (mx + pad, y_title, inner_w, fh, MarkFinishedHit::TitleField),
            (mx + pad, y_ag, half_w, fh, MarkFinishedHit::AuthorField),
            (mx + pad + half_w as i32 + gap, y_ag, inner_w.saturating_sub(half_w + gap as u32), fh, MarkFinishedHit::GenreField),
            (mx + pad, y_pdt, third_w, fh, MarkFinishedHit::PagesField),
            (mx + pad + third_w as i32 + gap, y_pdt, third_w, fh, MarkFinishedHit::DateField),
            (mx + pad + (third_w as i32 + gap) * 2, y_pdt, inner_w.saturating_sub(third_w * 2 + (gap * 2) as u32), fh, MarkFinishedHit::TimeField),
            (mx + pad, by, (92.0 * s).round() as u32, (30.0 * s).round() as u32, MarkFinishedHit::Cancel),
            (mx + mw as i32 - pad - (116.0 * s).round() as i32, by, (116.0 * s).round() as u32, (30.0 * s).round() as u32, MarkFinishedHit::Save),
        ];
        for si in 1u8..=5 {
            hits.push((sx0 + ((si - 1) as i32) * (star_box as i32 + 2), y_stars - 3, star_box, star_box, MarkFinishedHit::Star(si)));
        }
        ((mx, my, mw, mh), hits)
    }

    #[inline(never)]
    pub(super) fn draw_mark_finished_modal(&self, buffer: &mut [u32], buf_w: u32, buf_h: u32, sf: f64) {
        let Some(ref mf) = self.today.mark_finished_modal else {
            return;
        };
        let theme = self.ui_theme();
        let s = sf as f32;
        let scrim_rgb = (theme.modal_scrim.0 << 16) | (theme.modal_scrim.1 << 8) | theme.modal_scrim.2;
        fill_rounded_rect_alpha(buffer, buf_w, buf_h, 0, 0, buf_w, buf_h, 0.0, scrim_rgb, theme.modal_scrim.3);
        let ((mx, my, mw, mh), hits) = self.layout_mark_finished_modal(buf_w, buf_h, sf);
        fill_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, 12.0, theme.surface_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, 12.0, theme.border_subtle);

        let pad = (20.0 * s).round() as i32;
        let lbl_sz = (10.5 * s).clamp(9.5, 16.0);
        let val_sz = (11.5 * s).clamp(10.0, 18.0);
        draw_text(buffer, buf_w, buf_h, mx + pad, my + (16.0 * s).round() as i32, "Log Finished Book", (15.5 * s).clamp(13.0, 24.0), theme.text_primary, true);
        draw_text_clipped(buffer, buf_w, buf_h, mx + pad, my + (37.0 * s).round() as i32, mx + mw as i32 - pad, "Record a completed book into your encrypted reading logbook.", (10.5 * s).clamp(9.5, 16.0), theme.text_muted, false);

        let draw_field = |buffer: &mut [u32], rx: i32, ry: i32, rw: u32, rh: u32, label: &str, val: &str, placeholder: &str, active: bool| {
            draw_text(buffer, buf_w, buf_h, rx, ry - (16.0 * s).round() as i32, label, lbl_sz, theme.text_muted, true);
            fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0, theme.input_bg);
            stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0, if active { theme.input_focus_border } else { theme.border_subtle });
            let (show, col) = if val.is_empty() && !active {
                (placeholder.to_string(), theme.text_muted)
            } else if active {
                (format!("{val}|"), theme.text_primary)
            } else {
                (val.to_string(), theme.text_primary)
            };
            draw_text_vcenter(buffer, buf_w, buf_h, rx + 8, ry, rh, rx + rw as i32 - 8, &show, val_sz, col, false);
        };

        let y_stars = my + (238.0 * s).round() as i32;
        draw_text(buffer, buf_w, buf_h, mx + pad, y_stars + (3.0 * s).round() as i32, "Rating:", lbl_sz, theme.text_muted, true);

        for (rx, ry, rw, rh, hit) in hits {
            match hit {
                MarkFinishedHit::TitleField => {
                    draw_field(buffer, rx, ry, rw, rh, "Book Name *", &mf.title, "e.g. Clean Architecture", mf.active_field == 0);
                }
                MarkFinishedHit::AuthorField => {
                    draw_field(buffer, rx, ry, rw, rh, "Author", &mf.author, "e.g. Robert C. Martin", mf.active_field == 1);
                }
                MarkFinishedHit::GenreField => {
                    draw_field(buffer, rx, ry, rw, rh, "Genre", &mf.genre, "e.g. Engineering, Fiction", mf.active_field == 2);
                }
                MarkFinishedHit::PagesField => {
                    draw_field(buffer, rx, ry, rw, rh, "Total Pages", &mf.pages, "e.g. 320", mf.active_field == 3);
                }
                MarkFinishedHit::DateField => {
                    draw_field(buffer, rx, ry, rw, rh, "Finished Date", &mf.finish_date, "YYYY-MM-DD", mf.active_field == 4);
                }
                MarkFinishedHit::TimeField => {
                    draw_field(buffer, rx, ry, rw, rh, "Finished Time", &mf.finish_time, "HH:MM", mf.active_field == 5);
                }
                MarkFinishedHit::Star(si) => {
                    let filled = si <= mf.rating;
                    let star_sz = (18.0 * s).round() as u32;
                    let sx = rx + ((rw as i32 - star_sz as i32) / 2);
                    let sy = ry + ((rh as i32 - star_sz as i32) / 2);
                    draw_star_icon(
                        buffer,
                        buf_w,
                        buf_h,
                        sx,
                        sy,
                        star_sz,
                        if filled { Some(0x00F5_9E0B) } else { None },
                        if filled { 0x00D9_7706 } else { theme.border_subtle },
                    );
                }
                MarkFinishedHit::Cancel => {
                    fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 7.0, theme.surface_elevated);
                    stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 7.0, theme.border_subtle);
                    draw_centered_label(buffer, buf_w, buf_h, rx, ry, rw, rh, "Cancel", val_sz, theme.text_primary, false);
                }
                MarkFinishedHit::Save => {
                    fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 7.0, theme.accent);
                    draw_centered_label(buffer, buf_w, buf_h, rx, ry, rw, rh, "Save Book", val_sz, theme.text_on_accent, true);
                }
                MarkFinishedHit::InsideModal => {}
            }
        }

        let rating_txt = format!("{} / 5 stars  (click star or Tab between fields)", mf.rating);
        draw_text_clipped(buffer, buf_w, buf_h, mx + pad + (208.0 * s).round() as i32, y_stars + (4.0 * s).round() as i32, mx + mw as i32 - pad, &rating_txt, (10.0 * s).clamp(9.0, 15.0), theme.text_muted, false);

        if let Some(ref err) = mf.error {
            draw_text_clipped(buffer, buf_w, buf_h, mx + pad, my + (274.0 * s).round() as i32, mx + mw as i32 - pad, err, lbl_sz, theme.danger, true);
        }
    }

    pub(super) fn hit_test_mark_finished_modal(&self, mx: f64, my: f64, buf_w: u32, buf_h: u32, sf: f64) -> Option<MarkFinishedHit> {
        if self.today.mark_finished_modal.is_none() {
            return None;
        }
        let ((card_x, card_y, card_w, card_h), hits) = self.layout_mark_finished_modal(buf_w, buf_h, sf);
        if let Some(hit) = hits.into_iter().find_map(|(x, y, w, h, hit)| {
            if pt_in(mx, my, x, y, w, h) { Some(hit) } else { None }
        }) {
            return Some(hit);
        }
        if pt_in(mx, my, card_x, card_y, card_w, card_h) {
            Some(MarkFinishedHit::InsideModal)
        } else {
            None
        }
    }

    pub(super) fn handle_mark_finished_click(&mut self, hit: MarkFinishedHit) {
        match hit {
            MarkFinishedHit::InsideModal => {}
            MarkFinishedHit::TitleField => {
                if let Some(ref mut mf) = self.today.mark_finished_modal { mf.active_field = 0; mf.error = None; }
            }
            MarkFinishedHit::AuthorField => {
                if let Some(ref mut mf) = self.today.mark_finished_modal { mf.active_field = 1; }
            }
            MarkFinishedHit::GenreField => {
                if let Some(ref mut mf) = self.today.mark_finished_modal { mf.active_field = 2; }
            }
            MarkFinishedHit::PagesField => {
                if let Some(ref mut mf) = self.today.mark_finished_modal { mf.active_field = 3; }
            }
            MarkFinishedHit::DateField => {
                if let Some(ref mut mf) = self.today.mark_finished_modal { mf.active_field = 4; }
            }
            MarkFinishedHit::TimeField => {
                if let Some(ref mut mf) = self.today.mark_finished_modal { mf.active_field = 5; }
            }
            MarkFinishedHit::Star(r) => {
                if let Some(ref mut mf) = self.today.mark_finished_modal { mf.rating = r.clamp(1, 5); }
            }
            MarkFinishedHit::Cancel => {
                self.today.mark_finished_modal = None;
            }
            MarkFinishedHit::Save => {
                let valid = self
                    .today
                    .mark_finished_modal
                    .as_ref()
                    .map(|mf| !mf.title.trim().is_empty())
                    .unwrap_or(false);
                if !valid {
                    if let Some(ref mut mf) = self.today.mark_finished_modal {
                        mf.active_field = 0;
                        mf.error = Some("Please enter a book name before saving.".to_string());
                    }
                    self.request_redraw();
                    return;
                }
                if let Some(mf) = self.today.mark_finished_modal.take() {
                    let (y, m, d, hr, mn) = local_now_civil();
                    let f_date = if parse_ymd(mf.finish_date.trim()).is_some() {
                        mf.finish_date.trim().to_string()
                    } else {
                        format_ymd(y, m, d)
                    };
                    let f_time = if !mf.finish_time.trim().is_empty() {
                        mf.finish_time.trim().to_string()
                    } else {
                        format!("{hr:02}:{mn:02}")
                    };
                    let pages = mf.pages.trim().parse::<u32>().unwrap_or(0);
                    self.vault.data.finished_epubs.insert(
                        0,
                        FinishedEpub {
                            title: mf.title.trim().to_string(),
                            author: if mf.author.trim().is_empty() { "Unknown Author".to_string() } else { mf.author.trim().to_string() },
                            genre: if mf.genre.trim().is_empty() { "General".to_string() } else { mf.genre.trim().to_string() },
                            finish_date: f_date,
                            finish_time: f_time,
                            pages,
                            rating: mf.rating.clamp(1, 5),
                        },
                    );
                    self.save_vault();
                    self.status_notice = Some("Added to Finished Books".to_string());
                }
            }
        }
        self.request_redraw();
    }

    pub(super) fn handle_mark_finished_key(&mut self, event: &winit::event::KeyEvent) -> bool {
        use winit::keyboard::{Key, NamedKey};
        if self.today.mark_finished_modal.is_none() {
            return false;
        }
        if event.state != winit::event::ElementState::Pressed {
            return true;
        }
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                self.today.mark_finished_modal = None;
                self.request_redraw();
            }
            Key::Named(NamedKey::Tab) => {
                if let Some(ref mut mf) = self.today.mark_finished_modal {
                    mf.active_field = (mf.active_field + 1) % 6;
                }
                self.request_redraw();
            }
            Key::Named(NamedKey::Enter) => {
                self.handle_mark_finished_click(MarkFinishedHit::Save);
            }
            Key::Named(NamedKey::Backspace) => {
                if let Some(ref mut mf) = self.today.mark_finished_modal {
                    match mf.active_field {
                        0 => { mf.title.pop(); }
                        1 => { mf.author.pop(); }
                        2 => { mf.genre.pop(); }
                        3 => { mf.pages.pop(); }
                        4 => { mf.finish_date.pop(); }
                        _ => { mf.finish_time.pop(); }
                    }
                }
                self.request_redraw();
            }
            _ => {
                if let Some(txt) = &event.text {
                    let clean: String = txt.chars().filter(|c| !c.is_control()).collect();
                    if !clean.is_empty() {
                        if let Some(ref mut mf) = self.today.mark_finished_modal {
                            match mf.active_field {
                                0 if mf.title.len() < 120 => {
                                    mf.title.push_str(&clean);
                                    mf.error = None;
                                }
                                1 if mf.author.len() < 80 => mf.author.push_str(&clean),
                                2 if mf.genre.len() < 48 => mf.genre.push_str(&clean),
                                3 => {
                                    for ch in clean.chars().filter(|c| c.is_ascii_digit()) {
                                        if mf.pages.len() < 6 { mf.pages.push(ch); }
                                    }
                                }
                                4 => {
                                    for ch in clean.chars().filter(|c| c.is_ascii_digit() || *c == '-') {
                                        if mf.finish_date.len() < 10 { mf.finish_date.push(ch); }
                                    }
                                }
                                5 => {
                                    for ch in clean.chars().filter(|c| c.is_ascii_digit() || *c == ':') {
                                        if mf.finish_time.len() < 5 { mf.finish_time.push(ch); }
                                    }
                                }
                                _ => {}
                            }
                        }
                        self.request_redraw();
                    }
                }
            }
        }
        true
    }

    // --- Full-Screen Task Details Modal ---

    pub(super) fn open_todo_modal_new(&mut self) {
        let (y, m, d, _, _) = local_now_civil();
        let today = format_ymd(y, m, d);
        self.today.todo_modal = Some(TodoModalState {
            editing_id: None,
            title: String::new(),
            deadline: today,
            priority: TodoPriority::Medium,
            recurring: false,
            recurrence: TodoRecurrence::Daily,
            custom_days_text: "3".to_string(),
            subtasks: Vec::new(),
            new_subtask_text: String::new(),
            task_note: String::new(),
            ending_note: String::new(),
            done: false,
            focus: TodoModalField::Title,
            cursor: 0,
            anchor: None,
            task_note_scroll: 0.0,
            ending_note_scroll: 0.0,
            error: None,
        });
        self.today.todo_priority_dropdown = None;
        self.request_redraw();
    }

    pub(super) fn open_todo_modal_edit(&mut self, orig_idx: usize) {
        let Some(item) = self.vault.data.todos.get(orig_idx).cloned() else {
            return;
        };
        let recurring = item.recurrence.is_recurring();
        let (recurrence, custom_days_text) = match item.recurrence {
            TodoRecurrence::None => (TodoRecurrence::Daily, "3".to_string()),
            TodoRecurrence::EveryNDays(n) => (TodoRecurrence::EveryNDays(n), n.max(1).to_string()),
            other => (other, "3".to_string()),
        };
        let cursor = item.text.chars().count();
        self.today.todo_modal = Some(TodoModalState {
            editing_id: Some(item.id),
            title: item.text,
            deadline: item.deadline,
            priority: item.priority,
            recurring,
            recurrence,
            custom_days_text,
            subtasks: item.subtasks,
            new_subtask_text: String::new(),
            task_note: item.task_note,
            ending_note: item.ending_note,
            done: item.done,
            focus: TodoModalField::Title,
            cursor,
            anchor: None,
            task_note_scroll: 0.0,
            ending_note_scroll: 0.0,
            error: None,
        });
        self.today.todo_priority_dropdown = None;
        self.request_redraw();
    }

    #[allow(clippy::type_complexity)]
    fn layout_todo_modal(
        &self,
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) -> (
        (i32, i32, u32, u32),
        Vec<(i32, i32, u32, u32, TodoModalHit)>,
        (i32, i32, u32, u32), // title_rect
        (i32, i32, u32, u32), // deadline_rect
        Option<(i32, i32, u32, u32)>, // custom_days_rect
        (i32, i32, u32, u32), // subtask_input_rect
        (i32, i32, u32, u32), // task_note_rect
        (i32, i32, u32, u32), // ending_note_rect
    ) {
        let s = sf as f32;
        let margin = (20.0 * s).round() as u32;
        let mw = buf_w.saturating_sub(margin * 2).max(320);
        let mh = buf_h.saturating_sub(margin * 2).max(320);
        let mx = ((buf_w.saturating_sub(mw)) / 2) as i32;
        let my = ((buf_h.saturating_sub(mh)) / 2) as i32;
        let pad = (22.0 * s).round() as i32;
        let inner_w = mw.saturating_sub((pad * 2) as u32);
        let mut hits = Vec::new();

        // Close X in top-right header
        let close_sz = (28.0 * s).round() as u32;
        hits.push((
            mx + mw as i32 - pad - close_sz as i32,
            my + (12.0 * s).round() as i32,
            close_sz,
            close_sz,
            TodoModalHit::Cancel,
        ));

        // Row 1: Task Title
        let y_title = my + (72.0 * s).round() as i32;
        let title_h = (34.0 * s).round() as u32;
        let title_rect = (mx + pad, y_title, inner_w, title_h);
        hits.push((title_rect.0, title_rect.1, title_rect.2, title_rect.3, TodoModalHit::TitleField));

        // Row 2: Deadline (left) + Importance (right)
        let y_row2 = y_title + title_h as i32 + (28.0 * s).round() as i32;
        let ctrl_h = (30.0 * s).round() as u32;
        let dl_w = (122.0 * s).round() as u32;
        let deadline_rect = (mx + pad, y_row2, dl_w, ctrl_h);
        hits.push((deadline_rect.0, deadline_rect.1, deadline_rect.2, deadline_rect.3, TodoModalHit::DeadlineField));

        let mut px = mx + pad + dl_w as i32 + (8.0 * s).round() as i32;
        let presets: &[(i8, &str, f32)] = &[
            (0, "Today", 52.0),
            (1, "Tomorrow", 72.0),
            (3, "+3d", 38.0),
            (7, "+1w", 40.0),
            (-1, "Clear", 48.0),
        ];
        for &(code, _, bw) in presets {
            let pw = (bw * s).round() as u32;
            hits.push((px, y_row2, pw, ctrl_h, TodoModalHit::DeadlinePreset(code)));
            px += pw as i32 + (5.0 * s).round() as i32;
        }

        // Importance pills (right half if wide enough, else wrap to next line)
        let wide = mw >= (820.0 * s).round() as u32;
        let imp_y = if wide {
            y_row2
        } else {
            y_row2 + ctrl_h as i32 + (24.0 * s).round() as i32
        };
        let imp_start_x = if wide {
            (px + (18.0 * s).round() as i32).max(mx + pad + (inner_w as i32 / 2))
        } else {
            mx + pad
        };
        let imp_avail = (mx + mw as i32 - pad - imp_start_x).max(200) as u32;
        let imp_gap = (6.0 * s).round() as i32;
        let imp_w = ((imp_avail as i32 - imp_gap * 3) / 4).max(48) as u32;
        for (i, &prio) in TodoPriority::ALL.iter().enumerate() {
            let ix = imp_start_x + i as i32 * (imp_w as i32 + imp_gap);
            hits.push((ix, imp_y, imp_w, ctrl_h, TodoModalHit::Priority(prio)));
        }

        // Row 3: Recurrence toggle + Cycle pills
        let y_rec = imp_y + ctrl_h as i32 + (28.0 * s).round() as i32;
        let tog_w = (48.0 * s).round() as u32;
        hits.push((mx + pad, y_rec, tog_w, ctrl_h, TodoModalHit::RecurringToggle(false)));
        hits.push((mx + pad + tog_w as i32 + (5.0 * s).round() as i32, y_rec, tog_w, ctrl_h, TodoModalHit::RecurringToggle(true)));

        let recurring = self.today.todo_modal.as_ref().map(|m| m.recurring).unwrap_or(false);
        let is_every_n = self
            .today
            .todo_modal
            .as_ref()
            .map(|m| matches!(m.recurrence, TodoRecurrence::EveryNDays(_)))
            .unwrap_or(false);
        let mut custom_days_rect = None;
        let mut cy_bottom = y_rec + ctrl_h as i32;
        if recurring {
            let cycle_specs: &[(u8, &str, f32)] = &[
                (0, "Daily", 50.0),
                (1, "Weekly", 60.0),
                (2, "Biweekly", 68.0),
                (3, "Monthly", 64.0),
                (4, "Quarterly", 72.0),
                (5, "Half-Yearly", 82.0),
                (6, "Yearly", 56.0),
                (7, "Every N days", 90.0),
            ];
            let mut cx_cur = mx + pad + tog_w as i32 * 2 + (20.0 * s).round() as i32;
            let mut cy_cur = y_rec;
            let max_rx = mx + mw as i32 - pad;
            for &(idx, _, bw) in cycle_specs {
                let cw = (bw * s).round() as u32;
                if cx_cur + cw as i32 > max_rx && cx_cur > mx + pad {
                    cx_cur = mx + pad;
                    cy_cur += ctrl_h as i32 + (6.0 * s).round() as i32;
                }
                hits.push((cx_cur, cy_cur, cw, ctrl_h, TodoModalHit::CyclePreset(idx)));
                cx_cur += cw as i32 + (5.0 * s).round() as i32;
            }
            if is_every_n {
                let dw = (54.0 * s).round() as u32;
                if cx_cur + dw as i32 + (34.0 * s).round() as i32 > max_rx {
                    cx_cur = mx + pad;
                    cy_cur += ctrl_h as i32 + (6.0 * s).round() as i32;
                }
                let rect = (cx_cur, cy_cur, dw, ctrl_h);
                custom_days_rect = Some(rect);
                hits.push((rect.0, rect.1, rect.2, rect.3, TodoModalHit::CustomDaysField));
            }
            cy_bottom = cy_cur + ctrl_h as i32;
        }

        // Row 3.5: Subtasks checklist + inline "+ Add" input
        let y_sub_top = cy_bottom + (26.0 * s).round() as i32;
        let sub_count = self.today.todo_modal.as_ref().map(|m| m.subtasks.len()).unwrap_or(0);
        let sub_cols: usize = if mw >= (720.0 * s).round() as u32 { 2 } else { 1 };
        let sub_gap = (8.0 * s).round() as i32;
        let sub_row_h = (26.0 * s).round() as u32;
        let sub_col_w = if sub_cols == 2 {
            ((inner_w as i32 - sub_gap) / 2).max(120) as u32
        } else {
            inner_w
        };
        let max_sub_rows = 4usize; // up to 8 visible subtasks in 2-col layout without squeezing notes
        let shown_subs = sub_count.min(max_sub_rows * sub_cols);
        let del_w = (22.0 * s).round() as u32;
        for si in 0..shown_subs {
            let col = si % sub_cols;
            let row = si / sub_cols;
            let sx = mx + pad + (col as i32) * (sub_col_w as i32 + sub_gap);
            let sy = y_sub_top + (row as i32) * (sub_row_h as i32 + (4.0 * s).round() as i32);
            hits.push((sx, sy, sub_col_w.saturating_sub(del_w + 4), sub_row_h, TodoModalHit::SubtaskToggle(si)));
            hits.push((sx + sub_col_w as i32 - del_w as i32, sy, del_w, sub_row_h, TodoModalHit::SubtaskDelete(si)));
        }
        let sub_grid_rows = shown_subs.div_ceil(sub_cols);
        let y_sub_input = if sub_grid_rows > 0 {
            y_sub_top + (sub_grid_rows as i32) * (sub_row_h as i32 + (4.0 * s).round() as i32) + (2.0 * s).round() as i32
        } else {
            y_sub_top
        };
        let sub_add_w = (76.0 * s).round() as u32;
        let sub_in_h = (28.0 * s).round() as u32;
        let sub_in_w = inner_w.saturating_sub(sub_add_w + (8.0 * s).round() as u32).max(120);
        let subtask_input_rect = (mx + pad, y_sub_input, sub_in_w, sub_in_h);
        hits.push((subtask_input_rect.0, subtask_input_rect.1, subtask_input_rect.2, subtask_input_rect.3, TodoModalHit::SubtaskInputField));
        hits.push((mx + pad + sub_in_w as i32 + (8.0 * s).round() as i32, y_sub_input, sub_add_w, sub_in_h, TodoModalHit::SubtaskAdd));
        let sub_bottom = y_sub_input + sub_in_h as i32;

        // Row 4: Task Note & Ending Note (fills all remaining vertical space above footer)
        let foot_h = (54.0 * s).round() as i32;
        let y_notes = sub_bottom + (26.0 * s).round() as i32;
        let notes_avail_h = (my + mh as i32 - foot_h - y_notes - (10.0 * s).round() as i32).max((80.0 * s).round() as i32) as u32;

        let (task_note_rect, ending_note_rect) = if mw >= (680.0 * s).round() as u32 {
            let gap = (16.0 * s).round() as u32;
            let left_w = ((inner_w.saturating_sub(gap) as f32) * 0.56).round() as u32;
            let right_w = inner_w.saturating_sub(gap + left_w);
            (
                (mx + pad, y_notes, left_w, notes_avail_h),
                (mx + pad + left_w as i32 + gap as i32, y_notes, right_w, notes_avail_h),
            )
        } else {
            let gap = (26.0 * s).round() as u32;
            let half_h = (notes_avail_h.saturating_sub(gap) / 2).max(48);
            (
                (mx + pad, y_notes, inner_w, half_h),
                (mx + pad, y_notes + half_h as i32 + gap as i32, inner_w, notes_avail_h.saturating_sub(half_h + gap).max(48)),
            )
        };
        hits.push((task_note_rect.0, task_note_rect.1, task_note_rect.2, task_note_rect.3, TodoModalHit::TaskNoteField));
        hits.push((ending_note_rect.0, ending_note_rect.1, ending_note_rect.2, ending_note_rect.3, TodoModalHit::EndingNoteField));
        let fb_w = (22.0 * s).round() as u32;
        let fb_h = (20.0 * s).round() as u32;
        let fb_gap = (4.0 * s).round() as i32;
        let fb_total = 4 * fb_w as i32 + 3 * fb_gap;
        for (note_idx, nrect) in [(0u8, task_note_rect), (1u8, ending_note_rect)] {
            let fx0 = nrect.0 + nrect.2 as i32 - fb_total;
            let fy = nrect.1 - fb_h as i32 - (4.0 * s).round() as i32;
            for k in 0..4u8 {
                hits.push((
                    fx0 + k as i32 * (fb_w as i32 + fb_gap),
                    fy,
                    fb_w,
                    fb_h,
                    TodoModalHit::FormatNote(note_idx, k),
                ));
            }
        }

        // Footer buttons
        let btn_h = (32.0 * s).round() as u32;
        let btn_y = my + mh as i32 - (12.0 * s).round() as i32 - btn_h as i32;
        let editing = self.today.todo_modal.as_ref().and_then(|m| m.editing_id).is_some();
        if editing {
            let done_w = (108.0 * s).round() as u32;
            let del_w = (82.0 * s).round() as u32;
            hits.push((mx + pad, btn_y, done_w, btn_h, TodoModalHit::ToggleDone));
            hits.push((mx + pad + done_w as i32 + (8.0 * s).round() as i32, btn_y, del_w, btn_h, TodoModalHit::Delete));
        }
        let save_w = (116.0 * s).round() as u32;
        let cancel_w = (88.0 * s).round() as u32;
        let right_edge = mx + mw as i32 - pad;
        hits.push((right_edge - save_w as i32, btn_y, save_w, btn_h, TodoModalHit::Save));
        hits.push((right_edge - save_w as i32 - (8.0 * s).round() as i32 - cancel_w as i32, btn_y, cancel_w, btn_h, TodoModalHit::Cancel));

        ((mx, my, mw, mh), hits, title_rect, deadline_rect, custom_days_rect, subtask_input_rect, task_note_rect, ending_note_rect)
    }

    #[inline(never)]
    pub(super) fn draw_todo_modal(&self, buffer: &mut [u32], buf_w: u32, buf_h: u32, sf: f64) {
        let Some(ref tm) = self.today.todo_modal else {
            return;
        };
        let theme = self.ui_theme();
        let dark = super::theme::DashboardPalette::is_dark(self.reading_filter, self.ui_theme_mode);
        let s = sf as f32;
        let scrim_rgb = (theme.modal_scrim.0 << 16) | (theme.modal_scrim.1 << 8) | theme.modal_scrim.2;
        fill_rounded_rect_alpha(buffer, buf_w, buf_h, 0, 0, buf_w, buf_h, 0.0, scrim_rgb, theme.modal_scrim.3);

        let ((mx, my, mw, mh), hits, title_rect, deadline_rect, custom_days_rect, subtask_input_rect, task_note_rect, ending_note_rect) =
            self.layout_todo_modal(buf_w, buf_h, sf);
        let rad = (12.0 * s).clamp(8.0, 16.0);
        fill_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, rad, theme.surface_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, rad, theme.border_subtle);

        let pad = (22.0 * s).round() as i32;
        let hdr_sz = (16.5 * s).clamp(13.0, 24.0);
        let lbl_sz = (11.0 * s).clamp(10.0, 18.0);
        let body_sz = (12.5 * s).clamp(11.0, 20.0);
        let small_sz = (10.5 * s).clamp(9.5, 16.0);
        let field_style = TextStyle::ui(body_sz, false);
        let mono_st = TextStyle { family: FontFamily::CodeMono, size_px: (12.0 * s).clamp(10.5, 18.0), bold: false, italic: false };

        // Header
        let heading = if tm.editing_id.is_some() { "Task Details" } else { "New Task" };
        let hx_end = draw_text(buffer, buf_w, buf_h, mx + pad, my + (16.0 * s).round() as i32, heading, hdr_sz, theme.text_primary, true);
        if tm.editing_id.is_some() {
            let st_lbl = if tm.done { "Completed" } else { "Open" };
            let st_bg = if tm.done {
                if dark { 0x001B_3B2B } else { 0x00DC_FCE7 }
            } else if dark {
                0x001E_293B
            } else {
                0x00E0_F2FE
            };
            let st_fg = if tm.done {
                if dark { 0x004A_DE80 } else { 0x0015_803D }
            } else {
                theme.accent
            };
            let st_w = (measure_text(st_lbl, small_sz, true) + 16.0 * s).round() as u32;
            let st_h = (20.0 * s).round() as u32;
            fill_rounded_rect(buffer, buf_w, buf_h, hx_end + (10.0 * s).round() as i32, my + (16.0 * s).round() as i32, st_w, st_h, 6.0 * s, st_bg);
            draw_centered_label(buffer, buf_w, buf_h, hx_end + (10.0 * s).round() as i32, my + (16.0 * s).round() as i32, st_w, st_h, st_lbl, small_sz, st_fg, true);
        }
        let hint = "Tab: next field  •  Ctrl+Enter: save  •  Esc: close";
        let hint_w = measure_text(hint, small_sz, false).round() as i32;
        let hint_x = mx + mw as i32 - pad - (36.0 * s).round() as i32 - hint_w;
        if hint_x > hx_end + (110.0 * s).round() as i32 {
            draw_text(buffer, buf_w, buf_h, hint_x, my + (20.0 * s).round() as i32, hint, small_sz, theme.text_secondary, false);
        }
        let div_y = my + (48.0 * s).round() as i32;
        fill_rounded_rect(buffer, buf_w, buf_h, mx + pad, div_y, mw.saturating_sub((pad * 2) as u32), 1, 0.0, theme.border_subtle);

        // Field labels
        draw_text(buffer, buf_w, buf_h, title_rect.0, title_rect.1 - (17.0 * s).round() as i32, "Task Title *", lbl_sz, theme.text_secondary, true);
        draw_text(buffer, buf_w, buf_h, deadline_rect.0, deadline_rect.1 - (17.0 * s).round() as i32, "Deadline (YYYY-MM-DD)", lbl_sz, theme.text_secondary, true);
        if let Some(&(ix, iy, _, _, _)) = hits.iter().find(|h| matches!(h.4, TodoModalHit::Priority(TodoPriority::Emergency))) {
            draw_text(buffer, buf_w, buf_h, ix, iy - (17.0 * s).round() as i32, "Importance", lbl_sz, theme.text_secondary, true);
        }
        if let Some(&(rx, ry, _, _, _)) = hits.iter().find(|h| matches!(h.4, TodoModalHit::RecurringToggle(false))) {
            draw_text(buffer, buf_w, buf_h, rx, ry - (17.0 * s).round() as i32, "Recurring & Cycle", lbl_sz, theme.text_secondary, true);
        }
        let sub_lbl_y = hits
            .iter()
            .find(|h| matches!(h.4, TodoModalHit::SubtaskToggle(0)))
            .map(|h| h.1)
            .unwrap_or(subtask_input_rect.1)
            - (17.0 * s).round() as i32;
        let sub_done = tm.subtasks.iter().filter(|st| st.done).count();
        let sub_hdr = if tm.subtasks.is_empty() {
            "Subtasks (optional)".to_string()
        } else {
            format!("Subtasks ({sub_done} / {} done)", tm.subtasks.len())
        };
        draw_text(buffer, buf_w, buf_h, mx + pad, sub_lbl_y, &sub_hdr, lbl_sz, theme.text_secondary, true);
        draw_text(buffer, buf_w, buf_h, task_note_rect.0, task_note_rect.1 - (17.0 * s).round() as i32, "Task Note", lbl_sz, theme.text_secondary, true);
        draw_text(buffer, buf_w, buf_h, ending_note_rect.0, ending_note_rect.1 - (17.0 * s).round() as i32, "Ending Note (Wrap-up / Outcome)", lbl_sz, theme.text_secondary, true);

        // Draw Title input
        let title_focused = tm.focus == TodoModalField::Title;
        fill_rounded_rect(buffer, buf_w, buf_h, title_rect.0, title_rect.1, title_rect.2, title_rect.3, 7.0 * s, theme.surface_elevated);
        stroke_rounded_rect(buffer, buf_w, buf_h, title_rect.0, title_rect.1, title_rect.2, title_rect.3, 7.0 * s, if title_focused { theme.accent } else { theme.border_subtle });
        draw_editable_singleline(
            buffer, buf_w, buf_h,
            title_rect.0, title_rect.1, title_rect.2, title_rect.3,
            (10.0 * s).round() as i32, 10,
            &tm.title, "Enter task title...",
            title_focused, tm.cursor, tm.anchor,
            field_style, theme.text_primary, theme.text_secondary, theme.accent,
        );

        // Draw Deadline input
        let dl_focused = tm.focus == TodoModalField::Deadline;
        fill_rounded_rect(buffer, buf_w, buf_h, deadline_rect.0, deadline_rect.1, deadline_rect.2, deadline_rect.3, 7.0 * s, theme.surface_elevated);
        stroke_rounded_rect(buffer, buf_w, buf_h, deadline_rect.0, deadline_rect.1, deadline_rect.2, deadline_rect.3, 7.0 * s, if dl_focused { theme.accent } else { theme.border_subtle });
        draw_editable_singleline(
            buffer, buf_w, buf_h,
            deadline_rect.0, deadline_rect.1, deadline_rect.2, deadline_rect.3,
            (8.0 * s).round() as i32, 8,
            &tm.deadline, "YYYY-MM-DD",
            dl_focused, tm.cursor, tm.anchor,
            mono_st, theme.text_primary, theme.text_secondary, theme.accent,
        );

        // Draw Custom Days input (when Every N days selected)
        if let Some(dr) = custom_days_rect {
            let cd_focused = tm.focus == TodoModalField::RecurrenceDays;
            fill_rounded_rect(buffer, buf_w, buf_h, dr.0, dr.1, dr.2, dr.3, 6.0 * s, theme.surface_elevated);
            stroke_rounded_rect(buffer, buf_w, buf_h, dr.0, dr.1, dr.2, dr.3, 6.0 * s, if cd_focused { theme.accent } else { theme.border_subtle });
            draw_editable_singleline(
                buffer, buf_w, buf_h,
                dr.0, dr.1, dr.2, dr.3,
                (8.0 * s).round() as i32, 6,
                &tm.custom_days_text, "3",
                cd_focused, tm.cursor, tm.anchor,
                mono_st, theme.text_primary, theme.text_secondary, theme.accent,
            );
            draw_text_vcenter(buffer, buf_w, buf_h, dr.0 + dr.2 as i32 + (5.0 * s).round() as i32, dr.1, dr.3, mx + mw as i32 - pad, "days", small_sz, theme.text_secondary, false);
        }

        // Draw Subtask input box
        let sub_focused = tm.focus == TodoModalField::SubtaskInput;
        fill_rounded_rect(buffer, buf_w, buf_h, subtask_input_rect.0, subtask_input_rect.1, subtask_input_rect.2, subtask_input_rect.3, 7.0 * s, theme.surface_elevated);
        stroke_rounded_rect(buffer, buf_w, buf_h, subtask_input_rect.0, subtask_input_rect.1, subtask_input_rect.2, subtask_input_rect.3, 7.0 * s, if sub_focused { theme.accent } else { theme.border_subtle });
        draw_editable_singleline(
            buffer, buf_w, buf_h,
            subtask_input_rect.0, subtask_input_rect.1, subtask_input_rect.2, subtask_input_rect.3,
            (8.0 * s).round() as i32, 8,
            &tm.new_subtask_text, "Add a subtask and press Enter or click + Add...",
            sub_focused, tm.cursor, tm.anchor,
            field_style, theme.text_primary, theme.text_secondary, theme.accent,
        );

        // Draw Task Note & Ending Note multiline editors
        let note_lh = (body_sz * 1.45).round().max(16.0) as i32;
        let tn_focused = tm.focus == TodoModalField::TaskNote;
        fill_rounded_rect(buffer, buf_w, buf_h, task_note_rect.0, task_note_rect.1, task_note_rect.2, task_note_rect.3, 8.0 * s, theme.surface_elevated);
        stroke_rounded_rect(buffer, buf_w, buf_h, task_note_rect.0, task_note_rect.1, task_note_rect.2, task_note_rect.3, 8.0 * s, if tn_focused { theme.accent } else { theme.border_subtle });
        let tn_lines = draw_editable_multiline(
            buffer, buf_w, buf_h,
            task_note_rect.0, task_note_rect.1, task_note_rect.2, task_note_rect.3,
            &tm.task_note, "Write detailed task notes, steps, links, or checklist...",
            tn_focused, tm.cursor, tm.anchor, tm.task_note_scroll,
            field_style, note_lh, theme.text_primary, theme.text_secondary, theme.accent, s,
        );
        draw_scrollbar(
            buffer, buf_w, buf_h,
            task_note_rect.0, task_note_rect.1 + 4, task_note_rect.2, task_note_rect.3.saturating_sub(8),
            tm.task_note_scroll, (tn_lines as i32 * note_lh + (20.0 * s).round() as i32) as f32,
            theme.surface_bg, theme.text_secondary,
        );

        let en_focused = tm.focus == TodoModalField::EndingNote;
        fill_rounded_rect(buffer, buf_w, buf_h, ending_note_rect.0, ending_note_rect.1, ending_note_rect.2, ending_note_rect.3, 8.0 * s, theme.surface_elevated);
        stroke_rounded_rect(buffer, buf_w, buf_h, ending_note_rect.0, ending_note_rect.1, ending_note_rect.2, ending_note_rect.3, 8.0 * s, if en_focused { theme.accent } else { theme.border_subtle });
        let en_lines = draw_editable_multiline(
            buffer, buf_w, buf_h,
            ending_note_rect.0, ending_note_rect.1, ending_note_rect.2, ending_note_rect.3,
            &tm.ending_note, "Closing remarks, outcome, or follow-up notes...",
            en_focused, tm.cursor, tm.anchor, tm.ending_note_scroll,
            field_style, note_lh, theme.text_primary, theme.text_secondary, theme.accent, s,
        );
        draw_scrollbar(
            buffer, buf_w, buf_h,
            ending_note_rect.0, ending_note_rect.1 + 4, ending_note_rect.2, ending_note_rect.3.saturating_sub(8),
            tm.ending_note_scroll, (en_lines as i32 * note_lh + (20.0 * s).round() as i32) as f32,
            theme.surface_bg, theme.text_secondary,
        );

        // Draw all buttons / pills
        let (y_now, m_now, d_now, _, _) = local_now_civil();
        let today = format_ymd(y_now, m_now, d_now);
        for &(rx, ry, rw, rh, hit) in &hits {
            match hit {
                TodoModalHit::TitleField
                | TodoModalHit::DeadlineField
                | TodoModalHit::CustomDaysField
                | TodoModalHit::SubtaskInputField
                | TodoModalHit::TaskNoteField
                | TodoModalHit::EndingNoteField => {}
                TodoModalHit::SubtaskToggle(si) => {
                    if let Some(sub) = tm.subtasks.get(si) {
                        fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0 * s, theme.surface_elevated);
                        stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0 * s, theme.border_subtle);
                        let cbs = (13.0 * s).round() as u32;
                        let cbx = rx + (7.0 * s).round() as i32;
                        let cby = ry + ((rh as i32 - cbs as i32) / 2);
                        if sub.done {
                            fill_rounded_rect(buffer, buf_w, buf_h, cbx, cby, cbs, cbs, 3.0 * s, 0x0005_9669);
                            let chk = (9.0 * s).round() as u32;
                            draw_icon(buffer, buf_w, buf_h, UiIcon::Check, cbx + (cbs as i32 - chk as i32) / 2, cby + (cbs as i32 - chk as i32) / 2, chk, 0x00FF_FFFF);
                        } else {
                            fill_rounded_rect(buffer, buf_w, buf_h, cbx, cby, cbs, cbs, 3.0 * s, theme.surface_bg);
                            stroke_rounded_rect(buffer, buf_w, buf_h, cbx, cby, cbs, cbs, 3.0 * s, theme.border_subtle);
                        }
                        let stx = cbx + cbs as i32 + (7.0 * s).round() as i32;
                        let st_avail = ((rx + rw as i32 - 6) - stx).max(20) as f32;
                        let st_lbl = truncate_ellipsis(&sub.text, st_avail, small_sz, false);
                        draw_text_vcenter(buffer, buf_w, buf_h, stx, ry, rh, rx + rw as i32 - 6, &st_lbl, small_sz, if sub.done { theme.text_secondary } else { theme.text_primary }, false);
                    }
                }
                TodoModalHit::SubtaskDelete(_) => {
                    fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0 * s, theme.surface_elevated);
                    stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0 * s, theme.border_subtle);
                    draw_centered_label(buffer, buf_w, buf_h, rx, ry, rw, rh, "×", (13.0 * s).max(11.0), theme.text_secondary, true);
                }
                TodoModalHit::SubtaskAdd => {
                    fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0 * s, theme.accent);
                    draw_centered_label(buffer, buf_w, buf_h, rx, ry, rw, rh, "+ Add", small_sz, theme.text_on_accent, true);
                }
                TodoModalHit::FormatNote(_, kind) => {
                    let lbl = match kind {
                        0 => "B",
                        1 => "I",
                        2 => "U",
                        _ => "•",
                    };
                    fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 5.0 * s, theme.surface_elevated);
                    stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 5.0 * s, theme.border_subtle);
                    draw_centered_label(buffer, buf_w, buf_h, rx, ry, rw, rh, lbl, small_sz, theme.text_primary, kind == 0);
                    if kind == 2 {
                        let uy = ry + rh as i32 - (4.0 * s).round() as i32;
                        fill_rounded_rect(buffer, buf_w, buf_h, rx + (5.0 * s).round() as i32, uy, rw.saturating_sub((10.0 * s).round() as u32), 1, 0.0, theme.text_primary);
                    }
                }
                TodoModalHit::DeadlinePreset(code) => {
                    let lbl = match code {
                        0 => "Today",
                        1 => "Tomorrow",
                        3 => "+3d",
                        7 => "+1w",
                        _ => "Clear",
                    };
                    let active = match code {
                        -1 => tm.deadline.is_empty(),
                        n => add_days_ymd(&today, i64::from(n)).as_deref() == Some(tm.deadline.as_str()),
                    };
                    let bg = if active { theme.accent } else { theme.surface_elevated };
                    let fg = if active { theme.text_on_accent } else { theme.text_primary };
                    fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0 * s, bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0 * s, if active { theme.accent } else { theme.border_subtle });
                    draw_centered_label(buffer, buf_w, buf_h, rx, ry, rw, rh, lbl, small_sz, fg, active);
                }
                TodoModalHit::Priority(prio) => {
                    let active = tm.priority == prio;
                    let (bg, fg, bd) = match (prio, active, dark) {
                        (TodoPriority::Emergency, true, _) => (0x00DC_2626, 0x00FF_FFFF, 0x00DC_2626),
                        (TodoPriority::Emergency, false, true) => (0x003B_1818, 0x00FC_A5A5, 0x007F_1D1D),
                        (TodoPriority::Emergency, false, false) => (0x00FE_F2F2, 0x00B9_1C1C, 0x00FE_CACA),
                        (TodoPriority::High, true, _) => (0x00D9_7706, 0x00FF_FFFF, 0x00D9_7706),
                        (TodoPriority::High, false, true) => (0x003B_2A16, 0x00FB_BF24, 0x006B_481E),
                        (TodoPriority::High, false, false) => (0x00FF_FBEB, 0x00B4_5309, 0x00FD_E68A),
                        (TodoPriority::Medium, true, _) => (0x0025_63EB, 0x00FF_FFFF, 0x0025_63EB),
                        (TodoPriority::Medium, false, true) => (0x001E_293B, 0x0093_C5FD, 0x0037_465C),
                        (TodoPriority::Medium, false, false) => (0x00EF_F6FF, 0x001D_4ED8, 0x00BF_DBFE),
                        (TodoPriority::Low, true, _) => (0x0047_5569, 0x00FF_FFFF, 0x0047_5569),
                        (TodoPriority::Low, false, _) => (theme.surface_elevated, theme.text_secondary, theme.border_subtle),
                    };
                    fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0 * s, bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0 * s, bd);
                    let lbl = format!("{} · {}", prio.short_letter(), prio.label());
                    let short = if measure_text(&lbl, small_sz, true) + 8.0 * s <= rw as f32 {
                        lbl
                    } else {
                        prio.short_letter().to_string()
                    };
                    draw_centered_label(buffer, buf_w, buf_h, rx, ry, rw, rh, &short, small_sz, fg, true);
                }
                TodoModalHit::RecurringToggle(val) => {
                    let active = tm.recurring == val;
                    let bg = if active { theme.accent } else { theme.surface_elevated };
                    let fg = if active { theme.text_on_accent } else { theme.text_primary };
                    fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0 * s, bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0 * s, if active { theme.accent } else { theme.border_subtle });
                    draw_centered_label(buffer, buf_w, buf_h, rx, ry, rw, rh, if val { "Yes" } else { "No" }, small_sz, fg, active);
                }
                TodoModalHit::CyclePreset(idx) => {
                    let (lbl, active) = match idx {
                        0 => ("Daily", matches!(tm.recurrence, TodoRecurrence::Daily)),
                        1 => ("Weekly", matches!(tm.recurrence, TodoRecurrence::Weekly)),
                        2 => ("Biweekly", matches!(tm.recurrence, TodoRecurrence::Biweekly)),
                        3 => ("Monthly", matches!(tm.recurrence, TodoRecurrence::Monthly)),
                        4 => ("Quarterly", matches!(tm.recurrence, TodoRecurrence::Quarterly)),
                        5 => ("Half-Yearly", matches!(tm.recurrence, TodoRecurrence::HalfYearly)),
                        6 => ("Yearly", matches!(tm.recurrence, TodoRecurrence::Yearly)),
                        _ => ("Every N days", matches!(tm.recurrence, TodoRecurrence::EveryNDays(_))),
                    };
                    let bg = if active { theme.accent } else { theme.surface_elevated };
                    let fg = if active { theme.text_on_accent } else { theme.text_primary };
                    fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0 * s, bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0 * s, if active { theme.accent } else { theme.border_subtle });
                    draw_centered_label(buffer, buf_w, buf_h, rx, ry, rw, rh, lbl, small_sz, fg, active);
                }
                TodoModalHit::ToggleDone => {
                    let lbl = if tm.done { "Reopen Task" } else { "Mark Done" };
                    fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 7.0 * s, theme.surface_elevated);
                    stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 7.0 * s, theme.border_subtle);
                    draw_centered_label(buffer, buf_w, buf_h, rx, ry, rw, rh, lbl, lbl_sz, theme.text_primary, true);
                }
                TodoModalHit::Delete => {
                    let bg = if dark { 0x003B_1818 } else { 0x00FE_F2F2 };
                    let fg = if dark { 0x00FC_A5A5 } else { 0x00DC_2626 };
                    let bd = if dark { 0x007F_1D1D } else { 0x00FE_CACA };
                    fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 7.0 * s, bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 7.0 * s, bd);
                    draw_centered_label(buffer, buf_w, buf_h, rx, ry, rw, rh, "Delete", lbl_sz, fg, true);
                }
                TodoModalHit::Cancel => {
                    if rw <= (34.0 * s).round() as u32 {
                        fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0 * s, theme.surface_elevated);
                        stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0 * s, theme.border_subtle);
                        draw_centered_label(buffer, buf_w, buf_h, rx, ry, rw, rh, "×", (15.0 * s).max(12.0), theme.text_secondary, true);
                    } else {
                        fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 7.0 * s, theme.surface_elevated);
                        stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 7.0 * s, theme.border_subtle);
                        draw_centered_label(buffer, buf_w, buf_h, rx, ry, rw, rh, "Cancel", lbl_sz, theme.text_primary, false);
                    }
                }
                TodoModalHit::Save => {
                    let lbl = if tm.editing_id.is_some() { "Update Task" } else { "Save Task" };
                    fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 7.0 * s, theme.accent);
                    draw_centered_label(buffer, buf_w, buf_h, rx, ry, rw, rh, lbl, lbl_sz, theme.text_on_accent, true);
                }
            }
        }

        // Validation error message in footer center
        if let Some(ref err) = tm.error {
            let err_x = mx + pad + if tm.editing_id.is_some() { (204.0 * s).round() as i32 } else { 0 };
            let err_y = my + mh as i32 - (36.0 * s).round() as i32;
            let err_max_x = mx + mw as i32 - pad - (220.0 * s).round() as i32;
            if err_max_x > err_x + 40 {
                draw_text_clipped(buffer, buf_w, buf_h, err_x, err_y, err_max_x, err, lbl_sz, 0x00EF_4444, true);
            }
        }
    }

    pub(super) fn handle_todo_modal_wheel(
        &mut self,
        mx: f64,
        my: f64,
        dy: f32,
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) -> bool {
        if self.today.todo_modal.is_none() {
            return false;
        }
        let (_, _, _, _, _, _, tn_rect, en_rect) = self.layout_todo_modal(buf_w, buf_h, sf);
        let step = -dy * 34.0;
        if let Some(ref mut tm) = self.today.todo_modal {
            if pt_in(mx, my, tn_rect.0, tn_rect.1, tn_rect.2, tn_rect.3) {
                tm.task_note_scroll = (tm.task_note_scroll + step).max(0.0);
                self.request_redraw();
            } else if pt_in(mx, my, en_rect.0, en_rect.1, en_rect.2, en_rect.3) {
                tm.ending_note_scroll = (tm.ending_note_scroll + step).max(0.0);
                self.request_redraw();
            }
        }
        true
    }

    pub(super) fn handle_todo_modal_click_at(
        &mut self,
        mx: f64,
        my: f64,
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) {
        if self.today.todo_modal.is_none() {
            return;
        }
        let s = sf as f32;
        let body_sz = (12.5 * s).clamp(11.0, 20.0);
        let field_style = TextStyle::ui(body_sz, false);
        let mono_st = TextStyle { family: FontFamily::CodeMono, size_px: (12.0 * s).clamp(10.5, 18.0), bold: false, italic: false };
        let note_lh = (body_sz * 1.45).round().max(16.0) as i32;

        let ((card_x, card_y, card_w, card_h), hits, title_rect, deadline_rect, custom_days_rect, subtask_input_rect, tn_rect, en_rect) =
            self.layout_todo_modal(buf_w, buf_h, sf);

        let mut matched = None;
        for &(rx, ry, rw, rh, hit) in &hits {
            if pt_in(mx, my, rx, ry, rw, rh) {
                matched = Some(hit);
                break;
            }
        }
        if matched.is_none() && !pt_in(mx, my, card_x, card_y, card_w, card_h) {
            self.today.todo_modal = None;
            self.request_redraw();
            return;
        }
        let Some(hit) = matched else {
            return;
        };

        let (y_now, m_now, d_now, _, _) = local_now_civil();
        let today = format_ymd(y_now, m_now, d_now);

        match hit {
            TodoModalHit::TitleField => {
                if let Some(ref mut tm) = self.today.todo_modal {
                    let cur = if tm.focus == TodoModalField::Title { tm.cursor } else { tm.title.chars().count() };
                    tm.focus = TodoModalField::Title;
                    tm.cursor = hit_test_singleline_cursor(mx, title_rect.0, title_rect.2, (10.0 * s).round() as i32, 10, &tm.title, cur, field_style);
                    tm.anchor = None;
                    tm.error = None;
                }
            }
            TodoModalHit::DeadlineField => {
                if let Some(ref mut tm) = self.today.todo_modal {
                    let cur = if tm.focus == TodoModalField::Deadline { tm.cursor } else { tm.deadline.chars().count() };
                    tm.focus = TodoModalField::Deadline;
                    tm.cursor = hit_test_singleline_cursor(mx, deadline_rect.0, deadline_rect.2, (8.0 * s).round() as i32, 8, &tm.deadline, cur, mono_st);
                    tm.anchor = None;
                    tm.error = None;
                }
            }
            TodoModalHit::CustomDaysField => {
                if let (Some(tm), Some(dr)) = (&mut self.today.todo_modal, custom_days_rect) {
                    let cur = if tm.focus == TodoModalField::RecurrenceDays { tm.cursor } else { tm.custom_days_text.chars().count() };
                    tm.focus = TodoModalField::RecurrenceDays;
                    tm.cursor = hit_test_singleline_cursor(mx, dr.0, dr.2, (8.0 * s).round() as i32, 6, &tm.custom_days_text, cur, mono_st);
                    tm.anchor = None;
                    tm.error = None;
                }
            }
            TodoModalHit::SubtaskInputField => {
                if let Some(ref mut tm) = self.today.todo_modal {
                    let cur = if tm.focus == TodoModalField::SubtaskInput { tm.cursor } else { tm.new_subtask_text.chars().count() };
                    tm.focus = TodoModalField::SubtaskInput;
                    tm.cursor = hit_test_singleline_cursor(mx, subtask_input_rect.0, subtask_input_rect.2, (8.0 * s).round() as i32, 8, &tm.new_subtask_text, cur, field_style);
                    tm.anchor = None;
                    tm.error = None;
                }
            }
            TodoModalHit::SubtaskAdd => {
                if let Some(ref mut tm) = self.today.todo_modal {
                    let txt = tm.new_subtask_text.trim().to_string();
                    if !txt.is_empty() && tm.subtasks.len() < 32 {
                        tm.subtasks.push(TodoSubtask { text: txt, done: false });
                        tm.new_subtask_text.clear();
                        tm.done = false;
                        tm.focus = TodoModalField::SubtaskInput;
                        tm.cursor = 0;
                        tm.anchor = None;
                    }
                }
            }
            TodoModalHit::SubtaskToggle(si) => {
                if let Some(ref mut tm) = self.today.todo_modal {
                    if let Some(sub) = tm.subtasks.get_mut(si) {
                        sub.done = !sub.done;
                        tm.done = !tm.subtasks.is_empty() && tm.subtasks.iter().all(|s| s.done);
                    }
                }
            }
            TodoModalHit::SubtaskDelete(si) => {
                if let Some(ref mut tm) = self.today.todo_modal {
                    if si < tm.subtasks.len() {
                        tm.subtasks.remove(si);
                        if !tm.subtasks.is_empty() {
                            tm.done = tm.subtasks.iter().all(|s| s.done);
                        }
                    }
                }
            }
            TodoModalHit::TaskNoteField => {
                if let Some(ref mut tm) = self.today.todo_modal {
                    tm.focus = TodoModalField::TaskNote;
                    tm.cursor = hit_test_multiline_cursor(mx, my, tn_rect.0, tn_rect.1, tn_rect.2, &tm.task_note, tm.task_note_scroll, field_style, note_lh, s);
                    tm.anchor = None;
                }
            }
            TodoModalHit::EndingNoteField => {
                if let Some(ref mut tm) = self.today.todo_modal {
                    tm.focus = TodoModalField::EndingNote;
                    tm.cursor = hit_test_multiline_cursor(mx, my, en_rect.0, en_rect.1, en_rect.2, &tm.ending_note, tm.ending_note_scroll, field_style, note_lh, s);
                    tm.anchor = None;
                }
            }
            TodoModalHit::FormatNote(note_idx, kind) => {
                if let Some(ref mut tm) = self.today.todo_modal {
                    let target = if note_idx == 0 {
                        TodoModalField::TaskNote
                    } else {
                        TodoModalField::EndingNote
                    };
                    if tm.focus != target {
                        tm.focus = target;
                        tm.cursor = if note_idx == 0 {
                            tm.task_note.chars().count()
                        } else {
                            tm.ending_note.chars().count()
                        };
                        tm.anchor = None;
                    }
                    let buf = if note_idx == 0 { &mut tm.task_note } else { &mut tm.ending_note };
                    super::home_page::apply_inline_format(buf, &mut tm.cursor, &mut tm.anchor, kind);
                }
            }
            TodoModalHit::DeadlinePreset(code) => {
                if let Some(ref mut tm) = self.today.todo_modal {
                    tm.deadline = if code < 0 {
                        String::new()
                    } else {
                        add_days_ymd(&today, i64::from(code)).unwrap_or_else(|| today.clone())
                    };
                    if tm.focus == TodoModalField::Deadline {
                        tm.cursor = tm.deadline.chars().count();
                        tm.anchor = None;
                    }
                    tm.error = None;
                }
            }
            TodoModalHit::Priority(prio) => {
                if let Some(ref mut tm) = self.today.todo_modal {
                    tm.priority = prio;
                }
            }
            TodoModalHit::RecurringToggle(val) => {
                if let Some(ref mut tm) = self.today.todo_modal {
                    tm.recurring = val;
                    if !val && tm.focus == TodoModalField::RecurrenceDays {
                        tm.focus = TodoModalField::Title;
                        tm.cursor = tm.title.chars().count();
                        tm.anchor = None;
                    }
                }
            }
            TodoModalHit::CyclePreset(idx) => {
                if let Some(ref mut tm) = self.today.todo_modal {
                    tm.recurring = true;
                    tm.recurrence = match idx {
                        0 => TodoRecurrence::Daily,
                        1 => TodoRecurrence::Weekly,
                        2 => TodoRecurrence::Biweekly,
                        3 => TodoRecurrence::Monthly,
                        4 => TodoRecurrence::Quarterly,
                        5 => TodoRecurrence::HalfYearly,
                        6 => TodoRecurrence::Yearly,
                        _ => {
                            let n = tm.custom_days_text.trim().parse::<u16>().unwrap_or(3).clamp(1, 3650);
                            TodoRecurrence::EveryNDays(n)
                        }
                    };
                    if idx == 7 {
                        tm.focus = TodoModalField::RecurrenceDays;
                        tm.cursor = tm.custom_days_text.chars().count();
                        tm.anchor = None;
                    }
                }
            }
            TodoModalHit::ToggleDone => {
                if let Some(ref mut tm) = self.today.todo_modal {
                    tm.done = !tm.done;
                }
            }
            TodoModalHit::Delete => {
                if let Some(id) = self.today.todo_modal.as_ref().and_then(|m| m.editing_id) {
                    self.vault.data.todos.retain(|t| t.id != id);
                    self.save_vault();
                }
                self.today.todo_modal = None;
            }
            TodoModalHit::Cancel => {
                self.today.todo_modal = None;
            }
            TodoModalHit::Save => {
                self.save_todo_modal();
            }
        }
        self.request_redraw();
    }

    pub(super) fn save_todo_modal(&mut self) {
        let Some(mut tm) = self.today.todo_modal.clone() else {
            return;
        };
        let title = tm.title.trim().to_string();
        if title.is_empty() {
            if let Some(ref mut m) = self.today.todo_modal {
                m.error = Some("Please enter a task title.".to_string());
                m.focus = TodoModalField::Title;
                m.cursor = m.title.chars().count();
                m.anchor = None;
            }
            self.request_redraw();
            return;
        }
        let deadline = tm.deadline.trim().to_string();
        if !deadline.is_empty() && parse_ymd_strict(&deadline).is_none() {
            if let Some(ref mut m) = self.today.todo_modal {
                m.error = Some("Invalid deadline — use YYYY-MM-DD or clear it.".to_string());
                m.focus = TodoModalField::Deadline;
                m.cursor = m.deadline.chars().count();
                m.anchor = None;
            }
            self.request_redraw();
            return;
        }
        let recurrence = if !tm.recurring {
            TodoRecurrence::None
        } else if matches!(tm.recurrence, TodoRecurrence::EveryNDays(_)) {
            let Ok(n) = tm.custom_days_text.trim().parse::<u16>() else {
                if let Some(ref mut m) = self.today.todo_modal {
                    m.error = Some("Enter a valid number of days (1–3650).".to_string());
                    m.focus = TodoModalField::RecurrenceDays;
                    m.cursor = m.custom_days_text.chars().count();
                    m.anchor = None;
                }
                self.request_redraw();
                return;
            };
            if n == 0 || n > 3650 {
                if let Some(ref mut m) = self.today.todo_modal {
                    m.error = Some("Custom recurrence days must be between 1 and 3650.".to_string());
                    m.focus = TodoModalField::RecurrenceDays;
                }
                self.request_redraw();
                return;
            }
            TodoRecurrence::EveryNDays(n)
        } else {
            tm.recurrence
        };

        let (y, m, d, hr, mn) = local_now_civil();
        let today = format_ymd(y, m, d);
        let now_hm = format!("{hr:02}:{mn:02}");
        tm.task_note = tm.task_note.trim_end().to_string();
        tm.ending_note = tm.ending_note.trim_end().to_string();
        let pending_sub = tm.new_subtask_text.trim().to_string();
        if !pending_sub.is_empty() && tm.subtasks.len() < 32 {
            tm.subtasks.push(TodoSubtask { text: pending_sub, done: false });
        }

        if let Some(edit_id) = tm.editing_id {
            let mut spawn_next: Option<TodoItem> = None;
            if let Some(existing) = self.vault.data.todos.iter_mut().find(|t| t.id == edit_id) {
                let became_done = !existing.done && tm.done;
                existing.text = title;
                existing.deadline = deadline;
                existing.priority = tm.priority;
                existing.task_note = tm.task_note;
                existing.ending_note = tm.ending_note;
                existing.subtasks = tm.subtasks;
                existing.done = tm.done;
                if !tm.done {
                    existing.archived = false;
                }
                if became_done {
                    existing.tag = now_hm;
                    existing.date = today.clone();
                    if recurrence.is_recurring() {
                        let next_dl = recurrence.next_deadline(&existing.deadline, &today);
                        let reset_subs = existing
                            .subtasks
                            .iter()
                            .map(|s| TodoSubtask { text: s.text.clone(), done: false })
                            .collect();
                        spawn_next = Some(TodoItem {
                            id: 0,
                            text: existing.text.clone(),
                            done: false,
                            date: today.clone(),
                            tag: String::new(),
                            priority: existing.priority,
                            deadline: next_dl,
                            recurrence,
                            task_note: existing.task_note.clone(),
                            ending_note: String::new(),
                            subtasks: reset_subs,
                            archived: false,
                        });
                        existing.recurrence = TodoRecurrence::None;
                    } else {
                        existing.recurrence = TodoRecurrence::None;
                    }
                } else {
                    existing.recurrence = recurrence;
                }
            }
            if let Some(mut next_item) = spawn_next {
                next_item.id = self.vault.data.todos.iter().map(|t| t.id).max().unwrap_or(0) + 1;
                self.vault.data.todos.insert(0, next_item);
            }
        } else {
            let id = self.vault.data.todos.iter().map(|t| t.id).max().unwrap_or(0) + 1;
            self.vault.data.todos.insert(
                0,
                TodoItem {
                    id,
                    text: title,
                    done: tm.done,
                    date: today,
                    tag: if tm.done { now_hm } else { String::new() },
                    priority: tm.priority,
                    deadline,
                    recurrence,
                    task_note: tm.task_note,
                    ending_note: tm.ending_note,
                    subtasks: tm.subtasks,
                    archived: false,
                },
            );
        }

        self.today.todo_modal = None;
        self.save_vault();
        self.request_redraw();
    }

    pub(super) fn handle_todo_modal_key(&mut self, event: &winit::event::KeyEvent) -> bool {
        use winit::keyboard::{Key, NamedKey};
        if self.today.todo_modal.is_none() {
            return false;
        }
        if event.state != winit::event::ElementState::Pressed {
            return true;
        }
        let cmd = self.cmd_or_ctrl_pressed || self.ctrl_pressed;
        let shift = self.shift_pressed;

        let c2b = |s: &str, ci: usize| -> usize {
            s.char_indices().nth(ci).map(|(b, _)| b).unwrap_or(s.len())
        };
        let sel_range = |cur: usize, anc: Option<usize>, len: usize| -> Option<(usize, usize)> {
            let a = anc?.min(len);
            let c = cur.min(len);
            if a == c { None } else { Some((a.min(c), a.max(c))) }
        };

        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                self.today.todo_modal = None;
                self.request_redraw();
                return true;
            }
            Key::Named(NamedKey::Enter) if cmd => {
                self.save_todo_modal();
                return true;
            }
            Key::Named(NamedKey::Tab) => {
                if let Some(ref mut tm) = self.today.todo_modal {
                    let has_days = tm.recurring && matches!(tm.recurrence, TodoRecurrence::EveryNDays(_));
                    tm.focus = match (tm.focus, shift) {
                        (TodoModalField::Title, false) => TodoModalField::Deadline,
                        (TodoModalField::Deadline, false) => if has_days { TodoModalField::RecurrenceDays } else { TodoModalField::SubtaskInput },
                        (TodoModalField::RecurrenceDays, false) => TodoModalField::SubtaskInput,
                        (TodoModalField::SubtaskInput, false) => TodoModalField::TaskNote,
                        (TodoModalField::TaskNote, false) => TodoModalField::EndingNote,
                        (TodoModalField::EndingNote, false) => TodoModalField::Title,
                        (TodoModalField::Title, true) => TodoModalField::EndingNote,
                        (TodoModalField::EndingNote, true) => TodoModalField::TaskNote,
                        (TodoModalField::TaskNote, true) => TodoModalField::SubtaskInput,
                        (TodoModalField::SubtaskInput, true) => if has_days { TodoModalField::RecurrenceDays } else { TodoModalField::Deadline },
                        (TodoModalField::RecurrenceDays, true) => TodoModalField::Deadline,
                        (TodoModalField::Deadline, true) => TodoModalField::Title,
                    };
                    let new_len = match tm.focus {
                        TodoModalField::Title => tm.title.chars().count(),
                        TodoModalField::Deadline => tm.deadline.chars().count(),
                        TodoModalField::RecurrenceDays => tm.custom_days_text.chars().count(),
                        TodoModalField::SubtaskInput => tm.new_subtask_text.chars().count(),
                        TodoModalField::TaskNote => tm.task_note.chars().count(),
                        TodoModalField::EndingNote => tm.ending_note.chars().count(),
                    };
                    tm.cursor = new_len;
                    tm.anchor = None;
                }
                self.request_redraw();
                return true;
            }
            Key::Named(NamedKey::Enter) => {
                let focus = self.today.todo_modal.as_ref().map(|m| m.focus).unwrap_or(TodoModalField::Title);
                if focus == TodoModalField::SubtaskInput {
                    if let Some(ref mut tm) = self.today.todo_modal {
                        let txt = tm.new_subtask_text.trim().to_string();
                        if !txt.is_empty() && tm.subtasks.len() < 32 {
                            tm.subtasks.push(TodoSubtask { text: txt, done: false });
                            tm.new_subtask_text.clear();
                            tm.done = false;
                            tm.cursor = 0;
                            tm.anchor = None;
                        }
                    }
                    self.request_redraw();
                } else if matches!(focus, TodoModalField::TaskNote | TodoModalField::EndingNote) {
                    if let Some(ref mut tm) = self.today.todo_modal {
                        let buf = if focus == TodoModalField::TaskNote { &mut tm.task_note } else { &mut tm.ending_note };
                        super::home_page::insert_newline_with_bullet_continue(buf, &mut tm.cursor, &mut tm.anchor);
                    }
                    self.request_redraw();
                } else {
                    self.save_todo_modal();
                }
                return true;
            }
            Key::Named(NamedKey::ArrowLeft) => {
                if let Some(ref mut tm) = self.today.todo_modal {
                    let len = match tm.focus {
                        TodoModalField::Title => tm.title.chars().count(),
                        TodoModalField::Deadline => tm.deadline.chars().count(),
                        TodoModalField::RecurrenceDays => tm.custom_days_text.chars().count(),
                        TodoModalField::SubtaskInput => tm.new_subtask_text.chars().count(),
                        TodoModalField::TaskNote => tm.task_note.chars().count(),
                        TodoModalField::EndingNote => tm.ending_note.chars().count(),
                    };
                    let cur = tm.cursor.min(len);
                    if shift {
                        if tm.anchor.is_none() { tm.anchor = Some(cur); }
                        tm.cursor = cur.saturating_sub(1);
                    } else if let Some((a, _)) = sel_range(cur, tm.anchor, len) {
                        tm.cursor = a;
                        tm.anchor = None;
                    } else {
                        tm.cursor = cur.saturating_sub(1);
                        tm.anchor = None;
                    }
                }
                self.request_redraw();
                return true;
            }
            Key::Named(NamedKey::ArrowRight) => {
                if let Some(ref mut tm) = self.today.todo_modal {
                    let len = match tm.focus {
                        TodoModalField::Title => tm.title.chars().count(),
                        TodoModalField::Deadline => tm.deadline.chars().count(),
                        TodoModalField::RecurrenceDays => tm.custom_days_text.chars().count(),
                        TodoModalField::SubtaskInput => tm.new_subtask_text.chars().count(),
                        TodoModalField::TaskNote => tm.task_note.chars().count(),
                        TodoModalField::EndingNote => tm.ending_note.chars().count(),
                    };
                    let cur = tm.cursor.min(len);
                    if shift {
                        if tm.anchor.is_none() { tm.anchor = Some(cur); }
                        tm.cursor = (cur + 1).min(len);
                    } else if let Some((_, b)) = sel_range(cur, tm.anchor, len) {
                        tm.cursor = b;
                        tm.anchor = None;
                    } else {
                        tm.cursor = (cur + 1).min(len);
                        tm.anchor = None;
                    }
                }
                self.request_redraw();
                return true;
            }
            Key::Named(NamedKey::ArrowUp) | Key::Named(NamedKey::ArrowDown) => {
                let delta = if matches!(event.logical_key, Key::Named(NamedKey::ArrowUp)) { -1 } else { 1 };
                let (win_w, win_h, sf) = self.window.as_ref().map(|w| {
                    let sz = w.inner_size();
                    (sz.width.max(1), sz.height.max(1), self.effective_scale_factor(w.scale_factor()))
                }).unwrap_or((1280, 720, 1.0));
                let s = sf as f32;
                let body_sz = (12.5 * s).clamp(11.0, 20.0);
                let field_style = TextStyle::ui(body_sz, false);
                let (_, _, _, _, _, _, tn_rect, en_rect) = self.layout_todo_modal(win_w, win_h, sf);
                if let Some(ref mut tm) = self.today.todo_modal {
                    let (txt_opt, box_w) = match tm.focus {
                        TodoModalField::TaskNote => (Some(tm.task_note.as_str()), tn_rect.2),
                        TodoModalField::EndingNote => (Some(tm.ending_note.as_str()), en_rect.2),
                        _ => (None, 0),
                    };
                    if let Some(txt) = txt_opt {
                        let inner_w = (box_w as f32 - 28.0 * s).max(60.0);
                        let cur = tm.cursor.min(txt.chars().count());
                        if shift && tm.anchor.is_none() { tm.anchor = Some(cur); }
                        if !shift { tm.anchor = None; }
                        tm.cursor = move_cursor_vertical(txt, cur, delta, inner_w, field_style);
                    }
                }
                self.request_redraw();
                return true;
            }
            Key::Named(NamedKey::Home) | Key::Named(NamedKey::End) => {
                let to_end = matches!(event.logical_key, Key::Named(NamedKey::End));
                if let Some(ref mut tm) = self.today.todo_modal {
                    let len = match tm.focus {
                        TodoModalField::Title => tm.title.chars().count(),
                        TodoModalField::Deadline => tm.deadline.chars().count(),
                        TodoModalField::RecurrenceDays => tm.custom_days_text.chars().count(),
                        TodoModalField::SubtaskInput => tm.new_subtask_text.chars().count(),
                        TodoModalField::TaskNote => tm.task_note.chars().count(),
                        TodoModalField::EndingNote => tm.ending_note.chars().count(),
                    };
                    if shift && tm.anchor.is_none() { tm.anchor = Some(tm.cursor.min(len)); }
                    if !shift { tm.anchor = None; }
                    tm.cursor = if to_end { len } else { 0 };
                }
                self.request_redraw();
                return true;
            }
            Key::Named(NamedKey::Backspace) | Key::Named(NamedKey::Delete) => {
                let is_del = matches!(event.logical_key, Key::Named(NamedKey::Delete));
                if let Some(ref mut tm) = self.today.todo_modal {
                    let buf = match tm.focus {
                        TodoModalField::Title => &mut tm.title,
                        TodoModalField::Deadline => &mut tm.deadline,
                        TodoModalField::RecurrenceDays => &mut tm.custom_days_text,
                        TodoModalField::SubtaskInput => &mut tm.new_subtask_text,
                        TodoModalField::TaskNote => &mut tm.task_note,
                        TodoModalField::EndingNote => &mut tm.ending_note,
                    };
                    let len = buf.chars().count();
                    let cur = tm.cursor.min(len);
                    if let Some((a, b)) = sel_range(cur, tm.anchor, len) {
                        let ba = c2b(buf, a);
                        let bb = c2b(buf, b);
                        buf.replace_range(ba..bb, "");
                        tm.cursor = a;
                        tm.anchor = None;
                    } else if is_del && cur < len {
                        let ba = c2b(buf, cur);
                        let bb = c2b(buf, cur + 1);
                        buf.replace_range(ba..bb, "");
                    } else if !is_del && cur > 0 {
                        let ba = c2b(buf, cur - 1);
                        let bb = c2b(buf, cur);
                        buf.replace_range(ba..bb, "");
                        tm.cursor = cur - 1;
                    }
                    tm.error = None;
                }
                self.request_redraw();
                return true;
            }
            Key::Character(ch) if cmd => {
                let low = ch.to_ascii_lowercase();
                if low == "a" {
                    if let Some(ref mut tm) = self.today.todo_modal {
                        let len = match tm.focus {
                            TodoModalField::Title => tm.title.chars().count(),
                            TodoModalField::Deadline => tm.deadline.chars().count(),
                            TodoModalField::RecurrenceDays => tm.custom_days_text.chars().count(),
                            TodoModalField::SubtaskInput => tm.new_subtask_text.chars().count(),
                            TodoModalField::TaskNote => tm.task_note.chars().count(),
                            TodoModalField::EndingNote => tm.ending_note.chars().count(),
                        };
                        tm.anchor = Some(0);
                        tm.cursor = len;
                    }
                    self.request_redraw();
                } else if low == "c" || low == "x" {
                    let cut = low == "x";
                    if let Some(ref mut tm) = self.today.todo_modal {
                        let buf = match tm.focus {
                            TodoModalField::Title => &mut tm.title,
                            TodoModalField::Deadline => &mut tm.deadline,
                            TodoModalField::RecurrenceDays => &mut tm.custom_days_text,
                            TodoModalField::SubtaskInput => &mut tm.new_subtask_text,
                            TodoModalField::TaskNote => &mut tm.task_note,
                            TodoModalField::EndingNote => &mut tm.ending_note,
                        };
                        let len = buf.chars().count();
                        if let Some((a, b)) = sel_range(tm.cursor, tm.anchor, len) {
                            let ba = c2b(buf, a);
                            let bb = c2b(buf, b);
                            let slice = buf[ba..bb].to_string();
                            let _ = Self::copy_text_to_os_clipboard(&slice);
                            if cut {
                                buf.replace_range(ba..bb, "");
                                tm.cursor = a;
                                tm.anchor = None;
                            }
                        }
                    }
                    self.request_redraw();
                } else if low == "v" {
                    if let Ok(raw) = Self::read_text_from_os_clipboard() {
                        if let Some(ref mut tm) = self.today.todo_modal {
                            let multiline = matches!(tm.focus, TodoModalField::TaskNote | TodoModalField::EndingNote);
                            let filtered: String = match tm.focus {
                                TodoModalField::Deadline => raw.chars().filter(|c| c.is_ascii_digit() || *c == '-').take(10).collect(),
                                TodoModalField::RecurrenceDays => raw.chars().filter(|c| c.is_ascii_digit()).take(4).collect(),
                                _ => raw.replace("\r\n", "\n").chars().filter(|c| if multiline { !c.is_control() || *c == '\n' } else { !c.is_control() }).collect(),
                            };
                            let buf = match tm.focus {
                                TodoModalField::Title => &mut tm.title,
                                TodoModalField::Deadline => &mut tm.deadline,
                                TodoModalField::RecurrenceDays => &mut tm.custom_days_text,
                                TodoModalField::SubtaskInput => &mut tm.new_subtask_text,
                                TodoModalField::TaskNote => &mut tm.task_note,
                                TodoModalField::EndingNote => &mut tm.ending_note,
                            };
                            let len = buf.chars().count();
                            if let Some((a, b)) = sel_range(tm.cursor, tm.anchor, len) {
                                let ba = c2b(buf, a);
                                let bb = c2b(buf, b);
                                buf.replace_range(ba..bb, "");
                                tm.cursor = a;
                                tm.anchor = None;
                            }
                            let pos = c2b(buf, tm.cursor.min(buf.chars().count()));
                            buf.insert_str(pos, &filtered);
                            tm.cursor += filtered.chars().count();
                            tm.error = None;
                        }
                        self.request_redraw();
                    }
                } else if low == "b" || low == "i" || low == "u" {
                    let kind = match low.as_str() {
                        "b" => 0,
                        "i" => 1,
                        _ => 2,
                    };
                    if let Some(ref mut tm) = self.today.todo_modal {
                        if matches!(tm.focus, TodoModalField::TaskNote | TodoModalField::EndingNote) {
                            let buf = if tm.focus == TodoModalField::TaskNote { &mut tm.task_note } else { &mut tm.ending_note };
                            super::home_page::apply_inline_format(buf, &mut tm.cursor, &mut tm.anchor, kind);
                            self.request_redraw();
                        }
                    }
                }
                return true;
            }
            _ => {}
        }

        // Regular character input
        if !cmd {
            if let Some(txt) = &event.text {
                if let Some(ref mut tm) = self.today.todo_modal {
                    let clean: String = match tm.focus {
                        TodoModalField::Deadline => txt.chars().filter(|c| c.is_ascii_digit() || *c == '-').collect(),
                        TodoModalField::RecurrenceDays => txt.chars().filter(|c| c.is_ascii_digit()).collect(),
                        _ => txt.chars().filter(|c| !c.is_control()).collect(),
                    };
                    if !clean.is_empty() {
                        let max_len = match tm.focus {
                            TodoModalField::Title | TodoModalField::SubtaskInput => 180,
                            TodoModalField::Deadline => 10,
                            TodoModalField::RecurrenceDays => 4,
                            TodoModalField::TaskNote | TodoModalField::EndingNote => 16_000,
                        };
                        let buf = match tm.focus {
                            TodoModalField::Title => &mut tm.title,
                            TodoModalField::Deadline => &mut tm.deadline,
                            TodoModalField::RecurrenceDays => &mut tm.custom_days_text,
                            TodoModalField::SubtaskInput => &mut tm.new_subtask_text,
                            TodoModalField::TaskNote => &mut tm.task_note,
                            TodoModalField::EndingNote => &mut tm.ending_note,
                        };
                        let len = buf.chars().count();
                        if let Some((a, b)) = sel_range(tm.cursor, tm.anchor, len) {
                            let ba = c2b(buf, a);
                            let bb = c2b(buf, b);
                            buf.replace_range(ba..bb, "");
                            tm.cursor = a;
                            tm.anchor = None;
                        }
                        if buf.chars().count() + clean.chars().count() <= max_len {
                            let pos = c2b(buf, tm.cursor.min(buf.chars().count()));
                            buf.insert_str(pos, &clean);
                            tm.cursor += clean.chars().count();
                            tm.error = None;
                        }
                        self.request_redraw();
                    }
                }
            }
        }
        true
    }
}
