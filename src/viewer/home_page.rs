//! Pinned `Today` Tab (`src/viewer/home_page.rs`) & Prayer / Mark-Finished Modals.
//!
//! Pure CPU-rendered into `softbuffer` (`0x00RRGGBB`) via `ui_draw.rs`, harmonized
//! across all 6 `ReadingFilter` palettes via `DashboardPalette`.

use super::render::{blend_rect_rgba, fill_rect_clipped};
use super::state::*;
use super::theme::DashboardPalette;
use super::ui_draw::*;
use crate::prayer_times::{
    cities_for_country, compute_prayer_times, format_hhmm, format_tz_offset, format_ymd,
    now_civil, unique_countries,
};
use crate::vault::{CalcMethod, DiaryEntry, FinishedEpub, Mazhab, TodoItem};

#[derive(Copy, Clone, Debug)]
struct HomeHitBox {
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    hit: HomeHit,
}

fn wrap_lines(text: &str, max_w: f32, size_px: f32) -> Vec<String> {
    let mut lines = Vec::new();
    for raw_line in text.split('\n') {
        if raw_line.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut cur = String::new();
        for word in raw_line.split_whitespace() {
            let cand = if cur.is_empty() {
                word.to_string()
            } else {
                format!("{cur} {word}")
            };
            if measure_text(&cand, size_px, false) <= max_w {
                cur = cand;
            } else {
                if !cur.is_empty() {
                    lines.push(cur);
                }
                cur = word.to_string();
            }
        }
        lines.push(cur);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

impl<'a> PdfViewerApp<'a> {
    /// Records an EPUB page visit for today's automatic reading momentum.
    pub(super) fn record_epub_page_visit(&mut self) {
        if !self.vault_unlocked || self.active_doc_kind() != super::theme::DocKind::Epub {
            return;
        }
        let (y, m, d, _, _) = now_civil(self.vault_data.prayer.tz_offset_min);
        let ymd = format_ymd(y, m, d);
        let book_key = self
            .file_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("epub");
        let visit_key = format!("{ymd}|{book_key}|{}", self.current_page_index);
        if self.vault_data.epub_visited_pages.insert(visit_key) {
            let entry = self.vault_data.epub_daily_pages.entry(ymd).or_insert(0);
            *entry = entry.saturating_add(1);
            self.save_vault();
        }
    }

    pub(super) fn open_mark_finished_modal(&mut self) {
        if !self.vault_unlocked {
            return;
        }
        let epub_path = if self.active_doc_kind() == super::theme::DocKind::Epub {
            Some((self.file_path.clone(), self.total_pages().max(1) as u32))
        } else {
            self.tabs.iter().find_map(|t| {
                if super::theme::DocKind::from_path(&t.file_path) == super::theme::DocKind::Epub {
                    let pages = t.doc.as_ref().map(|d| d.pages().len() as u32).unwrap_or(200);
                    Some((t.file_path.clone(), pages.max(1)))
                } else {
                    None
                }
            })
        };
        let (title, pages) = match epub_path {
            Some((p, pg)) => (
                p.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Untitled EPUB")
                    .replace('_', " "),
                pg,
            ),
            None => ("Finished EPUB".to_string(), 250),
        };
        self.mark_finished_modal = Some(MarkFinishedModal {
            title,
            author: "Unknown Author".to_string(),
            genre: "Non-Fiction".to_string(),
            pages,
        });
        self.request_redraw();
    }

    fn compute_epub_momentum(&self) -> (u32, u32, u32, u32) {
        let (y, m, d, _, _) = now_civil(self.vault_data.prayer.tz_offset_min);
        let today_str = format_ymd(y, m, d);
        let month_prefix = format!("{y:04}-{m:02}-");
        let year_prefix = format!("{y:04}-");

        let today = *self.vault_data.epub_daily_pages.get(&today_str).unwrap_or(&0);
        let mut week = 0u32;
        let mut month = 0u32;
        let mut year = 0u32;

        // Build last 7 days strings simply via unix_to_civil
        let now_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|dur| dur.as_secs() as i64)
            .unwrap_or(0);
        let mut week_dates = Vec::with_capacity(7);
        for offset in 0..7i64 {
            let (wy, wm, wd, _, _) = crate::prayer_times::unix_to_civil(
                now_secs - offset * 86_400,
                self.vault_data.prayer.tz_offset_min,
            );
            week_dates.push(format_ymd(wy, wm, wd));
        }

        for (date_k, &pages) in &self.vault_data.epub_daily_pages {
            if week_dates.iter().any(|wd| wd == date_k) {
                week = week.saturating_add(pages);
            }
            if date_k.starts_with(&month_prefix) {
                month = month.saturating_add(pages);
            }
            if date_k.starts_with(&year_prefix) {
                year = year.saturating_add(pages);
            }
        }
        (today, week, month, year)
    }

    fn layout_today_page(
        &self,
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) -> (Vec<HomeHitBox>, (i32, i32, u32, u32)) {
        let s = sf as f32;
        let avail_h = buf_h.saturating_sub(top_bars_h + status_bar_h);
        let pad_x = (24.0 * s).round() as i32;
        let pad_y = (16.0 * s).round() as i32;
        let cw = buf_w.saturating_sub((pad_x * 2) as u32).min((1240.0 * s).round() as u32);
        let cx = ((buf_w.saturating_sub(cw)) / 2) as i32;
        let cy = top_bars_h as i32 + pad_y;
        let gap = (14.0 * s).round() as i32;

        let mut hits = Vec::new();

        // Header + Prayer strip (top 68px)
        let hdr_h = (66.0 * s).round() as u32;
        let prayer_w = (460.0 * s).round().min(cw as f32 * 0.52) as u32;
        let prayer_x = cx + cw as i32 - prayer_w as i32;
        let gear_sz = (22.0 * s).round() as u32;
        hits.push(HomeHitBox {
            x: prayer_x + prayer_w as i32 - gear_sz as i32 - (8.0 * s).round() as i32,
            y: cy + (6.0 * s).round() as i32,
            w: gear_sz,
            h: gear_sz,
            hit: HomeHit::PrayerSettings,
        });

        // Row 1: Reading Momentum (58%) + Water Log (42%)
        let r1_y = cy + hdr_h as i32 + gap;
        let r1_h = (112.0 * s).round() as u32;
        let mom_w = ((cw as i32 - gap) as f32 * 0.58).round() as u32;
        let water_x = cx + mom_w as i32 + gap;
        let water_w = cw.saturating_sub(mom_w + gap as u32);

        let goal = self.vault_data.water_goal.max(1).min(12);
        let cup_gap = (6.0 * s).round() as i32;
        let w_pad = (14.0 * s).round() as i32;
        let cups_w = water_w.saturating_sub((w_pad * 2) as u32) as i32;
        let cup_w = ((cups_w - cup_gap * (goal as i32 - 1)) / goal as i32).max(16) as u32;
        let cup_y = r1_y + (42.0 * s).round() as i32;
        let cup_h = (30.0 * s).round() as u32;
        for i in 0..goal {
            hits.push(HomeHitBox {
                x: water_x + w_pad + (i as i32) * (cup_w as i32 + cup_gap),
                y: cup_y,
                w: cup_w,
                h: cup_h,
                hit: HomeHit::WaterCup(i + 1),
            });
        }
        let btn_w = (46.0 * s).round() as u32;
        let btn_h = (20.0 * s).round() as u32;
        let wbtn_y = r1_y + r1_h as i32 - btn_h as i32 - (10.0 * s).round() as i32;
        hits.push(HomeHitBox {
            x: water_x + water_w as i32 - w_pad - btn_w as i32 * 2 - 6,
            y: wbtn_y,
            w: (32.0 * s).round() as u32,
            h: btn_h,
            hit: HomeHit::WaterDelta(-1),
        });
        hits.push(HomeHitBox {
            x: water_x + water_w as i32 - w_pad - btn_w as i32 - 4,
            y: wbtn_y,
            w: btn_w + 4,
            h: btn_h,
            hit: HomeHit::WaterDelta(1),
        });

        // Row 2: 3 equal columns (Focus, Scratchpad, Work Diary)
        let r2_y = r1_y + r1_h as i32 + gap;
        let rem_h = (cy + avail_h as i32 - pad_y * 2 - r2_y).max((260.0 * s).round() as i32);
        let r2_h = ((rem_h as f32 * 0.50).round() as u32).clamp((170.0 * s).round() as u32, (265.0 * s).round() as u32);
        let col_w = ((cw as i32 - gap * 2) / 3).max(160) as u32;
        let c1_x = cx;
        let c2_x = cx + col_w as i32 + gap;
        let c3_x = c2_x + col_w as i32 + gap;
        let c_pad = (12.0 * s).round() as i32;
        let inp_h = (26.0 * s).round() as u32;
        let add_w = (48.0 * s).round() as u32;

        // Todo header Clear Done + input + scroll area
        hits.push(HomeHitBox {
            x: c1_x + col_w as i32 - c_pad - (64.0 * s).round() as i32,
            y: r2_y + (10.0 * s).round() as i32,
            w: (64.0 * s).round() as u32,
            h: (20.0 * s).round() as u32,
            hit: HomeHit::TodoClearDone,
        });
        let inp_y = r2_y + (36.0 * s).round() as i32;
        hits.push(HomeHitBox {
            x: c1_x + c_pad,
            y: inp_y,
            w: col_w.saturating_sub((c_pad * 2) as u32 + add_w + 6),
            h: inp_h,
            hit: HomeHit::TodoInput,
        });
        hits.push(HomeHitBox {
            x: c1_x + col_w as i32 - c_pad - add_w as i32,
            y: inp_y,
            w: add_w,
            h: inp_h,
            hit: HomeHit::TodoAdd,
        });
        let list_y = inp_y + inp_h as i32 + (8.0 * s).round() as i32;
        let list_h = (r2_y + r2_h as i32 - list_y - (10.0 * s).round() as i32).max(40) as u32;
        hits.push(HomeHitBox {
            x: c1_x + c_pad,
            y: list_y,
            w: col_w.saturating_sub((c_pad * 2) as u32),
            h: list_h,
            hit: HomeHit::TodoScrollArea,
        });
        let row_h = (26.0 * s).round() as i32;
        let todo_scroll = self.home_todo_scroll.max(0.0) as i32;
        for i in 0..self.vault_data.todos.len() {
            let ry = list_y + (i as i32) * (row_h + 4) - todo_scroll;
            if ry + row_h > list_y && ry < list_y + list_h as i32 {
                hits.push(HomeHitBox {
                    x: c1_x + c_pad,
                    y: ry,
                    w: col_w.saturating_sub((c_pad * 2) as u32),
                    h: row_h as u32,
                    hit: HomeHit::TodoToggle(i),
                });
            }
        }

        // Scratchpad clear + editor box
        hits.push(HomeHitBox {
            x: c2_x + col_w as i32 - c_pad - (44.0 * s).round() as i32,
            y: r2_y + (10.0 * s).round() as i32,
            w: (44.0 * s).round() as u32,
            h: (20.0 * s).round() as u32,
            hit: HomeHit::ScratchpadClear,
        });
        let scr_y = r2_y + (36.0 * s).round() as i32;
        let scr_h = (r2_y + r2_h as i32 - scr_y - (24.0 * s).round() as i32).max(40) as u32;
        hits.push(HomeHitBox {
            x: c2_x + c_pad,
            y: scr_y,
            w: col_w.saturating_sub((c_pad * 2) as u32),
            h: scr_h,
            hit: HomeHit::Scratchpad,
        });
        hits.push(HomeHitBox {
            x: c2_x + c_pad,
            y: scr_y,
            w: col_w.saturating_sub((c_pad * 2) as u32),
            h: scr_h,
            hit: HomeHit::ScratchScrollArea,
        });

        // Work Diary input + Save + scroll area
        hits.push(HomeHitBox {
            x: c3_x + c_pad,
            y: inp_y,
            w: col_w.saturating_sub((c_pad * 2) as u32 + add_w + 6),
            h: inp_h,
            hit: HomeHit::DiaryInput,
        });
        hits.push(HomeHitBox {
            x: c3_x + col_w as i32 - c_pad - add_w as i32,
            y: inp_y,
            w: add_w,
            h: inp_h,
            hit: HomeHit::DiarySave,
        });
        hits.push(HomeHitBox {
            x: c3_x + c_pad,
            y: list_y,
            w: col_w.saturating_sub((c_pad * 2) as u32),
            h: list_h,
            hit: HomeHit::DiaryScrollArea,
        });

        // Row 3: Finished EPUBs Table (65%) + 12-Month Calendar (35%)
        let r3_y = r2_y + r2_h as i32 + gap;
        let r3_h = (cy + avail_h as i32 - pad_y * 2 - r3_y).max((150.0 * s).round() as i32) as u32;
        let books_w = ((cw as i32 - gap) as f32 * 0.65).round() as u32;
        let cal_x = cx + books_w as i32 + gap;
        let cal_w = cw.saturating_sub(books_w + gap as u32);

        let pm_sz = (20.0 * s).round() as u32;
        let log_w = (76.0 * s).round() as u32;
        hits.push(HomeHitBox {
            x: cx + books_w as i32 - c_pad - pm_sz as i32 * 2 - (38.0 * s).round() as i32 - log_w as i32,
            y: r3_y + (14.0 * s).round() as i32,
            w: log_w,
            h: pm_sz,
            hit: HomeHit::MarkCurrentEpubFinished,
        });
        hits.push(HomeHitBox {
            x: cx + books_w as i32 - c_pad - pm_sz as i32 * 2 - (30.0 * s).round() as i32,
            y: r3_y + (14.0 * s).round() as i32,
            w: pm_sz,
            h: pm_sz,
            hit: HomeHit::TargetDelta(-1),
        });
        hits.push(HomeHitBox {
            x: cx + books_w as i32 - c_pad - pm_sz as i32,
            y: r3_y + (14.0 * s).round() as i32,
            w: pm_sz,
            h: pm_sz,
            hit: HomeHit::TargetDelta(1),
        });
        hits.push(HomeHitBox {
            x: cx + c_pad,
            y: r3_y + (46.0 * s).round() as i32,
            w: books_w.saturating_sub((c_pad * 2) as u32),
            h: r3_h.saturating_sub((56.0 * s).round() as u32),
            hit: HomeHit::BooksScrollArea,
        });

        let _ = (cal_x, cal_w);
        (hits, (cx, cy, cw, avail_h))
    }

    pub(super) fn draw_today_page(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) {
        let pal = DashboardPalette::from_reading_filter(self.reading_filter);
        let s = sf as f32;
        fill_rect_clipped(buffer, buf_w, buf_h, 0, top_bars_h as i32, buf_w, buf_h.saturating_sub(top_bars_h + status_bar_h), pal.bg);

        let (hits, (cx, cy, cw, _)) = self.layout_today_page(buf_w, buf_h, top_bars_h, status_bar_h, sf);
        let gap = (14.0 * s).round() as i32;
        let rad = (12.0 * s).clamp(8.0, 16.0);
        let sm_rad = (8.0 * s).clamp(5.0, 10.0);

        let (year, month, day, hour, min) = now_civil(self.vault_data.prayer.tz_offset_min);
        let now_mins = (hour as i32) * 60 + (min as i32);
        let greeting = if hour < 12 {
            "Good Morning"
        } else if hour < 17 {
            "Good Afternoon"
        } else {
            "Good Evening"
        };

        let title_sz = (20.0 * s).clamp(16.0, 32.0);
        let h2_sz = (13.0 * s).clamp(11.0, 22.0);
        let body_sz = (11.5 * s).clamp(10.0, 18.0);
        let small_sz = (10.0 * s).clamp(9.0, 16.0);

        // Header Left
        draw_text(buffer, buf_w, buf_h, cx, cy + 2, greeting, title_sz, pal.fg, true);
        let date_str = format!("{:04}-{:02}-{:02} · {}, {}", year, month, day, self.vault_data.prayer.city, self.vault_data.prayer.country);
        draw_text(buffer, buf_w, buf_h, cx, cy + (28.0 * s).round() as i32, &date_str, body_sz, pal.muted, false);
        draw_text(buffer, buf_w, buf_h, cx, cy + (46.0 * s).round() as i32, "Small, steady pages build a library; quiet hours build a life.", small_sz, pal.muted, false);

        // Header Right: Compact 5-Time Prayer + Sunrise/Sunset Strip
        let hdr_h = (66.0 * s).round() as u32;
        let prayer_w = (460.0 * s).round().min(cw as f32 * 0.52) as u32;
        let prayer_x = cx + cw as i32 - prayer_w as i32;
        fill_rounded_rect(buffer, buf_w, buf_h, prayer_x, cy, prayer_w, hdr_h, rad, pal.card);
        stroke_rounded_rect(buffer, buf_w, buf_h, prayer_x, cy, prayer_w, hdr_h, rad, pal.border);

        let pt = compute_prayer_times(year, month, day, &self.vault_data.prayer);
        let slots = [
            ("Fajr", pt.fajr, true),
            ("Sunrise", pt.sunrise, false),
            ("Dhuhr", pt.dhuhr, true),
            ("Asr", pt.asr, true),
            ("Maghrib", pt.maghrib, true),
            ("Sunset", pt.sunset, false),
            ("Isha", pt.isha, true),
        ];
        let next_idx = slots
            .iter()
            .position(|&(_, m, is_salah)| is_salah && m > now_mins)
            .unwrap_or(0);

        let p_hdr = format!(
            "Prayer & Sun ({}) · Next: {} {}",
            self.vault_data.prayer.mazhab.short_label(),
            slots[next_idx].0,
            format_hhmm(slots[next_idx].1)
        );
        draw_text_clipped(buffer, buf_w, buf_h, prayer_x + 10, cy + 7, prayer_x + prayer_w as i32 - 34, &p_hdr, small_sz, pal.muted, true);

        // Gear button
        if let Some(gb) = hits.iter().find(|h| h.hit == HomeHit::PrayerSettings) {
            let hov = self.hovered_widget == Some(UiHit::Home(HomeHit::PrayerSettings));
            fill_rounded_rect(buffer, buf_w, buf_h, gb.x, gb.y, gb.w, gb.h, 5.0, if hov { pal.accent_soft } else { pal.pill });
            draw_text_vcenter(buffer, buf_w, buf_h, gb.x + 5, gb.y, gb.h, gb.x + gb.w as i32, "⚙", body_sz, pal.fg, false);
        }

        let cell_gap = (4.0 * s).round() as i32;
        let cell_w = ((prayer_w as i32 - 20 - cell_gap * 6) / 7).max(36) as u32;
        let cell_y = cy + (26.0 * s).round() as i32;
        let cell_h = (32.0 * s).round() as u32;
        for (i, (name, mins, is_salah)) in slots.iter().enumerate() {
            let sx = prayer_x + 10 + (i as i32) * (cell_w as i32 + cell_gap);
            let is_next = i == next_idx;
            let bg = if is_next {
                pal.accent
            } else if *is_salah {
                pal.pill
            } else {
                pal.card_inner
            };
            fill_rounded_rect(buffer, buf_w, buf_h, sx, cell_y, cell_w, cell_h, 5.0, bg);
            if !is_salah {
                stroke_rounded_rect(buffer, buf_w, buf_h, sx, cell_y, cell_w, cell_h, 5.0, pal.border);
            }
            let fg1 = if is_next { pal.accent_fg } else { pal.muted };
            let fg2 = if is_next { pal.accent_fg } else { pal.fg };
            draw_text_clipped(buffer, buf_w, buf_h, sx + 4, cell_y + 3, sx + cell_w as i32 - 2, name, (9.0 * s).max(8.5), fg1, false);
            draw_text_clipped(buffer, buf_w, buf_h, sx + 4, cell_y + (16.0 * s).round() as i32, sx + cell_w as i32 - 2, &format_hhmm(*mins), small_sz, fg2, true);
        }

        // Row 1: Reading Momentum + Water Log
        let r1_y = cy + hdr_h as i32 + gap;
        let r1_h = (112.0 * s).round() as u32;
        let mom_w = ((cw as i32 - gap) as f32 * 0.58).round() as u32;
        let water_x = cx + mom_w as i32 + gap;
        let water_w = cw.saturating_sub(mom_w + gap as u32);

        fill_rounded_rect(buffer, buf_w, buf_h, cx, r1_y, mom_w, r1_h, rad, pal.card);
        stroke_rounded_rect(buffer, buf_w, buf_h, cx, r1_y, mom_w, r1_h, rad, pal.border);
        draw_text(buffer, buf_w, buf_h, cx + 14, r1_y + 10, "EPUB Reading Momentum", h2_sz, pal.fg, true);
        draw_text(buffer, buf_w, buf_h, cx + 14, r1_y + 26, "Auto-calculated from daily EPUB reading", small_sz, pal.muted, false);

        let (p_today, p_week, p_month, p_year) = self.compute_epub_momentum();
        let m_cards = [
            ("Today", p_today.to_string(), "Pages today".to_string(), pal.success),
            ("This Week", p_week.to_string(), format!("{:.1} / day avg", p_week as f32 / 7.0), pal.muted),
            ("This Month", p_month.to_string(), format!("{year:04}-{month:02}"), pal.muted),
            ("This Year", p_year.to_string(), format!("{year:04} total"), pal.muted),
        ];
        let mc_gap = (8.0 * s).round() as i32;
        let mc_w = ((mom_w as i32 - 28 - mc_gap * 3) / 4).max(60) as u32;
        let mc_y = r1_y + (44.0 * s).round() as i32;
        let mc_h = (56.0 * s).round() as u32;
        for (i, (lbl, val, sub, sub_col)) in m_cards.iter().enumerate() {
            let mx = cx + 14 + (i as i32) * (mc_w as i32 + mc_gap);
            fill_rounded_rect(buffer, buf_w, buf_h, mx, mc_y, mc_w, mc_h, sm_rad, pal.card_inner);
            stroke_rounded_rect(buffer, buf_w, buf_h, mx, mc_y, mc_w, mc_h, sm_rad, pal.border);
            draw_text(buffer, buf_w, buf_h, mx + 8, mc_y + 5, lbl, small_sz, pal.muted, false);
            draw_text(buffer, buf_w, buf_h, mx + 8, mc_y + (19.0 * s).round() as i32, val, (16.0 * s).clamp(13.0, 24.0), if i == 3 { pal.accent } else { pal.fg }, true);
            draw_text_clipped(buffer, buf_w, buf_h, mx + 8, mc_y + (39.0 * s).round() as i32, mx + mc_w as i32 - 6, sub, (9.0 * s).max(8.5), *sub_col, false);
        }

        // Water Card
        fill_rounded_rect(buffer, buf_w, buf_h, water_x, r1_y, water_w, r1_h, rad, pal.card);
        stroke_rounded_rect(buffer, buf_w, buf_h, water_x, r1_y, water_w, r1_h, rad, pal.border);
        let ymd_today = format_ymd(year, month, day);
        let cups = *self.vault_data.water_cups.get(&ymd_today).unwrap_or(&0);
        let goal = self.vault_data.water_goal.max(1).min(12);
        draw_text(buffer, buf_w, buf_h, water_x + 14, r1_y + 10, "Water Drinking Log", h2_sz, pal.fg, true);
        let w_sum = format!("{cups} / {goal}");
        let w_sum_w = measure_text(&w_sum, h2_sz, true);
        draw_text(buffer, buf_w, buf_h, water_x + water_w as i32 - 14 - w_sum_w.round() as i32, r1_y + 10, &w_sum, h2_sz, pal.water, true);

        for hb in hits.iter().filter(|h| matches!(h.hit, HomeHit::WaterCup(_))) {
            if let HomeHit::WaterCup(idx) = hb.hit {
                let filled = idx <= cups;
                fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 6.0, if filled { pal.water_soft } else { pal.card_inner });
                stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 6.0, if filled { pal.water } else { pal.border });
                let lbl = format!("{idx}");
                let lw = measure_text(&lbl, small_sz, filled);
                draw_text_vcenter(buffer, buf_w, buf_h, hb.x + ((hb.w as f32 - lw) * 0.5).round() as i32, hb.y, hb.h, hb.x + hb.w as i32, &lbl, small_sz, if filled { pal.water } else { pal.muted }, filled);
            }
        }
        let ml_txt = format!("{} ml of {} ml", (cups as u32) * 250, (goal as u32) * 250);
        draw_text(buffer, buf_w, buf_h, water_x + 14, r1_y + r1_h as i32 - 24, &ml_txt, small_sz, pal.muted, false);
        for hb in hits.iter().filter(|h| matches!(h.hit, HomeHit::WaterDelta(_))) {
            let lbl = if hb.hit == HomeHit::WaterDelta(-1) { "-1" } else { "+1 cup" };
            fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 5.0, pal.card_inner);
            stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 5.0, pal.border);
            let lw = measure_text(lbl, small_sz, false);
            draw_text_vcenter(buffer, buf_w, buf_h, hb.x + ((hb.w as f32 - lw) * 0.5).round() as i32, hb.y, hb.h, hb.x + hb.w as i32, lbl, small_sz, pal.fg, false);
        }

        // Row 2: Focus, Scratchpad, Work Diary
        let r2_y = r1_y + r1_h as i32 + gap;
        let rem_h = (cy + buf_h.saturating_sub(top_bars_h + status_bar_h) as i32 - 32 - r2_y).max((260.0 * s).round() as i32);
        let r2_h = ((rem_h as f32 * 0.50).round() as u32).clamp((170.0 * s).round() as u32, (265.0 * s).round() as u32);
        let col_w = ((cw as i32 - gap * 2) / 3).max(160) as u32;
        let c1_x = cx;
        let c2_x = cx + col_w as i32 + gap;
        let c3_x = c2_x + col_w as i32 + gap;

        for &cx_col in &[c1_x, c2_x, c3_x] {
            fill_rounded_rect(buffer, buf_w, buf_h, cx_col, r2_y, col_w, r2_h, rad, pal.card);
            stroke_rounded_rect(buffer, buf_w, buf_h, cx_col, r2_y, col_w, r2_h, rad, pal.border);
        }

        // Col 1: Today's Focus
        let done_n = self.vault_data.todos.iter().filter(|t| t.done).count();
        let focus_hdr = format!("Today's Focus ({done_n}/{})", self.vault_data.todos.len());
        draw_text(buffer, buf_w, buf_h, c1_x + 12, r2_y + 10, &focus_hdr, h2_sz, pal.fg, true);
        if let Some(hb) = hits.iter().find(|h| h.hit == HomeHit::TodoClearDone) {
            draw_text_vcenter(buffer, buf_w, buf_h, hb.x, hb.y, hb.h, hb.x + hb.w as i32, "Clear done", small_sz, pal.muted, false);
        }
        if let Some(hb) = hits.iter().find(|h| h.hit == HomeHit::TodoInput) {
            let active = self.home_focus == HomeFocusField::TodoInput;
            fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 6.0, pal.card_inner);
            stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 6.0, if active { pal.accent } else { pal.border });
            let txt = if self.home_todo_input.is_empty() && !active {
                "Add a task..."
            } else {
                &self.home_todo_input
            };
            let disp = if active { format!("{txt}|") } else { txt.to_string() };
            draw_text_vcenter(buffer, buf_w, buf_h, hb.x + 8, hb.y, hb.h, hb.x + hb.w as i32 - 6, &disp, body_sz, if self.home_todo_input.is_empty() && !active { pal.muted } else { pal.fg }, false);
        }
        if let Some(hb) = hits.iter().find(|h| h.hit == HomeHit::TodoAdd) {
            fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 6.0, pal.accent);
            let lw = measure_text("Add", body_sz, true);
            draw_text_vcenter(buffer, buf_w, buf_h, hb.x + ((hb.w as f32 - lw) * 0.5).round() as i32, hb.y, hb.h, hb.x + hb.w as i32, "Add", body_sz, pal.accent_fg, true);
        }
        if let Some(area) = hits.iter().find(|h| h.hit == HomeHit::TodoScrollArea) {
            for hb in hits.iter().filter(|h| matches!(h.hit, HomeHit::TodoToggle(_))) {
                if let HomeHit::TodoToggle(i) = hb.hit {
                    if let Some(t) = self.vault_data.todos.get(i) {
                        let y_clamped = hb.y.max(area.y);
                        if y_clamped < area.y + area.h as i32 {
                            fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 6.0, pal.card_inner);
                            stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 6.0, pal.border);
                            let box_sz = (14.0 * s).round() as u32;
                            let bx = hb.x + 8;
                            let by = hb.y + ((hb.h.saturating_sub(box_sz)) / 2) as i32;
                            fill_rounded_rect(buffer, buf_w, buf_h, bx, by, box_sz, box_sz, 3.0, if t.done { pal.accent } else { pal.card_inner });
                            stroke_rounded_rect(buffer, buf_w, buf_h, bx, by, box_sz, box_sz, 3.0, if t.done { pal.accent } else { pal.border });
                            if t.done {
                                draw_text_vcenter(buffer, buf_w, buf_h, bx + 3, by, box_sz, bx + box_sz as i32, "✓", small_sz, pal.accent_fg, true);
                            }
                            let lbl = truncate_ellipsis(&t.text, (hb.w as f32 - 34.0).max(20.0), body_sz, false);
                            draw_text_vcenter(buffer, buf_w, buf_h, bx + box_sz as i32 + 8, hb.y, hb.h, hb.x + hb.w as i32 - 6, &lbl, body_sz, if t.done { pal.muted } else { pal.fg }, false);
                        }
                    }
                }
            }
        }

        // Col 2: Scratchpad (Scrollable)
        draw_text(buffer, buf_w, buf_h, c2_x + 12, r2_y + 10, "Scratchpad", h2_sz, pal.fg, true);
        if let Some(hb) = hits.iter().find(|h| h.hit == HomeHit::ScratchpadClear) {
            draw_text_vcenter(buffer, buf_w, buf_h, hb.x, hb.y, hb.h, hb.x + hb.w as i32, "Clear", small_sz, pal.muted, false);
        }
        if let Some(hb) = hits.iter().find(|h| h.hit == HomeHit::Scratchpad) {
            let active = self.home_focus == HomeFocusField::Scratchpad;
            fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 8.0, pal.card_inner);
            stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 8.0, if active { pal.accent } else { pal.border });
            let lines = wrap_lines(&self.vault_data.scratchpad, (hb.w as f32 - 18.0).max(40.0), body_sz);
            let line_h = (16.0 * s).round() as i32;
            let scroll = self.home_scratch_scroll.max(0.0) as i32;
            for (li, line) in lines.iter().enumerate() {
                let ly = hb.y + 8 + (li as i32) * line_h - scroll;
                if ly >= hb.y && ly + line_h <= hb.y + hb.h as i32 {
                    let is_last = li + 1 == lines.len();
                    let disp = if active && is_last { format!("{line}|") } else { line.clone() };
                    draw_text_clipped(buffer, buf_w, buf_h, hb.x + 8, ly, hb.x + hb.w as i32 - 8, &disp, body_sz, pal.fg, false);
                }
            }
            if self.vault_data.scratchpad.is_empty() && !active {
                draw_text_clipped(buffer, buf_w, buf_h, hb.x + 8, hb.y + 8, hb.x + hb.w as i32 - 8, "Click here to type quick notes...", body_sz, pal.muted, false);
            }
        }
        let ch_lbl = format!("{} chars · Saved encrypted", self.vault_data.scratchpad.chars().count());
        draw_text(buffer, buf_w, buf_h, c2_x + 12, r2_y + r2_h as i32 - 18, &ch_lbl, small_sz, pal.muted, false);

        // Col 3: Work Diary (Scrollable)
        draw_text(buffer, buf_w, buf_h, c3_x + 12, r2_y + 10, "Work Diary", h2_sz, pal.fg, true);
        if let Some(hb) = hits.iter().find(|h| h.hit == HomeHit::DiaryInput) {
            let active = self.home_focus == HomeFocusField::DiaryInput;
            fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 6.0, pal.card_inner);
            stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 6.0, if active { pal.accent } else { pal.border });
            let txt = if self.home_diary_input.is_empty() && !active {
                "Log what happened..."
            } else {
                &self.home_diary_input
            };
            let disp = if active { format!("{txt}|") } else { txt.to_string() };
            draw_text_vcenter(buffer, buf_w, buf_h, hb.x + 8, hb.y, hb.h, hb.x + hb.w as i32 - 6, &disp, body_sz, if self.home_diary_input.is_empty() && !active { pal.muted } else { pal.fg }, false);
        }
        if let Some(hb) = hits.iter().find(|h| h.hit == HomeHit::DiarySave) {
            fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 6.0, pal.card_inner);
            stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 6.0, pal.border);
            let lw = measure_text("Save", body_sz, true);
            draw_text_vcenter(buffer, buf_w, buf_h, hb.x + ((hb.w as f32 - lw) * 0.5).round() as i32, hb.y, hb.h, hb.x + hb.w as i32, "Save", body_sz, pal.fg, true);
        }
        if let Some(area) = hits.iter().find(|h| h.hit == HomeHit::DiaryScrollArea) {
            let mut dy = area.y - self.home_diary_scroll.max(0.0) as i32;
            for entry in &self.vault_data.diary {
                let d_lines = wrap_lines(&entry.text, (area.w as f32 - 16.0).max(40.0), body_sz);
                let eh = (20 + d_lines.len() * 15) as i32;
                if dy + eh > area.y && dy < area.y + area.h as i32 {
                    let draw_h = eh.min(area.y + area.h as i32 - dy).max(18) as u32;
                    fill_rounded_rect(buffer, buf_w, buf_h, area.x, dy.max(area.y), area.w, draw_h, 6.0, pal.card_inner);
                    stroke_rounded_rect(buffer, buf_w, buf_h, area.x, dy.max(area.y), area.w, draw_h, 6.0, pal.border);
                    if dy >= area.y {
                        let hdr = format!("{} · {}", entry.date, entry.time);
                        draw_text_clipped(buffer, buf_w, buf_h, area.x + 8, dy + 4, area.x + area.w as i32 - 8, &hdr, small_sz, pal.accent, true);
                    }
                    for (li, l) in d_lines.iter().enumerate() {
                        let ly = dy + 18 + (li as i32) * 15;
                        if ly >= area.y && ly + 14 <= area.y + area.h as i32 {
                            draw_text_clipped(buffer, buf_w, buf_h, area.x + 8, ly, area.x + area.w as i32 - 8, l, body_sz, pal.fg, false);
                        }
                    }
                }
                dy += eh + 6;
            }
        }

        // Row 3: Finished EPUBs Table (65%) + 12-Month Calendar (35%)
        let r3_y = r2_y + r2_h as i32 + gap;
        let r3_h = (cy + buf_h.saturating_sub(top_bars_h + status_bar_h) as i32 - 32 - r3_y).max((150.0 * s).round() as i32) as u32;
        let books_w = ((cw as i32 - gap) as f32 * 0.65).round() as u32;
        let cal_x = cx + books_w as i32 + gap;
        let cal_w = cw.saturating_sub(books_w + gap as u32);

        fill_rounded_rect(buffer, buf_w, buf_h, cx, r3_y, books_w, r3_h, rad, pal.card);
        stroke_rounded_rect(buffer, buf_w, buf_h, cx, r3_y, books_w, r3_h, rad, pal.border);

        let year_str = format!("{year:04}-");
        let finished_this_year: Vec<&FinishedEpub> = self
            .vault_data
            .finished_epubs
            .iter()
            .filter(|b| b.finish_date.starts_with(&year_str))
            .collect();
        let finished_cnt = finished_this_year.len() as u32;
        let target = self.vault_data.yearly_book_target.max(1);
        let left_cnt = target.saturating_sub(finished_cnt);
        let b_hdr = format!("{year} Finished EPUBs ({finished_cnt} / {target} · {left_cnt} left)");
        draw_text(buffer, buf_w, buf_h, cx + 12, r3_y + 12, &b_hdr, h2_sz, pal.fg, true);

        if let Some(hb) = hits.iter().find(|h| h.hit == HomeHit::MarkCurrentEpubFinished) {
            fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 4.0, pal.accent_soft);
            let lw = measure_text("+ Log EPUB", small_sz, true);
            draw_text_vcenter(buffer, buf_w, buf_h, hb.x + ((hb.w as f32 - lw) * 0.5).round() as i32, hb.y, hb.h, hb.x + hb.w as i32, "+ Log EPUB", small_sz, pal.accent, true);
        }

        for hb in hits.iter().filter(|h| matches!(h.hit, HomeHit::TargetDelta(_))) {
            let lbl = if hb.hit == HomeHit::TargetDelta(-1) { "-" } else { "+" };
            fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 4.0, pal.card_inner);
            stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 4.0, pal.border);
            let lw = measure_text(lbl, body_sz, true);
            draw_text_vcenter(buffer, buf_w, buf_h, hb.x + ((hb.w as f32 - lw) * 0.5).round() as i32, hb.y, hb.h, hb.x + hb.w as i32, lbl, body_sz, pal.fg, true);
        }
        let t_lbl = format!("{target}");
        let tw = measure_text(&t_lbl, body_sz, true);
        draw_text(buffer, buf_w, buf_h, cx + books_w as i32 - 12 - 20 - (tw * 0.5).round() as i32 - 14, r3_y + 16, &t_lbl, body_sz, pal.accent, true);

        // Books Table
        if let Some(area) = hits.iter().find(|h| h.hit == HomeHit::BooksScrollArea) {
            fill_rounded_rect(buffer, buf_w, buf_h, area.x, area.y, area.w, area.h, 8.0, pal.card_inner);
            stroke_rounded_rect(buffer, buf_w, buf_h, area.x, area.y, area.w, area.h, 8.0, pal.border);

            let th_h = (24.0 * s).round() as i32;
            fill_rounded_rect(buffer, buf_w, buf_h, area.x, area.y, area.w, th_h as u32, 6.0, pal.pill);
            let c_title = area.x + 10;
            let c_author = area.x + ((area.w as f32 * 0.34) as i32);
            let c_genre = area.x + ((area.w as f32 * 0.58) as i32);
            let c_date = area.x + ((area.w as f32 * 0.76) as i32);
            let c_pages = area.x + area.w as i32 - 48;

            draw_text_vcenter(buffer, buf_w, buf_h, c_title, area.y, th_h as u32, c_author, "Title", small_sz, pal.muted, true);
            draw_text_vcenter(buffer, buf_w, buf_h, c_author, area.y, th_h as u32, c_genre, "Author", small_sz, pal.muted, true);
            draw_text_vcenter(buffer, buf_w, buf_h, c_genre, area.y, th_h as u32, c_date, "Genre", small_sz, pal.muted, true);
            draw_text_vcenter(buffer, buf_w, buf_h, c_date, area.y, th_h as u32, c_pages, "Finished", small_sz, pal.muted, true);
            draw_text_vcenter(buffer, buf_w, buf_h, c_pages, area.y, th_h as u32, area.x + area.w as i32 - 6, "Pages", small_sz, pal.muted, true);

            let row_h = (24.0 * s).round() as i32;
            let mut ry = area.y + th_h - self.home_books_scroll.max(0.0) as i32;
            for b in &finished_this_year {
                if ry + row_h > area.y + th_h && ry < area.y + area.h as i32 - 4 {
                    let t_s = truncate_ellipsis(&b.title, (c_author - c_title - 8).max(20) as f32, body_sz, true);
                    let a_s = truncate_ellipsis(&b.author, (c_genre - c_author - 8).max(20) as f32, body_sz, false);
                    let g_s = truncate_ellipsis(&b.genre, (c_date - c_genre - 8).max(20) as f32, small_sz, false);
                    let p_s = format!("{}p", b.pages);
                    draw_text_vcenter(buffer, buf_w, buf_h, c_title, ry, row_h as u32, c_author - 4, &t_s, body_sz, pal.fg, true);
                    draw_text_vcenter(buffer, buf_w, buf_h, c_author, ry, row_h as u32, c_genre - 4, &a_s, body_sz, pal.muted, false);
                    draw_text_vcenter(buffer, buf_w, buf_h, c_genre, ry, row_h as u32, c_date - 4, &g_s, small_sz, pal.fg, false);
                    draw_text_vcenter(buffer, buf_w, buf_h, c_date, ry, row_h as u32, c_pages - 4, &b.finish_date, small_sz, pal.muted, false);
                    draw_text_vcenter(buffer, buf_w, buf_h, c_pages, ry, row_h as u32, area.x + area.w as i32 - 6, &p_s, body_sz, pal.fg, true);
                }
                ry += row_h;
            }
            if finished_this_year.is_empty() {
                draw_text(buffer, buf_w, buf_h, c_title, area.y + th_h + 12, "No finished EPUBs recorded yet this year. Use Book -> Mark Finished while reading.", body_sz, pal.muted, false);
            }
        }

        // 12-Month Calendar Card
        fill_rounded_rect(buffer, buf_w, buf_h, cal_x, r3_y, cal_w, r3_h, rad, pal.card);
        stroke_rounded_rect(buffer, buf_w, buf_h, cal_x, r3_y, cal_w, r3_h, rad, pal.border);
        draw_text(buffer, buf_w, buf_h, cal_x + 12, r3_y + 12, &format!("{year} Reading Calendar"), h2_sz, pal.fg, true);

        let mut month_counts = [0u32; 12];
        for b in &finished_this_year {
            if let Some(m_str) = b.finish_date.get(5..7) {
                if let Ok(m_num) = m_str.parse::<usize>() {
                    if (1..=12).contains(&m_num) {
                        month_counts[m_num - 1] += 1;
                    }
                }
            }
        }
        const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
        let mgap = (6.0 * s).round() as i32;
        let m_w = ((cal_w as i32 - 24 - mgap * 2) / 3).max(46) as u32;
        let m_h = ((r3_h as i32 - 48 - mgap * 3) / 4).max(20) as u32;
        for (i, m_name) in MONTHS.iter().enumerate() {
            let col = (i % 3) as i32;
            let row = (i / 3) as i32;
            let mx = cal_x + 12 + col * (m_w as i32 + mgap);
            let my = r3_y + 38 + row * (m_h as i32 + mgap);
            let cnt = month_counts[i];
            fill_rounded_rect(buffer, buf_w, buf_h, mx, my, m_w, m_h, 6.0, if cnt > 0 { pal.accent_soft } else { pal.card_inner });
            stroke_rounded_rect(buffer, buf_w, buf_h, mx, my, m_w, m_h, 6.0, if cnt > 0 { pal.accent } else { pal.border });
            draw_text_vcenter(buffer, buf_w, buf_h, mx + 8, my, m_h, mx + m_w as i32 - 24, m_name, small_sz, if cnt > 0 { pal.fg } else { pal.muted }, cnt > 0);
            let c_str = format!("{cnt}");
            let cw_t = measure_text(&c_str, small_sz, true);
            draw_text_vcenter(buffer, buf_w, buf_h, mx + m_w as i32 - 8 - cw_t.round() as i32, my, m_h, mx + m_w as i32 - 4, &c_str, small_sz, if cnt > 0 { pal.accent } else { pal.muted }, true);
        }
    }

    pub(super) fn hit_test_today_page(&self, mx: f64, my: f64, buf_w: u32, buf_h: u32, top_bars_h: u32, status_bar_h: u32, sf: f64) -> Option<HomeHit> {
        let (hits, _) = self.layout_today_page(buf_w, buf_h, top_bars_h, status_bar_h, sf);
        // Check specific buttons/items before scroll areas
        for hb in hits.iter().rev() {
            if mx >= hb.x as f64 && mx < (hb.x + hb.w as i32) as f64 && my >= hb.y as f64 && my < (hb.y + hb.h as i32) as f64 {
                return Some(hb.hit);
            }
        }
        None
    }

    pub(super) fn handle_today_click(&mut self, hit: HomeHit) {
        let (y, m, d, hh, mm) = now_civil(self.vault_data.prayer.tz_offset_min);
        let today_ymd = format_ymd(y, m, d);
        match hit {
            HomeHit::PrayerSettings => {
                let countries = unique_countries();
                let c_idx = countries
                    .iter()
                    .position(|c| c.eq_ignore_ascii_case(&self.vault_data.prayer.country))
                    .unwrap_or(0);
                let cities = cities_for_country(countries[c_idx]);
                let city_idx = cities
                    .iter()
                    .position(|cp| cp.city.eq_ignore_ascii_case(&self.vault_data.prayer.city))
                    .unwrap_or(0);
                self.prayer_modal = Some(PrayerSettingsModal {
                    country_idx: c_idx,
                    city_idx,
                    mazhab: self.vault_data.prayer.mazhab,
                    method: self.vault_data.prayer.method,
                });
            }
            HomeHit::WaterCup(idx) => {
                let cur = *self.vault_data.water_cups.get(&today_ymd).unwrap_or(&0);
                let next = if cur == idx { idx.saturating_sub(1) } else { idx };
                self.vault_data.water_cups.insert(today_ymd, next);
                self.save_vault();
            }
            HomeHit::WaterDelta(delta) => {
                let cur = *self.vault_data.water_cups.get(&today_ymd).unwrap_or(&0) as i16;
                let goal = self.vault_data.water_goal.max(1) as i16;
                let next = (cur + delta as i16).clamp(0, goal) as u8;
                self.vault_data.water_cups.insert(today_ymd, next);
                self.save_vault();
            }
            HomeHit::TodoInput => self.home_focus = HomeFocusField::TodoInput,
            HomeHit::Scratchpad | HomeHit::ScratchScrollArea => self.home_focus = HomeFocusField::Scratchpad,
            HomeHit::DiaryInput => self.home_focus = HomeFocusField::DiaryInput,
            HomeHit::TodoAdd => {
                let txt = self.home_todo_input.trim().to_string();
                if !txt.is_empty() {
                    let id = self.vault_data.todos.iter().map(|t| t.id).max().unwrap_or(0) + 1;
                    self.vault_data.todos.insert(0, TodoItem { id, text: txt, done: false });
                    self.home_todo_input.clear();
                    self.save_vault();
                }
            }
            HomeHit::TodoToggle(idx) => {
                if let Some(t) = self.vault_data.todos.get_mut(idx) {
                    t.done = !t.done;
                    self.save_vault();
                }
            }
            HomeHit::TodoClearDone => {
                self.vault_data.todos.retain(|t| !t.done);
                self.save_vault();
            }
            HomeHit::ScratchpadClear => {
                self.vault_data.scratchpad.clear();
                self.home_scratch_scroll = 0.0;
                self.save_vault();
            }
            HomeHit::DiarySave => {
                let txt = self.home_diary_input.trim().to_string();
                if !txt.is_empty() {
                    self.vault_data.diary.insert(
                        0,
                        DiaryEntry {
                            date: today_ymd,
                            time: format!("{hh:02}:{mm:02}"),
                            text: txt,
                        },
                    );
                    self.home_diary_input.clear();
                    self.save_vault();
                }
            }
            HomeHit::TargetDelta(delta) => {
                let cur = self.vault_data.yearly_book_target as i32;
                self.vault_data.yearly_book_target = (cur + delta as i32).clamp(1, 500) as u32;
                self.save_vault();
            }
            HomeHit::MarkCurrentEpubFinished => self.open_mark_finished_modal(),
            _ => {}
        }
        self.request_redraw();
    }

    pub(super) fn handle_today_wheel(&mut self, mx: f64, my: f64, delta_y: f32, buf_w: u32, buf_h: u32, top_bars_h: u32, status_bar_h: u32, sf: f64) -> bool {
        let (hits, _) = self.layout_today_page(buf_w, buf_h, top_bars_h, status_bar_h, sf);
        let step = -delta_y * 24.0;
        for hb in &hits {
            if mx >= hb.x as f64 && mx < (hb.x + hb.w as i32) as f64 && my >= hb.y as f64 && my < (hb.y + hb.h as i32) as f64 {
                match hb.hit {
                    HomeHit::TodoScrollArea => {
                        self.home_todo_scroll = (self.home_todo_scroll + step).max(0.0);
                        self.request_redraw();
                        return true;
                    }
                    HomeHit::ScratchScrollArea | HomeHit::Scratchpad => {
                        self.home_scratch_scroll = (self.home_scratch_scroll + step).max(0.0);
                        self.request_redraw();
                        return true;
                    }
                    HomeHit::DiaryScrollArea => {
                        self.home_diary_scroll = (self.home_diary_scroll + step).max(0.0);
                        self.request_redraw();
                        return true;
                    }
                    HomeHit::BooksScrollArea => {
                        self.home_books_scroll = (self.home_books_scroll + step).max(0.0);
                        self.request_redraw();
                        return true;
                    }
                    _ => {}
                }
            }
        }
        false
    }

    pub(super) fn handle_today_key(&mut self, event: &winit::event::KeyEvent) -> bool {
        use winit::keyboard::{Key, NamedKey};
        if self.home_focus == HomeFocusField::None {
            return false;
        }
        if event.state != winit::event::ElementState::Pressed {
            return true;
        }
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                self.home_focus = HomeFocusField::None;
                self.request_redraw();
                return true;
            }
            Key::Named(NamedKey::Enter) => {
                match self.home_focus {
                    HomeFocusField::TodoInput => self.handle_today_click(HomeHit::TodoAdd),
                    HomeFocusField::DiaryInput => self.handle_today_click(HomeHit::DiarySave),
                    HomeFocusField::Scratchpad => {
                        self.vault_data.scratchpad.push('\n');
                        self.save_vault();
                        self.request_redraw();
                    }
                    HomeFocusField::None => {}
                }
                return true;
            }
            Key::Named(NamedKey::Backspace) => {
                match self.home_focus {
                    HomeFocusField::TodoInput => {
                        self.home_todo_input.pop();
                    }
                    HomeFocusField::DiaryInput => {
                        self.home_diary_input.pop();
                    }
                    HomeFocusField::Scratchpad => {
                        self.vault_data.scratchpad.pop();
                        self.save_vault();
                    }
                    HomeFocusField::None => {}
                }
                self.request_redraw();
                return true;
            }
            _ => {
                if !self.cmd_or_ctrl_pressed && !self.ctrl_pressed && !self.alt_pressed {
                    if let Some(txt) = &event.text {
                        let clean: String = txt.chars().filter(|c| !c.is_control()).collect();
                        if !clean.is_empty() {
                            match self.home_focus {
                                HomeFocusField::TodoInput => self.home_todo_input.push_str(&clean),
                                HomeFocusField::DiaryInput => self.home_diary_input.push_str(&clean),
                                HomeFocusField::Scratchpad => {
                                    self.vault_data.scratchpad.push_str(&clean);
                                    self.save_vault();
                                }
                                HomeFocusField::None => {}
                            }
                            self.request_redraw();
                            return true;
                        }
                    }
                }
            }
        }
        false
    }

    // --- Prayer Settings Modal (Mazhab + Country/City + Coordinate Confirmation) ---

    fn layout_prayer_modal(&self, buf_w: u32, buf_h: u32, sf: f64) -> ((i32, i32, u32, u32), Vec<(i32, i32, u32, u32, PrayerModalHit)>) {
        let s = sf as f32;
        let mw = ((450.0 * s).round() as u32).min(buf_w.saturating_sub(32));
        let mh = (300.0 * s).round() as u32;
        let mx = ((buf_w.saturating_sub(mw)) / 2) as i32;
        let my = ((buf_h.saturating_sub(mh)) / 2) as i32;
        let pad = (20.0 * s).round() as i32;
        let arrow = (28.0 * s).round() as u32;
        let row_h = (28.0 * s).round() as u32;
        let right_x = mx + mw as i32 - pad;

        let mut hits = Vec::new();
        let y_country = my + (56.0 * s).round() as i32;
        let y_city = y_country + (40.0 * s).round() as i32;
        let y_mazhab = y_city + (44.0 * s).round() as i32;
        let y_method = y_mazhab + (42.0 * s).round() as i32;

        hits.push((right_x - arrow as i32 * 2 - 6, y_country, arrow, row_h, PrayerModalHit::CountryPrev));
        hits.push((right_x - arrow as i32, y_country, arrow, row_h, PrayerModalHit::CountryNext));
        hits.push((right_x - arrow as i32 * 2 - 6, y_city, arrow, row_h, PrayerModalHit::CityPrev));
        hits.push((right_x - arrow as i32, y_city, arrow, row_h, PrayerModalHit::CityNext));

        let m_w = (126.0 * s).round() as u32;
        hits.push((mx + pad, y_mazhab, m_w, row_h, PrayerModalHit::MazhabShafi));
        hits.push((mx + pad + m_w as i32 + 8, y_mazhab, m_w, row_h, PrayerModalHit::MazhabHanafi));

        hits.push((right_x - arrow as i32 * 2 - 6, y_method, arrow, row_h, PrayerModalHit::MethodPrev));
        hits.push((right_x - arrow as i32, y_method, arrow, row_h, PrayerModalHit::MethodNext));

        let by = my + mh as i32 - pad - (30.0 * s).round() as i32;
        hits.push((mx + pad, by, (86.0 * s).round() as u32, (30.0 * s).round() as u32, PrayerModalHit::Close));
        hits.push((right_x - (110.0 * s).round() as i32, by, (110.0 * s).round() as u32, (30.0 * s).round() as u32, PrayerModalHit::Save));

        ((mx, my, mw, mh), hits)
    }

    pub(super) fn draw_prayer_modal(&self, buffer: &mut [u32], buf_w: u32, buf_h: u32, sf: f64) {
        let Some(ref pm) = self.prayer_modal else {
            return;
        };
        let theme = self.ui_theme();
        let s = sf as f32;
        blend_rect_rgba(buffer, buf_w, buf_h, 0, 0, buf_w, buf_h, theme.modal_scrim);
        let ((mx, my, mw, mh), hits) = self.layout_prayer_modal(buf_w, buf_h, sf);
        let rad = (12.0 * s).clamp(8.0, 16.0);
        fill_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, rad, theme.surface_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, rad, theme.border_subtle);

        let pad = (20.0 * s).round() as i32;
        let sub_sz = (11.5 * s).clamp(10.0, 20.0);
        draw_text(buffer, buf_w, buf_h, mx + pad, my + 16, "Prayer Location & Mazhab", (15.0 * s).clamp(12.0, 24.0), theme.text_primary, true);

        let countries = unique_countries();
        let country = countries[pm.country_idx % countries.len()];
        let cities = cities_for_country(country);
        let preset = cities[pm.city_idx % cities.len()];

        let y_country = my + (56.0 * s).round() as i32;
        let y_city = y_country + (40.0 * s).round() as i32;
        let y_mazhab = y_city + (44.0 * s).round() as i32;
        let y_method = y_mazhab + (42.0 * s).round() as i32;

        draw_text(buffer, buf_w, buf_h, mx + pad, y_country + 6, &format!("Country: {country}"), sub_sz, theme.text_primary, false);
        draw_text(buffer, buf_w, buf_h, mx + pad, y_city + 6, &format!("City: {}", preset.city), sub_sz, theme.text_primary, false);
        draw_text(buffer, buf_w, buf_h, mx + pad, y_method + 6, &format!("Method: {}", pm.method.label()), sub_sz, theme.text_primary, false);

        // Coordinate confirmation line
        let confirm = format!(
            "Location: {}, {} ({:.2}°, {:.2}° · {})",
            preset.city,
            preset.country,
            preset.lat,
            preset.lon,
            format_tz_offset(preset.tz_offset_min)
        );
        draw_text_clipped(buffer, buf_w, buf_h, mx + pad, y_method + (36.0 * s).round() as i32, mx + mw as i32 - pad, &confirm, (10.5 * s).max(9.5), theme.accent, true);

        for &(rx, ry, rw, rh, hit) in &hits {
            let active = matches!(
                (hit, pm.mazhab),
                (PrayerModalHit::MazhabShafi, Mazhab::Shafi) | (PrayerModalHit::MazhabHanafi, Mazhab::Hanafi)
            );
            let is_save = hit == PrayerModalHit::Save;
            let bg = if is_save || active { theme.accent } else { theme.surface_elevated };
            let fg = if is_save || active { theme.text_on_accent } else { theme.text_primary };
            fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0, bg);
            stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0, if is_save || active { theme.accent } else { theme.border_subtle });
            let lbl = match hit {
                PrayerModalHit::CountryPrev | PrayerModalHit::CityPrev | PrayerModalHit::MethodPrev => "‹",
                PrayerModalHit::CountryNext | PrayerModalHit::CityNext | PrayerModalHit::MethodNext => "›",
                PrayerModalHit::MazhabShafi => "Shafi / Standard",
                PrayerModalHit::MazhabHanafi => "Hanafi",
                PrayerModalHit::Save => "Save",
                PrayerModalHit::Close => "Cancel",
            };
            let lw = measure_text(lbl, sub_sz, is_save || active);
            draw_text_vcenter(buffer, buf_w, buf_h, rx + ((rw as f32 - lw) * 0.5).round() as i32, ry, rh, rx + rw as i32, lbl, sub_sz, fg, is_save || active);
        }
    }

    pub(super) fn hit_test_prayer_modal(&self, mx: f64, my: f64, buf_w: u32, buf_h: u32, sf: f64) -> Option<PrayerModalHit> {
        if self.prayer_modal.is_none() {
            return None;
        }
        let (_, hits) = self.layout_prayer_modal(buf_w, buf_h, sf);
        hits.into_iter().find_map(|(x, y, w, h, hit)| {
            if mx >= x as f64 && mx < (x + w as i32) as f64 && my >= y as f64 && my < (y + h as i32) as f64 {
                Some(hit)
            } else {
                None
            }
        })
    }

    pub(super) fn handle_prayer_modal_click(&mut self, hit: PrayerModalHit) {
        let Some(ref mut pm) = self.prayer_modal else {
            return;
        };
        let countries = unique_countries();
        match hit {
            PrayerModalHit::CountryPrev => {
                pm.country_idx = if pm.country_idx == 0 { countries.len() - 1 } else { pm.country_idx - 1 };
                pm.city_idx = 0;
                let cities = cities_for_country(countries[pm.country_idx]);
                pm.method = cities[0].default_method;
            }
            PrayerModalHit::CountryNext => {
                pm.country_idx = (pm.country_idx + 1) % countries.len();
                pm.city_idx = 0;
                let cities = cities_for_country(countries[pm.country_idx]);
                pm.method = cities[0].default_method;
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
            PrayerModalHit::Save => {
                let cities = cities_for_country(countries[pm.country_idx]);
                let preset = cities[pm.city_idx % cities.len()];
                self.vault_data.prayer.country = preset.country.to_string();
                self.vault_data.prayer.city = preset.city.to_string();
                self.vault_data.prayer.lat = preset.lat;
                self.vault_data.prayer.lon = preset.lon;
                self.vault_data.prayer.tz_offset_min = preset.tz_offset_min;
                self.vault_data.prayer.mazhab = pm.mazhab;
                self.vault_data.prayer.method = pm.method;
                self.prayer_modal = None;
                self.save_vault();
                self.request_redraw();
                return;
            }
            PrayerModalHit::Close => {
                self.prayer_modal = None;
            }
        }
        self.request_redraw();
    }

    // --- Mark Finished EPUB Modal ---

    fn layout_mark_finished_modal(&self, buf_w: u32, buf_h: u32, sf: f64) -> ((i32, i32, u32, u32), Vec<(i32, i32, u32, u32, MarkFinishedHit)>) {
        let s = sf as f32;
        let mw = ((400.0 * s).round() as u32).min(buf_w.saturating_sub(32));
        let mh = (200.0 * s).round() as u32;
        let mx = ((buf_w.saturating_sub(mw)) / 2) as i32;
        let my = ((buf_h.saturating_sub(mh)) / 2) as i32;
        let pad = (20.0 * s).round() as i32;
        let fy = my + (92.0 * s).round() as i32;
        let by = my + mh as i32 - pad - (30.0 * s).round() as i32;
        let hits = vec![
            (mx + pad, fy, mw.saturating_sub((pad * 2) as u32), (30.0 * s).round() as u32, MarkFinishedHit::GenreField),
            (mx + pad, by, (86.0 * s).round() as u32, (30.0 * s).round() as u32, MarkFinishedHit::Cancel),
            (mx + mw as i32 - pad - (110.0 * s).round() as i32, by, (110.0 * s).round() as u32, (30.0 * s).round() as u32, MarkFinishedHit::Save),
        ];
        ((mx, my, mw, mh), hits)
    }

    pub(super) fn draw_mark_finished_modal(&self, buffer: &mut [u32], buf_w: u32, buf_h: u32, sf: f64) {
        let Some(ref mf) = self.mark_finished_modal else {
            return;
        };
        let theme = self.ui_theme();
        let s = sf as f32;
        blend_rect_rgba(buffer, buf_w, buf_h, 0, 0, buf_w, buf_h, theme.modal_scrim);
        let ((mx, my, mw, mh), hits) = self.layout_mark_finished_modal(buf_w, buf_h, sf);
        fill_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, 12.0, theme.surface_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, 12.0, theme.border_subtle);

        let pad = (20.0 * s).round() as i32;
        let sub_sz = (11.5 * s).clamp(10.0, 20.0);
        draw_text(buffer, buf_w, buf_h, mx + pad, my + 18, "Mark EPUB as Finished", (15.0 * s).clamp(12.0, 24.0), theme.text_primary, true);
        draw_text_clipped(buffer, buf_w, buf_h, mx + pad, my + 44, mx + mw as i32 - pad, &format!("{} ({}p)", mf.title, mf.pages), sub_sz, theme.text_muted, false);
        draw_text(buffer, buf_w, buf_h, mx + pad, my + 72, "Genre:", sub_sz, theme.text_muted, false);

        for (rx, ry, rw, rh, hit) in hits {
            match hit {
                MarkFinishedHit::GenreField => {
                    fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0, theme.input_bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0, theme.input_focus_border);
                    draw_text_vcenter(buffer, buf_w, buf_h, rx + 8, ry, rh, rx + rw as i32 - 8, &format!("{}|", mf.genre), sub_sz, theme.text_primary, false);
                }
                MarkFinishedHit::Cancel => {
                    fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0, theme.surface_elevated);
                    stroke_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0, theme.border_subtle);
                    let lw = measure_text("Cancel", sub_sz, false);
                    draw_text_vcenter(buffer, buf_w, buf_h, rx + ((rw as f32 - lw) * 0.5).round() as i32, ry, rh, rx + rw as i32, "Cancel", sub_sz, theme.text_primary, false);
                }
                MarkFinishedHit::Save => {
                    fill_rounded_rect(buffer, buf_w, buf_h, rx, ry, rw, rh, 6.0, theme.accent);
                    let lw = measure_text("Mark Finished", sub_sz, true);
                    draw_text_vcenter(buffer, buf_w, buf_h, rx + ((rw as f32 - lw) * 0.5).round() as i32, ry, rh, rx + rw as i32, "Mark Finished", sub_sz, theme.text_on_accent, true);
                }
            }
        }
    }

    pub(super) fn hit_test_mark_finished_modal(&self, mx: f64, my: f64, buf_w: u32, buf_h: u32, sf: f64) -> Option<MarkFinishedHit> {
        if self.mark_finished_modal.is_none() {
            return None;
        }
        let (_, hits) = self.layout_mark_finished_modal(buf_w, buf_h, sf);
        hits.into_iter().find_map(|(x, y, w, h, hit)| {
            if mx >= x as f64 && mx < (x + w as i32) as f64 && my >= y as f64 && my < (y + h as i32) as f64 {
                Some(hit)
            } else {
                None
            }
        })
    }

    pub(super) fn handle_mark_finished_click(&mut self, hit: MarkFinishedHit) {
        match hit {
            MarkFinishedHit::GenreField => {}
            MarkFinishedHit::Cancel => {
                self.mark_finished_modal = None;
            }
            MarkFinishedHit::Save => {
                if let Some(mf) = self.mark_finished_modal.take() {
                    let (y, m, d, _, _) = now_civil(self.vault_data.prayer.tz_offset_min);
                    self.vault_data.finished_epubs.insert(
                        0,
                        FinishedEpub {
                            title: mf.title,
                            author: mf.author,
                            genre: if mf.genre.trim().is_empty() { "General".to_string() } else { mf.genre.trim().to_string() },
                            finish_date: format_ymd(y, m, d),
                            pages: mf.pages,
                        },
                    );
                    self.save_vault();
                    self.status_notice = Some("Added to 2026 Finished EPUBs".to_string());
                }
            }
        }
        self.request_redraw();
    }

    pub(super) fn handle_mark_finished_key(&mut self, event: &winit::event::KeyEvent) -> bool {
        use winit::keyboard::{Key, NamedKey};
        let Some(ref mut mf) = self.mark_finished_modal else {
            return false;
        };
        if event.state != winit::event::ElementState::Pressed {
            return true;
        }
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                self.mark_finished_modal = None;
                self.request_redraw();
            }
            Key::Named(NamedKey::Enter) => {
                self.handle_mark_finished_click(MarkFinishedHit::Save);
            }
            Key::Named(NamedKey::Backspace) => {
                mf.genre.pop();
                self.request_redraw();
            }
            _ => {
                if let Some(txt) = &event.text {
                    let clean: String = txt.chars().filter(|c| !c.is_control()).collect();
                    if !clean.is_empty() && mf.genre.len() < 40 {
                        mf.genre.push_str(&clean);
                        self.request_redraw();
                    }
                }
            }
        }
        true
    }
}
