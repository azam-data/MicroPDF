//! Today View modal dialogs: Prayer Location & Mazhab Settings and Log Finished Book (R4).

use super::home_page::{draw_centered_label, parse_ymd, pt_in};
use super::state::{MarkFinishedHit, PdfViewerApp, PrayerModalHit};
use super::ui_draw::{
    draw_icon, draw_star_icon, draw_text, draw_text_clipped, draw_text_vcenter, fill_rounded_rect,
    fill_rounded_rect_alpha, measure_text, stroke_rounded_rect, UiIcon,
};
use crate::prayer_times::{
    cities_for_country, format_tz_offset, format_ymd, local_now_civil, unique_countries,
};
use crate::vault::{CalcMethod, FinishedEpub, Mazhab};

impl<'a> PdfViewerApp<'a> {
    // --- Prayer Location & Mazhab Modal ---

    fn layout_prayer_modal(
        &self,
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) -> ((i32, i32, u32, u32), Vec<(i32, i32, u32, u32, PrayerModalHit)>) {
        let s = sf as f32;
        let mw = ((470.0 * s).round() as u32).min(buf_w.saturating_sub(32));
        let mh = (340.0 * s).round() as u32;
        let mx = ((buf_w.saturating_sub(mw)) / 2) as i32;
        let my = ((buf_h.saturating_sub(mh)) / 2) as i32;
        let pad = (20.0 * s).round() as i32;
        let arrow_w = (28.0 * s).round() as u32;
        let row_h = (28.0 * s).round() as u32;

        let mut hits = Vec::new();
        let y_country = my + (56.0 * s).round() as i32;
        let y_city = y_country + (40.0 * s).round() as i32;
        let y_mazhab = y_city + (44.0 * s).round() as i32;
        let y_method = y_mazhab + (42.0 * s).round() as i32;
        let y_dst = y_method + (38.0 * s).round() as i32;

        let right_edge = mx + mw as i32 - pad;
        hits.push((right_edge - arrow_w as i32 * 2 - 6, y_country, arrow_w, row_h, PrayerModalHit::CountryPrev));
        hits.push((right_edge - arrow_w as i32, y_country, arrow_w, row_h, PrayerModalHit::CountryNext));
        hits.push((right_edge - arrow_w as i32 * 2 - 6, y_city, arrow_w, row_h, PrayerModalHit::CityPrev));
        hits.push((right_edge - arrow_w as i32, y_city, arrow_w, row_h, PrayerModalHit::CityNext));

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
        let sub_sz = (11.5 * s).clamp(10.0, 20.0);
        draw_text(buffer, buf_w, buf_h, mx + pad, my + (16.0 * s).round() as i32, "Prayer Location & Mazhab", (15.0 * s).clamp(12.0, 24.0), theme.text_primary, true);

        let countries = unique_countries();
        let country = countries[pm.country_idx % countries.len()];
        let cities = cities_for_country(country);
        let preset = cities[pm.city_idx % cities.len()];

        let y_country = my + (56.0 * s).round() as i32;
        let y_city = y_country + (40.0 * s).round() as i32;
        let y_mazhab = y_city + (44.0 * s).round() as i32;
        let y_method = y_mazhab + (42.0 * s).round() as i32;
        let y_dst = y_method + (38.0 * s).round() as i32;

        draw_text(buffer, buf_w, buf_h, mx + pad, y_country + (6.0 * s).round() as i32, &format!("Country: {country}"), sub_sz, theme.text_primary, false);
        draw_text(buffer, buf_w, buf_h, mx + pad, y_city + (6.0 * s).round() as i32, &format!("City: {}", preset.city), sub_sz, theme.text_primary, false);
        draw_text(buffer, buf_w, buf_h, mx + pad, y_method + (6.0 * s).round() as i32, &format!("Method: {}", pm.method.label()), sub_sz, theme.text_primary, false);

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
            let active = matches!(
                (hit, pm.mazhab),
                (PrayerModalHit::MazhabShafi, Mazhab::Shafi) | (PrayerModalHit::MazhabHanafi, Mazhab::Hanafi)
            ) || (hit == PrayerModalHit::ToggleDst && dst_on);
            let is_save = hit == PrayerModalHit::Save;
            let bg = if is_save || active { theme.accent } else { theme.surface_elevated };
            let fg = if is_save || active { theme.text_on_accent } else { theme.text_primary };
            fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0, bg);
            stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0, if is_save || active { theme.accent } else { theme.border_subtle });
            match hit {
                PrayerModalHit::CountryPrev | PrayerModalHit::CityPrev | PrayerModalHit::MethodPrev => {
                    draw_icon(buffer, buf_w, buf_h, UiIcon::ChevronLeft, rx + ((rw - ic_sz) / 2) as i32, ry + ((rh - ic_sz) / 2) as i32, ic_sz, fg);
                }
                PrayerModalHit::CountryNext | PrayerModalHit::CityNext | PrayerModalHit::MethodNext => {
                    draw_icon(buffer, buf_w, buf_h, UiIcon::ChevronRight, rx + ((rw - ic_sz) / 2) as i32, ry + ((rh - ic_sz) / 2) as i32, ic_sz, fg);
                }
                _ => {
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
                    let lw = measure_text(lbl, sub_sz, is_save || active);
                    draw_text_vcenter(buffer, buf_w, buf_h, rx + ((rw as f32 - lw) * 0.5).round() as i32, ry, rh, rx + rw as i32, lbl, sub_sz, fg, is_save || active);
                }
            }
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
        if hit == PrayerModalHit::InsideModal {
            return;
        }
        let Some(ref mut pm) = self.today.prayer_modal else {
            return;
        };
        let countries = unique_countries();
        match hit {
            PrayerModalHit::InsideModal => {}
            PrayerModalHit::CountryPrev => {
                pm.country_idx = if pm.country_idx == 0 { countries.len() - 1 } else { pm.country_idx - 1 };
                pm.city_idx = 0;
                pm.method = cities_for_country(countries[pm.country_idx])[0].default_method;
            }
            PrayerModalHit::CountryNext => {
                pm.country_idx = (pm.country_idx + 1) % countries.len();
                pm.city_idx = 0;
                pm.method = cities_for_country(countries[pm.country_idx])[0].default_method;
            }
            PrayerModalHit::CityPrev => {
                let cities = cities_for_country(countries[pm.country_idx]);
                pm.city_idx = if pm.city_idx == 0 { cities.len() - 1 } else { pm.city_idx - 1 };
            }
            PrayerModalHit::CityNext => {
                let cities = cities_for_country(countries[pm.country_idx]);
                pm.city_idx = (pm.city_idx + 1) % cities.len();
            }
            PrayerModalHit::MazhabShafi => pm.mazhab = Mazhab::Shafi,
            PrayerModalHit::MazhabHanafi => pm.mazhab = Mazhab::Hanafi,
            PrayerModalHit::MethodPrev => {
                let idx = CalcMethod::ALL.iter().position(|&m| m == pm.method).unwrap_or(0);
                pm.method = CalcMethod::ALL[if idx == 0 { CalcMethod::ALL.len() - 1 } else { idx - 1 }];
            }
            PrayerModalHit::MethodNext => {
                let idx = CalcMethod::ALL.iter().position(|&m| m == pm.method).unwrap_or(0);
                pm.method = CalcMethod::ALL[(idx + 1) % CalcMethod::ALL.len()];
            }
            PrayerModalHit::ToggleDst => {
                pm.dst_mode = pm.dst_mode.next();
            }
            PrayerModalHit::Save => {
                let cities = cities_for_country(countries[pm.country_idx]);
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
            draw_text_clipped(buffer, buf_w, buf_h, mx + pad, my + (274.0 * s).round() as i32, mx + mw as i32 - pad, err, lbl_sz, 0x00DC_2626, true);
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
}
