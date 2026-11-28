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

#[derive(Copy, Clone, Debug)]
struct TodayLayout {
    cx: i32,
    cy: i32,
    cw: u32,
    gap: i32,
    hdr_h: u32,
    prayer_x: i32,
    prayer_w: u32,
    r1_y: i32,
    r1_h: u32,
    mom_w: u32,
    water_x: i32,
    water_w: u32,
    r2_y: i32,
    r2_h: u32,
    col_w: u32,
    c1_x: i32,
    c2_x: i32,
    c3_x: i32,
    r3_y: i32,
    r3_h: u32,
    books_w: u32,
    cal_x: i32,
    cal_w: u32,
}

fn format_pretty_date(year: i32, month: u8, day: u8) -> String {
    // Sakamoto's day-of-week algorithm (0=Sun..6=Sat)
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if month < 3 { year - 1 } else { year };
    let dow = ((y + y / 4 - y / 100 + y / 400 + T[(month.clamp(1, 12) - 1) as usize] + day as i32)
        .rem_euclid(7)) as usize;
    const DAYS: [&str; 7] = [
        "Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday",
    ];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!(
        "{}, {} {}, {}",
        DAYS[dow],
        MONTHS[(month.clamp(1, 12) - 1) as usize],
        day,
        year
    )
}

fn draw_water_drop(buffer: &mut [u32], buf_w: u32, buf_h: u32, cx: f32, cy: f32, r: f32, color: u32) {
    // Bottom bulb of droplet
    fill_circle_aa(buffer, buf_w, buf_h, cx, cy + r * 0.25, r * 0.72, color);
    // Tapered upper peak
    let steps = (r * 1.1).ceil().max(2.0) as i32;
    for i in 0..=steps {
        let t = (i as f32) / (steps as f32);
        let py = cy + r * 0.25 - t * (r * 1.15);
        let pr = (r * 0.65 * (1.0 - t * 0.85)).max(0.8);
        fill_circle_aa(buffer, buf_w, buf_h, cx, py, pr, color);
    }
}

fn draw_subtle_scrollbar(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    area_x: i32,
    area_y: i32,
    area_w: u32,
    area_h: u32,
    scroll: f32,
    content_h: f32,
    color: u32,
) {
    let view_h = area_h as f32;
    if content_h <= view_h + 2.0 || view_h < 24.0 {
        return;
    }
    let bar_w = 4u32;
    let bx = area_x + area_w as i32 - bar_w as i32 - 2;
    let thumb_h = ((view_h / content_h) * view_h).clamp(18.0, view_h - 6.0);
    let max_scroll = (content_h - view_h).max(1.0);
    let ratio = (scroll / max_scroll).clamp(0.0, 1.0);
    let by = area_y + ((view_h - thumb_h) * ratio).round() as i32;
    fill_rounded_rect(buffer, buf_w, buf_h, bx, by, bar_w, thumb_h.round() as u32, 2.0, color);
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
    ) -> (Vec<HomeHitBox>, TodayLayout) {
        let s = sf as f32;
        let avail_h = buf_h.saturating_sub(top_bars_h + status_bar_h);
        let pad_x = (28.0 * s).round() as i32;
        let pad_y = (16.0 * s).round() as i32;
        let cw = buf_w
            .saturating_sub((pad_x * 2) as u32)
            .min((1260.0 * s).round() as u32);
        let cx = ((buf_w.saturating_sub(cw)) / 2) as i32;
        let cy = top_bars_h as i32 + pad_y;
        let gap = (14.0 * s).round() as i32;
        let c_pad = (14.0 * s).round() as i32;

        let mut hits = Vec::new();

        // Header + Prayer Strip
        let hdr_h = (74.0 * s).round() as u32;
        let prayer_w = (490.0 * s).round().min(cw as f32 * 0.54) as u32;
        let prayer_x = cx + cw as i32 - prayer_w as i32;
        let set_w = (58.0 * s).round() as u32;
        let set_h = (20.0 * s).round() as u32;
        hits.push(HomeHitBox {
            x: prayer_x + prayer_w as i32 - set_w as i32 - (10.0 * s).round() as i32,
            y: cy + (7.0 * s).round() as i32,
            w: set_w,
            h: set_h,
            hit: HomeHit::PrayerSettings,
        });

        // Row 1: EPUB Reading Momentum (58%) + Water Log (42%)
        let r1_y = cy + hdr_h as i32 + (18.0 * s).round() as i32;
        let r1_h = (126.0 * s).round() as u32;
        let mom_w = ((cw as i32 - gap) as f32 * 0.58).round() as u32;
        let water_x = cx + mom_w as i32 + gap;
        let water_w = cw.saturating_sub(mom_w + gap as u32);

        let goal = self.vault_data.water_goal.max(1).min(12);
        let cup_gap = (6.0 * s).round() as i32;
        let cups_w = water_w.saturating_sub((c_pad * 2) as u32) as i32;
        let cup_w = ((cups_w - cup_gap * (goal as i32 - 1)) / goal as i32).max(16) as u32;
        let cup_y = r1_y + (46.0 * s).round() as i32;
        let cup_h = (32.0 * s).round() as u32;
        for i in 0..goal {
            hits.push(HomeHitBox {
                x: water_x + c_pad + (i as i32) * (cup_w as i32 + cup_gap),
                y: cup_y,
                w: cup_w,
                h: cup_h,
                hit: HomeHit::WaterCup(i + 1),
            });
        }
        let btn_h = (20.0 * s).round() as u32;
        let wbtn_y = r1_y + r1_h as i32 - btn_h as i32 - (10.0 * s).round() as i32;
        let minus_w = (28.0 * s).round() as u32;
        let plus_w = (58.0 * s).round() as u32;
        hits.push(HomeHitBox {
            x: water_x + water_w as i32 - c_pad - plus_w as i32 - minus_w as i32 - (6.0 * s).round() as i32,
            y: wbtn_y,
            w: minus_w,
            h: btn_h,
            hit: HomeHit::WaterDelta(-1),
        });
        hits.push(HomeHitBox {
            x: water_x + water_w as i32 - c_pad - plus_w as i32,
            y: wbtn_y,
            w: plus_w,
            h: btn_h,
            hit: HomeHit::WaterDelta(1),
        });

        // Row 2: 3 equal scrollable columns (Focus, Scratchpad, Work Diary)
        let r2_y = r1_y + r1_h as i32 + gap;
        let bottom_y = cy + avail_h as i32 - pad_y * 2;
        let rem_h = (bottom_y - r2_y - gap).max((300.0 * s).round() as i32);
        let r2_h = ((rem_h as f32 * 0.52).round() as u32)
            .clamp((176.0 * s).round() as u32, (280.0 * s).round() as u32);
        let col_w = ((cw as i32 - gap * 2) / 3).max(160) as u32;
        let c1_x = cx;
        let c2_x = cx + col_w as i32 + gap;
        let c3_x = c2_x + col_w as i32 + gap;
        let inp_h = (28.0 * s).round() as u32;
        let add_w = (50.0 * s).round() as u32;
        let inp_gap = (6.0 * s).round() as i32;

        // Col 1: Focus
        hits.push(HomeHitBox {
            x: c1_x + col_w as i32 - c_pad - (64.0 * s).round() as i32,
            y: r2_y + (12.0 * s).round() as i32,
            w: (64.0 * s).round() as u32,
            h: (20.0 * s).round() as u32,
            hit: HomeHit::TodoClearDone,
        });
        let inp_y = r2_y + (46.0 * s).round() as i32;
        hits.push(HomeHitBox {
            x: c1_x + c_pad,
            y: inp_y,
            w: col_w.saturating_sub((c_pad * 2) as u32 + add_w + inp_gap as u32),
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
        let list_h = (r2_y + r2_h as i32 - list_y - (12.0 * s).round() as i32).max(40) as u32;
        hits.push(HomeHitBox {
            x: c1_x + c_pad,
            y: list_y,
            w: col_w.saturating_sub((c_pad * 2) as u32),
            h: list_h,
            hit: HomeHit::TodoScrollArea,
        });
        let row_h = (28.0 * s).round() as i32;
        let row_gap = (5.0 * s).round() as i32;
        let todo_scroll = self.home_todo_scroll.max(0.0) as i32;
        for i in 0..self.vault_data.todos.len() {
            let ry = list_y + (i as i32) * (row_h + row_gap) - todo_scroll;
            if ry >= list_y && ry + row_h <= list_y + list_h as i32 {
                hits.push(HomeHitBox {
                    x: c1_x + c_pad,
                    y: ry,
                    w: col_w.saturating_sub((c_pad * 2) as u32 + (8.0 * s).round() as u32),
                    h: row_h as u32,
                    hit: HomeHit::TodoToggle(i),
                });
            }
        }

        // Col 2: Scratchpad
        let scr_y = r2_y + (46.0 * s).round() as i32;
        let scr_h = (r2_y + r2_h as i32 - scr_y - (26.0 * s).round() as i32).max(40) as u32;
        hits.push(HomeHitBox {
            x: c2_x + col_w as i32 - c_pad - (42.0 * s).round() as i32,
            y: r2_y + r2_h as i32 - (22.0 * s).round() as i32,
            w: (42.0 * s).round() as u32,
            h: (18.0 * s).round() as u32,
            hit: HomeHit::ScratchpadClear,
        });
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

        // Col 3: Work Diary
        hits.push(HomeHitBox {
            x: c3_x + c_pad,
            y: inp_y,
            w: col_w.saturating_sub((c_pad * 2) as u32 + add_w + inp_gap as u32),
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
        let r3_h = (bottom_y - r3_y).max((165.0 * s).round() as i32) as u32;
        let books_w = ((cw as i32 - gap) as f32 * 0.65).round() as u32;
        let cal_x = cx + books_w as i32 + gap;
        let cal_w = cw.saturating_sub(books_w + gap as u32);

        let pm_sz = (22.0 * s).round() as u32;
        let num_w = (26.0 * s).round() as i32;
        let sub_r = cx + books_w as i32 - c_pad - (8.0 * s).round() as i32;
        let pm_y = r3_y + (16.0 * s).round() as i32;
        hits.push(HomeHitBox {
            x: sub_r - pm_sz as i32,
            y: pm_y,
            w: pm_sz,
            h: pm_sz,
            hit: HomeHit::TargetDelta(1),
        });
        hits.push(HomeHitBox {
            x: sub_r - pm_sz as i32 * 2 - num_w,
            y: pm_y,
            w: pm_sz,
            h: pm_sz,
            hit: HomeHit::TargetDelta(-1),
        });
        let log_w = (76.0 * s).round() as u32;
        let target_card_w = (240.0 * s).round() as i32;
        hits.push(HomeHitBox {
            x: cx + books_w as i32 - c_pad - target_card_w - (8.0 * s).round() as i32 - log_w as i32,
            y: pm_y,
            w: log_w,
            h: pm_sz,
            hit: HomeHit::MarkCurrentEpubFinished,
        });
        let tbl_y = r3_y + (56.0 * s).round() as i32;
        hits.push(HomeHitBox {
            x: cx + c_pad,
            y: tbl_y,
            w: books_w.saturating_sub((c_pad * 2) as u32),
            h: (r3_y + r3_h as i32 - tbl_y - (12.0 * s).round() as i32).max(48) as u32,
            hit: HomeHit::BooksScrollArea,
        });

        let layout = TodayLayout {
            cx,
            cy,
            cw,
            gap,
            hdr_h,
            prayer_x,
            prayer_w,
            r1_y,
            r1_h,
            mom_w,
            water_x,
            water_w,
            r2_y,
            r2_h,
            col_w,
            c1_x,
            c2_x,
            c3_x,
            r3_y,
            r3_h,
            books_w,
            cal_x,
            cal_w,
        };
        (hits, layout)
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
        fill_rect_clipped(
            buffer,
            buf_w,
            buf_h,
            0,
            top_bars_h as i32,
            buf_w,
            buf_h.saturating_sub(top_bars_h + status_bar_h),
            pal.bg,
        );

        let (hits, l) = self.layout_today_page(buf_w, buf_h, top_bars_h, status_bar_h, sf);
        let c_pad = (14.0 * s).round() as i32;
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

        let title_sz = (21.0 * s).clamp(16.0, 34.0);
        let h2_sz = (13.0 * s).clamp(11.0, 22.0);
        let body_sz = (11.5 * s).clamp(10.0, 18.0);
        let small_sz = (10.0 * s).clamp(9.0, 16.0);
        let tiny_sz = (9.2 * s).clamp(8.5, 14.0);

        // Header Left: Greeting + Inline Rounded Date Pill + Inspiring Quote
        draw_text(buffer, buf_w, buf_h, l.cx, l.cy + (6.0 * s).round() as i32, greeting, title_sz, pal.fg, true);
        let gw = measure_text(greeting, title_sz, true).ceil() as i32;
        let pill_txt = format_pretty_date(year, month, day);
        let pill_w = (measure_text(&pill_txt, small_sz, false).ceil() as u32) + (18.0 * s).round() as u32;
        let pill_h = (22.0 * s).round() as u32;
        let pill_x = l.cx + gw + (12.0 * s).round() as i32;
        let pill_y = l.cy + (8.0 * s).round() as i32;
        if pill_x + pill_w as i32 <= l.prayer_x - (10.0 * s).round() as i32 {
            fill_rounded_rect(buffer, buf_w, buf_h, pill_x, pill_y, pill_w, pill_h, (pill_h as f32) * 0.5, pal.card);
            stroke_rounded_rect(buffer, buf_w, buf_h, pill_x, pill_y, pill_w, pill_h, (pill_h as f32) * 0.5, pal.border);
            draw_text_vcenter(buffer, buf_w, buf_h, pill_x + (9.0 * s).round() as i32, pill_y, pill_h, pill_x + pill_w as i32 - 4, &pill_txt, small_sz, pal.muted, false);
        }
        draw_text_clipped(
            buffer,
            buf_w,
            buf_h,
            l.cx,
            l.cy + (38.0 * s).round() as i32,
            l.prayer_x - (12.0 * s).round() as i32,
            "Small, steady pages build a library; quiet, intentional hours build a life.",
            body_sz,
            pal.muted,
            false,
        );
        let loc_txt = format!("{}, {}", self.vault_data.prayer.city, self.vault_data.prayer.country);
        draw_text_clipped(
            buffer,
            buf_w,
            buf_h,
            l.cx,
            l.cy + (56.0 * s).round() as i32,
            l.prayer_x - (12.0 * s).round() as i32,
            &loc_txt,
            small_sz,
            pal.accent,
            false,
        );

        // Header Right: Compact 5-Time Prayer + Sunrise/Sunset Strip
        fill_rounded_rect(buffer, buf_w, buf_h, l.prayer_x, l.cy, l.prayer_w, l.hdr_h, rad, pal.card);
        stroke_rounded_rect(buffer, buf_w, buf_h, l.prayer_x, l.cy, l.prayer_w, l.hdr_h, rad, pal.border);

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

        let sun_sz = (13.0 * s).round() as u32;
        draw_icon(buffer, buf_w, buf_h, UiIcon::Sun, l.prayer_x + (10.0 * s).round() as i32, l.cy + (9.0 * s).round() as i32, sun_sz, pal.accent);
        let p_hdr = format!(
            "Prayer & Sun ({}) · Next: {} {}",
            self.vault_data.prayer.mazhab.short_label(),
            slots[next_idx].0,
            format_hhmm(slots[next_idx].1)
        );
        draw_text_clipped(
            buffer,
            buf_w,
            buf_h,
            l.prayer_x + (28.0 * s).round() as i32,
            l.cy + (9.0 * s).round() as i32,
            l.prayer_x + l.prayer_w as i32 - (74.0 * s).round() as i32,
            &p_hdr,
            small_sz,
            pal.muted,
            true,
        );

        if let Some(gb) = hits.iter().find(|h| h.hit == HomeHit::PrayerSettings) {
            let hov = self.hovered_widget == Some(UiHit::Home(HomeHit::PrayerSettings));
            fill_rounded_rect(buffer, buf_w, buf_h, gb.x, gb.y, gb.w, gb.h, 5.0, if hov { pal.accent_soft } else { pal.pill });
            stroke_rounded_rect(buffer, buf_w, buf_h, gb.x, gb.y, gb.w, gb.h, 5.0, pal.border);
            let lw = measure_text("Settings", tiny_sz, false);
            draw_text_vcenter(buffer, buf_w, buf_h, gb.x + ((gb.w as f32 - lw) * 0.5).round() as i32, gb.y, gb.h, gb.x + gb.w as i32, "Settings", tiny_sz, pal.fg, false);
        }

        let cell_gap = (5.0 * s).round() as i32;
        let p_pad = (10.0 * s).round() as i32;
        let cell_w = ((l.prayer_w as i32 - p_pad * 2 - cell_gap * 6) / 7).max(36) as u32;
        let cell_y = l.cy + (30.0 * s).round() as i32;
        let cell_h = (36.0 * s).round() as u32;
        for (i, (name, mins, is_salah)) in slots.iter().enumerate() {
            let sx = l.prayer_x + p_pad + (i as i32) * (cell_w as i32 + cell_gap);
            let is_next = i == next_idx;
            let bg = if is_next {
                pal.accent
            } else if *is_salah {
                pal.pill
            } else {
                pal.card_inner
            };
            fill_rounded_rect(buffer, buf_w, buf_h, sx, cell_y, cell_w, cell_h, 6.0, bg);
            if !is_salah {
                draw_dashed_rect(buffer, buf_w, buf_h, sx, cell_y, cell_w, cell_h, 3, 3, pal.border);
            }
            let fg1 = if is_next { pal.accent_fg } else { pal.muted };
            let fg2 = if is_next { pal.accent_fg } else { pal.fg };
            let nw = measure_text(name, tiny_sz, false);
            draw_text_clipped(buffer, buf_w, buf_h, sx + ((cell_w as f32 - nw) * 0.5).round().max(2.0) as i32, cell_y + (4.0 * s).round() as i32, sx + cell_w as i32 - 2, name, tiny_sz, fg1, false);
            let t_str = format_hhmm(*mins);
            let tw = measure_text(&t_str, small_sz, true);
            draw_text_clipped(buffer, buf_w, buf_h, sx + ((cell_w as f32 - tw) * 0.5).round().max(2.0) as i32, cell_y + (18.0 * s).round() as i32, sx + cell_w as i32 - 2, &t_str, small_sz, fg2, true);
        }

        // Subtle horizontal divider below header
        fill_rect_clipped(buffer, buf_w, buf_h, l.cx, l.cy + l.hdr_h as i32 + (9.0 * s).round() as i32, l.cw, 1, pal.border);

        // Row 1: Reading Momentum + Water Log
        fill_rounded_rect(buffer, buf_w, buf_h, l.cx, l.r1_y, l.mom_w, l.r1_h, rad, pal.card);
        stroke_rounded_rect(buffer, buf_w, buf_h, l.cx, l.r1_y, l.mom_w, l.r1_h, rad, pal.border);

        let badge_sz = (28.0 * s).round() as u32;
        fill_rounded_rect(buffer, buf_w, buf_h, l.cx + c_pad, l.r1_y + (10.0 * s).round() as i32, badge_sz, badge_sz, 7.0, pal.accent_soft);
        let ic_sz = (15.0 * s).round() as u32;
        draw_icon(buffer, buf_w, buf_h, UiIcon::Document, l.cx + c_pad + ((badge_sz - ic_sz) / 2) as i32, l.r1_y + (10.0 * s).round() as i32 + ((badge_sz - ic_sz) / 2) as i32, ic_sz, pal.accent);
        draw_text(buffer, buf_w, buf_h, l.cx + c_pad + badge_sz as i32 + (10.0 * s).round() as i32, l.r1_y + (10.0 * s).round() as i32, "EPUB Reading Momentum", h2_sz, pal.fg, true);
        draw_text(buffer, buf_w, buf_h, l.cx + c_pad + badge_sz as i32 + (10.0 * s).round() as i32, l.r1_y + (26.0 * s).round() as i32, "Automatically summed from daily EPUB reading", small_sz, pal.muted, false);

        // Auto-tracked pill
        let at_lbl = "Auto-tracked";
        let at_w = (measure_text(at_lbl, tiny_sz, false).ceil() as u32) + (16.0 * s).round() as u32;
        let at_h = (20.0 * s).round() as u32;
        let at_x = l.cx + l.mom_w as i32 - c_pad - at_w as i32;
        fill_rounded_rect(buffer, buf_w, buf_h, at_x, l.r1_y + (12.0 * s).round() as i32, at_w, at_h, (at_h as f32) * 0.5, pal.card_inner);
        stroke_rounded_rect(buffer, buf_w, buf_h, at_x, l.r1_y + (12.0 * s).round() as i32, at_w, at_h, (at_h as f32) * 0.5, pal.border);
        draw_text_vcenter(buffer, buf_w, buf_h, at_x + (8.0 * s).round() as i32, l.r1_y + (12.0 * s).round() as i32, at_h, at_x + at_w as i32 - 4, at_lbl, tiny_sz, pal.muted, false);

        let (p_today, p_week, p_month, p_year) = self.compute_epub_momentum();
        let m_cards = [
            ("Today", p_today.to_string(), "From today's sessions".to_string(), pal.success),
            ("This Week", p_week.to_string(), format!("{:.1} / day avg", p_week as f32 / 7.0), pal.muted),
            ("This Month", p_month.to_string(), format!("{year:04}-{month:02}"), pal.muted),
            ("This Year", p_year.to_string(), format!("{year:04} total"), pal.muted),
        ];
        let mc_gap = (8.0 * s).round() as i32;
        let mc_w = ((l.mom_w as i32 - c_pad * 2 - mc_gap * 3) / 4).max(60) as u32;
        let mc_y = l.r1_y + (48.0 * s).round() as i32;
        let mc_h = (64.0 * s).round() as u32;
        for (i, (lbl, val, sub, sub_col)) in m_cards.iter().enumerate() {
            let mx = l.cx + c_pad + (i as i32) * (mc_w as i32 + mc_gap);
            fill_rounded_rect(buffer, buf_w, buf_h, mx, mc_y, mc_w, mc_h, sm_rad, pal.card_inner);
            stroke_rounded_rect(buffer, buf_w, buf_h, mx, mc_y, mc_w, mc_h, sm_rad, pal.border);
            draw_text(buffer, buf_w, buf_h, mx + (10.0 * s).round() as i32, mc_y + (6.0 * s).round() as i32, lbl, small_sz, pal.muted, false);
            draw_text(buffer, buf_w, buf_h, mx + (10.0 * s).round() as i32, mc_y + (22.0 * s).round() as i32, val, (17.0 * s).clamp(13.0, 26.0), if i == 3 { pal.accent } else { pal.fg }, true);
            draw_text_clipped(buffer, buf_w, buf_h, mx + (10.0 * s).round() as i32, mc_y + (44.0 * s).round() as i32, mx + mc_w as i32 - 6, sub, tiny_sz, *sub_col, false);
        }

        // Water Drinking Log Card
        fill_rounded_rect(buffer, buf_w, buf_h, l.water_x, l.r1_y, l.water_w, l.r1_h, rad, pal.card);
        stroke_rounded_rect(buffer, buf_w, buf_h, l.water_x, l.r1_y, l.water_w, l.r1_h, rad, pal.border);

        fill_rounded_rect(buffer, buf_w, buf_h, l.water_x + c_pad, l.r1_y + (10.0 * s).round() as i32, badge_sz, badge_sz, 7.0, pal.water_soft);
        draw_water_drop(buffer, buf_w, buf_h, (l.water_x + c_pad) as f32 + badge_sz as f32 * 0.5, (l.r1_y + (10.0 * s).round() as i32) as f32 + badge_sz as f32 * 0.54, 6.0 * s, pal.water);

        let ymd_today = format_ymd(year, month, day);
        let cups = *self.vault_data.water_cups.get(&ymd_today).unwrap_or(&0);
        let goal = self.vault_data.water_goal.max(1).min(12);
        draw_text(buffer, buf_w, buf_h, l.water_x + c_pad + badge_sz as i32 + (10.0 * s).round() as i32, l.r1_y + (10.0 * s).round() as i32, "Water Drinking Log", h2_sz, pal.fg, true);
        draw_text(buffer, buf_w, buf_h, l.water_x + c_pad + badge_sz as i32 + (10.0 * s).round() as i32, l.r1_y + (26.0 * s).round() as i32, "Daily hydration · 250 ml per glass", small_sz, pal.muted, false);
        let w_sum = format!("{cups} / {goal}");
        let w_sum_w = measure_text(&w_sum, h2_sz, true);
        draw_text(buffer, buf_w, buf_h, l.water_x + l.water_w as i32 - c_pad - w_sum_w.round() as i32, l.r1_y + (12.0 * s).round() as i32, &w_sum, h2_sz, pal.water, true);

        for hb in hits.iter().filter(|h| matches!(h.hit, HomeHit::WaterCup(_))) {
            if let HomeHit::WaterCup(idx) = hb.hit {
                let filled = idx <= cups;
                let hov = self.hovered_widget == Some(UiHit::Home(hb.hit));
                fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 6.0, if filled { pal.water_soft } else if hov { pal.pill } else { pal.card_inner });
                stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 6.0, if filled { pal.water } else { pal.border });
                draw_water_drop(
                    buffer,
                    buf_w,
                    buf_h,
                    hb.x as f32 + hb.w as f32 * 0.5,
                    hb.y as f32 + hb.h as f32 * 0.54,
                    (5.2 * s).clamp(4.0, 8.0),
                    if filled { pal.water } else { pal.border },
                );
            }
        }

        // Hydration Progress Bar
        let bar_y = l.r1_y + (84.0 * s).round() as i32;
        let bar_h = (6.0 * s).round().max(4.0) as u32;
        let bar_w = l.water_w.saturating_sub((c_pad * 2) as u32);
        fill_rounded_rect(buffer, buf_w, buf_h, l.water_x + c_pad, bar_y, bar_w, bar_h, bar_h as f32 * 0.5, pal.pill);
        let fill_w = ((bar_w as f32) * (cups as f32 / goal as f32).clamp(0.0, 1.0)).round() as u32;
        if fill_w > 0 {
            fill_rounded_rect(buffer, buf_w, buf_h, l.water_x + c_pad, bar_y, fill_w.max(bar_h), bar_h, bar_h as f32 * 0.5, pal.water);
        }

        let ml_txt = format!("{} ml of {} ml", (cups as u32) * 250, (goal as u32) * 250);
        draw_text(buffer, buf_w, buf_h, l.water_x + c_pad, l.r1_y + l.r1_h as i32 - (26.0 * s).round() as i32, &ml_txt, small_sz, pal.muted, false);
        for hb in hits.iter().filter(|h| matches!(h.hit, HomeHit::WaterDelta(_))) {
            let hov = self.hovered_widget == Some(UiHit::Home(hb.hit));
            let lbl = if hb.hit == HomeHit::WaterDelta(-1) { "-1" } else { "+1 glass" };
            fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 5.0, if hov { pal.pill } else { pal.card_inner });
            stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 5.0, pal.border);
            let lw = measure_text(lbl, tiny_sz, false);
            draw_text_vcenter(buffer, buf_w, buf_h, hb.x + ((hb.w as f32 - lw) * 0.5).round() as i32, hb.y, hb.h, hb.x + hb.w as i32, lbl, tiny_sz, pal.fg, false);
        }

        // Row 2: 3 Equal Scrollable Cards
        for &cx_col in &[l.c1_x, l.c2_x, l.c3_x] {
            fill_rounded_rect(buffer, buf_w, buf_h, cx_col, l.r2_y, l.col_w, l.r2_h, rad, pal.card);
            stroke_rounded_rect(buffer, buf_w, buf_h, cx_col, l.r2_y, l.col_w, l.r2_h, rad, pal.border);
        }

        // Col 1: Today's Focus
        let done_n = self.vault_data.todos.iter().filter(|t| t.done).count();
        draw_text(buffer, buf_w, buf_h, l.c1_x + c_pad, l.r2_y + (10.0 * s).round() as i32, "Today's Focus", h2_sz, pal.fg, true);
        draw_text(buffer, buf_w, buf_h, l.c1_x + c_pad, l.r2_y + (26.0 * s).round() as i32, &format!("{done_n} of {} completed", self.vault_data.todos.len()), small_sz, pal.muted, false);
        if let Some(hb) = hits.iter().find(|h| h.hit == HomeHit::TodoClearDone) {
            let hov = self.hovered_widget == Some(UiHit::Home(HomeHit::TodoClearDone));
            draw_text_vcenter(buffer, buf_w, buf_h, hb.x, hb.y, hb.h, hb.x + hb.w as i32, "Clear done", small_sz, if hov { pal.fg } else { pal.muted }, false);
        }
        if let Some(hb) = hits.iter().find(|h| h.hit == HomeHit::TodoInput) {
            let active = self.home_focus == HomeFocusField::TodoInput;
            fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 6.0, pal.card_inner);
            stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 6.0, if active { pal.accent } else { pal.border });
            let txt = if self.home_todo_input.is_empty() && !active { "Add a task..." } else { &self.home_todo_input };
            let disp = if active { format!("{txt}|") } else { txt.to_string() };
            draw_text_vcenter(buffer, buf_w, buf_h, hb.x + (8.0 * s).round() as i32, hb.y, hb.h, hb.x + hb.w as i32 - 6, &disp, body_sz, if self.home_todo_input.is_empty() && !active { pal.muted } else { pal.fg }, false);
        }
        if let Some(hb) = hits.iter().find(|h| h.hit == HomeHit::TodoAdd) {
            fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 6.0, pal.accent);
            let lw = measure_text("Add", body_sz, true);
            draw_text_vcenter(buffer, buf_w, buf_h, hb.x + ((hb.w as f32 - lw) * 0.5).round() as i32, hb.y, hb.h, hb.x + hb.w as i32, "Add", body_sz, pal.accent_fg, true);
        }
        if let Some(area) = hits.iter().find(|h| h.hit == HomeHit::TodoScrollArea) {
            let row_h = (28.0 * s).round() as i32;
            let row_gap = (5.0 * s).round() as i32;
            let content_h = (self.vault_data.todos.len() as f32) * ((row_h + row_gap) as f32);
            for hb in hits.iter().filter(|h| matches!(h.hit, HomeHit::TodoToggle(_))) {
                if let HomeHit::TodoToggle(i) = hb.hit {
                    if let Some(t) = self.vault_data.todos.get(i) {
                        fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 7.0, pal.card_inner);
                        stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 7.0, pal.border);
                        let box_sz = (14.0 * s).round() as u32;
                        let bx = hb.x + (8.0 * s).round() as i32;
                        let by = hb.y + ((hb.h.saturating_sub(box_sz)) / 2) as i32;
                        fill_rounded_rect(buffer, buf_w, buf_h, bx, by, box_sz, box_sz, 3.0, if t.done { pal.accent } else { pal.card_inner });
                        stroke_rounded_rect(buffer, buf_w, buf_h, bx, by, box_sz, box_sz, 3.0, if t.done { pal.accent } else { pal.border });
                        if t.done {
                            draw_icon(buffer, buf_w, buf_h, UiIcon::Check, bx + 2, by + 2, box_sz.saturating_sub(4), pal.accent_fg);
                        }
                        let tx = bx + box_sz as i32 + (8.0 * s).round() as i32;
                        let max_tw = (hb.x + hb.w as i32 - tx - 8).max(20) as f32;
                        let lbl = truncate_ellipsis(&t.text, max_tw, body_sz, false);
                        draw_text_vcenter(buffer, buf_w, buf_h, tx, hb.y, hb.h, hb.x + hb.w as i32 - 6, &lbl, body_sz, if t.done { pal.muted } else { pal.fg }, false);
                        if t.done {
                            let lw = measure_text(&lbl, body_sz, false).min(max_tw).round() as u32;
                            fill_rect_clipped(buffer, buf_w, buf_h, tx, hb.y + (hb.h as i32) / 2, lw, 1, pal.muted);
                        }
                    }
                }
            }
            draw_subtle_scrollbar(buffer, buf_w, buf_h, area.x, area.y, area.w, area.h, self.home_todo_scroll, content_h, pal.border);
        }

        // Col 2: Scratchpad
        draw_text(buffer, buf_w, buf_h, l.c2_x + c_pad, l.r2_y + (10.0 * s).round() as i32, "Scratchpad", h2_sz, pal.fg, true);
        draw_text(buffer, buf_w, buf_h, l.c2_x + c_pad, l.r2_y + (26.0 * s).round() as i32, "Quick thoughts & snippets", small_sz, pal.muted, false);
        let sv_lbl = "Saved locally";
        let sv_w = measure_text(sv_lbl, tiny_sz, false);
        draw_text(buffer, buf_w, buf_h, l.c2_x + l.col_w as i32 - c_pad - sv_w.round() as i32, l.r2_y + (14.0 * s).round() as i32, sv_lbl, tiny_sz, pal.muted, false);
        if let Some(hb) = hits.iter().find(|h| h.hit == HomeHit::ScratchpadClear) {
            let hov = self.hovered_widget == Some(UiHit::Home(HomeHit::ScratchpadClear));
            draw_text_vcenter(buffer, buf_w, buf_h, hb.x, hb.y, hb.h, hb.x + hb.w as i32, "Clear", small_sz, if hov { pal.fg } else { pal.muted }, false);
        }
        if let Some(hb) = hits.iter().find(|h| h.hit == HomeHit::Scratchpad) {
            let active = self.home_focus == HomeFocusField::Scratchpad;
            fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 8.0, pal.card_inner);
            stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 8.0, if active { pal.accent } else { pal.border });
            let lines = wrap_lines(&self.vault_data.scratchpad, (hb.w as f32 - (22.0 * s)).max(40.0), body_sz);
            let line_h = (17.0 * s).round() as i32;
            let pad_i = (8.0 * s).round() as i32;
            let scroll = self.home_scratch_scroll.max(0.0) as i32;
            for (li, line) in lines.iter().enumerate() {
                let ly = hb.y + pad_i + (li as i32) * line_h - scroll;
                if ly >= hb.y + 2 && ly + line_h <= hb.y + hb.h as i32 - 2 {
                    let is_last = li + 1 == lines.len();
                    let disp = if active && is_last { format!("{line}|") } else { line.clone() };
                    draw_text_clipped(buffer, buf_w, buf_h, hb.x + pad_i, ly, hb.x + hb.w as i32 - pad_i - 4, &disp, body_sz, pal.fg, false);
                }
            }
            if self.vault_data.scratchpad.is_empty() && !active {
                draw_text_clipped(buffer, buf_w, buf_h, hb.x + pad_i, hb.y + pad_i, hb.x + hb.w as i32 - pad_i, "Jot anything down here...", body_sz, pal.muted, false);
            }
            draw_subtle_scrollbar(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, self.home_scratch_scroll, (lines.len() as f32) * line_h as f32 + (pad_i * 2) as f32, pal.border);
        }
        let ch_lbl = format!("{} chars", self.vault_data.scratchpad.chars().count());
        draw_text(buffer, buf_w, buf_h, l.c2_x + c_pad, l.r2_y + l.r2_h as i32 - (20.0 * s).round() as i32, &ch_lbl, small_sz, pal.muted, false);

        // Col 3: Work Diary
        draw_text(buffer, buf_w, buf_h, l.c3_x + c_pad, l.r2_y + (10.0 * s).round() as i32, "Work Diary", h2_sz, pal.fg, true);
        draw_text(buffer, buf_w, buf_h, l.c3_x + c_pad, l.r2_y + (26.0 * s).round() as i32, "Log book of what happened today", small_sz, pal.muted, false);
        let lb_w = (54.0 * s).round() as u32;
        let lb_h = (18.0 * s).round() as u32;
        let lb_x = l.c3_x + l.col_w as i32 - c_pad - lb_w as i32;
        fill_rounded_rect(buffer, buf_w, buf_h, lb_x, l.r2_y + (12.0 * s).round() as i32, lb_w, lb_h, 5.0, pal.pill);
        let lb_tw = measure_text("Logbook", tiny_sz, false);
        draw_text_vcenter(buffer, buf_w, buf_h, lb_x + ((lb_w as f32 - lb_tw) * 0.5).round() as i32, l.r2_y + (12.0 * s).round() as i32, lb_h, lb_x + lb_w as i32, "Logbook", tiny_sz, pal.muted, false);

        if let Some(hb) = hits.iter().find(|h| h.hit == HomeHit::DiaryInput) {
            let active = self.home_focus == HomeFocusField::DiaryInput;
            fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 6.0, pal.card_inner);
            stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 6.0, if active { pal.accent } else { pal.border });
            let txt = if self.home_diary_input.is_empty() && !active { "Log what happened..." } else { &self.home_diary_input };
            let disp = if active { format!("{txt}|") } else { txt.to_string() };
            draw_text_vcenter(buffer, buf_w, buf_h, hb.x + (8.0 * s).round() as i32, hb.y, hb.h, hb.x + hb.w as i32 - 6, &disp, body_sz, if self.home_diary_input.is_empty() && !active { pal.muted } else { pal.fg }, false);
        }
        if let Some(hb) = hits.iter().find(|h| h.hit == HomeHit::DiarySave) {
            fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 6.0, pal.card_inner);
            stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 6.0, pal.border);
            let lw = measure_text("Save", body_sz, true);
            draw_text_vcenter(buffer, buf_w, buf_h, hb.x + ((hb.w as f32 - lw) * 0.5).round() as i32, hb.y, hb.h, hb.x + hb.w as i32, "Save", body_sz, pal.fg, true);
        }
        if let Some(area) = hits.iter().find(|h| h.hit == HomeHit::DiaryScrollArea) {
            let line_h = (16.0 * s).round() as i32;
            let hdr_step = (20.0 * s).round() as i32;
            let card_gap = (6.0 * s).round() as i32;
            let mut dy = area.y - self.home_diary_scroll.max(0.0) as i32;
            let mut total_h = 0i32;
            let item_w = area.w.saturating_sub((8.0 * s).round() as u32);
            for entry in &self.vault_data.diary {
                let d_lines = wrap_lines(&entry.text, (item_w as f32 - (16.0 * s)).max(40.0), body_sz);
                let eh = hdr_step + (d_lines.len() as i32) * line_h + (8.0 * s).round() as i32;
                total_h += eh + card_gap;
                if dy >= area.y && dy + eh <= area.y + area.h as i32 {
                    fill_rounded_rect(buffer, buf_w, buf_h, area.x, dy, item_w, eh as u32, 7.0, pal.card_inner);
                    stroke_rounded_rect(buffer, buf_w, buf_h, area.x, dy, item_w, eh as u32, 7.0, pal.border);
                    let hdr = format!("{} · {}", entry.date, entry.time);
                    draw_text_clipped(buffer, buf_w, buf_h, area.x + (8.0 * s).round() as i32, dy + (5.0 * s).round() as i32, area.x + item_w as i32 - 8, &hdr, small_sz, pal.accent, true);
                    for (li, line_s) in d_lines.iter().enumerate() {
                        let ly = dy + hdr_step + (li as i32) * line_h;
                        draw_text_clipped(buffer, buf_w, buf_h, area.x + (8.0 * s).round() as i32, ly, area.x + item_w as i32 - 8, line_s, body_sz, pal.fg, false);
                    }
                }
                dy += eh + card_gap;
            }
            draw_subtle_scrollbar(buffer, buf_w, buf_h, area.x, area.y, area.w, area.h, self.home_diary_scroll, total_h as f32, pal.border);
        }

        // Row 3: Finished EPUBs Table + 12-Month Calendar
        fill_rounded_rect(buffer, buf_w, buf_h, l.cx, l.r3_y, l.books_w, l.r3_h, rad, pal.card);
        stroke_rounded_rect(buffer, buf_w, buf_h, l.cx, l.r3_y, l.books_w, l.r3_h, rad, pal.border);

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

        let b_title = format!("{year} Finished EPUBs");
        draw_text(buffer, buf_w, buf_h, l.cx + c_pad, l.r3_y + (12.0 * s).round() as i32, &b_title, h2_sz, pal.fg, true);
        let bt_w = measure_text(&b_title, h2_sz, true).ceil() as i32;
        let fin_badge = format!("{finished_cnt} finished");
        let fb_w = (measure_text(&fin_badge, tiny_sz, true).ceil() as u32) + (14.0 * s).round() as u32;
        let fb_h = (18.0 * s).round() as u32;
        fill_rounded_rect(buffer, buf_w, buf_h, l.cx + c_pad + bt_w + (8.0 * s).round() as i32, l.r3_y + (11.0 * s).round() as i32, fb_w, fb_h, fb_h as f32 * 0.5, pal.accent_soft);
        draw_text_vcenter(buffer, buf_w, buf_h, l.cx + c_pad + bt_w + (15.0 * s).round() as i32, l.r3_y + (11.0 * s).round() as i32, fb_h, l.cx + l.books_w as i32, &fin_badge, tiny_sz, pal.accent, true);
        draw_text(buffer, buf_w, buf_h, l.cx + c_pad, l.r3_y + (32.0 * s).round() as i32, "Completed books with author, genre, finish date & pages", small_sz, pal.muted, false);

        // Yearly Target Sub-card with Progress Bar & -/+ buttons
        let target_card_w = (240.0 * s).round() as u32;
        let target_card_h = (38.0 * s).round() as u32;
        let tc_x = l.cx + l.books_w as i32 - c_pad - target_card_w as i32;
        let tc_y = l.r3_y + (9.0 * s).round() as i32;
        fill_rounded_rect(buffer, buf_w, buf_h, tc_x, tc_y, target_card_w, target_card_h, 8.0, pal.card_inner);
        stroke_rounded_rect(buffer, buf_w, buf_h, tc_x, tc_y, target_card_w, target_card_h, 8.0, pal.border);

        let left_lbl = if left_cnt == 0 {
            format!("Target {target} met!")
        } else {
            format!("{left_cnt} left to {target}")
        };
        draw_text(buffer, buf_w, buf_h, tc_x + (10.0 * s).round() as i32, tc_y + (6.0 * s).round() as i32, &left_lbl, tiny_sz, pal.accent, true);
        let tbar_w = (138.0 * s).round() as u32;
        let tbar_h = (5.0 * s).round().max(4.0) as u32;
        let tbar_y = tc_y + (23.0 * s).round() as i32;
        fill_rounded_rect(buffer, buf_w, buf_h, tc_x + (10.0 * s).round() as i32, tbar_y, tbar_w, tbar_h, 2.5, pal.pill);
        let tfill = ((tbar_w as f32) * (finished_cnt as f32 / target as f32).clamp(0.0, 1.0)).round() as u32;
        if tfill > 0 {
            fill_rounded_rect(buffer, buf_w, buf_h, tc_x + (10.0 * s).round() as i32, tbar_y, tfill.max(tbar_h), tbar_h, 2.5, pal.accent);
        }

        if let Some(hb) = hits.iter().find(|h| h.hit == HomeHit::MarkCurrentEpubFinished) {
            fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 5.0, pal.accent_soft);
            let lw = measure_text("+ Log EPUB", tiny_sz, true);
            draw_text_vcenter(buffer, buf_w, buf_h, hb.x + ((hb.w as f32 - lw) * 0.5).round() as i32, hb.y, hb.h, hb.x + hb.w as i32, "+ Log EPUB", tiny_sz, pal.accent, true);
        }

        let mut minus_right = tc_x + (160.0 * s).round() as i32;
        for hb in hits.iter().filter(|h| matches!(h.hit, HomeHit::TargetDelta(_))) {
            let lbl = if hb.hit == HomeHit::TargetDelta(-1) {
                minus_right = hb.x + hb.w as i32;
                "-"
            } else {
                "+"
            };
            fill_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 4.0, pal.card);
            stroke_rounded_rect(buffer, buf_w, buf_h, hb.x, hb.y, hb.w, hb.h, 4.0, pal.border);
            let lw = measure_text(lbl, body_sz, true);
            draw_text_vcenter(buffer, buf_w, buf_h, hb.x + ((hb.w as f32 - lw) * 0.5).round() as i32, hb.y, hb.h, hb.x + hb.w as i32, lbl, body_sz, pal.fg, true);
        }
        let t_lbl = format!("{target}");
        let tw = measure_text(&t_lbl, body_sz, true);
        let num_w = (26.0 * s).round() as f32;
        draw_text_vcenter(buffer, buf_w, buf_h, minus_right + ((num_w - tw) * 0.5).round() as i32, l.r3_y + (16.0 * s).round() as i32, (22.0 * s).round() as u32, minus_right + num_w as i32, &t_lbl, body_sz, pal.fg, true);

        // Finished Books Table
        if let Some(area) = hits.iter().find(|h| h.hit == HomeHit::BooksScrollArea) {
            fill_rounded_rect(buffer, buf_w, buf_h, area.x, area.y, area.w, area.h, 8.0, pal.card_inner);
            stroke_rounded_rect(buffer, buf_w, buf_h, area.x, area.y, area.w, area.h, 8.0, pal.border);

            let th_h = (26.0 * s).round() as i32;
            fill_rounded_rect(buffer, buf_w, buf_h, area.x, area.y, area.w, th_h as u32, 6.0, pal.pill);
            let c_title = area.x + (10.0 * s).round() as i32;
            let c_author = area.x + ((area.w as f32 * 0.33) as i32);
            let c_genre = area.x + ((area.w as f32 * 0.56) as i32);
            let c_date = area.x + ((area.w as f32 * 0.75) as i32);
            let c_pages = area.x + area.w as i32 - (52.0 * s).round() as i32;

            draw_text_vcenter(buffer, buf_w, buf_h, c_title, area.y, th_h as u32, c_author, "Title", small_sz, pal.muted, true);
            draw_text_vcenter(buffer, buf_w, buf_h, c_author, area.y, th_h as u32, c_genre, "Author", small_sz, pal.muted, true);
            draw_text_vcenter(buffer, buf_w, buf_h, c_genre, area.y, th_h as u32, c_date, "Genre", small_sz, pal.muted, true);
            draw_text_vcenter(buffer, buf_w, buf_h, c_date, area.y, th_h as u32, c_pages, "Finished", small_sz, pal.muted, true);
            draw_text_vcenter(buffer, buf_w, buf_h, c_pages, area.y, th_h as u32, area.x + area.w as i32 - 6, "Pages", small_sz, pal.muted, true);

            let row_h = (28.0 * s).round() as i32;
            let mut ry = area.y + th_h - self.home_books_scroll.max(0.0) as i32;
            for b in &finished_this_year {
                if ry >= area.y + th_h && ry + row_h <= area.y + area.h as i32 {
                    fill_rect_clipped(buffer, buf_w, buf_h, area.x + 2, ry + row_h - 1, area.w.saturating_sub(4), 1, pal.border);
                    let t_s = truncate_ellipsis(&b.title, (c_author - c_title - 8).max(20) as f32, body_sz, true);
                    let a_s = truncate_ellipsis(&b.author, (c_genre - c_author - 8).max(20) as f32, body_sz, false);
                    let g_s = truncate_ellipsis(&b.genre, (c_date - c_genre - 18).max(20) as f32, tiny_sz, false);
                    let p_s = format!("{}p", b.pages);
                    draw_text_vcenter(buffer, buf_w, buf_h, c_title, ry, row_h as u32, c_author - 4, &t_s, body_sz, pal.fg, true);
                    draw_text_vcenter(buffer, buf_w, buf_h, c_author, ry, row_h as u32, c_genre - 4, &a_s, body_sz, pal.muted, false);
                    // Genre Pill Badge
                    let gp_w = (measure_text(&g_s, tiny_sz, false).ceil() as u32 + (12.0 * s).round() as u32).min((c_date - c_genre - 6).max(24) as u32);
                    let gp_h = (18.0 * s).round() as u32;
                    let gp_y = ry + ((row_h as u32).saturating_sub(gp_h) / 2) as i32;
                    fill_rounded_rect(buffer, buf_w, buf_h, c_genre, gp_y, gp_w, gp_h, gp_h as f32 * 0.5, pal.pill);
                    draw_text_vcenter(buffer, buf_w, buf_h, c_genre + (6.0 * s).round() as i32, gp_y, gp_h, c_genre + gp_w as i32 - 4, &g_s, tiny_sz, pal.fg, false);

                    draw_text_vcenter(buffer, buf_w, buf_h, c_date, ry, row_h as u32, c_pages - 4, &b.finish_date, small_sz, pal.muted, false);
                    draw_text_vcenter(buffer, buf_w, buf_h, c_pages, ry, row_h as u32, area.x + area.w as i32 - 8, &p_s, body_sz, pal.fg, true);
                }
                ry += row_h;
            }
            if finished_this_year.is_empty() {
                draw_text(buffer, buf_w, buf_h, c_title, area.y + th_h + (12.0 * s).round() as i32, "No finished EPUBs recorded yet this year. Click '+ Log EPUB' to add one.", body_sz, pal.muted, false);
            }
            draw_subtle_scrollbar(buffer, buf_w, buf_h, area.x, area.y + th_h, area.w, area.h.saturating_sub(th_h as u32), self.home_books_scroll, (finished_this_year.len() as f32) * row_h as f32, pal.border);
        }

        // 12-Month Calendar Card
        fill_rounded_rect(buffer, buf_w, buf_h, l.cal_x, l.r3_y, l.cal_w, l.r3_h, rad, pal.card);
        stroke_rounded_rect(buffer, buf_w, buf_h, l.cal_x, l.r3_y, l.cal_w, l.r3_h, rad, pal.border);
        draw_text(buffer, buf_w, buf_h, l.cal_x + c_pad, l.r3_y + (12.0 * s).round() as i32, &format!("{year} Reading Calendar"), h2_sz, pal.fg, true);
        draw_text(buffer, buf_w, buf_h, l.cal_x + c_pad, l.r3_y + (28.0 * s).round() as i32, "Books finished per month", small_sz, pal.muted, false);
        let m12_w = (62.0 * s).round() as u32;
        let m12_h = (18.0 * s).round() as u32;
        let m12_x = l.cal_x + l.cal_w as i32 - c_pad - m12_w as i32;
        fill_rounded_rect(buffer, buf_w, buf_h, m12_x, l.r3_y + (12.0 * s).round() as i32, m12_w, m12_h, 5.0, pal.pill);
        let m12_tw = measure_text("12 months", tiny_sz, false);
        draw_text_vcenter(buffer, buf_w, buf_h, m12_x + ((m12_w as f32 - m12_tw) * 0.5).round() as i32, l.r3_y + (12.0 * s).round() as i32, m12_h, m12_x + m12_w as i32, "12 months", tiny_sz, pal.muted, false);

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
        let grid_top = l.r3_y + (48.0 * s).round() as i32;
        let footer_h = (28.0 * s).round() as i32;
        let m_w = ((l.cal_w as i32 - c_pad * 2 - mgap * 2) / 3).max(46) as u32;
        let m_h = ((l.r3_y + l.r3_h as i32 - footer_h - grid_top - mgap * 3) / 4).max(20) as u32;
        let mut best_m = 0usize;
        for (i, m_name) in MONTHS.iter().enumerate() {
            if month_counts[i] > month_counts[best_m] {
                best_m = i;
            }
            let col = (i % 3) as i32;
            let row = (i / 3) as i32;
            let mx = l.cal_x + c_pad + col * (m_w as i32 + mgap);
            let my = grid_top + row * (m_h as i32 + mgap);
            let cnt = month_counts[i];
            fill_rounded_rect(buffer, buf_w, buf_h, mx, my, m_w, m_h, 6.0, if cnt > 0 { pal.accent_soft } else { pal.card_inner });
            stroke_rounded_rect(buffer, buf_w, buf_h, mx, my, m_w, m_h, 6.0, if cnt > 0 { pal.accent } else { pal.border });
            draw_text_vcenter(buffer, buf_w, buf_h, mx + (8.0 * s).round() as i32, my, m_h, mx + m_w as i32 - (24.0 * s).round() as i32, m_name, small_sz, if cnt > 0 { pal.fg } else { pal.muted }, cnt > 0);
            let c_str = format!("{cnt}");
            let cb_w = (18.0 * s).round() as u32;
            let cb_h = (16.0 * s).round() as u32;
            let cb_x = mx + m_w as i32 - cb_w as i32 - (6.0 * s).round() as i32;
            let cb_y = my + ((m_h.saturating_sub(cb_h)) / 2) as i32;
            fill_rounded_rect(buffer, buf_w, buf_h, cb_x, cb_y, cb_w, cb_h, 4.0, if cnt > 0 { pal.accent } else { pal.pill });
            let cw_t = measure_text(&c_str, tiny_sz, true);
            draw_text_vcenter(buffer, buf_w, buf_h, cb_x + ((cb_w as f32 - cw_t) * 0.5).round() as i32, cb_y, cb_h, cb_x + cb_w as i32, &c_str, tiny_sz, if cnt > 0 { pal.accent_fg } else { pal.muted }, true);
        }

        // Calendar Footer (Best month + Total)
        let fy = l.r3_y + l.r3_h as i32 - footer_h;
        fill_rect_clipped(buffer, buf_w, buf_h, l.cal_x + c_pad, fy, l.cal_w.saturating_sub((c_pad * 2) as u32), 1, pal.border);
        let best_txt = if month_counts[best_m] > 0 {
            format!("Best: {} ({})", MONTHS[best_m], month_counts[best_m])
        } else {
            "Best: —".to_string()
        };
        draw_text_vcenter(buffer, buf_w, buf_h, l.cal_x + c_pad, fy + 2, (footer_h - 4) as u32, l.cal_x + l.cal_w as i32 / 2, &best_txt, small_sz, pal.muted, false);
        let tot_txt = format!("Total: {finished_cnt} books");
        let tot_w = measure_text(&tot_txt, small_sz, true);
        draw_text_vcenter(buffer, buf_w, buf_h, l.cal_x + l.cal_w as i32 - c_pad - tot_w.round() as i32, fy + 2, (footer_h - 4) as u32, l.cal_x + l.cal_w as i32 - c_pad + 4, &tot_txt, small_sz, pal.accent, true);
    }

    pub(super) fn hit_test_today_page(&self, mx: f64, my: f64, buf_w: u32, buf_h: u32, top_bars_h: u32, status_bar_h: u32, sf: f64) -> Option<HomeHit> {
        let (hits, _) = self.layout_today_page(buf_w, buf_h, top_bars_h, status_bar_h, sf);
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
        draw_text(buffer, buf_w, buf_h, mx + pad, my + (16.0 * s).round() as i32, "Prayer Location & Mazhab", (15.0 * s).clamp(12.0, 24.0), theme.text_primary, true);

        let countries = unique_countries();
        let country = countries[pm.country_idx % countries.len()];
        let cities = cities_for_country(country);
        let preset = cities[pm.city_idx % cities.len()];

        let y_country = my + (56.0 * s).round() as i32;
        let y_city = y_country + (40.0 * s).round() as i32;
        let y_mazhab = y_city + (44.0 * s).round() as i32;
        let y_method = y_mazhab + (42.0 * s).round() as i32;

        draw_text(buffer, buf_w, buf_h, mx + pad, y_country + (6.0 * s).round() as i32, &format!("Country: {country}"), sub_sz, theme.text_primary, false);
        draw_text(buffer, buf_w, buf_h, mx + pad, y_city + (6.0 * s).round() as i32, &format!("City: {}", preset.city), sub_sz, theme.text_primary, false);
        draw_text(buffer, buf_w, buf_h, mx + pad, y_method + (6.0 * s).round() as i32, &format!("Method: {}", pm.method.label()), sub_sz, theme.text_primary, false);

        let confirm = format!(
            "Location: {}, {} ({:.2}°, {:.2}° · {})",
            preset.city,
            preset.country,
            preset.lat,
            preset.lon,
            format_tz_offset(preset.tz_offset_min)
        );
        draw_text_clipped(buffer, buf_w, buf_h, mx + pad, y_method + (36.0 * s).round() as i32, mx + mw as i32 - pad, &confirm, (10.5 * s).max(9.5), theme.accent, true);

        let ic_sz = (12.0 * s).round() as u32;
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
        draw_text(buffer, buf_w, buf_h, mx + pad, my + (18.0 * s).round() as i32, "Mark EPUB as Finished", (15.0 * s).clamp(12.0, 24.0), theme.text_primary, true);
        draw_text_clipped(buffer, buf_w, buf_h, mx + pad, my + (44.0 * s).round() as i32, mx + mw as i32 - pad, &format!("{} ({}p)", mf.title, mf.pages), sub_sz, theme.text_muted, false);
        draw_text(buffer, buf_w, buf_h, mx + pad, my + (72.0 * s).round() as i32, "Genre:", sub_sz, theme.text_muted, false);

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
                    self.status_notice = Some("Added to Finished EPUBs".to_string());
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
