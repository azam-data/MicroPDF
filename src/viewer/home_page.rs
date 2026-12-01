//! Pinned Encrypted `Today` Tab — High-Density 2-Column Productivity & Reading Workspace.
//!
//! Pure CPU-rendered into the `softbuffer` `0x00RRGGBB` pixel slice via `ui_draw.rs`,
//! adapting to all 6 `ReadingFilter` palettes and persisting inside `micropdf_vault.enc`.

use crate::prayer_times::{
    cities_for_country, compute_prayer_times, days_in_month, format_hhmm, format_tz_offset,
    format_ymd, now_civil, now_civil_hms, qibla_bearing, unique_countries, weekday_from_ymd,
};
use crate::vault::{CalcMethod, DiaryEntry, FinishedEpub, Mazhab, TodoItem};

use super::bidi_shaper::draw_shaped_text_clipped;
use super::state::{
    BooksDrillMode, CardDrillMode, HomeFocusField, HomeHit, MarkFinishedHit, MarkFinishedModal,
    PdfViewerApp, PomodoroMode, PrayerModalHit, PrayerSettingsModal, UiHit,
};
use super::theme::DashboardPalette;
use super::ui_draw::{
    draw_icon, draw_star_icon, draw_text, draw_text_clipped, draw_text_styled_clipped,
    draw_text_vcenter, fill_rounded_rect, fill_rounded_rect_alpha, measure_text,
    measure_text_styled, stroke_rounded_rect, truncate_ellipsis, FontFamily, TextStyle, UiIcon,
};

#[inline]
#[allow(clippy::too_many_arguments)]
fn fill_rect(buffer: &mut [u32], buf_w: u32, buf_h: u32, x: i32, y: i32, w: u32, h: u32, color: u32) {
    fill_rounded_rect(buffer, buf_w, buf_h, x, y, w, h, 0.0, color);
}

#[derive(Clone, Debug)]
struct HomeHitBox {
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    hit: HomeHit,
}

#[derive(Clone, Debug)]
struct TodayLayout {
    hits: Vec<HomeHitBox>,
    content_total_h: u32,
    greeting_rect: (i32, i32, u32, u32),
    prayer_rect: (i32, i32, u32, u32),
    focus_rect: (i32, i32, u32, u32),
    scratch_rect: (i32, i32, u32, u32),
    diary_rect: (i32, i32, u32, u32),
    timer_rect: (i32, i32, u32, u32),
    hydration_rect: (i32, i32, u32, u32),
    momentum_rect: (i32, i32, u32, u32),
    books_rect: (i32, i32, u32, u32),
}

fn pt_in(px: f64, py: f64, x: i32, y: i32, w: u32, h: u32) -> bool {
    px >= x as f64 && px < (x + w as i32) as f64 && py >= y as f64 && py < (y + h as i32) as f64
}

fn month_short(m: u8) -> &'static str {
    match m {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        _ => "Dec",
    }
}

fn weekday_full(wd: u8) -> &'static str {
    match wd {
        0 => "Sunday",
        1 => "Monday",
        2 => "Tuesday",
        3 => "Wednesday",
        4 => "Thursday",
        5 => "Friday",
        _ => "Saturday",
    }
}

fn weekday_short(wd: u8) -> &'static str {
    match wd {
        0 => "Sun",
        1 => "Mon",
        2 => "Tue",
        3 => "Wed",
        4 => "Thu",
        5 => "Fri",
        _ => "Sat",
    }
}

fn format_pretty_date(ymd: &str) -> String {
    let parts: Vec<&str> = ymd.split('-').collect();
    if parts.len() == 3 {
        let m = parts[1].parse::<u8>().unwrap_or(1);
        let d = parts[2].parse::<u8>().unwrap_or(1);
        return format!("{} {:02}, {}", month_short(m), d, parts[0]);
    }
    ymd.to_string()
}

fn wrap_lines_styled(text: &str, max_w: f32, style: TextStyle) -> Vec<String> {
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
            if measure_text_styled(&cand, style) > max_w && !cur.is_empty() {
                lines.push(cur);
                cur = word.to_string();
            } else {
                cur = cand;
            }
        }
        lines.push(cur);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn wrap_lines(text: &str, max_w: f32, size_px: f32) -> Vec<String> {
    wrap_lines_styled(text, max_w, TextStyle::ui(size_px, false))
}

#[allow(clippy::too_many_arguments)]
fn draw_centered_label(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    bx: i32,
    by: i32,
    bw: u32,
    bh: u32,
    text: &str,
    size_px: f32,
    color: u32,
    bold: bool,
) {
    let tw = measure_text(text, size_px, bold);
    let tx = bx + ((bw as f32 - tw) * 0.5).round() as i32;
    draw_text_vcenter(buffer, buf_w, buf_h, tx, by, bh, bx + bw as i32, text, size_px, color, bold);
}

#[allow(clippy::too_many_arguments)]
fn draw_speaker_icon(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    x: i32,
    y: i32,
    sz: u32,
    muted: bool,
    color: u32,
) {
    let s = sz as f32 / 14.0;
    // Speaker body + horn
    fill_rounded_rect(buffer, buf_w, buf_h, x + (2.0 * s).round() as i32, y + (5.0 * s).round() as i32, (3.0 * s).max(2.0).round() as u32, (4.0 * s).max(3.0).round() as u32, 0.5, color);
    fill_rounded_rect(buffer, buf_w, buf_h, x + (5.0 * s).round() as i32, y + (3.0 * s).round() as i32, (3.0 * s).max(2.0).round() as u32, (8.0 * s).max(5.0).round() as u32, 0.5, color);
    if muted {
        fill_rounded_rect(buffer, buf_w, buf_h, x + (9.0 * s).round() as i32, y + (6.0 * s).round() as i32, (4.0 * s).max(3.0).round() as u32, 2, 0.5, color);
    } else {
        fill_rounded_rect(buffer, buf_w, buf_h, x + (10.0 * s).round() as i32, y + (5.0 * s).round() as i32, 2, (4.0 * s).max(3.0).round() as u32, 0.5, color);
        fill_rounded_rect(buffer, buf_w, buf_h, x + (12.0 * s).round() as i32, y + (3.0 * s).round() as i32, 2, (8.0 * s).max(5.0).round() as u32, 0.5, color);
    }
}

fn draw_scrollbar(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    scroll: f32,
    total_h: f32,
    color: u32,
) {
    if total_h <= h as f32 + 2.0 || h < 16 {
        return;
    }
    let track_h = h.saturating_sub(8) as f32;
    let thumb_h = ((h as f32 / total_h) * track_h).clamp(18.0, track_h);
    let max_scroll = (total_h - h as f32).max(1.0);
    let ratio = (scroll / max_scroll).clamp(0.0, 1.0);
    let ty = y + 4 + ((track_h - thumb_h) * ratio).round() as i32;
    fill_rounded_rect(buffer, buf_w, buf_h, x + w as i32 - 5, ty, 3, thumb_h.round() as u32, 1.5, color);
}

fn draw_resize_grip(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    active: bool,
    pal: &DashboardPalette,
) {
    let grip_col = if active { pal.accent } else { pal.border };
    let grip_w = 32u32.min(w.saturating_sub(24));
    let gx = x + ((w.saturating_sub(grip_w)) / 2) as i32;
    let gy = y + (h as i32 / 2) - 2;
    fill_rounded_rect(buffer, buf_w, buf_h, gx, gy, grip_w, 4, 2.0, grip_col);
    // Subtle bottom-right corner drag grip indicator
    let rx = x + w as i32 - 12;
    let ry = y + (h as i32 / 2) - 1;
    fill_rect(buffer, buf_w, buf_h, rx, ry + 2, 4, 1, grip_col);
    fill_rect(buffer, buf_w, buf_h, rx + 2, ry, 2, 2, grip_col);
}

impl<'a> PdfViewerApp<'a> {
    pub(super) fn tick_today_timers(&mut self) {
        let now = std::time::Instant::now();
        let (y, m, d, _, _, sec) = now_civil_hms(self.vault_data.prayer.tz_offset_min);
        let today_ymd = format_ymd(y, m, d);

        if self.pomodoro_running {
            let elapsed = now.duration_since(self.pomodoro_last_tick).as_secs() as u32;
            if elapsed >= 1 {
                self.pomodoro_last_tick = now;
                if self.pomodoro_remaining_secs > elapsed {
                    self.pomodoro_remaining_secs -= elapsed;
                } else {
                    self.pomodoro_remaining_secs = 0;
                    self.pomodoro_running = false;
                    if self.pomodoro_mode == PomodoroMode::Focus {
                        if self.vault_data.pomodoro_day != today_ymd {
                            self.vault_data.pomodoro_day = today_ymd.clone();
                            self.vault_data.pomodoro_mins = 0;
                        }
                        self.vault_data.pomodoro_mins = self.vault_data.pomodoro_mins.saturating_add(25);
                        self.pomodoro_cycles_done = (self.pomodoro_cycles_done + 1).min(4);
                        self.save_vault();
                        self.pomodoro_mode = if self.pomodoro_cycles_done >= 4 {
                            PomodoroMode::LongBreak
                        } else {
                            PomodoroMode::ShortBreak
                        };
                        self.pomodoro_remaining_secs = if self.pomodoro_mode == PomodoroMode::LongBreak {
                            15 * 60
                        } else {
                            5 * 60
                        };
                        if !self.pomodoro_muted {
                            self.status_notice = Some("Focus session complete! Time for a break.".to_string());
                        }
                    } else {
                        self.pomodoro_mode = PomodoroMode::Focus;
                        self.pomodoro_remaining_secs = 25 * 60;
                        if !self.pomodoro_muted {
                            self.status_notice = Some("Break complete! Ready for next Focus session.".to_string());
                        }
                    }
                }
                if self.showing_today_tab && self.vault_unlocked {
                    self.request_redraw();
                }
            }
        }

        if self.showing_today_tab && self.vault_unlocked && sec != self.home_clock_last_sec {
            self.home_clock_last_sec = sec;
            self.request_redraw();
        }
    }

    pub(super) fn handle_today_resize_drag(&mut self, card_idx: u8, py: f64, sf: f64) {
        let s = sf as f32;
        let idx = (card_idx as usize).min(3);
        let top_bars_h = self.menu_bar_height_px(sf) + self.tab_bar_height_px(sf);
        let status_bar_h = self.status_bar_height_px(sf);
        let (win_w, win_h) = self
            .window
            .as_ref()
            .map(|w| {
                let sz = w.inner_size();
                (sz.width.max(800), sz.height.max(600))
            })
            .unwrap_or((1280, 900));
        let lay = self.layout_today_page(win_w, win_h, top_bars_h, status_bar_h, sf);
        let rect = match idx {
            0 => lay.focus_rect,
            1 => lay.scratch_rect,
            2 => lay.diary_rect,
            _ => lay.books_rect,
        };
        let min_h = if idx == 3 { 250.0 } else { 230.0 };
        let new_h = ((py as f32 - rect.1 as f32) / s).clamp(min_h, 860.0);
        self.vault_data.card_heights[idx] = new_h;
        self.request_redraw();
    }

    /// Records a single unique EPUB page visit into the unlocked vault (0-cost when locked).
    pub(super) fn record_epub_page_visit(&mut self) {
        if !self.vault_unlocked || self.active_doc_kind() != super::theme::DocKind::Epub {
            return;
        }
        let (y, m, d, _, _) = now_civil(self.vault_data.prayer.tz_offset_min);
        let ymd = format_ymd(y, m, d);
        let book_key = self
            .file_path
            .file_name()
            .and_then(|n| n.to_str())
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
        let active_meta = self.markdown_doc.as_ref().and_then(|d| d.book_meta.as_ref());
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
                active_meta
                    .map(|m| m.title.clone())
                    .filter(|t| !t.trim().is_empty())
                    .unwrap_or_else(|| {
                        p.file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("Untitled EPUB")
                            .replace('_', " ")
                    }),
                pg,
            ),
            None => ("Finished Book".to_string(), 250),
        };
        let author = active_meta
            .and_then(|m| m.author.clone())
            .filter(|a| !a.trim().is_empty())
            .unwrap_or_else(|| "Unknown Author".to_string());
        let genre = active_meta
            .and_then(|m| m.genre.clone())
            .filter(|g| !g.trim().is_empty())
            .unwrap_or_else(|| "General".to_string());
        self.mark_finished_modal = Some(MarkFinishedModal {
            title,
            author,
            genre,
            pages,
            rating: 5,
        });
        self.request_redraw();
    }

    fn compute_epub_momentum(&self) -> (u32, f32, u32, u32) {
        let (y, m, d, _, _) = now_civil(self.vault_data.prayer.tz_offset_min);
        let today_str = format_ymd(y, m, d);
        let month_prefix = format!("{y:04}-{m:02}-");
        let year_prefix = format!("{y:04}-");

        let today = *self.vault_data.epub_daily_pages.get(&today_str).unwrap_or(&0);
        let mut week_sum = 0u32;
        let mut month = 0u32;
        let mut year = 0u32;

        for (k, &v) in &self.vault_data.epub_daily_pages {
            if k.starts_with(&year_prefix) {
                year = year.saturating_add(v);
            }
            if k.starts_with(&month_prefix) {
                month = month.saturating_add(v);
            }
            if let Some((ky, km, kd)) = parse_ymd(k) {
                if ky == y && km == m && kd <= d && (d - kd) < 7 {
                    week_sum = week_sum.saturating_add(v);
                }
            }
        }
        (today, week_sum as f32 / 7.0, month, year)
    }

    fn earliest_year_for_card(&self, card_idx: u8, cur_year: i32) -> i32 {
        let mut min_y = cur_year;
        match card_idx {
            0 => {
                for t in &self.vault_data.todos {
                    if let Some((y, _, _)) = parse_ymd(&t.date) {
                        min_y = min_y.min(y);
                    }
                }
            }
            1 => {
                for k in self.vault_data.scratchpad_history.keys() {
                    if let Some((y, _, _)) = parse_ymd(k) {
                        min_y = min_y.min(y);
                    }
                }
            }
            2 => {
                for d in &self.vault_data.diary {
                    if let Some((y, _, _)) = parse_ymd(&d.date) {
                        min_y = min_y.min(y);
                    }
                }
            }
            _ => {
                for b in &self.vault_data.finished_epubs {
                    if let Some((y, _, _)) = parse_ymd(&b.finish_date) {
                        min_y = min_y.min(y);
                    }
                }
            }
        }
        min_y.min(cur_year)
    }

    fn card_count_for_month(&self, card_idx: u8, year: i32, month: u8) -> usize {
        let prefix = format!("{year:04}-{month:02}-");
        match card_idx {
            0 => self.vault_data.todos.iter().filter(|t| t.date.starts_with(&prefix)).count(),
            1 => self
                .vault_data
                .scratchpad_history
                .iter()
                .filter(|(k, v)| k.starts_with(&prefix) && !v.trim().is_empty())
                .count(),
            2 => self.vault_data.diary.iter().filter(|d| d.date.starts_with(&prefix)).count(),
            _ => self
                .vault_data
                .finished_epubs
                .iter()
                .filter(|b| b.finish_date.starts_with(&prefix))
                .count(),
        }
    }

    fn card_count_for_day(&self, card_idx: u8, year: i32, month: u8, day: u8) -> usize {
        let ymd = format_ymd(year, month, day);
        match card_idx {
            0 => self.vault_data.todos.iter().filter(|t| t.date == ymd).count(),
            1 => usize::from(
                self.vault_data
                    .scratchpad_history
                    .get(&ymd)
                    .is_some_and(|s| !s.trim().is_empty()),
            ),
            2 => self.vault_data.diary.iter().filter(|d| d.date == ymd).count(),
            _ => self.vault_data.finished_epubs.iter().filter(|b| b.finish_date == ymd).count(),
        }
    }

    fn finder_results(&self, card_idx: u8) -> Vec<(String, String)> {
        let q = self.home_finder_queries[card_idx as usize].trim().to_lowercase();
        let mut out = Vec::new();
        match card_idx {
            0 => {
                for t in &self.vault_data.todos {
                    if q.is_empty() || t.text.to_lowercase().contains(&q) {
                        let d = if t.date.is_empty() { "Today".to_string() } else { t.date.clone() };
                        out.push((d, t.text.clone()));
                    }
                }
            }
            1 => {
                for (d, txt) in self.vault_data.scratchpad_history.iter().rev() {
                    if !txt.trim().is_empty() && (q.is_empty() || txt.to_lowercase().contains(&q)) {
                        out.push((d.clone(), txt.clone()));
                    }
                }
            }
            _ => {
                for d in &self.vault_data.diary {
                    if q.is_empty() || d.text.to_lowercase().contains(&q) {
                        out.push((d.date.clone(), format!("{} — {}", d.time, d.text)));
                    }
                }
            }
        }
        out
    }

    fn layout_today_page(
        &self,
        buf_w: u32,
        _buf_h: u32,
        top_bars_h: u32,
        _status_bar_h: u32,
        sf: f64,
    ) -> TodayLayout {
        let s = sf as f32;
        let pad_x = (18.0 * s).round() as i32;
        let pad_y = (14.0 * s).round() as i32;
        let gap = (12.0 * s).round() as i32;
        let content_w = buf_w.saturating_sub((pad_x * 2) as u32).min((1640.0 * s).round() as u32);
        let x0 = ((buf_w.saturating_sub(content_w)) / 2) as i32;
        let scroll = self.home_page_scroll.max(0.0).round() as i32;
        let y0 = top_bars_h as i32 + pad_y - scroll;

        let left_w = ((content_w as i32 - gap) as f32 * 0.65).round().max(420.0 * s) as u32;
        let right_x = x0 + left_w as i32 + gap;
        let right_w = content_w.saturating_sub(left_w + gap as u32);
        let collapsed_h = (40.0 * s).round() as u32;

        let mut hits = Vec::new();

        // ---------------------------------------------------------------------
        // LEFT COLUMN (~65%)
        // ---------------------------------------------------------------------
        let mut ly = y0;

        // 1. Greeting & Live Clock Hero Card (tightly hugs headline bottom)
        let greet_h = (138.0 * s).round() as u32;
        let greeting_rect = (x0, ly, left_w, greet_h);
        ly += greet_h as i32 + gap;

        // 2. Prayer & Sun Schedule Card (7 columns)
        let prayer_h = if self.home_collapsed[0] {
            collapsed_h
        } else {
            (150.0 * s).round() as u32
        };
        let prayer_rect = (x0, ly, left_w, prayer_h);
        let p_col_btn = (22.0 * s).round() as u32;
        hits.push(HomeHitBox {
            x: x0 + left_w as i32 - (12.0 * s).round() as i32 - p_col_btn as i32,
            y: prayer_rect.1 + (9.0 * s).round() as i32,
            w: p_col_btn,
            h: p_col_btn,
            hit: HomeHit::ToggleCollapse(0),
        });
        if !self.home_collapsed[0] {
            hits.push(HomeHitBox {
                x: x0 + left_w as i32 - (12.0 * s).round() as i32 - p_col_btn as i32 * 2 - (4.0 * s).round() as i32,
                y: prayer_rect.1 + (9.0 * s).round() as i32,
                w: p_col_btn,
                h: p_col_btn,
                hit: HomeHit::PrayerSettings,
            });
        }
        ly += prayer_h as i32 + gap;

        // 3. Side-by-side Today's Focus & Scratchpad
        let half_w = ((left_w as i32 - gap) / 2).max(200) as u32;
        let scratch_x = x0 + half_w as i32 + gap;
        let scratch_w = left_w.saturating_sub(half_w + gap as u32);
        let focus_h = if self.home_collapsed[1] {
            collapsed_h
        } else {
            (self.vault_data.card_heights[0] * s).clamp(230.0 * s, 860.0 * s).round() as u32
        };
        let scratch_h = if self.home_collapsed[2] {
            collapsed_h
        } else {
            (self.vault_data.card_heights[1] * s).clamp(230.0 * s, 860.0 * s).round() as u32
        };
        let focus_rect = (x0, ly, half_w, focus_h);
        let scratch_rect = (scratch_x, ly, scratch_w, scratch_h);

        let add_prod_controls = |hits: &mut Vec<HomeHitBox>, rect: (i32, i32, u32, u32), card_idx: u8, collapse_idx: u8, resize_idx: u8, mode: &CardDrillMode| {
            let (cx, cy, cw, ch) = rect;
            let b_sz = (22.0 * s).round() as u32;
            let by = cy + (9.0 * s).round() as i32;
            let mut rx = cx + cw as i32 - (10.0 * s).round() as i32 - b_sz as i32;
            hits.push(HomeHitBox { x: rx, y: by, w: b_sz, h: b_sz, hit: HomeHit::ToggleCollapse(collapse_idx) });
            if !self.home_collapsed[collapse_idx as usize] {
                rx -= b_sz as i32 + (4.0 * s).round() as i32;
                hits.push(HomeHitBox { x: rx, y: by, w: b_sz, h: b_sz, hit: HomeHit::CardFinderBtn(card_idx) });
                rx -= b_sz as i32 + (4.0 * s).round() as i32;
                hits.push(HomeHitBox { x: rx, y: by, w: b_sz, h: b_sz, hit: HomeHit::CardCalendarBtn(card_idx) });

                if *mode != CardDrillMode::Default {
                    hits.push(HomeHitBox {
                        x: cx + (12.0 * s).round() as i32,
                        y: cy + (42.0 * s).round() as i32,
                        w: (72.0 * s).round() as u32,
                        h: (24.0 * s).round() as u32,
                        hit: HomeHit::CardBackBtn(card_idx),
                    });
                }

                match mode {
                    CardDrillMode::Default => {}
                    CardDrillMode::CalendarMonths(_) => {
                        let nav_y = cy + (42.0 * s).round() as i32;
                        hits.push(HomeHitBox { x: cx + cw as i32 - (78.0 * s).round() as i32, y: nav_y, w: (24.0 * s).round() as u32, h: (24.0 * s).round() as u32, hit: HomeHit::CardYearDelta(card_idx, -1) });
                        hits.push(HomeHitBox { x: cx + cw as i32 - (34.0 * s).round() as i32, y: nav_y, w: (24.0 * s).round() as u32, h: (24.0 * s).round() as u32, hit: HomeHit::CardYearDelta(card_idx, 1) });
                        let gx0 = cx + (12.0 * s).round() as i32;
                        let gy0 = cy + (74.0 * s).round() as i32;
                        let g_gap = (6.0 * s).round() as i32;
                        let cell_w = ((cw as i32 - (24.0 * s).round() as i32 - g_gap * 3) / 4).max(36) as u32;
                        let cell_h = (40.0 * s).round() as u32;
                        for m in 1u8..=12 {
                            let col = ((m - 1) % 4) as i32;
                            let row = ((m - 1) / 4) as i32;
                            hits.push(HomeHitBox {
                                x: gx0 + col * (cell_w as i32 + g_gap),
                                y: gy0 + row * (cell_h as i32 + g_gap),
                                w: cell_w,
                                h: cell_h,
                                hit: HomeHit::CardSelectMonth(card_idx, m),
                            });
                        }
                    }
                    CardDrillMode::CalendarDays(yr, mo) => {
                        let days = days_in_month(*yr, *mo);
                        let first_wd = weekday_from_ymd(*yr, *mo, 1) as i32;
                        let gx0 = cx + (12.0 * s).round() as i32;
                        let gy0 = cy + (90.0 * s).round() as i32;
                        let g_gap = (4.0 * s).round() as i32;
                        let cell_w = ((cw as i32 - (24.0 * s).round() as i32 - g_gap * 6) / 7).max(20) as u32;
                        let cell_h = (22.0 * s).round() as u32;
                        for day in 1u8..=days {
                            let slot = first_wd + (day as i32 - 1);
                            let col = slot % 7;
                            let row = slot / 7;
                            hits.push(HomeHitBox {
                                x: gx0 + col * (cell_w as i32 + g_gap),
                                y: gy0 + row * (cell_h as i32 + g_gap),
                                w: cell_w,
                                h: cell_h,
                                hit: HomeHit::CardSelectDay(card_idx, day),
                            });
                        }
                    }
                    CardDrillMode::DayEntries(_) => {}
                    CardDrillMode::Finder => {
                        hits.push(HomeHitBox {
                            x: cx + (90.0 * s).round() as i32,
                            y: cy + (42.0 * s).round() as i32,
                            w: cw.saturating_sub((104.0 * s).round() as u32),
                            h: (26.0 * s).round() as u32,
                            hit: HomeHit::CardFinderInput(card_idx),
                        });
                        let list_y = cy + (76.0 * s).round() as i32;
                        let row_h = (30.0 * s).round() as i32;
                        let vis_rows = ((ch as i32 - (96.0 * s).round() as i32) / row_h).max(1) as usize;
                        for r in 0..vis_rows {
                            hits.push(HomeHitBox {
                                x: cx + (12.0 * s).round() as i32,
                                y: list_y + (r as i32) * row_h,
                                w: cw.saturating_sub((24.0 * s).round() as u32),
                                h: (row_h - 3) as u32,
                                hit: HomeHit::CardFinderPickDate(card_idx, r),
                            });
                        }
                    }
                }

                // Bottom resize grip (14px tall zone for easy grabbing)
                hits.push(HomeHitBox {
                    x: cx,
                    y: cy + ch as i32 - (14.0 * s).round() as i32,
                    w: cw,
                    h: (14.0 * s).round() as u32,
                    hit: HomeHit::ResizeCard(resize_idx),
                });
            }
        };

        add_prod_controls(&mut hits, focus_rect, 0, 1, 0, &self.home_card_modes[0]);
        if !self.home_collapsed[1] && self.home_card_modes[0] == CardDrillMode::Default {
            let (fx, fy, fw, fh) = focus_rect;
            let in_y = fy + (44.0 * s).round() as i32;
            let add_w = (66.0 * s).round() as u32;
            let in_w = fw.saturating_sub((32.0 * s).round() as u32 + add_w);
            hits.push(HomeHitBox { x: fx + (12.0 * s).round() as i32, y: in_y, w: in_w, h: (32.0 * s).round() as u32, hit: HomeHit::TodoInput });
            hits.push(HomeHitBox { x: fx + fw as i32 - (12.0 * s).round() as i32 - add_w as i32, y: in_y, w: add_w, h: (32.0 * s).round() as u32, hit: HomeHit::TodoAdd });
            hits.push(HomeHitBox { x: fx + fw as i32 - (84.0 * s).round() as i32, y: fy + fh as i32 - (36.0 * s).round() as i32, w: (72.0 * s).round() as u32, h: (20.0 * s).round() as u32, hit: HomeHit::TodoClearDone });
            let list_y = fy + (84.0 * s).round() as i32;
            let list_h = fh.saturating_sub((126.0 * s).round() as u32);
            let row_h = (36.0 * s).round() as i32;
            let mut ry = list_y - self.home_todo_scroll.max(0.0) as i32;
            for i in 0..self.vault_data.todos.len() {
                if ry + row_h > list_y && ry < list_y + list_h as i32 {
                    hits.push(HomeHitBox {
                        x: fx + (12.0 * s).round() as i32,
                        y: ry.max(list_y),
                        w: fw.saturating_sub((28.0 * s).round() as u32),
                        h: (row_h - 4) as u32,
                        hit: HomeHit::TodoToggle(i),
                    });
                }
                ry += row_h;
            }
            hits.push(HomeHitBox { x: fx + (10.0 * s).round() as i32, y: list_y, w: fw.saturating_sub((20.0 * s).round() as u32), h: list_h, hit: HomeHit::TodoScrollArea });
        }

        add_prod_controls(&mut hits, scratch_rect, 1, 2, 1, &self.home_card_modes[1]);
        if !self.home_collapsed[2] && self.home_card_modes[1] == CardDrillMode::Default {
            let (sx, sy, sw, sh) = scratch_rect;
            let body_y = sy + (44.0 * s).round() as i32;
            let body_h = sh.saturating_sub((84.0 * s).round() as u32);
            hits.push(HomeHitBox { x: sx + (12.0 * s).round() as i32, y: body_y, w: sw.saturating_sub((24.0 * s).round() as u32), h: body_h, hit: HomeHit::Scratchpad });
            hits.push(HomeHitBox { x: sx + (12.0 * s).round() as i32, y: body_y, w: sw.saturating_sub((24.0 * s).round() as u32), h: body_h, hit: HomeHit::ScratchScrollArea });
            hits.push(HomeHitBox { x: sx + sw as i32 - (84.0 * s).round() as i32, y: sy + sh as i32 - (36.0 * s).round() as i32, w: (72.0 * s).round() as u32, h: (20.0 * s).round() as u32, hit: HomeHit::ScratchpadClear });
        }

        ly += focus_h.max(scratch_h) as i32 + gap;

        // 4. Full-Width Work Diary & Reflection Card
        let diary_h = if self.home_collapsed[3] {
            collapsed_h
        } else {
            (self.vault_data.card_heights[2] * s).clamp(230.0 * s, 860.0 * s).round() as u32
        };
        let diary_rect = (x0, ly, left_w, diary_h);
        add_prod_controls(&mut hits, diary_rect, 2, 3, 2, &self.home_card_modes[2]);
        if !self.home_collapsed[3] && self.home_card_modes[2] == CardDrillMode::Default {
            let (dx, dy, dw, dh) = diary_rect;
            // Tag chips (#DeepWork, #EPUB, #Idea)
            let tag_y = dy + (42.0 * s).round() as i32;
            let mut tx_r = dx + dw as i32 - (14.0 * s).round() as i32;
            for (idx, lbl) in [(2u8, "#Idea"), (1u8, "#EPUB"), (0u8, "#DeepWork")] {
                let tw = (measure_text(lbl, (10.5 * s).max(9.5), true) + 16.0 * s).round() as u32;
                tx_r -= tw as i32;
                hits.push(HomeHitBox { x: tx_r, y: tag_y, w: tw, h: (22.0 * s).round() as u32, hit: HomeHit::DiaryTag(idx) });
                tx_r -= (6.0 * s).round() as i32;
            }
            let box_y = dy + (70.0 * s).round() as i32;
            let box_h = dh.saturating_sub((120.0 * s).round() as u32);
            hits.push(HomeHitBox { x: dx + (14.0 * s).round() as i32, y: box_y, w: dw.saturating_sub((28.0 * s).round() as u32), h: box_h, hit: HomeHit::DiaryInput });
            hits.push(HomeHitBox { x: dx + (14.0 * s).round() as i32, y: box_y, w: dw.saturating_sub((28.0 * s).round() as u32), h: box_h, hit: HomeHit::DiaryScrollArea });
            let foot_y = dy + dh as i32 - (44.0 * s).round() as i32;
            let save_w = (106.0 * s).round() as u32;
            hits.push(HomeHitBox { x: dx + dw as i32 - (14.0 * s).round() as i32 - save_w as i32, y: foot_y, w: save_w, h: (28.0 * s).round() as u32, hit: HomeHit::DiarySave });
            hits.push(HomeHitBox { x: dx + dw as i32 - (14.0 * s).round() as i32 - save_w as i32 - (58.0 * s).round() as i32, y: foot_y + 2, w: (50.0 * s).round() as u32, h: (24.0 * s).round() as u32, hit: HomeHit::DiaryClear });
        }
        ly += diary_h as i32 + gap;

        // ---------------------------------------------------------------------
        // RIGHT COLUMN (~35%)
        // ---------------------------------------------------------------------
        let mut ry = y0;

        // 5. Focus Timer (Pomodoro)
        let timer_h = if self.home_collapsed[4] { collapsed_h } else { (208.0 * s).round() as u32 };
        let timer_rect = (right_x, ry, right_w, timer_h);
        let r_btn = (22.0 * s).round() as u32;
        hits.push(HomeHitBox { x: right_x + right_w as i32 - (12.0 * s).round() as i32 - r_btn as i32, y: ry + (9.0 * s).round() as i32, w: r_btn, h: r_btn, hit: HomeHit::ToggleCollapse(4) });
        if !self.home_collapsed[4] {
            hits.push(HomeHitBox { x: right_x + right_w as i32 - (12.0 * s).round() as i32 - r_btn as i32 * 2 - (4.0 * s).round() as i32, y: ry + (9.0 * s).round() as i32, w: r_btn, h: r_btn, hit: HomeHit::TimerMuteToggle });
            let seg_x = right_x + (14.0 * s).round() as i32;
            let seg_w = right_w.saturating_sub((28.0 * s).round() as u32);
            let seg_y = ry + (40.0 * s).round() as i32;
            let seg_each = (seg_w / 3).max(40);
            for (mi, mode) in [(0, PomodoroMode::Focus), (1, PomodoroMode::ShortBreak), (2, PomodoroMode::LongBreak)] {
                hits.push(HomeHitBox { x: seg_x + mi * seg_each as i32, y: seg_y, w: seg_each, h: (28.0 * s).round() as u32, hit: HomeHit::TimerMode(mode) });
            }
            let act_y = ry + (156.0 * s).round() as i32;
            let start_w = (90.0 * s).round() as u32;
            let rst_w = (64.0 * s).round() as u32;
            let skp_w = (38.0 * s).round() as u32;
            hits.push(HomeHitBox { x: seg_x, y: act_y, w: start_w, h: (32.0 * s).round() as u32, hit: HomeHit::TimerStartPause });
            hits.push(HomeHitBox { x: seg_x + start_w as i32 + (6.0 * s).round() as i32, y: act_y, w: rst_w, h: (32.0 * s).round() as u32, hit: HomeHit::TimerReset });
            hits.push(HomeHitBox { x: seg_x + start_w as i32 + rst_w as i32 + (12.0 * s).round() as i32, y: act_y, w: skp_w, h: (32.0 * s).round() as u32, hit: HomeHit::TimerSkip });
        }
        ry += timer_h as i32 + gap;

        // 6. Hydration Log
        let hyd_h = if self.home_collapsed[5] { collapsed_h } else { (164.0 * s).round() as u32 };
        let hydration_rect = (right_x, ry, right_w, hyd_h);
        hits.push(HomeHitBox { x: right_x + right_w as i32 - (12.0 * s).round() as i32 - r_btn as i32, y: ry + (9.0 * s).round() as i32, w: r_btn, h: r_btn, hit: HomeHit::ToggleCollapse(5) });
        if !self.home_collapsed[5] {
            let plus_x = right_x + right_w as i32 - (12.0 * s).round() as i32 - r_btn as i32 * 2 - (6.0 * s).round() as i32;
            let minus_x = plus_x - r_btn as i32 - (4.0 * s).round() as i32;
            let rst_x = minus_x - (50.0 * s).round() as i32;
            hits.push(HomeHitBox { x: plus_x, y: ry + (9.0 * s).round() as i32, w: r_btn, h: r_btn, hit: HomeHit::WaterDelta(1) });
            hits.push(HomeHitBox { x: minus_x, y: ry + (9.0 * s).round() as i32, w: r_btn, h: r_btn, hit: HomeHit::WaterDelta(-1) });
            hits.push(HomeHitBox { x: rst_x, y: ry + (9.0 * s).round() as i32, w: (46.0 * s).round() as u32, h: r_btn, hit: HomeHit::WaterReset });
            // Beaker click increments water
            hits.push(HomeHitBox { x: right_x + (16.0 * s).round() as i32, y: ry + (52.0 * s).round() as i32, w: (46.0 * s).round() as u32, h: (58.0 * s).round() as u32, hit: HomeHit::WaterDelta(1) });
        }
        ry += hyd_h as i32 + gap;

        // 7. Reading Momentum (2x2 Grid)
        let mom_h = if self.home_collapsed[6] { collapsed_h } else { (208.0 * s).round() as u32 };
        let momentum_rect = (right_x, ry, right_w, mom_h);
        hits.push(HomeHitBox { x: right_x + right_w as i32 - (12.0 * s).round() as i32 - r_btn as i32, y: ry + (9.0 * s).round() as i32, w: r_btn, h: r_btn, hit: HomeHit::ToggleCollapse(6) });
        ry += mom_h as i32 + gap;

        // 8. Finished Books & Goal Tracker (Collapsible + Resizable + Calendar Flip)
        let books_h = if self.home_collapsed[7] {
            collapsed_h
        } else {
            (self.vault_data.card_heights[3] * s).clamp(250.0 * s, 860.0 * s).round() as u32
        };
        let books_rect = (right_x, ry, right_w, books_h);
        hits.push(HomeHitBox { x: right_x + right_w as i32 - (12.0 * s).round() as i32 - r_btn as i32, y: ry + (9.0 * s).round() as i32, w: r_btn, h: r_btn, hit: HomeHit::ToggleCollapse(7) });
        if !self.home_collapsed[7] {
            hits.push(HomeHitBox {
                x: right_x + right_w as i32 - (12.0 * s).round() as i32 - r_btn as i32 * 2 - (4.0 * s).round() as i32,
                y: ry + (9.0 * s).round() as i32,
                w: r_btn,
                h: r_btn,
                hit: HomeHit::BooksCalendarToggle,
            });
            hits.push(HomeHitBox {
                x: right_x + (14.0 * s).round() as i32,
                y: ry + (39.0 * s).round() as i32,
                w: (98.0 * s).round() as u32,
                h: (26.0 * s).round() as u32,
                hit: HomeHit::MarkCurrentEpubFinished,
            });
            match self.home_books_mode {
                BooksDrillMode::Default | BooksDrillMode::MonthFiltered(_, _) => {
                    if matches!(self.home_books_mode, BooksDrillMode::MonthFiltered(_, _)) {
                        hits.push(HomeHitBox {
                            x: right_x + (118.0 * s).round() as i32,
                            y: ry + (39.0 * s).round() as i32,
                            w: (74.0 * s).round() as u32,
                            h: (26.0 * s).round() as u32,
                            hit: HomeHit::BooksBackDefault,
                        });
                    }
                    let tgt_y = ry + (72.0 * s).round() as i32;
                    hits.push(HomeHitBox { x: right_x + right_w as i32 - (52.0 * s).round() as i32, y: tgt_y, w: (18.0 * s).round() as u32, h: (18.0 * s).round() as u32, hit: HomeHit::TargetDelta(-1) });
                    hits.push(HomeHitBox { x: right_x + right_w as i32 - (30.0 * s).round() as i32, y: tgt_y, w: (18.0 * s).round() as u32, h: (18.0 * s).round() as u32, hit: HomeHit::TargetDelta(1) });
                    let list_y = ry + (98.0 * s).round() as i32;
                    let list_h = books_h.saturating_sub((140.0 * s).round() as u32);
                    hits.push(HomeHitBox { x: right_x + (12.0 * s).round() as i32, y: list_y, w: right_w.saturating_sub((24.0 * s).round() as u32), h: list_h, hit: HomeHit::BooksScrollArea });
                    hits.push(HomeHitBox {
                        x: right_x + right_w as i32 - (196.0 * s).round() as i32,
                        y: ry + books_h as i32 - (36.0 * s).round() as i32,
                        w: (184.0 * s).round() as u32,
                        h: (22.0 * s).round() as u32,
                        hit: HomeHit::BooksCalendarToggle,
                    });
                }
                BooksDrillMode::CalendarMonths(_) => {
                    hits.push(HomeHitBox {
                        x: right_x + (118.0 * s).round() as i32,
                        y: ry + (39.0 * s).round() as i32,
                        w: (74.0 * s).round() as u32,
                        h: (26.0 * s).round() as u32,
                        hit: HomeHit::BooksBackDefault,
                    });
                    let yr_y = ry + (74.0 * s).round() as i32;
                    hits.push(HomeHitBox { x: right_x + right_w as i32 - (78.0 * s).round() as i32, y: yr_y, w: (24.0 * s).round() as u32, h: (24.0 * s).round() as u32, hit: HomeHit::BooksYearDelta(-1) });
                    hits.push(HomeHitBox { x: right_x + right_w as i32 - (34.0 * s).round() as i32, y: yr_y, w: (24.0 * s).round() as u32, h: (24.0 * s).round() as u32, hit: HomeHit::BooksYearDelta(1) });
                    let gx0 = right_x + (14.0 * s).round() as i32;
                    let gy0 = ry + (104.0 * s).round() as i32;
                    let g_gap = (6.0 * s).round() as i32;
                    let cw = ((right_w as i32 - (28.0 * s).round() as i32 - g_gap * 2) / 3).max(40) as u32;
                    let ch = (44.0 * s).round() as u32;
                    for m in 1u8..=12 {
                        let col = ((m - 1) % 3) as i32;
                        let row = ((m - 1) / 3) as i32;
                        hits.push(HomeHitBox {
                            x: gx0 + col * (cw as i32 + g_gap),
                            y: gy0 + row * (ch as i32 + g_gap),
                            w: cw,
                            h: ch,
                            hit: HomeHit::BooksSelectMonth(m),
                        });
                    }
                }
            }
            // Bottom resize grip for Books card (14px tall zone)
            hits.push(HomeHitBox {
                x: right_x,
                y: ry + books_h as i32 - (14.0 * s).round() as i32,
                w: right_w,
                h: (14.0 * s).round() as u32,
                hit: HomeHit::ResizeCard(3),
            });
        }
        ry += books_h as i32 + gap;

        let max_bottom = ly.max(ry) + scroll - top_bars_h as i32 + pad_y;
        TodayLayout {
            hits,
            content_total_h: max_bottom.max(0) as u32,
            greeting_rect,
            prayer_rect,
            focus_rect,
            scratch_rect,
            diary_rect,
            timer_rect,
            hydration_rect,
            momentum_rect,
            books_rect,
        }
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
        let s = sf as f32;
        let pal = DashboardPalette::from_reading_filter(self.reading_filter);
        let lay = self.layout_today_page(buf_w, buf_h, top_bars_h, status_bar_h, sf);
        let avail_h = buf_h.saturating_sub(top_bars_h + status_bar_h);
        let clip_top = top_bars_h as i32;
        let clip_bot = (top_bars_h + avail_h) as i32;

        fill_rect(buffer, buf_w, buf_h, 0, clip_top, buf_w, avail_h, pal.bg);

        let h1_sz = (30.0 * s).clamp(22.0, 42.0);
        let clk_sz = (36.0 * s).clamp(26.0, 48.0);
        let timer_sz = (36.0 * s).clamp(26.0, 48.0);
        let hyd_sz = (28.0 * s).clamp(20.0, 38.0);
        let mom_val_sz = (21.0 * s).clamp(15.0, 30.0);
        let prayer_t_sz = (15.0 * s).clamp(12.0, 22.0);
        let hdr_sz = (12.5 * s).clamp(10.5, 19.0);
        let body_sz = (13.0 * s).clamp(11.0, 19.0);
        let small_sz = (11.5 * s).clamp(10.0, 17.0);
        let tiny_sz = (10.5 * s).clamp(9.0, 15.0);
        let card_rad = 12.0;

        let mono_bold = |sz: f32| TextStyle { family: FontFamily::CodeMono, size_px: sz, bold: true, italic: false };
        let mono_reg = TextStyle::mono(body_sz);

        let (y, m, d, hr, mn, sec) = now_civil_hms(self.vault_data.prayer.tz_offset_min);
        let today_ymd = format_ymd(y, m, d);
        let wd = weekday_from_ymd(y, m, d);

        // =====================================================================
        // CARD 1: AMBIENT GREETING & LIVE CLOCK
        // =====================================================================
        let (gx, gy, gw, gh) = lay.greeting_rect;
        if gy + gh as i32 > clip_top && gy < clip_bot {
            fill_rounded_rect(buffer, buf_w, buf_h, gx, gy, gw, gh, card_rad, pal.card);
            stroke_rounded_rect(buffer, buf_w, buf_h, gx, gy, gw, gh, card_rad, pal.border);

            let p = (16.0 * s).round() as i32;
            // Brand badge
            let badge_sz = (28.0 * s).round() as u32;
            fill_rounded_rect(buffer, buf_w, buf_h, gx + p, gy + (12.0 * s).round() as i32, badge_sz, badge_sz, 7.0, pal.bookmark_soft);
            draw_icon(buffer, buf_w, buf_h, UiIcon::Sun, gx + p + (6.0 * s).round() as i32, gy + (18.0 * s).round() as i32, (15.0 * s).round() as u32, pal.bookmark);
            draw_text(buffer, buf_w, buf_h, gx + p + badge_sz as i32 + (9.0 * s).round() as i32, gy + (11.0 * s).round() as i32, "MICROPDF", hdr_sz, pal.fg, true);
            draw_text(buffer, buf_w, buf_h, gx + p + badge_sz as i32 + (9.0 * s).round() as i32, gy + (27.0 * s).round() as i32, "Workspace • Today", tiny_sz, pal.muted, false);

            // Date Pill & Soft Green Status Pill on right
            let date_str = format!("{}, {} {:02}, {:04}", weekday_full(wd), month_short(m), d, y);
            let dw_pill = (measure_text(&date_str, small_sz, true) + 28.0 * s).round() as u32;
            let dx_pill = gx + gw as i32 - p - dw_pill as i32;
            fill_rounded_rect(buffer, buf_w, buf_h, dx_pill, gy + (12.0 * s).round() as i32, dw_pill, (26.0 * s).round() as u32, 13.0, pal.card_inner);
            stroke_rounded_rect(buffer, buf_w, buf_h, dx_pill, gy + (12.0 * s).round() as i32, dw_pill, (26.0 * s).round() as u32, 13.0, pal.border);
            fill_rounded_rect(buffer, buf_w, buf_h, dx_pill + (10.0 * s).round() as i32, gy + (22.0 * s).round() as i32, 6, 6, 3.0, pal.bookmark);
            draw_text_vcenter(buffer, buf_w, buf_h, dx_pill + (20.0 * s).round() as i32, gy + (12.0 * s).round() as i32, (26.0 * s).round() as u32, dx_pill + dw_pill as i32 - 6, &date_str, small_sz, pal.fg, true);

            let sess_lbl = if self.pomodoro_running { "Focus Running" } else { "Session in Progress" };
            let sw_pill = (measure_text(sess_lbl, small_sz, true) + 28.0 * s).round() as u32;
            let sx_pill = gx + gw as i32 - p - sw_pill as i32;
            fill_rounded_rect(buffer, buf_w, buf_h, sx_pill, gy + (45.0 * s).round() as i32, sw_pill, (24.0 * s).round() as u32, 12.0, pal.success_soft);
            fill_rounded_rect(buffer, buf_w, buf_h, sx_pill + (10.0 * s).round() as i32, gy + (54.0 * s).round() as i32, 6, 6, 3.0, pal.success);
            draw_text_vcenter(buffer, buf_w, buf_h, sx_pill + (20.0 * s).round() as i32, gy + (45.0 * s).round() as i32, (24.0 * s).round() as u32, sx_pill + sw_pill as i32 - 6, sess_lbl, small_sz, pal.success, true);

            // Live Digital Clock: CURRENT TIME: 11:57 :28 PM (large tabular digits)
            let hr12 = match hr % 12 { 0 => 12, x => x };
            let ampm = if hr < 12 { "AM" } else { "PM" };
            let hm_str = format!("{hr12:02}:{mn:02}");
            let sec_str = format!(" :{sec:02}");
            let ct_end = draw_text(buffer, buf_w, buf_h, gx + p, gy + (60.0 * s).round() as i32, "CURRENT TIME:", small_sz, pal.muted, true);
            let hm_end = draw_text_styled_clipped(buffer, buf_w, buf_h, ct_end + (10.0 * s).round() as i32, gy + (46.0 * s).round() as i32, sx_pill - 8, &hm_str, mono_bold(clk_sz), pal.fg);
            let sec_end = draw_text_styled_clipped(buffer, buf_w, buf_h, hm_end, gy + (58.0 * s).round() as i32, sx_pill - 8, &sec_str, mono_bold((19.0 * s).clamp(14.0, 26.0)), pal.bookmark);
            draw_text(buffer, buf_w, buf_h, sec_end + (6.0 * s).round() as i32, gy + (60.0 * s).round() as i32, ampm, (13.0 * s).clamp(11.0, 18.0), pal.muted, true);

            // Welcome headline + tightly aligned subtitle
            let greet = if hr < 12 { "Good Morning" } else if hr < 17 { "Good Afternoon" } else { "Good Evening" };
            draw_text(buffer, buf_w, buf_h, gx + p, gy + (94.0 * s).round() as i32, greet, h1_sz, pal.fg, true);
            let sub = "Ready for a focused reading & synthesis session";
            let sub_w = measure_text(sub, small_sz, false);
            draw_text(buffer, buf_w, buf_h, (gx + gw as i32 - p - sub_w.round() as i32).max(gx + (240.0 * s).round() as i32), gy + (108.0 * s).round() as i32, sub, small_sz, pal.muted, false);
        }

        // =====================================================================
        // CARD 2: PRAYER & SUN SCHEDULE (7 COLUMNS)
        // =====================================================================
        let (px, py, pw, ph) = lay.prayer_rect;
        if py + ph as i32 > clip_top && py < clip_bot {
            fill_rounded_rect(buffer, buf_w, buf_h, px, py, pw, ph, card_rad, pal.card);
            stroke_rounded_rect(buffer, buf_w, buf_h, px, py, pw, ph, card_rad, pal.border);
            let pad = (14.0 * s).round() as i32;
            fill_rounded_rect(buffer, buf_w, buf_h, px + pad, py + (15.0 * s).round() as i32, 7, 7, 3.5, pal.success);
            let hdr_t = format!("PRAYER & SUN ({})", self.vault_data.prayer.mazhab.short_label());
            draw_text(buffer, buf_w, buf_h, px + pad + 13, py + (11.0 * s).round() as i32, &hdr_t, hdr_sz, pal.fg, true);

            let pt = compute_prayer_times(y, m, d, &self.vault_data.prayer);
            let now_min = (hr as i32) * 60 + (mn as i32);
            let slots: [(&str, i32, &str); 7] = [
                ("FAJR", pt.fajr, "Dawn"),
                ("SUNRISE", pt.sunrise, "Shuruq"),
                ("DHUHR", pt.dhuhr, "Midday"),
                ("ASR", pt.asr, "Afternoon"),
                ("SUNSET", pt.sunset, "Dusk"),
                ("MAGHRIB", pt.maghrib, "Evening"),
                ("ISHA", pt.isha, "Night"),
            ];
            let active_idx = slots.iter().rposition(|&(_, t, _)| now_min >= t).unwrap_or(6);
            let next_idx = slots.iter().position(|&(_, t, _)| t > now_min).unwrap_or(0);
            let next_lbl = format!("Next: {} {}", slots[next_idx].0, format_hhmm(slots[next_idx].1));

            // Collapse & Settings buttons
            if let Some(cb) = lay.hits.iter().find(|h| h.hit == HomeHit::ToggleCollapse(0)) {
                draw_centered_label(buffer, buf_w, buf_h, cb.x, cb.y, cb.w, cb.h, if self.home_collapsed[0] { "+" } else { "v" }, small_sz, pal.muted, true);
            }
            if !self.home_collapsed[0] {
                if let Some(sb) = lay.hits.iter().find(|h| h.hit == HomeHit::PrayerSettings) {
                    fill_rounded_rect(buffer, buf_w, buf_h, sb.x, sb.y, sb.w, sb.h, 6.0, pal.card_inner);
                    draw_icon(buffer, buf_w, buf_h, UiIcon::Sun, sb.x + (4.0 * s).round() as i32, sb.y + (4.0 * s).round() as i32, (14.0 * s).round() as u32, pal.muted);
                    let np_w = (measure_text(&next_lbl, tiny_sz, true) + 18.0 * s).round() as u32;
                    let np_x = sb.x - np_w as i32 - (8.0 * s).round() as i32;
                    fill_rounded_rect(buffer, buf_w, buf_h, np_x, sb.y, np_w, sb.h, 11.0, pal.success_soft);
                    draw_centered_label(buffer, buf_w, buf_h, np_x, sb.y, np_w, sb.h, &next_lbl, tiny_sz, pal.success, true);
                }

                let row_y = py + (40.0 * s).round() as i32;
                let row_h = (72.0 * s).round() as u32;
                let c_gap = (6.0 * s).round() as i32;
                let col_w = ((pw as i32 - pad * 2 - c_gap * 6) / 7).max(40) as u32;
                for (i, &(name, mins, sub)) in slots.iter().enumerate() {
                    let cx = px + pad + (i as i32) * (col_w as i32 + c_gap);
                    let is_act = i == active_idx;
                    fill_rounded_rect(buffer, buf_w, buf_h, cx, row_y, col_w, row_h, 8.0, if is_act { pal.accent } else { pal.card_inner });
                    if !is_act {
                        stroke_rounded_rect(buffer, buf_w, buf_h, cx, row_y, col_w, row_h, 8.0, pal.border);
                    }
                    let fg_n = if is_act { 0x00DBEAFE } else { pal.muted };
                    let fg_t = if is_act { 0x00FFFFFF } else { pal.fg };
                    let fg_s = if is_act { 0x00FDE68A } else if name == "SUNRISE" || name == "SUNSET" { pal.bookmark } else { pal.muted };

                    let nw = measure_text(name, tiny_sz, true);
                    draw_text(buffer, buf_w, buf_h, cx + ((col_w as f32 - nw) * 0.5).round() as i32, row_y + (8.0 * s).round() as i32, name, tiny_sz, fg_n, true);
                    let t_str = format_hhmm(mins);
                    let t_style = mono_bold(prayer_t_sz);
                    let tw = measure_text_styled(&t_str, t_style);
                    draw_text_styled_clipped(buffer, buf_w, buf_h, cx + ((col_w as f32 - tw) * 0.5).round() as i32, row_y + (26.0 * s).round() as i32, cx + col_w as i32 - 2, &t_str, t_style, fg_t);
                    let sub_lbl = if is_act { "Active" } else { sub };
                    let sw = measure_text(sub_lbl, tiny_sz, is_act);
                    draw_text(buffer, buf_w, buf_h, cx + ((col_w as f32 - sw) * 0.5).round() as i32, row_y + (50.0 * s).round() as i32, sub_lbl, tiny_sz, fg_s, is_act);
                }

                let (q_deg, q_dir) = qibla_bearing(self.vault_data.prayer.lat, self.vault_data.prayer.lon);
                let foot_l = format!(
                    "Auto-calculated • {} / {} • Qibla {}° {}",
                    self.vault_data.prayer.mazhab.short_label(),
                    self.vault_data.prayer.method.to_code().to_uppercase(),
                    q_deg,
                    q_dir
                );
                fill_rounded_rect(buffer, buf_w, buf_h, px + pad, py + ph as i32 - (18.0 * s).round() as i32, 6, 6, 3.0, pal.success);
                draw_text(buffer, buf_w, buf_h, px + pad + 11, py + ph as i32 - (22.0 * s).round() as i32, &foot_l, tiny_sz, pal.muted, false);
                let foot_r = format!("Local: {} {} {:02}, {:04}", weekday_short(wd), month_short(m), d, y);
                let fr_w = measure_text(&foot_r, tiny_sz, false);
                draw_text(buffer, buf_w, buf_h, px + pw as i32 - pad - fr_w.round() as i32, py + ph as i32 - (22.0 * s).round() as i32, &foot_r, tiny_sz, pal.muted, false);
            }
        }

        // =====================================================================
        // CARDS 3, 4, 5: TODAY'S FOCUS, SCRATCHPAD, WORK DIARY (WITH CALENDAR & FINDER)
        // =====================================================================
        let left_cards = [
            (lay.focus_rect, 0u8, 1u8, 0u8, "TODAY'S FOCUS", pal.accent),
            (lay.scratch_rect, 1u8, 2u8, 1u8, "SCRATCHPAD", pal.success),
            (lay.diary_rect, 2u8, 3u8, 2u8, "WORK DIARY & REFLECTION", pal.accent),
        ];

        for &(rect, card_idx, col_idx, res_idx, title, dot_col) in &left_cards {
            let (cx, cy, cw, ch) = rect;
            if cy + ch as i32 <= clip_top || cy >= clip_bot {
                continue;
            }
            fill_rounded_rect(buffer, buf_w, buf_h, cx, cy, cw, ch, card_rad, pal.card);
            stroke_rounded_rect(buffer, buf_w, buf_h, cx, cy, cw, ch, card_rad, pal.border);
            let pad = (14.0 * s).round() as i32;
            fill_rounded_rect(buffer, buf_w, buf_h, cx + pad, cy + (15.0 * s).round() as i32, 6, 6, 3.0, dot_col);
            let title_end = draw_text(buffer, buf_w, buf_h, cx + pad + 11, cy + (11.0 * s).round() as i32, title, hdr_sz, pal.fg, true);

            let badge = match card_idx {
                0 => {
                    let done = self.vault_data.todos.iter().filter(|t| t.done).count();
                    format!("{done}/{} done", self.vault_data.todos.len())
                }
                1 => format!("{} chars", self.vault_data.scratchpad.chars().count()),
                _ => "Logbook".to_string(),
            };
            let bw_p = (measure_text(&badge, tiny_sz, true) + 14.0 * s).round() as u32;
            if title_end + (8.0 * s).round() as i32 + bw_p as i32 + (88.0 * s).round() as i32 <= cx + cw as i32 {
                fill_rounded_rect(buffer, buf_w, buf_h, title_end + (8.0 * s).round() as i32, cy + (9.0 * s).round() as i32, bw_p, (21.0 * s).round() as u32, 10.5, pal.pill);
                draw_centered_label(buffer, buf_w, buf_h, title_end + (8.0 * s).round() as i32, cy + (9.0 * s).round() as i32, bw_p, (21.0 * s).round() as u32, &badge, tiny_sz, pal.muted, true);
            }

            // Header action buttons: Calendar, Finder, Collapse
            if let Some(b) = lay.hits.iter().find(|h| h.hit == HomeHit::ToggleCollapse(col_idx)) {
                draw_centered_label(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, if self.home_collapsed[col_idx as usize] { "+" } else { "v" }, small_sz, pal.muted, true);
            }
            if self.home_collapsed[col_idx as usize] {
                continue;
            }
            if let Some(b) = lay.hits.iter().find(|h| h.hit == HomeHit::CardFinderBtn(card_idx)) {
                let act = matches!(self.home_card_modes[card_idx as usize], CardDrillMode::Finder);
                if act {
                    fill_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, 5.0, pal.accent_soft);
                }
                draw_icon(buffer, buf_w, buf_h, UiIcon::Search, b.x + (4.0 * s).round() as i32, b.y + (4.0 * s).round() as i32, (13.0 * s).round() as u32, if act { pal.accent } else { pal.muted });
            }
            if let Some(b) = lay.hits.iter().find(|h| h.hit == HomeHit::CardCalendarBtn(card_idx)) {
                let act = matches!(self.home_card_modes[card_idx as usize], CardDrillMode::CalendarMonths(_) | CardDrillMode::CalendarDays(_, _) | CardDrillMode::DayEntries(_));
                if act {
                    fill_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, 5.0, pal.accent_soft);
                }
                draw_icon(buffer, buf_w, buf_h, UiIcon::Grid, b.x + (4.0 * s).round() as i32, b.y + (4.0 * s).round() as i32, (13.0 * s).round() as u32, if act { pal.accent } else { pal.muted });
            }

            // Card Body by Drill-Down Mode
            match &self.home_card_modes[card_idx as usize] {
                CardDrillMode::Default => {
                    if card_idx == 0 {
                        // TODAY'S FOCUS
                        if let Some(ib) = lay.hits.iter().find(|h| h.hit == HomeHit::TodoInput) {
                            let foc = self.home_focus == HomeFocusField::TodoInput;
                            fill_rounded_rect(buffer, buf_w, buf_h, ib.x, ib.y, ib.w, ib.h, 7.0, pal.card_inner);
                            stroke_rounded_rect(buffer, buf_w, buf_h, ib.x, ib.y, ib.w, ib.h, 7.0, if foc { pal.accent } else { pal.border });
                            let txt = if self.home_todo_input.is_empty() && !foc {
                                "Add an intentional task..."
                            } else {
                                self.home_todo_input.as_str()
                            };
                            let disp = if foc { format!("{}|", self.home_todo_input) } else { txt.to_string() };
                            draw_text_vcenter(buffer, buf_w, buf_h, ib.x + 10, ib.y, ib.h, ib.x + ib.w as i32 - 8, &disp, body_sz, if self.home_todo_input.is_empty() && !foc { pal.muted } else { pal.fg }, false);
                        }
                        if let Some(ab) = lay.hits.iter().find(|h| h.hit == HomeHit::TodoAdd) {
                            fill_rounded_rect(buffer, buf_w, buf_h, ab.x, ab.y, ab.w, ab.h, 7.0, pal.accent);
                            draw_centered_label(buffer, buf_w, buf_h, ab.x, ab.y, ab.w, ab.h, "+ Add", small_sz, 0x00FFFFFF, true);
                        }
                        let list_y = cy + (84.0 * s).round() as i32;
                        let list_h = ch.saturating_sub((126.0 * s).round() as u32);
                        let row_h = (36.0 * s).round() as i32;
                        let mut ry = list_y - self.home_todo_scroll.max(0.0) as i32;
                        for t in &self.vault_data.todos {
                            if ry >= list_y && ry + row_h - 4 <= list_y + list_h as i32 {
                                let rw = cw.saturating_sub((pad * 2 + 6) as u32);
                                fill_rounded_rect(buffer, buf_w, buf_h, cx + pad, ry, rw, (row_h - 4) as u32, 7.0, pal.card_inner);
                                stroke_rounded_rect(buffer, buf_w, buf_h, cx + pad, ry, rw, (row_h - 4) as u32, 7.0, pal.border);
                                let chk_sz = (15.0 * s).round() as u32;
                                let chk_x = cx + pad + (9.0 * s).round() as i32;
                                let chk_y = ry + ((row_h - 4 - chk_sz as i32) / 2);
                                fill_rounded_rect(buffer, buf_w, buf_h, chk_x, chk_y, chk_sz, chk_sz, 4.0, if t.done { pal.accent } else { pal.card });
                                stroke_rounded_rect(buffer, buf_w, buf_h, chk_x, chk_y, chk_sz, chk_sz, 4.0, if t.done { pal.accent } else { pal.border });
                                if t.done {
                                    draw_icon(buffer, buf_w, buf_h, UiIcon::Check, chk_x + 2, chk_y + 2, chk_sz.saturating_sub(4), 0x00FFFFFF);
                                }
                                let tag_w = if t.tag.is_empty() { 0.0 } else { measure_text(&t.tag, tiny_sz, false) + 14.0 * s };
                                let tx = chk_x + chk_sz as i32 + (9.0 * s).round() as i32;
                                let max_tx = cx + pad + rw as i32 - 10 - tag_w.round() as i32;
                                let tr = truncate_ellipsis(&t.text, (max_tx - tx).max(30) as f32, body_sz, false);
                                draw_shaped_text_clipped(buffer, buf_w, buf_h, tx, ry + (8.0 * s).round() as i32, max_tx, list_y, list_y + list_h as i32, &tr, body_sz, if t.done { pal.muted } else { pal.fg }, false);
                                if t.done {
                                    let lw = measure_text(&tr, body_sz, false).min((max_tx - tx) as f32);
                                    fill_rect(buffer, buf_w, buf_h, tx, ry + (16.0 * s).round() as i32, lw.round().max(8.0) as u32, 1, pal.muted);
                                }
                                if !t.tag.is_empty() {
                                    let tw = measure_text(&t.tag, tiny_sz, false);
                                    draw_text(buffer, buf_w, buf_h, cx + pad + rw as i32 - 10 - tw.round() as i32, ry + (9.0 * s).round() as i32, &t.tag, tiny_sz, pal.muted, false);
                                }
                            }
                            ry += row_h;
                        }
                        if self.vault_data.todos.is_empty() {
                            draw_text(buffer, buf_w, buf_h, cx + pad, list_y + 10, "No tasks yet — type above and press Enter", small_sz, pal.muted, false);
                        }
                        draw_scrollbar(buffer, buf_w, buf_h, cx, list_y, cw - 6, list_h, self.home_todo_scroll, (self.vault_data.todos.len() as i32 * row_h) as f32, pal.border);
                        draw_text(buffer, buf_w, buf_h, cx + pad, cy + ch as i32 - (32.0 * s).round() as i32, "Pro-tip: Press Enter to queue tasks", tiny_sz, pal.muted, false);
                        if let Some(cd) = lay.hits.iter().find(|h| h.hit == HomeHit::TodoClearDone) {
                            draw_centered_label(buffer, buf_w, buf_h, cd.x, cd.y, cd.w, cd.h, "Clear done", tiny_sz, pal.fg, true);
                        }
                    } else if card_idx == 1 {
                        // SCRATCHPAD (Monospace notes with 1.48 line-height)
                        let body_y = cy + (44.0 * s).round() as i32;
                        let body_h = ch.saturating_sub((84.0 * s).round() as u32);
                        let foc = self.home_focus == HomeFocusField::Scratchpad;
                        fill_rounded_rect(buffer, buf_w, buf_h, cx + pad, body_y, cw.saturating_sub((pad * 2) as u32), body_h, 7.0, pal.card_inner);
                        stroke_rounded_rect(buffer, buf_w, buf_h, cx + pad, body_y, cw.saturating_sub((pad * 2) as u32), body_h, 7.0, pal.border);
                        let text_owned = if self.vault_data.scratchpad.is_empty() && !foc {
                            "Jot quick thoughts, reading quotes, or synthesis notes...".to_string()
                        } else if foc {
                            format!("{}|", self.vault_data.scratchpad)
                        } else {
                            self.vault_data.scratchpad.clone()
                        };
                        let lines = wrap_lines_styled(&text_owned, (cw as f32 - (pad * 2 + 24) as f32).max(60.0), mono_reg);
                        let lh = (body_sz * 1.48).round() as i32;
                        let mut ly = body_y + (9.0 * s).round() as i32 - self.home_scratch_scroll.max(0.0) as i32;
                        let col = if self.vault_data.scratchpad.is_empty() && !foc { pal.muted } else { pal.fg };
                        for line in &lines {
                            if ly >= body_y && ly + lh <= body_y + body_h as i32 {
                                draw_text_styled_clipped(buffer, buf_w, buf_h, cx + pad + 10, ly, cx + cw as i32 - pad - 10, line, mono_reg, col);
                            }
                            ly += lh;
                        }
                        draw_scrollbar(buffer, buf_w, buf_h, cx + pad, body_y, cw.saturating_sub((pad * 2) as u32), body_h, self.home_scratch_scroll, (lines.len() as i32 * lh + 18) as f32, pal.border);
                        fill_rounded_rect(buffer, buf_w, buf_h, cx + pad, cy + ch as i32 - (28.0 * s).round() as i32, 6, 6, 3.0, pal.success);
                        draw_text(buffer, buf_w, buf_h, cx + pad + 10, cy + ch as i32 - (32.0 * s).round() as i32, "Saved locally", tiny_sz, pal.muted, false);
                        if let Some(sc) = lay.hits.iter().find(|h| h.hit == HomeHit::ScratchpadClear) {
                            draw_centered_label(buffer, buf_w, buf_h, sc.x, sc.y, sc.w, sc.h, "Clear text", tiny_sz, pal.fg, true);
                        }
                    } else {
                        // WORK DIARY & REFLECTION (Clean-Slate, completely borderless seamless textarea)
                        draw_text(buffer, buf_w, buf_h, cx + pad, cy + (44.0 * s).round() as i32, "Clean Slate Reflection • Distraction-free logbook", small_sz, pal.muted, false);
                        for (idx, lbl) in [(0u8, "#DeepWork"), (1u8, "#EPUB"), (2u8, "#Idea")] {
                            if let Some(tb) = lay.hits.iter().find(|h| h.hit == HomeHit::DiaryTag(idx)) {
                                fill_rounded_rect(buffer, buf_w, buf_h, tb.x, tb.y, tb.w, tb.h, 11.0, pal.pill);
                                stroke_rounded_rect(buffer, buf_w, buf_h, tb.x, tb.y, tb.w, tb.h, 11.0, pal.border);
                                draw_centered_label(buffer, buf_w, buf_h, tb.x, tb.y, tb.w, tb.h, lbl, tiny_sz, pal.muted, true);
                            }
                        }
                        let box_y = cy + (70.0 * s).round() as i32;
                        let box_h = ch.saturating_sub((120.0 * s).round() as u32);
                        let foc = self.home_focus == HomeFocusField::DiaryInput;
                        // Seamless background matching card surface — zero bright blue focus outline or inner border
                        fill_rounded_rect(buffer, buf_w, buf_h, cx + pad, box_y, cw.saturating_sub((pad * 2) as u32), box_h, 6.0, pal.card);
                        let text_owned = if self.home_diary_input.is_empty() && !foc {
                            "Clean Slate Reflection • Distraction-free logbook — type today's insights and press Save Entry for a fresh clean slate.".to_string()
                        } else if foc {
                            format!("{}|", self.home_diary_input)
                        } else {
                            self.home_diary_input.clone()
                        };
                        let lines = wrap_lines(&text_owned, (cw as f32 - (pad * 2 + 22) as f32).max(80.0), body_sz);
                        let lh = (body_sz * 1.48).round() as i32;
                        let mut ly = box_y + (6.0 * s).round() as i32 - self.home_diary_scroll.max(0.0) as i32;
                        let col = if self.home_diary_input.is_empty() && !foc { pal.muted } else { pal.fg };
                        for line in &lines {
                            if ly >= box_y && ly + lh <= box_y + box_h as i32 {
                                draw_shaped_text_clipped(buffer, buf_w, buf_h, cx + pad + 4, ly, cx + cw as i32 - pad - 10, box_y, box_y + box_h as i32, line, body_sz, col, false);
                            }
                            ly += lh;
                        }
                        draw_scrollbar(buffer, buf_w, buf_h, cx + pad, box_y, cw.saturating_sub((pad * 2) as u32), box_h, self.home_diary_scroll, (lines.len() as i32 * lh + 16) as f32, pal.border);

                        let foot_y = cy + ch as i32 - (44.0 * s).round() as i32;
                        fill_rounded_rect(buffer, buf_w, buf_h, cx + pad, foot_y + 11, 6, 6, 3.0, pal.success);
                        draw_text(buffer, buf_w, buf_h, cx + pad + 11, foot_y + 7, "Entries archived to searchable logbook", tiny_sz, pal.muted, false);
                        if let Some(cb) = lay.hits.iter().find(|h| h.hit == HomeHit::DiaryClear) {
                            draw_centered_label(buffer, buf_w, buf_h, cb.x, cb.y, cb.w, cb.h, "Clear", small_sz, pal.muted, false);
                        }
                        if let Some(sb) = lay.hits.iter().find(|h| h.hit == HomeHit::DiarySave) {
                            fill_rounded_rect(buffer, buf_w, buf_h, sb.x, sb.y, sb.w, sb.h, 7.0, pal.accent);
                            draw_centered_label(buffer, buf_w, buf_h, sb.x, sb.y, sb.w, sb.h, "Save Entry", small_sz, 0x00FFFFFF, true);
                        }
                    }
                }
                CardDrillMode::CalendarMonths(yr) => {
                    if let Some(bb) = lay.hits.iter().find(|h| h.hit == HomeHit::CardBackBtn(card_idx)) {
                        fill_rounded_rect(buffer, buf_w, buf_h, bb.x, bb.y, bb.w, bb.h, 6.0, pal.card_inner);
                        stroke_rounded_rect(buffer, buf_w, buf_h, bb.x, bb.y, bb.w, bb.h, 6.0, pal.border);
                        draw_centered_label(buffer, buf_w, buf_h, bb.x, bb.y, bb.w, bb.h, "<- Back", tiny_sz, pal.accent, true);
                    }
                    let yr_lbl = format!("{yr}");
                    draw_text(buffer, buf_w, buf_h, cx + cw as i32 - (56.0 * s).round() as i32, cy + (48.0 * s).round() as i32, &yr_lbl, small_sz, pal.fg, true);
                    for (delta, lbl) in [(-1i8, "<"), (1i8, ">")] {
                        if let Some(yb) = lay.hits.iter().find(|h| h.hit == HomeHit::CardYearDelta(card_idx, delta)) {
                            fill_rounded_rect(buffer, buf_w, buf_h, yb.x, yb.y, yb.w, yb.h, 5.0, pal.card_inner);
                            stroke_rounded_rect(buffer, buf_w, buf_h, yb.x, yb.y, yb.w, yb.h, 5.0, pal.border);
                            draw_centered_label(buffer, buf_w, buf_h, yb.x, yb.y, yb.w, yb.h, lbl, small_sz, pal.fg, true);
                        }
                    }
                    for mo in 1u8..=12 {
                        if let Some(mb) = lay.hits.iter().find(|h| h.hit == HomeHit::CardSelectMonth(card_idx, mo)) {
                            let cnt = self.card_count_for_month(card_idx, *yr, mo);
                            fill_rounded_rect(buffer, buf_w, buf_h, mb.x, mb.y, mb.w, mb.h, 7.0, if cnt > 0 { pal.accent_soft } else { pal.card_inner });
                            stroke_rounded_rect(buffer, buf_w, buf_h, mb.x, mb.y, mb.w, mb.h, 7.0, if cnt > 0 { pal.accent } else { pal.border });
                            draw_text(buffer, buf_w, buf_h, mb.x + 8, mb.y + 6, month_short(mo), tiny_sz, if cnt > 0 { pal.accent } else { pal.muted }, true);
                            draw_text(buffer, buf_w, buf_h, mb.x + 8, mb.y + 22, &format!("{cnt}"), small_sz, pal.fg, cnt > 0);
                        }
                    }
                }
                CardDrillMode::CalendarDays(yr, mo) => {
                    if let Some(bb) = lay.hits.iter().find(|h| h.hit == HomeHit::CardBackBtn(card_idx)) {
                        fill_rounded_rect(buffer, buf_w, buf_h, bb.x, bb.y, bb.w, bb.h, 6.0, pal.card_inner);
                        stroke_rounded_rect(buffer, buf_w, buf_h, bb.x, bb.y, bb.w, bb.h, 6.0, pal.border);
                        draw_centered_label(buffer, buf_w, buf_h, bb.x, bb.y, bb.w, bb.h, "<- Back", tiny_sz, pal.accent, true);
                    }
                    draw_text(buffer, buf_w, buf_h, cx + (92.0 * s).round() as i32, cy + (47.0 * s).round() as i32, &format!("{} {}", month_short(*mo), yr), small_sz, pal.fg, true);
                    let gx0 = cx + (12.0 * s).round() as i32;
                    let g_gap = (4.0 * s).round() as i32;
                    let cell_w = ((cw as i32 - (24.0 * s).round() as i32 - g_gap * 6) / 7).max(20) as u32;
                    for wd_i in 0..7u8 {
                        draw_text(buffer, buf_w, buf_h, gx0 + wd_i as i32 * (cell_w as i32 + g_gap) + 4, cy + (72.0 * s).round() as i32, weekday_short(wd_i), tiny_sz, pal.muted, true);
                    }
                    for day in 1u8..=days_in_month(*yr, *mo) {
                        if let Some(db) = lay.hits.iter().find(|h| h.hit == HomeHit::CardSelectDay(card_idx, day)) {
                            let cnt = self.card_count_for_day(card_idx, *yr, *mo, day);
                            fill_rounded_rect(buffer, buf_w, buf_h, db.x, db.y, db.w, db.h, 5.0, if cnt > 0 { pal.accent_soft } else { pal.card_inner });
                            stroke_rounded_rect(buffer, buf_w, buf_h, db.x, db.y, db.w, db.h, 5.0, if cnt > 0 { pal.accent } else { pal.border });
                            draw_centered_label(buffer, buf_w, buf_h, db.x, db.y, db.w, db.h, &format!("{day}"), tiny_sz, if cnt > 0 { pal.accent } else { pal.muted }, cnt > 0);
                        }
                    }
                }
                CardDrillMode::DayEntries(ymd) => {
                    if let Some(bb) = lay.hits.iter().find(|h| h.hit == HomeHit::CardBackBtn(card_idx)) {
                        fill_rounded_rect(buffer, buf_w, buf_h, bb.x, bb.y, bb.w, bb.h, 6.0, pal.card_inner);
                        stroke_rounded_rect(buffer, buf_w, buf_h, bb.x, bb.y, bb.w, bb.h, 6.0, pal.border);
                        draw_centered_label(buffer, buf_w, buf_h, bb.x, bb.y, bb.w, bb.h, "<- Back", tiny_sz, pal.accent, true);
                    }
                    draw_text(buffer, buf_w, buf_h, cx + (92.0 * s).round() as i32, cy + (47.0 * s).round() as i32, &format_pretty_date(ymd), small_sz, pal.accent, true);
                    let list_y = cy + (74.0 * s).round() as i32;
                    let list_h = ch.saturating_sub((94.0 * s).round() as u32);
                    let mut ey = list_y;
                    let lh = (20.0 * s).round() as i32;
                    let items: Vec<String> = match card_idx {
                        0 => self.vault_data.todos.iter().filter(|t| &t.date == ymd).map(|t| format!("{} {}", if t.done { "[x]" } else { "[ ]" }, t.text)).collect(),
                        1 => self.vault_data.scratchpad_history.get(ymd).map(|txt| wrap_lines(txt, (cw as f32 - 36.0 * s).max(60.0), body_sz)).unwrap_or_default(),
                        _ => self.vault_data.diary.iter().filter(|d| &d.date == ymd).map(|d| format!("[{}] {}", d.time, d.text)).collect(),
                    };
                    if items.is_empty() {
                        draw_text(buffer, buf_w, buf_h, cx + pad, ey + 6, "No entries recorded on this date.", small_sz, pal.muted, false);
                    } else {
                        for line in &items {
                            if ey + lh <= list_y + list_h as i32 {
                                draw_shaped_text_clipped(buffer, buf_w, buf_h, cx + pad, ey, cx + cw as i32 - pad, list_y, list_y + list_h as i32, line, body_sz, pal.fg, false);
                            }
                            ey += lh;
                        }
                    }
                }
                CardDrillMode::Finder => {
                    if let Some(bb) = lay.hits.iter().find(|h| h.hit == HomeHit::CardBackBtn(card_idx)) {
                        fill_rounded_rect(buffer, buf_w, buf_h, bb.x, bb.y, bb.w, bb.h, 6.0, pal.card_inner);
                        stroke_rounded_rect(buffer, buf_w, buf_h, bb.x, bb.y, bb.w, bb.h, 6.0, pal.border);
                        draw_centered_label(buffer, buf_w, buf_h, bb.x, bb.y, bb.w, bb.h, "<- Back", tiny_sz, pal.accent, true);
                    }
                    if let Some(fb) = lay.hits.iter().find(|h| h.hit == HomeHit::CardFinderInput(card_idx)) {
                        let foc = self.home_focus == HomeFocusField::Finder(card_idx);
                        fill_rounded_rect(buffer, buf_w, buf_h, fb.x, fb.y, fb.w, fb.h, 6.0, pal.card_inner);
                        stroke_rounded_rect(buffer, buf_w, buf_h, fb.x, fb.y, fb.w, fb.h, 6.0, if foc { pal.accent } else { pal.border });
                        let q = &self.home_finder_queries[card_idx as usize];
                        let disp = if q.is_empty() && !foc { "Search previous entries...".to_string() } else if foc { format!("{q}|") } else { q.clone() };
                        draw_text_vcenter(buffer, buf_w, buf_h, fb.x + 8, fb.y, fb.h, fb.x + fb.w as i32 - 6, &disp, small_sz, if q.is_empty() && !foc { pal.muted } else { pal.fg }, false);
                    }
                    let results = self.finder_results(card_idx);
                    if results.is_empty() {
                        draw_text(buffer, buf_w, buf_h, cx + pad, cy + (82.0 * s).round() as i32, "No matching entries found.", small_sz, pal.muted, false);
                    } else {
                        for (idx, (d, txt)) in results.iter().enumerate() {
                            if let Some(rb) = lay.hits.iter().find(|h| h.hit == HomeHit::CardFinderPickDate(card_idx, idx)) {
                                fill_rounded_rect(buffer, buf_w, buf_h, rb.x, rb.y, rb.w, rb.h, 6.0, pal.card_inner);
                                stroke_rounded_rect(buffer, buf_w, buf_h, rb.x, rb.y, rb.w, rb.h, 6.0, pal.border);
                                let line = format!("{d}: {txt}");
                                let tr = truncate_ellipsis(&line, (rb.w as f32 - 14.0 * s).max(40.0), small_sz, false);
                                draw_shaped_text_clipped(buffer, buf_w, buf_h, rb.x + 8, rb.y + 6, rb.x + rb.w as i32 - 6, rb.y, rb.y + rb.h as i32, &tr, small_sz, pal.fg, false);
                            }
                        }
                    }
                }
            }

            // Bottom tactile drag-resize grip
            let res_act = self.home_drag_resize == Some(res_idx)
                || self.hovered_widget == Some(UiHit::Home(HomeHit::ResizeCard(res_idx)));
            draw_resize_grip(buffer, buf_w, buf_h, cx, cy + ch as i32 - (12.0 * s).round() as i32, cw, (12.0 * s).round() as u32, res_act, &pal);
        }

        // =====================================================================
        // RIGHT COLUMN CARD 1: FOCUS TIMER (POMODORO)
        // =====================================================================
        let (tx, ty, tw, th) = lay.timer_rect;
        if ty + th as i32 > clip_top && ty < clip_bot {
            fill_rounded_rect(buffer, buf_w, buf_h, tx, ty, tw, th, card_rad, pal.card);
            stroke_rounded_rect(buffer, buf_w, buf_h, tx, ty, tw, th, card_rad, pal.border);
            let pad = (14.0 * s).round() as i32;
            let coral = 0x00EF4444;
            fill_rounded_rect(buffer, buf_w, buf_h, tx + pad, ty + (15.0 * s).round() as i32, 6, 6, 3.0, coral);
            let tend = draw_text(buffer, buf_w, buf_h, tx + pad + 11, ty + (11.0 * s).round() as i32, "FOCUS TIMER", hdr_sz, pal.fg, true);
            let sess_txt = format!("Session {}/4", (self.pomodoro_cycles_done + 1).min(4));
            let sw = (measure_text(&sess_txt, tiny_sz, true) + 14.0 * s).round() as u32;
            let coral_bg = if pal.bg < 0x0050_0000 { 0x003B_2024 } else { 0x00FE_E2E2 };
            fill_rounded_rect(buffer, buf_w, buf_h, tend + 8, ty + (9.0 * s).round() as i32, sw, (21.0 * s).round() as u32, 10.5, coral_bg);
            draw_centered_label(buffer, buf_w, buf_h, tend + 8, ty + (9.0 * s).round() as i32, sw, (21.0 * s).round() as u32, &sess_txt, tiny_sz, coral, true);

            if let Some(cb) = lay.hits.iter().find(|h| h.hit == HomeHit::ToggleCollapse(4)) {
                draw_centered_label(buffer, buf_w, buf_h, cb.x, cb.y, cb.w, cb.h, if self.home_collapsed[4] { "+" } else { "v" }, small_sz, pal.muted, true);
            }
            if !self.home_collapsed[4] {
                if let Some(mb) = lay.hits.iter().find(|h| h.hit == HomeHit::TimerMuteToggle) {
                    draw_speaker_icon(buffer, buf_w, buf_h, mb.x + (4.0 * s).round() as i32, mb.y + (4.0 * s).round() as i32, (14.0 * s).round() as u32, self.pomodoro_muted, pal.muted);
                }
                // Mode segmented bar
                fill_rounded_rect(buffer, buf_w, buf_h, tx + pad, ty + (40.0 * s).round() as i32, tw.saturating_sub((pad * 2) as u32), (28.0 * s).round() as u32, 7.0, pal.card_inner);
                for (mode, lbl) in [(PomodoroMode::Focus, "Focus (25m)"), (PomodoroMode::ShortBreak, "Short (5m)"), (PomodoroMode::LongBreak, "Long (15m)")] {
                    if let Some(b) = lay.hits.iter().find(|h| h.hit == HomeHit::TimerMode(mode)) {
                        let act = self.pomodoro_mode == mode;
                        if act {
                            fill_rounded_rect(buffer, buf_w, buf_h, b.x + 2, b.y + 2, b.w.saturating_sub(4), b.h.saturating_sub(4), 5.0, pal.card);
                            stroke_rounded_rect(buffer, buf_w, buf_h, b.x + 2, b.y + 2, b.w.saturating_sub(4), b.h.saturating_sub(4), 5.0, pal.border);
                        }
                        draw_centered_label(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, lbl, tiny_sz, if act { pal.fg } else { pal.muted }, act);
                    }
                }
                // Big tabular countdown digits
                let mins = self.pomodoro_remaining_secs / 60;
                let secs = self.pomodoro_remaining_secs % 60;
                let time_str = format!("{mins:02}:{secs:02}");
                draw_text_styled_clipped(buffer, buf_w, buf_h, tx + pad, ty + (82.0 * s).round() as i32, tx + tw as i32 - (80.0 * s).round() as i32, &time_str, mono_bold(timer_sz), pal.fg);

                // Cycle dots on right
                let cyc_x = tx + tw as i32 - pad - (58.0 * s).round() as i32;
                draw_text(buffer, buf_w, buf_h, cyc_x + 8, ty + (86.0 * s).round() as i32, "CYCLE", tiny_sz, pal.muted, true);
                for ci in 0..4u8 {
                    let dx_c = cyc_x + (ci as i32) * 14;
                    let filled = ci < self.pomodoro_cycles_done;
                    fill_rounded_rect(buffer, buf_w, buf_h, dx_c, ty + (104.0 * s).round() as i32, 10, 10, 5.0, if filled { coral } else { pal.card_inner });
                    if !filled {
                        stroke_rounded_rect(buffer, buf_w, buf_h, dx_c, ty + (104.0 * s).round() as i32, 10, 10, 5.0, pal.border);
                    }
                }

                // Action buttons
                if let Some(sb) = lay.hits.iter().find(|h| h.hit == HomeHit::TimerStartPause) {
                    fill_rounded_rect(buffer, buf_w, buf_h, sb.x, sb.y, sb.w, sb.h, 15.0, coral);
                    let lbl = if self.pomodoro_running { "Pause" } else { "Start" };
                    draw_centered_label(buffer, buf_w, buf_h, sb.x, sb.y, sb.w, sb.h, lbl, small_sz, 0x00FFFFFF, true);
                }
                if let Some(rb) = lay.hits.iter().find(|h| h.hit == HomeHit::TimerReset) {
                    fill_rounded_rect(buffer, buf_w, buf_h, rb.x, rb.y, rb.w, rb.h, 8.0, pal.card_inner);
                    stroke_rounded_rect(buffer, buf_w, buf_h, rb.x, rb.y, rb.w, rb.h, 8.0, pal.border);
                    draw_centered_label(buffer, buf_w, buf_h, rb.x, rb.y, rb.w, rb.h, "Reset", small_sz, pal.fg, false);
                }
                if let Some(kb) = lay.hits.iter().find(|h| h.hit == HomeHit::TimerSkip) {
                    fill_rounded_rect(buffer, buf_w, buf_h, kb.x, kb.y, kb.w, kb.h, 8.0, pal.card_inner);
                    stroke_rounded_rect(buffer, buf_w, buf_h, kb.x, kb.y, kb.w, kb.h, 8.0, pal.border);
                    draw_centered_label(buffer, buf_w, buf_h, kb.x, kb.y, kb.w, kb.h, ">>", small_sz, pal.muted, true);
                }
                let p_mins = if self.vault_data.pomodoro_day == today_ymd { self.vault_data.pomodoro_mins } else { 0 };
                let done_lbl = format!("Today: {p_mins}m done");
                let dlw = measure_text(&done_lbl, tiny_sz, true);
                draw_text(buffer, buf_w, buf_h, tx + tw as i32 - pad - dlw.round() as i32, ty + (165.0 * s).round() as i32, &done_lbl, tiny_sz, pal.muted, true);
            }
        }

        // =====================================================================
        // RIGHT COLUMN CARD 2: HYDRATION LOG (BEAKER + N/8 GLASSES)
        // =====================================================================
        let (hx, hy, hw, hh) = lay.hydration_rect;
        if hy + hh as i32 > clip_top && hy < clip_bot {
            fill_rounded_rect(buffer, buf_w, buf_h, hx, hy, hw, hh, card_rad, pal.card);
            stroke_rounded_rect(buffer, buf_w, buf_h, hx, hy, hw, hh, card_rad, pal.border);
            let pad = (14.0 * s).round() as i32;
            fill_rounded_rect(buffer, buf_w, buf_h, hx + pad, hy + (15.0 * s).round() as i32, 6, 6, 3.0, pal.water);
            draw_text(buffer, buf_w, buf_h, hx + pad + 11, hy + (11.0 * s).round() as i32, "Hydration Log", hdr_sz, pal.fg, true);
            if let Some(cb) = lay.hits.iter().find(|h| h.hit == HomeHit::ToggleCollapse(5)) {
                draw_centered_label(buffer, buf_w, buf_h, cb.x, cb.y, cb.w, cb.h, if self.home_collapsed[5] { "+" } else { "v" }, small_sz, pal.muted, true);
            }
            if !self.home_collapsed[5] {
                for (hit, lbl) in [(HomeHit::WaterDelta(-1), "-"), (HomeHit::WaterDelta(1), "+")] {
                    if let Some(b) = lay.hits.iter().find(|h| h.hit == hit) {
                        fill_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, 6.0, pal.card_inner);
                        stroke_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, 6.0, pal.border);
                        draw_centered_label(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, lbl, small_sz, pal.fg, true);
                    }
                }
                if let Some(rb) = lay.hits.iter().find(|h| h.hit == HomeHit::WaterReset) {
                    draw_centered_label(buffer, buf_w, buf_h, rb.x, rb.y, rb.w, rb.h, "Reset", small_sz, pal.muted, false);
                }

                let cups = *self.vault_data.water_cups.get(&today_ymd).unwrap_or(&0);
                let goal = self.vault_data.water_goal.max(1);
                let ratio = (cups as f32 / goal as f32).clamp(0.0, 1.0);

                // Stylized Rounded Beaker / Liquid Fill Cylinder
                let bx_k = hx + pad + 2;
                let by_k = hy + (52.0 * s).round() as i32;
                let bw_k = (38.0 * s).round() as u32;
                let bh_k = (54.0 * s).round() as u32;
                fill_rounded_rect(buffer, buf_w, buf_h, bx_k, by_k, bw_k, bh_k, 4.0, pal.card_inner);
                let fill_h = ((bh_k.saturating_sub(6) as f32) * ratio).round() as u32;
                if fill_h > 0 {
                    let fy = by_k + bh_k as i32 - 3 - fill_h as i32;
                    fill_rounded_rect(buffer, buf_w, buf_h, bx_k + 3, fy, bw_k.saturating_sub(6), fill_h, 4.0, pal.water);
                    // Meniscus highlight
                    fill_rounded_rect(buffer, buf_w, buf_h, bx_k + 5, fy, bw_k.saturating_sub(10), 2, 1.0, 0x007D_D3FC);
                }
                stroke_rounded_rect(buffer, buf_w, buf_h, bx_k, by_k, bw_k, bh_k, 4.0, pal.border);

                draw_text(buffer, buf_w, buf_h, bx_k + bw_k as i32 + 12, by_k + 12, "LOGGED", tiny_sz, pal.muted, true);
                draw_text_styled_clipped(buffer, buf_w, buf_h, bx_k + bw_k as i32 + 12, by_k + 27, hx + hw as i32 - (100.0 * s).round() as i32, &format!("{} ml", cups as u32 * 250), mono_bold(body_sz), pal.fg);

                let big_c = format!("{cups}");
                let bc_style = mono_bold(hyd_sz);
                let bc_w = measure_text_styled(&big_c, bc_style);
                let slash_c = format!(" / {goal}");
                let sc_w = measure_text(&slash_c, body_sz, false);
                let num_x = hx + hw as i32 - pad - (bc_w + sc_w).round() as i32;
                draw_text_styled_clipped(buffer, buf_w, buf_h, num_x, by_k + 4, hx + hw as i32 - pad, &big_c, bc_style, pal.fg);
                draw_text(buffer, buf_w, buf_h, num_x + bc_w.round() as i32, by_k + 15, &slash_c, body_sz, pal.muted, false);
                let gl_w = measure_text("glasses", tiny_sz, false);
                draw_text(buffer, buf_w, buf_h, hx + hw as i32 - pad - gl_w.round() as i32, by_k + 37, "glasses", tiny_sz, pal.muted, false);

                let m_prefix = format!("{y:04}-{m:02}-");
                let days_hit = self.vault_data.water_cups.iter().filter(|(k, v)| k.starts_with(&m_prefix) && **v >= goal).count();
                draw_text(buffer, buf_w, buf_h, hx + pad, hy + hh as i32 - (26.0 * s).round() as i32, "Target achieved this month:", tiny_sz, pal.muted, false);
                let d_lbl = format!("{days_hit} days");
                let dlw = (measure_text(&d_lbl, tiny_sz, true) + 16.0 * s).round() as u32;
                fill_rounded_rect(buffer, buf_w, buf_h, hx + hw as i32 - pad - dlw as i32, hy + hh as i32 - (30.0 * s).round() as i32, dlw, (21.0 * s).round() as u32, 10.5, pal.accent_soft);
                draw_centered_label(buffer, buf_w, buf_h, hx + hw as i32 - pad - dlw as i32, hy + hh as i32 - (30.0 * s).round() as i32, dlw, (21.0 * s).round() as u32, &d_lbl, tiny_sz, pal.accent, true);
            }
        }

        // =====================================================================
        // RIGHT COLUMN CARD 3: READING MOMENTUM (2x2 GRID)
        // =====================================================================
        let (mx, my, mw, mh) = lay.momentum_rect;
        if my + mh as i32 > clip_top && my < clip_bot {
            fill_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, card_rad, pal.card);
            stroke_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, card_rad, pal.border);
            let pad = (14.0 * s).round() as i32;
            draw_icon(buffer, buf_w, buf_h, UiIcon::Document, mx + pad, my + (12.0 * s).round() as i32, (14.0 * s).round() as u32, pal.accent);
            draw_text(buffer, buf_w, buf_h, mx + pad + 19, my + (11.0 * s).round() as i32, "READING MOMENTUM", hdr_sz, pal.fg, true);
            if let Some(cb) = lay.hits.iter().find(|h| h.hit == HomeHit::ToggleCollapse(6)) {
                draw_centered_label(buffer, buf_w, buf_h, cb.x, cb.y, cb.w, cb.h, if self.home_collapsed[6] { "+" } else { "v" }, small_sz, pal.muted, true);
            }
            if !self.home_collapsed[6] {
                let aw = (measure_text("Auto-tracked", tiny_sz, true) + 14.0 * s).round() as u32;
                let ax = mx + mw as i32 - pad - (26.0 * s).round() as i32 - aw as i32;
                fill_rounded_rect(buffer, buf_w, buf_h, ax, my + (9.0 * s).round() as i32, aw, (21.0 * s).round() as u32, 10.5, pal.success_soft);
                draw_centered_label(buffer, buf_w, buf_h, ax, my + (9.0 * s).round() as i32, aw, (21.0 * s).round() as u32, "Auto-tracked", tiny_sz, pal.success, true);

                let (p_day, p_wk_avg, p_mo, p_yr) = self.compute_epub_momentum();
                let g_gap = (8.0 * s).round() as i32;
                let cw_m = ((mw as i32 - pad * 2 - g_gap) / 2).max(80) as u32;
                let ch_m = (69.0 * s).round() as u32;
                let gy0 = my + (42.0 * s).round() as i32;
                let mo_sub = format!("{y:04}-{m:02}");
                let yr_sub = format!("{y:04} total");
                let cells = [
                    (0, 0, "TODAY", format!("{p_day}"), "pages", "Daily reading", pal.success),
                    (1, 0, "THIS WEEK", format!("{p_wk_avg:.1}"), "p/day", "Steady velocity", pal.accent),
                    (0, 1, "THIS MONTH", format!("{p_mo}"), "pages", mo_sub.as_str(), pal.muted),
                    (1, 1, "THIS YEAR", format!("{p_yr}"), "pages", yr_sub.as_str(), pal.muted),
                ];
                for (ci, ri, lbl, val, unit, sub, sub_col) in cells {
                    let cx = mx + pad + ci * (cw_m as i32 + g_gap);
                    let cy = gy0 + ri * (ch_m as i32 + g_gap);
                    fill_rounded_rect(buffer, buf_w, buf_h, cx, cy, cw_m, ch_m, 8.0, pal.card_inner);
                    stroke_rounded_rect(buffer, buf_w, buf_h, cx, cy, cw_m, ch_m, 8.0, pal.border);
                    draw_text(buffer, buf_w, buf_h, cx + 10, cy + 8, lbl, tiny_sz, pal.muted, true);
                    let vw = draw_text_styled_clipped(buffer, buf_w, buf_h, cx + 10, cy + 23, cx + cw_m as i32 - 38, &val, mono_bold(mom_val_sz), if ci == 1 && ri == 1 { pal.accent } else { pal.fg });
                    draw_text(buffer, buf_w, buf_h, vw + 5, cy + 30, unit, tiny_sz, pal.muted, false);
                    draw_text(buffer, buf_w, buf_h, cx + 10, cy + 49, sub, tiny_sz, sub_col, false);
                }
            }
        }

        // =====================================================================
        // RIGHT COLUMN CARD 4: FINISHED BOOKS & GOAL TRACKER
        // =====================================================================
        let (bx, by, bw, bh) = lay.books_rect;
        if by + bh as i32 > clip_top && by < clip_bot {
            fill_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, card_rad, pal.card);
            stroke_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, card_rad, pal.border);
            let pad = (14.0 * s).round() as i32;
            fill_rounded_rect(buffer, buf_w, buf_h, bx + pad, by + (15.0 * s).round() as i32, 6, 6, 3.0, pal.bookmark);
            let yr_prefix = format!("{y:04}-");
            let yr_cnt = self.vault_data.finished_epubs.iter().filter(|b| b.finish_date.starts_with(&yr_prefix)).count();
            let b_hdr = format!("{y} FINISHED BOOKS");
            let b_end = draw_text(buffer, buf_w, buf_h, bx + pad + 11, by + (11.0 * s).round() as i32, &b_hdr, hdr_sz, pal.fg, true);
            let cnt_p = format!("{yr_cnt} finished");
            let cpw = (measure_text(&cnt_p, tiny_sz, true) + 14.0 * s).round() as u32;
            if b_end + 8 + cpw as i32 + (58.0 * s).round() as i32 <= bx + bw as i32 {
                fill_rounded_rect(buffer, buf_w, buf_h, b_end + 8, by + (9.0 * s).round() as i32, cpw, (21.0 * s).round() as u32, 10.5, pal.accent_soft);
                draw_centered_label(buffer, buf_w, buf_h, b_end + 8, by + (9.0 * s).round() as i32, cpw, (21.0 * s).round() as u32, &cnt_p, tiny_sz, pal.accent, true);
            }

            if let Some(cb) = lay.hits.iter().find(|h| h.hit == HomeHit::ToggleCollapse(7)) {
                draw_centered_label(buffer, buf_w, buf_h, cb.x, cb.y, cb.w, cb.h, if self.home_collapsed[7] { "+" } else { "v" }, small_sz, pal.muted, true);
            }
            if !self.home_collapsed[7] {
                if let Some(cal_b) = lay.hits.iter().find(|h| h.hit == HomeHit::BooksCalendarToggle && h.y < by + 35) {
                    let act = matches!(self.home_books_mode, BooksDrillMode::CalendarMonths(_));
                    if act {
                        fill_rounded_rect(buffer, buf_w, buf_h, cal_b.x, cal_b.y, cal_b.w, cal_b.h, 5.0, pal.accent_soft);
                    }
                    draw_icon(buffer, buf_w, buf_h, UiIcon::Grid, cal_b.x + 4, cal_b.y + 4, (13.0 * s).round() as u32, if act { pal.accent } else { pal.muted });
                }
                if let Some(lb) = lay.hits.iter().find(|h| h.hit == HomeHit::MarkCurrentEpubFinished) {
                    fill_rounded_rect(buffer, buf_w, buf_h, lb.x, lb.y, lb.w, lb.h, 7.0, pal.accent);
                    draw_centered_label(buffer, buf_w, buf_h, lb.x, lb.y, lb.w, lb.h, "+ Log Book", small_sz, 0x00FFFFFF, true);
                }

                match self.home_books_mode {
                    BooksDrillMode::Default | BooksDrillMode::MonthFiltered(_, _) => {
                        if let BooksDrillMode::MonthFiltered(fy, fm) = self.home_books_mode {
                            if let Some(bb) = lay.hits.iter().find(|h| h.hit == HomeHit::BooksBackDefault) {
                                fill_rounded_rect(buffer, buf_w, buf_h, bb.x, bb.y, bb.w, bb.h, 6.0, pal.card_inner);
                                stroke_rounded_rect(buffer, buf_w, buf_h, bb.x, bb.y, bb.w, bb.h, 6.0, pal.border);
                                draw_centered_label(buffer, buf_w, buf_h, bb.x, bb.y, bb.w, bb.h, "<- Back", tiny_sz, pal.accent, true);
                            }
                            draw_text(buffer, buf_w, buf_h, bx + (200.0 * s).round() as i32, by + (45.0 * s).round() as i32, &format!("{} {}", month_short(fm), fy), small_sz, pal.bookmark, true);
                        }

                        // Yearly Target Progress Bar (dynamically positioned so label never collides)
                        let tgt_y = by + (72.0 * s).round() as i32;
                        let goal_lbl = "Yearly Target Goal:";
                        let goal_end = draw_text(buffer, buf_w, buf_h, bx + pad, tgt_y + 2, goal_lbl, tiny_sz, pal.muted, false);
                        let tgt = self.vault_data.yearly_book_target.max(1);
                        let pct = ((yr_cnt as f32 / tgt as f32) * 100.0).min(100.0).round() as u32;
                        let stat_txt = format!("{yr_cnt}/{tgt} ({pct}%)");
                        let stat_w = measure_text(&stat_txt, tiny_sz, true).round() as i32;
                        let bar_x = goal_end + (8.0 * s).round() as i32;
                        let right_btns_w = (58.0 * s).round() as i32;
                        let bar_right = bx + bw as i32 - pad - right_btns_w - stat_w - (8.0 * s).round() as i32;
                        let bar_w = (bar_right - bar_x).max(36) as u32;
                        fill_rounded_rect(buffer, buf_w, buf_h, bar_x, tgt_y + 5, bar_w, 6, 3.0, pal.card_inner);
                        stroke_rounded_rect(buffer, buf_w, buf_h, bar_x, tgt_y + 5, bar_w, 6, 3.0, pal.border);
                        let fw = ((bar_w as f32) * (yr_cnt as f32 / tgt as f32).clamp(0.0, 1.0)).round() as u32;
                        if fw > 0 {
                            fill_rounded_rect(buffer, buf_w, buf_h, bar_x, tgt_y + 5, fw, 6, 3.0, pal.bookmark);
                        }
                        draw_text(buffer, buf_w, buf_h, bar_x + bar_w as i32 + 7, tgt_y + 2, &stat_txt, tiny_sz, pal.fg, true);
                        for (hit, lbl) in [(HomeHit::TargetDelta(-1), "-"), (HomeHit::TargetDelta(1), "+")] {
                            if let Some(tb) = lay.hits.iter().find(|h| h.hit == hit) {
                                fill_rounded_rect(buffer, buf_w, buf_h, tb.x, tb.y, tb.w, tb.h, 4.0, pal.card_inner);
                                stroke_rounded_rect(buffer, buf_w, buf_h, tb.x, tb.y, tb.w, tb.h, 4.0, pal.border);
                                draw_centered_label(buffer, buf_w, buf_h, tb.x, tb.y, tb.w, tb.h, lbl, tiny_sz, pal.fg, true);
                            }
                        }

                        // Filtered or Full Scrollable Book List / Centered Empty State
                        let filtered: Vec<&FinishedEpub> = match self.home_books_mode {
                            BooksDrillMode::MonthFiltered(fy, fm) => {
                                let pfx = format!("{fy:04}-{fm:02}-");
                                self.vault_data.finished_epubs.iter().filter(|b| b.finish_date.starts_with(&pfx)).collect()
                            }
                            _ => self.vault_data.finished_epubs.iter().collect(),
                        };
                        let list_y = by + (98.0 * s).round() as i32;
                        let list_h = bh.saturating_sub((140.0 * s).round() as u32);
                        let row_h = (56.0 * s).round() as i32;
                        let mut ry = list_y - self.home_books_scroll.max(0.0) as i32;
                        for bk in &filtered {
                            if ry >= list_y && ry + row_h - 6 <= list_y + list_h as i32 {
                                let rw = bw.saturating_sub((pad * 2 + 8) as u32);
                                fill_rounded_rect(buffer, buf_w, buf_h, bx + pad, ry, rw, (row_h - 6) as u32, 8.0, pal.card_inner);
                                stroke_rounded_rect(buffer, buf_w, buf_h, bx + pad, ry, rw, (row_h - 6) as u32, 8.0, pal.border);
                                let tr_t = truncate_ellipsis(&bk.title, (rw as f32 - 102.0 * s).max(60.0), small_sz, true);
                                draw_shaped_text_clipped(buffer, buf_w, buf_h, bx + pad + 10, ry + 7, bx + pad + rw as i32 - 86, list_y, list_y + list_h as i32, &tr_t, small_sz, pal.fg, false);
                                let meta = format!("{} • {}", bk.author, bk.genre);
                                let tr_m = truncate_ellipsis(&meta, (rw as f32 - 134.0 * s).max(60.0), tiny_sz, false);
                                draw_shaped_text_clipped(buffer, buf_w, buf_h, bx + pad + 10, ry + 27, bx + pad + rw as i32 - (118.0 * s).round() as i32, list_y, list_y + list_h as i32, &tr_m, tiny_sz, pal.muted, false);

                                // 5 Gold Star Rating + Finish Date (& Time) on right
                                for si in 0..5u8 {
                                    let sx = bx + pad + rw as i32 - 78 + (si as i32 * 14);
                                    let filled = si < bk.rating;
                                    draw_star_icon(
                                        buffer,
                                        buf_w,
                                        buf_h,
                                        sx,
                                        ry + 8,
                                        11,
                                        if filled { Some(pal.bookmark) } else { None },
                                        if filled { 0x00D9_7706 } else { pal.border },
                                    );
                                }
                                let dt = if bk.finish_time.trim().is_empty() {
                                    format_pretty_date(&bk.finish_date)
                                } else {
                                    format!("{} • {}", format_pretty_date(&bk.finish_date), bk.finish_time)
                                };
                                let dtw = measure_text(&dt, tiny_sz, false);
                                draw_text(buffer, buf_w, buf_h, bx + pad + rw as i32 - 10 - dtw.round() as i32, ry + 27, &dt, tiny_sz, pal.muted, false);
                            }
                            ry += row_h;
                        }
                        if filtered.is_empty() {
                            let mid_y = list_y + (list_h as i32 / 2) - (26.0 * s).round() as i32;
                            draw_icon(buffer, buf_w, buf_h, UiIcon::Document, bx + (bw as i32 / 2) - (11.0 * s).round() as i32, mid_y, (22.0 * s).round() as u32, pal.border);
                            let e1 = "No finished books in this view yet.";
                            let e2 = "Click '+ Log Book' to add one.";
                            let w1 = measure_text(e1, small_sz, false);
                            let w2 = measure_text(e2, tiny_sz, false);
                            draw_text(buffer, buf_w, buf_h, bx + ((bw as f32 - w1) * 0.5).round() as i32, mid_y + (28.0 * s).round() as i32, e1, small_sz, pal.muted, false);
                            draw_text(buffer, buf_w, buf_h, bx + ((bw as f32 - w2) * 0.5).round() as i32, mid_y + (46.0 * s).round() as i32, e2, tiny_sz, pal.muted, false);
                        }
                        draw_scrollbar(buffer, buf_w, buf_h, bx, list_y, bw - 6, list_h, self.home_books_scroll, (filtered.len() as i32 * row_h) as f32, pal.border);

                        let fy_b = by + bh as i32 - (32.0 * s).round() as i32;
                        let r_end = draw_text(buffer, buf_w, buf_h, bx + pad, fy_b, "Rating scale:", tiny_sz, pal.muted, false);
                        draw_icon(buffer, buf_w, buf_h, UiIcon::Star, r_end + 4, fy_b + 1, 10, pal.bookmark);
                        draw_text(buffer, buf_w, buf_h, r_end + 17, fy_b, "1 to 5", tiny_sz, pal.muted, false);
                        let link = "Show 12-Month Calendar Grid ->";
                        let lw = measure_text(link, tiny_sz, true);
                        draw_text(buffer, buf_w, buf_h, bx + bw as i32 - pad - lw.round() as i32, fy_b, link, tiny_sz, pal.accent, true);
                    }
                    BooksDrillMode::CalendarMonths(yr) => {
                        if let Some(bb) = lay.hits.iter().find(|h| h.hit == HomeHit::BooksBackDefault) {
                            fill_rounded_rect(buffer, buf_w, buf_h, bb.x, bb.y, bb.w, bb.h, 6.0, pal.card_inner);
                            stroke_rounded_rect(buffer, buf_w, buf_h, bb.x, bb.y, bb.w, bb.h, 6.0, pal.border);
                            draw_centered_label(buffer, buf_w, buf_h, bb.x, bb.y, bb.w, bb.h, "<- Back", tiny_sz, pal.accent, true);
                        }
                        draw_text(buffer, buf_w, buf_h, bx + pad, by + (76.0 * s).round() as i32, &format!("{yr} Books Completed"), small_sz, pal.fg, true);
                        for (delta, lbl) in [(-1i8, "<"), (1i8, ">")] {
                            if let Some(yb) = lay.hits.iter().find(|h| h.hit == HomeHit::BooksYearDelta(delta)) {
                                fill_rounded_rect(buffer, buf_w, buf_h, yb.x, yb.y, yb.w, yb.h, 5.0, pal.card_inner);
                                stroke_rounded_rect(buffer, buf_w, buf_h, yb.x, yb.y, yb.w, yb.h, 5.0, pal.border);
                                draw_centered_label(buffer, buf_w, buf_h, yb.x, yb.y, yb.w, yb.h, lbl, small_sz, pal.fg, true);
                            }
                        }
                        for mo in 1u8..=12 {
                            if let Some(mb) = lay.hits.iter().find(|h| h.hit == HomeHit::BooksSelectMonth(mo)) {
                                let cnt = self.card_count_for_month(3, yr, mo);
                                fill_rounded_rect(buffer, buf_w, buf_h, mb.x, mb.y, mb.w, mb.h, 7.0, if cnt > 0 { pal.bookmark_soft } else { pal.card_inner });
                                stroke_rounded_rect(buffer, buf_w, buf_h, mb.x, mb.y, mb.w, mb.h, 7.0, if cnt > 0 { pal.bookmark } else { pal.border });
                                draw_text(buffer, buf_w, buf_h, mb.x + 8, mb.y + 6, month_short(mo), tiny_sz, if cnt > 0 { pal.bookmark } else { pal.muted }, true);
                                draw_text(buffer, buf_w, buf_h, mb.x + 8, mb.y + 23, &format!("{cnt} books"), tiny_sz, pal.fg, cnt > 0);
                            }
                        }
                    }
                }
                let res_act = self.home_drag_resize == Some(3)
                    || self.hovered_widget == Some(UiHit::Home(HomeHit::ResizeCard(3)));
                draw_resize_grip(buffer, buf_w, buf_h, bx, by + bh as i32 - (12.0 * s).round() as i32, bw, (12.0 * s).round() as u32, res_act, &pal);
            }
        }

        // Page-level vertical scrollbar
        draw_scrollbar(buffer, buf_w, buf_h, 0, clip_top, buf_w, avail_h, self.home_page_scroll, lay.content_total_h as f32, pal.border);
    }

    pub(super) fn hit_test_today_page(
        &self,
        mx: f64,
        my: f64,
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) -> Option<HomeHit> {
        if my < top_bars_h as f64 || my >= (buf_h.saturating_sub(status_bar_h)) as f64 {
            return None;
        }
        let lay = self.layout_today_page(buf_w, buf_h, top_bars_h, status_bar_h, sf);
        for h in lay.hits.iter().rev() {
            if matches!(
                h.hit,
                HomeHit::TodoScrollArea
                    | HomeHit::ScratchScrollArea
                    | HomeHit::DiaryScrollArea
                    | HomeHit::BooksScrollArea
                    | HomeHit::PageScrollArea
            ) {
                continue;
            }
            if pt_in(mx, my, h.x, h.y, h.w, h.h) {
                return Some(h.hit);
            }
        }
        for h in lay.hits.iter().rev() {
            if pt_in(mx, my, h.x, h.y, h.w, h.h) {
                return Some(h.hit);
            }
        }
        Some(HomeHit::PageScrollArea)
    }

    pub(super) fn handle_today_click(&mut self, hit: HomeHit) {
        let (y, m, d, _, _) = now_civil(self.vault_data.prayer.tz_offset_min);
        let today = format_ymd(y, m, d);
        match hit {
            HomeHit::PrayerSettings => {
                let countries = unique_countries();
                let c_idx = countries.iter().position(|c| c.eq_ignore_ascii_case(&self.vault_data.prayer.country)).unwrap_or(0);
                let cities = cities_for_country(countries[c_idx]);
                let ci_idx = cities.iter().position(|p| p.city.eq_ignore_ascii_case(&self.vault_data.prayer.city)).unwrap_or(0);
                self.prayer_modal = Some(PrayerSettingsModal {
                    country_idx: c_idx,
                    city_idx: ci_idx,
                    mazhab: self.vault_data.prayer.mazhab,
                    method: self.vault_data.prayer.method,
                });
            }
            HomeHit::WaterDelta(delta) => {
                let cur = *self.vault_data.water_cups.get(&today).unwrap_or(&0) as i32;
                let next = (cur + delta as i32).clamp(0, 24) as u8;
                self.vault_data.water_cups.insert(today, next);
                self.save_vault();
            }
            HomeHit::WaterReset => {
                self.vault_data.water_cups.insert(today, 0);
                self.save_vault();
            }
            HomeHit::TodoInput => self.home_focus = HomeFocusField::TodoInput,
            HomeHit::TodoAdd => {
                let txt = self.home_todo_input.trim().to_string();
                if !txt.is_empty() {
                    let id = self.vault_data.todos.iter().map(|t| t.id).max().unwrap_or(0) + 1;
                    let (_, _, _, hr, mn) = now_civil(self.vault_data.prayer.tz_offset_min);
                    self.vault_data.todos.insert(
                        0,
                        TodoItem {
                            id,
                            text: txt,
                            done: false,
                            date: today,
                            tag: format!("{hr:02}:{mn:02}"),
                        },
                    );
                    self.home_todo_input.clear();
                    self.save_vault();
                }
                self.home_focus = HomeFocusField::TodoInput;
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
            HomeHit::Scratchpad => self.home_focus = HomeFocusField::Scratchpad,
            HomeHit::ScratchpadClear => {
                self.vault_data.scratchpad.clear();
                self.vault_data.scratchpad_history.insert(today, String::new());
                self.save_vault();
            }
            HomeHit::DiaryInput => self.home_focus = HomeFocusField::DiaryInput,
            HomeHit::DiaryTag(idx) => {
                let tag = match idx {
                    0 => "#DeepWork",
                    1 => "#EPUB",
                    _ => "#Idea",
                };
                if !self.home_diary_input.is_empty() && !self.home_diary_input.ends_with(' ') {
                    self.home_diary_input.push(' ');
                }
                self.home_diary_input.push_str(tag);
                self.home_diary_input.push(' ');
                self.home_focus = HomeFocusField::DiaryInput;
            }
            HomeHit::DiaryClear => {
                self.home_diary_input.clear();
            }
            HomeHit::DiarySave => {
                let txt = self.home_diary_input.trim().to_string();
                if !txt.is_empty() {
                    let (_, _, _, hr, mn) = now_civil(self.vault_data.prayer.tz_offset_min);
                    self.vault_data.diary.insert(
                        0,
                        DiaryEntry {
                            date: today,
                            time: format!("{hr:02}:{mn:02}"),
                            text: txt,
                        },
                    );
                    self.home_diary_input.clear();
                    self.save_vault();
                    self.status_notice = Some("Saved entry to Work Diary logbook".to_string());
                }
            }
            HomeHit::TargetDelta(delta) => {
                let next = (self.vault_data.yearly_book_target as i32 + delta as i32).clamp(1, 200) as u32;
                self.vault_data.yearly_book_target = next;
                self.save_vault();
            }
            HomeHit::MarkCurrentEpubFinished => self.open_mark_finished_modal(),
            HomeHit::BooksCalendarToggle => {
                self.home_books_mode = match self.home_books_mode {
                    BooksDrillMode::CalendarMonths(_) => BooksDrillMode::Default,
                    _ => BooksDrillMode::CalendarMonths(y),
                };
            }
            HomeHit::BooksYearDelta(delta) => {
                if let BooksDrillMode::CalendarMonths(cur_y) = self.home_books_mode {
                    let min_y = self.earliest_year_for_card(3, y);
                    let next_y = (cur_y + delta as i32).clamp(min_y, y);
                    self.home_books_mode = BooksDrillMode::CalendarMonths(next_y);
                }
            }
            HomeHit::BooksSelectMonth(mo) => {
                if let BooksDrillMode::CalendarMonths(cur_y) = self.home_books_mode {
                    self.home_books_mode = BooksDrillMode::MonthFiltered(cur_y, mo);
                    self.home_books_scroll = 0.0;
                }
            }
            HomeHit::BooksBackDefault => {
                self.home_books_mode = BooksDrillMode::Default;
                self.home_books_scroll = 0.0;
            }
            HomeHit::TimerMode(mode) => {
                self.pomodoro_mode = mode;
                self.pomodoro_running = false;
                self.pomodoro_remaining_secs = match mode {
                    PomodoroMode::Focus => 25 * 60,
                    PomodoroMode::ShortBreak => 5 * 60,
                    PomodoroMode::LongBreak => 15 * 60,
                };
            }
            HomeHit::TimerStartPause => {
                self.pomodoro_running = !self.pomodoro_running;
                self.pomodoro_last_tick = std::time::Instant::now();
            }
            HomeHit::TimerReset => {
                self.pomodoro_running = false;
                self.pomodoro_remaining_secs = match self.pomodoro_mode {
                    PomodoroMode::Focus => 25 * 60,
                    PomodoroMode::ShortBreak => 5 * 60,
                    PomodoroMode::LongBreak => 15 * 60,
                };
            }
            HomeHit::TimerSkip => {
                self.pomodoro_running = false;
                self.pomodoro_mode = match self.pomodoro_mode {
                    PomodoroMode::Focus => PomodoroMode::ShortBreak,
                    PomodoroMode::ShortBreak | PomodoroMode::LongBreak => PomodoroMode::Focus,
                };
                self.pomodoro_remaining_secs = match self.pomodoro_mode {
                    PomodoroMode::Focus => 25 * 60,
                    PomodoroMode::ShortBreak => 5 * 60,
                    PomodoroMode::LongBreak => 15 * 60,
                };
            }
            HomeHit::TimerMuteToggle => {
                self.pomodoro_muted = !self.pomodoro_muted;
            }
            HomeHit::ToggleCollapse(idx) => {
                if let Some(slot) = self.home_collapsed.get_mut(idx as usize) {
                    *slot = !*slot;
                }
            }
            HomeHit::ResizeCard(idx) => {
                self.home_drag_resize = Some(idx);
            }
            HomeHit::CardCalendarBtn(c) => {
                let ci = (c as usize).min(2);
                self.home_card_modes[ci] = match self.home_card_modes[ci] {
                    CardDrillMode::CalendarMonths(_) | CardDrillMode::CalendarDays(_, _) | CardDrillMode::DayEntries(_) => CardDrillMode::Default,
                    _ => CardDrillMode::CalendarMonths(y),
                };
            }
            HomeHit::CardFinderBtn(c) => {
                let ci = (c as usize).min(2);
                self.home_card_modes[ci] = if matches!(self.home_card_modes[ci], CardDrillMode::Finder) {
                    CardDrillMode::Default
                } else {
                    self.home_focus = HomeFocusField::Finder(c);
                    CardDrillMode::Finder
                };
            }
            HomeHit::CardBackBtn(c) => {
                let ci = (c as usize).min(2);
                self.home_card_modes[ci] = match &self.home_card_modes[ci] {
                    CardDrillMode::DayEntries(ymd) => {
                        if let Some((ey, em, _)) = parse_ymd(ymd) {
                            CardDrillMode::CalendarDays(ey, em)
                        } else {
                            CardDrillMode::Default
                        }
                    }
                    CardDrillMode::CalendarDays(ey, _) => CardDrillMode::CalendarMonths(*ey),
                    _ => CardDrillMode::Default,
                };
            }
            HomeHit::CardYearDelta(c, delta) => {
                let ci = (c as usize).min(2);
                if let CardDrillMode::CalendarMonths(cur_y) = self.home_card_modes[ci] {
                    let min_y = self.earliest_year_for_card(c, y);
                    self.home_card_modes[ci] = CardDrillMode::CalendarMonths((cur_y + delta as i32).clamp(min_y, y));
                }
            }
            HomeHit::CardSelectMonth(c, mo) => {
                let ci = (c as usize).min(2);
                if let CardDrillMode::CalendarMonths(cur_y) = self.home_card_modes[ci] {
                    self.home_card_modes[ci] = CardDrillMode::CalendarDays(cur_y, mo);
                }
            }
            HomeHit::CardSelectDay(c, day) => {
                let ci = (c as usize).min(2);
                if let CardDrillMode::CalendarDays(cur_y, mo) = self.home_card_modes[ci] {
                    self.home_card_modes[ci] = CardDrillMode::DayEntries(format_ymd(cur_y, mo, day));
                }
            }
            HomeHit::CardFinderInput(c) => {
                self.home_focus = HomeFocusField::Finder(c);
            }
            HomeHit::CardFinderPickDate(c, r) => {
                let results = self.finder_results(c);
                if let Some((d, _)) = results.get(r) {
                    self.home_card_modes[(c as usize).min(2)] = CardDrillMode::DayEntries(d.clone());
                }
            }
            HomeHit::TodoScrollArea
            | HomeHit::ScratchScrollArea
            | HomeHit::DiaryScrollArea
            | HomeHit::BooksScrollArea
            | HomeHit::PageScrollArea => {}
        }
        self.request_redraw();
    }

    pub(super) fn handle_today_wheel(&mut self, mx: f64, my: f64, delta_y: f32, win_w: u32, win_h: u32, top_bars_h: u32, status_bar_h: u32, sf: f64) -> bool {
        let step = -delta_y * 32.0;
        match self.hit_test_today_page(mx, my, win_w, win_h, top_bars_h, status_bar_h, sf) {
            Some(HomeHit::TodoScrollArea) | Some(HomeHit::TodoToggle(_)) => {
                self.home_todo_scroll = (self.home_todo_scroll + step).max(0.0);
            }
            Some(HomeHit::ScratchScrollArea) | Some(HomeHit::Scratchpad) => {
                self.home_scratch_scroll = (self.home_scratch_scroll + step).max(0.0);
            }
            Some(HomeHit::DiaryScrollArea) | Some(HomeHit::DiaryInput) => {
                self.home_diary_scroll = (self.home_diary_scroll + step).max(0.0);
            }
            Some(HomeHit::BooksScrollArea) => {
                self.home_books_scroll = (self.home_books_scroll + step).max(0.0);
            }
            _ => {
                let lay = self.layout_today_page(win_w, win_h, top_bars_h, status_bar_h, sf);
                let avail_h = win_h.saturating_sub(top_bars_h + status_bar_h) as f32;
                let max_scroll = (lay.content_total_h as f32 - avail_h).max(0.0);
                self.home_page_scroll = (self.home_page_scroll + step).clamp(0.0, max_scroll);
            }
        }
        self.request_redraw();
        true
    }

    pub(super) fn handle_today_key(&mut self, event: &winit::event::KeyEvent) -> bool {
        use winit::keyboard::{Key, NamedKey};
        if self.home_focus == HomeFocusField::None {
            return false;
        }
        if event.state != winit::event::ElementState::Pressed {
            return true;
        }
        let (y, m, d, _, _) = now_civil(self.vault_data.prayer.tz_offset_min);
        let today = format_ymd(y, m, d);

        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                self.home_focus = HomeFocusField::None;
                self.request_redraw();
                return true;
            }
            Key::Named(NamedKey::Backspace) => {
                match self.home_focus {
                    HomeFocusField::TodoInput => { self.home_todo_input.pop(); }
                    HomeFocusField::Scratchpad => {
                        self.vault_data.scratchpad.pop();
                        self.vault_data.scratchpad_history.insert(today, self.vault_data.scratchpad.clone());
                        self.save_vault();
                    }
                    HomeFocusField::DiaryInput => { self.home_diary_input.pop(); }
                    HomeFocusField::Finder(c) => { self.home_finder_queries[(c as usize).min(2)].pop(); }
                    HomeFocusField::None => {}
                }
                self.request_redraw();
                return true;
            }
            Key::Named(NamedKey::Enter) => {
                match self.home_focus {
                    HomeFocusField::TodoInput => self.handle_today_click(HomeHit::TodoAdd),
                    HomeFocusField::Scratchpad => {
                        self.vault_data.scratchpad.push('\n');
                        self.vault_data.scratchpad_history.insert(today, self.vault_data.scratchpad.clone());
                        self.save_vault();
                        self.request_redraw();
                    }
                    HomeFocusField::DiaryInput => {
                        self.home_diary_input.push('\n');
                        self.request_redraw();
                    }
                    HomeFocusField::Finder(_) | HomeFocusField::None => {}
                }
                return true;
            }
            _ => {
                if let Some(txt) = &event.text {
                    let clean: String = txt.chars().filter(|c| !c.is_control()).collect();
                    if !clean.is_empty() {
                        match self.home_focus {
                            HomeFocusField::TodoInput => self.home_todo_input.push_str(&clean),
                            HomeFocusField::Scratchpad => {
                                self.vault_data.scratchpad.push_str(&clean);
                                self.vault_data.scratchpad_history.insert(today, self.vault_data.scratchpad.clone());
                                self.save_vault();
                            }
                            HomeFocusField::DiaryInput => self.home_diary_input.push_str(&clean),
                            HomeFocusField::Finder(c) => self.home_finder_queries[(c as usize).min(2)].push_str(&clean),
                            HomeFocusField::None => {}
                        }
                        self.request_redraw();
                    }
                }
                return true;
            }
        }
    }

    // --- Prayer Location & Mazhab Modal ---

    fn layout_prayer_modal(&self, buf_w: u32, buf_h: u32, sf: f64) -> ((i32, i32, u32, u32), Vec<(i32, i32, u32, u32, PrayerModalHit)>) {
        let s = sf as f32;
        let mw = ((470.0 * s).round() as u32).min(buf_w.saturating_sub(32));
        let mh = (300.0 * s).round() as u32;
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

        let btn_y = my + mh as i32 - pad - (30.0 * s).round() as i32;
        hits.push((mx + pad, btn_y, (90.0 * s).round() as u32, (30.0 * s).round() as u32, PrayerModalHit::Close));
        hits.push((right_edge - (100.0 * s).round() as i32, btn_y, (100.0 * s).round() as u32, (30.0 * s).round() as u32, PrayerModalHit::Save));

        ((mx, my, mw, mh), hits)
    }

    pub(super) fn draw_prayer_modal(&self, buffer: &mut [u32], buf_w: u32, buf_h: u32, sf: f64) {
        let Some(ref pm) = self.prayer_modal else {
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
            if pt_in(mx, my, x, y, w, h) { Some(hit) } else { None }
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

    // --- Mark Finished Book Modal (with 1-5 Star Rating) ---

    fn layout_mark_finished_modal(&self, buf_w: u32, buf_h: u32, sf: f64) -> ((i32, i32, u32, u32), Vec<(i32, i32, u32, u32, MarkFinishedHit)>) {
        let s = sf as f32;
        let mw = ((400.0 * s).round() as u32).min(buf_w.saturating_sub(32));
        let mh = (224.0 * s).round() as u32;
        let mx = ((buf_w.saturating_sub(mw)) / 2) as i32;
        let my = ((buf_h.saturating_sub(mh)) / 2) as i32;
        let pad = (20.0 * s).round() as i32;
        let fy = my + (90.0 * s).round() as i32;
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
        let scrim_rgb = (theme.modal_scrim.0 << 16) | (theme.modal_scrim.1 << 8) | theme.modal_scrim.2;
        fill_rounded_rect_alpha(buffer, buf_w, buf_h, 0, 0, buf_w, buf_h, 0.0, scrim_rgb, theme.modal_scrim.3);
        let ((mx, my, mw, mh), hits) = self.layout_mark_finished_modal(buf_w, buf_h, sf);
        fill_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, 12.0, theme.surface_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, 12.0, theme.border_subtle);

        let pad = (20.0 * s).round() as i32;
        let sub_sz = (11.5 * s).clamp(10.0, 20.0);
        draw_text(buffer, buf_w, buf_h, mx + pad, my + (18.0 * s).round() as i32, "Log Finished Book", (15.0 * s).clamp(12.0, 24.0), theme.text_primary, true);
        draw_text_clipped(buffer, buf_w, buf_h, mx + pad, my + (44.0 * s).round() as i32, mx + mw as i32 - pad, &format!("{} ({}p)", mf.title, mf.pages), sub_sz, theme.text_muted, false);
        draw_text(buffer, buf_w, buf_h, mx + pad, my + (70.0 * s).round() as i32, "Genre:", sub_sz, theme.text_muted, false);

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
                    let lw = measure_text("Save Book", sub_sz, true);
                    draw_text_vcenter(buffer, buf_w, buf_h, rx + ((rw as f32 - lw) * 0.5).round() as i32, ry, rh, rx + rw as i32, "Save Book", sub_sz, theme.text_on_accent, true);
                }
            }
        }
        // Star rating preview
        let sy = my + (132.0 * s).round() as i32;
        draw_text(buffer, buf_w, buf_h, mx + pad, sy, "Rating (1-5 keys):", sub_sz, theme.text_muted, false);
        for si in 0..5u8 {
            let filled = si < mf.rating;
            draw_star_icon(
                buffer,
                buf_w,
                buf_h,
                mx + pad + (120.0 * s).round() as i32 + (si as i32 * 18),
                sy,
                14,
                if filled { Some(0x00F59E0B) } else { None },
                if filled { 0x00D97706 } else { theme.border_subtle },
            );
        }
    }

    pub(super) fn hit_test_mark_finished_modal(&self, mx: f64, my: f64, buf_w: u32, buf_h: u32, sf: f64) -> Option<MarkFinishedHit> {
        if self.mark_finished_modal.is_none() {
            return None;
        }
        let (_, hits) = self.layout_mark_finished_modal(buf_w, buf_h, sf);
        hits.into_iter().find_map(|(x, y, w, h, hit)| {
            if pt_in(mx, my, x, y, w, h) { Some(hit) } else { None }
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
                    let (y, m, d, hr, mn) = now_civil(self.vault_data.prayer.tz_offset_min);
                    self.vault_data.finished_epubs.insert(
                        0,
                        FinishedEpub {
                            title: mf.title,
                            author: mf.author,
                            genre: if mf.genre.trim().is_empty() { "General".to_string() } else { mf.genre.trim().to_string() },
                            finish_date: format_ymd(y, m, d),
                            finish_time: format!("{hr:02}:{mn:02}"),
                            pages: mf.pages,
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
                    if let Some(d) = txt.chars().next().and_then(|c| c.to_digit(10)) {
                        if (1..=5).contains(&d) && txt.len() == 1 {
                            mf.rating = d as u8;
                            self.request_redraw();
                            return true;
                        }
                    }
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

fn parse_ymd(s: &str) -> Option<(i32, u8, u8)> {
    let mut parts = s.split('-');
    let y = parts.next()?.parse::<i32>().ok()?;
    let m = parts.next()?.parse::<u8>().ok()?;
    let d = parts.next()?.parse::<u8>().ok()?;
    if (1..=12).contains(&m) && (1..=31).contains(&d) {
        Some((y, m, d))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::PdfEngine;
    use crate::viewer::state::ReadingFilter;
    use std::path::PathBuf;

    fn save_argb_png(buf: &[u32], w: u32, h: u32, path: &std::path::Path) {
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for &px in buf {
            rgba.push(((px >> 16) & 0xFF) as u8);
            rgba.push(((px >> 8) & 0xFF) as u8);
            rgba.push((px & 0xFF) as u8);
            rgba.push(255);
        }
        let img = image::RgbaImage::from_raw(w, h, rgba).expect("valid rgba image");
        img.save(path).expect("save today snapshot png");
    }

    #[test]
    fn snapshot_today_view_light_and_dark() {
        let Ok(out_dir) = std::env::var("MICROPDF_SNAPSHOT_DIR") else {
            return;
        };
        let Ok(engine) = PdfEngine::new() else {
            return;
        };
        let mut app = PdfViewerApp::new(&engine, None).expect("app");
        app.showing_today_tab = true;
        app.vault_unlocked = true;
        app.vault_stealth_hidden = false;
        let (y, m, d, _, _) = now_civil(app.vault_data.prayer.tz_offset_min);
        let today = format_ymd(y, m, d);

        app.vault_data.todos = vec![
            TodoItem { id: 1, text: "Read 35 pages of Clean Architecture EPUB".into(), done: true, date: today.clone(), tag: "09:30".into() },
            TodoItem { id: 2, text: "Annotate Chapter 4 highlights".into(), done: true, date: today.clone(), tag: "11:15".into() },
            TodoItem { id: 3, text: "Review quarterly reading milestones".into(), done: false, date: today.clone(), tag: "High".into() },
            TodoItem { id: 4, text: "Write evening reflection notes in Diary".into(), done: false, date: today.clone(), tag: "Evening".into() },
        ];
        app.vault_data.scratchpad = "• \"Architecture is about the intent of the system, not the framework used.\" (Martin)\n• Check Chapter 7 before tomorrow's synthesis session.".into();
        app.vault_data.water_cups.insert(today.clone(), 5);
        app.vault_data.pomodoro_day = today.clone();
        app.vault_data.pomodoro_mins = 50;
        app.pomodoro_cycles_done = 3;
        app.vault_data.epub_daily_pages.insert(today.clone(), 35);
        app.vault_data.finished_epubs = vec![
            FinishedEpub { title: "Designing Data-Intensive Applications".into(), author: "Martin Kleppmann".into(), genre: "Engineering".into(), finish_date: format!("{y:04}-{m:02}-18"), finish_time: "21:15".into(), pages: 616, rating: 5 },
            FinishedEpub { title: "Clean Architecture".into(), author: "Robert C. Martin".into(), genre: "Software Design".into(), finish_date: format!("{y:04}-{m:02}-04"), finish_time: "18:40".into(), pages: 432, rating: 5 },
            FinishedEpub { title: "A Philosophy of Software Design".into(), author: "John Ousterhout".into(), genre: "Computer Science".into(), finish_date: format!("{y:04}-10-22"), finish_time: "22:05".into(), pages: 190, rating: 5 },
        ];

        let (w, h) = (1280u32, 1100u32);
        let mut buf = vec![0u32; (w * h) as usize];

        app.reading_filter = ReadingFilter::Normal;
        app.home_focus = HomeFocusField::DiaryInput;
        app.render_frame_into_buffer(&mut buf, w, h, 1.0);
        save_argb_png(&buf, w, h, &PathBuf::from(&out_dir).join("today_light_actual.png"));

        app.reading_filter = ReadingFilter::DarkInvert;
        app.home_focus = HomeFocusField::None;
        app.render_frame_into_buffer(&mut buf, w, h, 1.0);
        save_argb_png(&buf, w, h, &PathBuf::from(&out_dir).join("today_dark_actual.png"));
    }
}
