//! Pinned Encrypted `Today` Tab — High-Density 2-Column Productivity & Reading Workspace.
//!
//! Pure CPU-rendered into the `softbuffer` `0x00RRGGBB` pixel slice via `ui_draw.rs`,
//! adapting to all 6 `ReadingFilter` palettes and persisting inside `micropdf_vault.enc`.

use crate::prayer_times::{
    cities_for_country, compute_prayer_times, days_in_month, format_hhmm,
    format_ymd, local_now_civil, local_now_civil_hms, qibla_bearing, unique_countries, weekday_from_ymd,
};
use crate::vault::{
    days_from_civil, parse_ymd_strict, DiaryEntry, FinishedEpub, ScratchNote, TodoItem,
    TodoPriority, TodoRecurrence, TodoSubtask,
};

use super::state::{
    BooksDrillMode, CardColorsModalState, CardDrillMode, HomeFocusField, HomeHit,
    HydrationSettingsModal, MarkFinishedModal, PdfViewerApp, PomodoroMode, PrayerSettingsModal,
    TodoFilterMode, TodoSortMode, UiHit,
};
use super::theme::DashboardPalette;
use super::ui_draw::{
    blend_pixel, draw_icon, draw_star_icon, draw_text_clipped, draw_text_styled_clipped,
    draw_text_vcenter, fill_rounded_rect, fill_rounded_rect_alpha, measure_text,
    measure_text_styled, stroke_rounded_rect, truncate_ellipsis, FontFamily, TextStyle, UiIcon,
};

/// Pure-Rust HSV (`h` in 0..360, `s` in 0..=1, `v` in 0..=1) to `0x00RRGGBB`.
pub(super) fn hsv_to_rgb_u32(h_deg: f32, s: f32, v: f32) -> u32 {
    let h = h_deg.rem_euclid(360.0);
    let s = s.clamp(0.0, 1.0);
    let v = v.clamp(0.0, 1.0);
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r1, g1, b1) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    let r = ((r1 + m) * 255.0).round().clamp(0.0, 255.0) as u32;
    let g = ((g1 + m) * 255.0).round().clamp(0.0, 255.0) as u32;
    let b = ((b1 + m) * 255.0).round().clamp(0.0, 255.0) as u32;
    (r << 16) | (g << 8) | b
}

/// Computes the soft pastel (Light) or subtle dark tint (Dark/Night) background for a Today card.
pub(super) fn today_card_bg_color(tint: Option<(u16, u8)>, base: u32, dark: bool) -> u32 {
    let Some((hue, sat_pct)) = tint else {
        return base;
    };
    let sat = (sat_pct.min(100) as f32) / 100.0;
    if dark {
        hsv_to_rgb_u32(hue as f32, sat * 0.34, 0.22)
    } else {
        hsv_to_rgb_u32(hue as f32, sat * 0.22, 0.99)
    }
}

pub(super) const TODAY_CARD_NAMES: [&str; 9] = [
    "Good Morning",
    "Prayer & Sun",
    "Hydration",
    "Focus Timer",
    "Today's Focus",
    "Scratchpad",
    "Diary",
    "Reading Momentum",
    "Finished Books",
];

#[inline]
#[allow(clippy::too_many_arguments)]
fn fill_rect(buffer: &mut [u32], buf_w: u32, buf_h: u32, x: i32, y: i32, w: u32, h: u32, color: u32) {
    fill_rounded_rect(buffer, buf_w, buf_h, x, y, w, h, 0.0, color);
}

#[inline]
fn put_pixel_alpha(buffer: &mut [u32], buf_w: u32, buf_h: u32, px: i32, py: i32, color: u32, alpha: u8) {
    if px >= 0 && py >= 0 && (px as u32) < buf_w && (py as u32) < buf_h {
        let idx = (py as u32 * buf_w + px as u32) as usize;
        buffer[idx] = blend_pixel(buffer[idx], color, alpha as u32);
    }
}

/// Draws a crisp procedural speaker / muted-speaker icon inside `(x, y, sz, sz)`.
fn draw_speaker_icon(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    x: i32,
    y: i32,
    sz: i32,
    color: u32,
    muted: bool,
) {
    let f = (sz.max(10) as f32) / 14.0;
    // Speaker body (left rectangle)
    let bx = x + (1.5 * f).round() as i32;
    let by = y + (4.5 * f).round() as i32;
    let bw = (2.8 * f).round().max(2.0) as u32;
    let bh = (5.0 * f).round().max(3.0) as u32;
    fill_rect(buffer, buf_w, buf_h, bx, by, bw, bh, color);
    // Speaker cone (trapezoid expanding rightward)
    let cone_x0 = bx + bw as i32;
    let cone_w = (3.5 * f).round().max(2.0) as i32;
    let mid_y = y + sz / 2;
    for dx in 0..cone_w {
        let half_h = ((2.2 + (dx as f32 / cone_w.max(1) as f32) * 3.0) * f).round() as i32;
        fill_rect(
            buffer,
            buf_w,
            buf_h,
            cone_x0 + dx,
            mid_y - half_h,
            1,
            (half_h * 2).max(1) as u32,
            color,
        );
    }
    if muted {
        // Diagonal slash across sound area
        let sx0 = cone_x0 + cone_w + (1.0 * f).round() as i32;
        let sy0 = mid_y - (3.0 * f).round() as i32;
        let span = (5.0 * f).round().max(3.0) as i32;
        for i in 0..span {
            put_pixel_alpha(buffer, buf_w, buf_h, sx0 + i, sy0 + i, color, 240);
            put_pixel_alpha(buffer, buf_w, buf_h, sx0 + i, sy0 + span - 1 - i, color, 240);
        }
    } else {
        // Two small sound wave arcs on the right
        let wx = cone_x0 + cone_w + (1.5 * f).round() as i32;
        for (r, dy_max) in [(2.2 * f, 2.2 * f), (4.2 * f, 3.8 * f)] {
            let steps = 9;
            for si in 0..=steps {
                let ang = -0.85 + (si as f32 / steps as f32) * 1.70;
                let px = wx + (ang.cos() * r).round() as i32 - (1.0 * f).round() as i32;
                let py = mid_y + (ang.sin() * dy_max).round() as i32;
                put_pixel_alpha(buffer, buf_w, buf_h, px, py, color, 230);
            }
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct HomeHitBox {
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    pub(super) hit: HomeHit,
}

#[derive(Clone, Debug)]
pub(super) struct TodayLayout {
    pub(super) hits: Vec<HomeHitBox>,
    content_total_h: u32,
    greeting_rect: (i32, i32, u32, u32),
    prayer_rect: (i32, i32, u32, u32),
    hydration_rect: (i32, i32, u32, u32),
    timer_rect: (i32, i32, u32, u32),
    focus_rect: (i32, i32, u32, u32),
    notes_rect: (i32, i32, u32, u32),
    momentum_rect: (i32, i32, u32, u32),
    books_rect: (i32, i32, u32, u32),
    expanded_rect: Option<(i32, i32, u32, u32)>,
    priority_menu_rect: Option<(i32, i32, u32, u32)>,
    clear_confirm_rect: Option<(i32, i32, u32, u32)>,
}

/// Shared card geometry & theme context passed to split `draw_prod_card_*` helpers (R4).
struct ProdCardCtx {
    cx: i32,
    cy: i32,
    cw: u32,
    ch: u32,
    pad: i32,
    s: f32,
    dark: bool,
    accent_col: u32,
    accent_soft: u32,
    pal: DashboardPalette,
}

impl ProdCardCtx {
    fn contains(&self, hb: &HomeHitBox) -> bool {
        hb.x >= self.cx - 4
            && hb.x < self.cx + self.cw as i32 + 4
            && hb.y >= self.cy - 4
            && hb.y < self.cy + self.ch as i32 + 4
    }
}

pub(super) fn pt_in(px: f64, py: f64, x: i32, y: i32, w: u32, h: u32) -> bool {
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

fn month_upper(m: u8) -> &'static str {
    match m {
        1 => "JAN",
        2 => "FEB",
        3 => "MAR",
        4 => "APR",
        5 => "MAY",
        6 => "JUN",
        7 => "JUL",
        8 => "AUG",
        9 => "SEP",
        10 => "OCT",
        11 => "NOV",
        _ => "DEC",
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

fn format_thousands(n: u32) -> String {
    let s = n.to_string();
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + 3);
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(b as char);
    }
    out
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

/// Wraps `text` while tracking `(line_text, start_char_idx, end_char_idx)` for exact caret & selection rendering.
fn wrap_lines_with_ranges(text: &str, max_w: f32, style: TextStyle) -> Vec<(String, usize, usize)> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0usize;
    let n = chars.len();
    loop {
        let para_start = i;
        while i < n && chars[i] != '\n' {
            i += 1;
        }
        let para_end = i;
        if para_start == para_end {
            out.push((String::new(), para_start, para_end));
        } else {
            let mut line_start = para_start;
            let mut pos = para_start;
            while pos < para_end {
                let mut last_break: Option<usize> = None;
                let mut cur = String::new();
                while pos < para_end {
                    let ch = chars[pos];
                    cur.push(ch);
                    if ch.is_whitespace() {
                        last_break = Some(pos + 1);
                    }
                    if measure_text_styled(&cur, style) > max_w && pos > line_start {
                        if let Some(brk) = last_break {
                            let s: String = chars[line_start..brk].iter().collect();
                            out.push((s, line_start, brk));
                            line_start = brk;
                            pos = brk;
                        } else {
                            let s: String = chars[line_start..pos].iter().collect();
                            out.push((s, line_start, pos));
                            line_start = pos;
                        }
                        break;
                    }
                    pos += 1;
                }
                if pos == para_end {
                    let s: String = chars[line_start..para_end].iter().collect();
                    out.push((s, line_start, para_end));
                }
            }
        }
        if i >= n {
            break;
        }
        i += 1; // skip '\n'
    }
    if out.is_empty() {
        out.push((String::new(), 0, 0));
    }
    out
}

/// Applies inline formatting (`0=Bold **`, `1=Italic *`, `2=Underline __`, `3=Bullet • `)
/// to `buf` at `(cursor, anchor)`, updating `cursor` and `anchor` in place.
pub(super) fn apply_inline_format(
    buf: &mut String,
    cursor: &mut usize,
    anchor: &mut Option<usize>,
    kind: u8,
) {
    let c2b = |s: &str, ci: usize| -> usize {
        s.char_indices().nth(ci).map(|(b, _)| b).unwrap_or(s.len())
    };
    let len = buf.chars().count();
    let cur = (*cursor).min(len);
    let anc = anchor.map(|a| a.min(len));
    let (s0, s1) = match anc {
        Some(a) if a != cur => (a.min(cur), a.max(cur)),
        _ => (cur, cur),
    };

    if kind == 3 {
        // Toggle "• " at the start of every line touched by [s0..=s1]
        let chars: Vec<char> = buf.chars().collect();
        let mut line_starts = Vec::new();
        let mut ls = s0;
        while ls > 0 && chars[ls - 1] != '\n' {
            ls -= 1;
        }
        line_starts.push(ls);
        let mut i = ls;
        while i < s1 && i < chars.len() {
            if chars[i] == '\n' && i + 1 <= chars.len() {
                line_starts.push(i + 1);
            }
            i += 1;
        }
        let all_bulleted = line_starts.iter().all(|&p| {
            p + 1 < chars.len() && chars[p] == '•' && chars[p + 1] == ' '
        });
        let mut delta_total: isize = 0;
        for &p in line_starts.iter().rev() {
            let bp = c2b(buf, p);
            if all_bulleted {
                let bp_end = c2b(buf, p + 2);
                buf.replace_range(bp..bp_end, "");
                delta_total -= 2;
            } else {
                buf.insert_str(bp, "• ");
                delta_total += 2;
            }
        }
        if s0 == s1 {
            *cursor = (cur as isize + delta_total).max(0) as usize;
            *anchor = None;
        } else {
            let first_delta: isize = if all_bulleted { -2 } else { 2 };
            *anchor = Some((s0 as isize + first_delta).max(0) as usize);
            *cursor = (s1 as isize + delta_total).max(0) as usize;
        }
        return;
    }

    let marker = match kind {
        0 => "**",
        1 => "*",
        _ => "__",
    };
    let mlen = marker.chars().count();
    let b0 = c2b(buf, s0);
    let b1 = c2b(buf, s1);
    if s0 == s1 {
        let pair = format!("{marker}{marker}");
        buf.insert_str(b0, &pair);
        *cursor = s0 + mlen;
        *anchor = None;
    } else {
        let selected = buf[b0..b1].to_string();
        if selected.starts_with(marker) && selected.ends_with(marker) && selected.len() >= marker.len() * 2 {
            let inner = &selected[marker.len()..selected.len() - marker.len()];
            let inner_chars = inner.chars().count();
            buf.replace_range(b0..b1, inner);
            *anchor = Some(s0);
            *cursor = s0 + inner_chars;
        } else {
            let wrapped = format!("{marker}{selected}{marker}");
            let wrapped_chars = wrapped.chars().count();
            buf.replace_range(b0..b1, &wrapped);
            *anchor = Some(s0);
            *cursor = s0 + wrapped_chars;
        }
    }
}

/// Inserts a newline in a multiline formatted buffer. If the current line starts
/// with `"• "` and has text after the bullet, continues the bullet list with `"\n• "`.
/// If the current line is an empty `"• "` bullet, clears the bullet prefix instead.
pub(super) fn insert_newline_with_bullet_continue(
    buf: &mut String,
    cursor: &mut usize,
    anchor: &mut Option<usize>,
) {
    let c2b = |s: &str, ci: usize| -> usize {
        s.char_indices().nth(ci).map(|(b, _)| b).unwrap_or(s.len())
    };
    let len = buf.chars().count();
    let c = (*cursor).min(len);
    let (s0, s1) = match (*anchor).map(|a| a.min(len)) {
        Some(a) if a != c => (a.min(c), a.max(c)),
        _ => (c, c),
    };
    if s0 == s1 {
        let chars: Vec<char> = buf.chars().collect();
        let mut ls = s0;
        while ls > 0 && chars[ls - 1] != '\n' {
            ls -= 1;
        }
        if ls + 1 < chars.len() && chars[ls] == '•' && chars[ls + 1] == ' ' {
            // Check if the line only contains "• " (empty bullet item)
            let mut le = s0;
            while le < chars.len() && chars[le] != '\n' {
                le += 1;
            }
            let after_bullet: String = chars[(ls + 2)..le].iter().collect();
            if after_bullet.trim().is_empty() && s0 >= ls + 2 {
                let b_ls = c2b(buf, ls);
                let b_le = c2b(buf, le);
                buf.replace_range(b_ls..b_le, "");
                *cursor = ls;
                *anchor = None;
                return;
            }
            if s0 >= ls + 2 {
                let b0 = c2b(buf, s0);
                buf.insert_str(b0, "\n• ");
                *cursor = s0 + 3;
                *anchor = None;
                return;
            }
        }
    }
    let b0 = c2b(buf, s0);
    let b1 = c2b(buf, s1);
    buf.replace_range(b0..b1, "\n");
    *cursor = s0 + 1;
    *anchor = None;
}

/// Renders a single line with live inline `**bold**`, `*italic*`, and `__underline__` styling
/// while preserving exact character positions (markers are softly dimmed).
#[allow(clippy::too_many_arguments)]
fn draw_formatted_line_clipped(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    x0: i32,
    ty: i32,
    max_x: i32,
    line: &str,
    base_style: TextStyle,
    fg_col: u32,
    muted_col: u32,
) {
    if !line.contains('*') && !line.contains("__") {
        draw_text_styled_clipped(buffer, buf_w, buf_h, x0, ty, max_x, line, base_style, fg_col);
        return;
    }
    let bytes = line.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;
    let mut bold = base_style.bold;
    let mut italic = base_style.italic;
    let mut underline = false;
    let mut seg_start = 0usize;
    let mut x_off = 0.0f32;

    let flush = |buffer: &mut [u32],
                 seg: &str,
                 x_off: &mut f32,
                 b: bool,
                 it: bool,
                 ul: bool,
                 col: u32| {
        if seg.is_empty() {
            return;
        }
        let st = TextStyle { family: base_style.family, size_px: base_style.size_px, bold: b, italic: it };
        let sx = x0 + x_off.round() as i32;
        if sx < max_x {
            draw_text_styled_clipped(buffer, buf_w, buf_h, sx, ty, max_x, seg, st, col);
            let adv = measure_text_styled(seg, base_style);
            if ul {
                let ul_y = ty + (base_style.size_px + 1.0).round() as i32;
                let ul_w = (adv.round() as i32).min((max_x - sx).max(0)).max(0) as u32;
                if ul_w > 0 {
                    fill_rect(buffer, buf_w, buf_h, sx, ul_y, ul_w, 1, col);
                }
            }
            *x_off += adv;
        }
    };

    while i < n {
        if i + 1 < n && bytes[i] == b'*' && bytes[i + 1] == b'*' {
            flush(buffer, &line[seg_start..i], &mut x_off, bold, italic, underline, fg_col);
            flush(buffer, "**", &mut x_off, false, false, false, muted_col);
            bold = !bold;
            i += 2;
            seg_start = i;
        } else if i + 1 < n && bytes[i] == b'_' && bytes[i + 1] == b'_' {
            flush(buffer, &line[seg_start..i], &mut x_off, bold, italic, underline, fg_col);
            flush(buffer, "__", &mut x_off, false, false, false, muted_col);
            underline = !underline;
            i += 2;
            seg_start = i;
        } else if bytes[i] == b'*' {
            flush(buffer, &line[seg_start..i], &mut x_off, bold, italic, underline, fg_col);
            flush(buffer, "*", &mut x_off, false, false, false, muted_col);
            italic = !italic;
            i += 1;
            seg_start = i;
        } else {
            let ch_len = line[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
            i += ch_len;
        }
    }
    flush(buffer, &line[seg_start..n], &mut x_off, bold, italic, underline, fg_col);
}

/// Renders a multiline editable text area with translucent selection highlight and exact caret bar.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_editable_multiline(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    bx: i32,
    by: i32,
    bw: u32,
    bh: u32,
    text: &str,
    placeholder: &str,
    focused: bool,
    cursor: usize,
    anchor: Option<usize>,
    scroll: f32,
    style: TextStyle,
    lh: i32,
    fg_col: u32,
    muted_col: u32,
    caret_col: u32,
    s: f32,
) -> usize {
    let pad_l = (12.0 * s).round() as i32;
    let inner_w = (bw as f32 - 28.0 * s).max(60.0);
    if text.is_empty() && !focused {
        let lines = wrap_lines_styled(placeholder, inner_w, style);
        let mut ty = by + (10.0 * s).round() as i32 - scroll.max(0.0) as i32;
        for line in &lines {
            if ty + lh > by + 4 && ty < by + bh as i32 - 6 {
                draw_text_styled_clipped(buffer, buf_w, buf_h, bx + pad_l, ty, bx + bw as i32 - 14, line, style, muted_col);
            }
            ty += lh;
        }
        return lines.len();
    }

    let lines = wrap_lines_with_ranges(text, inner_w, style);
    let sel_range = if focused {
        anchor.and_then(|a| if a != cursor { Some((a.min(cursor), a.max(cursor))) } else { None })
    } else {
        None
    };

    let mut ty = by + (10.0 * s).round() as i32 - scroll.max(0.0) as i32;
    let mut caret_drawn = false;
    for (idx, (line, c_start, c_end)) in lines.iter().enumerate() {
        let visible = ty + lh > by + 4 && ty < by + bh as i32 - 6;
        if visible {
            if let Some((s0, s1)) = sel_range {
                let ov0 = s0.max(*c_start);
                let ov1 = s1.min(*c_end);
                if ov0 < ov1 {
                    let pre: String = line.chars().take(ov0 - *c_start).collect();
                    let mid: String = line.chars().skip(ov0 - *c_start).take(ov1 - ov0).collect();
                    let x0 = bx + pad_l + measure_text_styled(&pre, style).round() as i32;
                    let w_sel = measure_text_styled(&mid, style).round().max(4.0) as u32;
                    let max_w_clip = (bx + bw as i32 - 12 - x0).max(0) as u32;
                    fill_rounded_rect_alpha(buffer, buf_w, buf_h, x0, ty - 1, w_sel.min(max_w_clip), lh.saturating_sub(1) as u32, 3.0, 0x0025_63EB, 85);
                }
            }
            draw_formatted_line_clipped(buffer, buf_w, buf_h, bx + pad_l, ty, bx + bw as i32 - 14, line, style, fg_col, muted_col);
            let is_last = idx + 1 == lines.len();
            if focused && !caret_drawn && cursor >= *c_start && (cursor < *c_end || (cursor == *c_end && (is_last || lines[idx + 1].1 > *c_end))) {
                let pre: String = line.chars().take(cursor - *c_start).collect();
                let cx_pos = (bx + pad_l + measure_text_styled(&pre, style).round() as i32).min(bx + bw as i32 - 12);
                fill_rect(buffer, buf_w, buf_h, cx_pos, ty, 2, (style.size_px + 2.0).round() as u32, caret_col);
                caret_drawn = true;
            }
        }
        ty += lh;
    }
    lines.len()
}

/// Finds the character offset within `line` whose pixel x position is closest to `rel_x`.
fn nearest_char_in_line(line: &str, rel_x: f32, style: TextStyle) -> usize {
    if rel_x <= 0.0 || line.is_empty() {
        return 0;
    }
    let mut best_idx = 0usize;
    let mut best_dist = rel_x.abs();
    let mut prefix = String::new();
    for (i, ch) in line.chars().enumerate() {
        prefix.push(ch);
        let w = measure_text_styled(&prefix, style);
        let dist = (w - rel_x).abs();
        if dist < best_dist {
            best_dist = dist;
            best_idx = i + 1;
        }
        if w > rel_x && dist > best_dist {
            break;
        }
    }
    best_idx
}

/// Computes the first visible character index for a single-line input so `cursor` stays inside `avail_w`.
fn singleline_visible_start(text: &str, cursor: usize, avail_w: f32, style: TextStyle) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let cur = cursor.min(chars.len());
    let pre: String = chars[..cur].iter().collect();
    let caret_w = measure_text_styled(&pre, style);
    let budget = (avail_w - 6.0).max(16.0);
    if caret_w <= budget {
        return 0;
    }
    let target_scroll = caret_w - budget;
    let mut acc = String::new();
    for (i, &ch) in chars[..cur].iter().enumerate() {
        acc.push(ch);
        if measure_text_styled(&acc, style) >= target_scroll {
            return (i + 1).min(cur);
        }
    }
    cur
}

/// Renders a single-line editable text box with selection highlight and exact caret bar at `cursor`.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_editable_singleline(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    bx: i32,
    by: i32,
    bw: u32,
    bh: u32,
    pad_l: i32,
    pad_r: i32,
    text: &str,
    placeholder: &str,
    focused: bool,
    cursor: usize,
    anchor: Option<usize>,
    style: TextStyle,
    fg_col: u32,
    muted_col: u32,
    caret_col: u32,
) {
    let text_x = bx + pad_l;
    let clip_r = (bx + bw as i32 - pad_r).max(text_x + 8);
    let avail_w = (clip_r - text_x) as f32;
    let ty = by + ((bh as f32 - style.size_px) * 0.5).round() as i32 - 1;

    if text.is_empty() && !focused {
        draw_text_styled_clipped(buffer, buf_w, buf_h, text_x, ty, clip_r, placeholder, style, muted_col);
        return;
    }

    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let cur = cursor.min(len);
    let vis_start = if focused {
        singleline_visible_start(text, cur, avail_w, style)
    } else {
        0
    };
    let vis_str: String = chars[vis_start..].iter().collect();

    if focused {
        if let Some(a) = anchor.map(|a| a.min(len)) {
            if a != cur {
                let s0 = a.min(cur).max(vis_start);
                let s1 = a.max(cur).max(vis_start);
                if s0 < s1 {
                    let pre: String = chars[vis_start..s0].iter().collect();
                    let mid: String = chars[s0..s1].iter().collect();
                    let x0 = text_x + measure_text_styled(&pre, style).round() as i32;
                    let w_sel = measure_text_styled(&mid, style).round().max(4.0) as u32;
                    let max_w = (clip_r - x0).max(0) as u32;
                    let sel_h = (style.size_px + 4.0).round() as u32;
                    fill_rounded_rect_alpha(buffer, buf_w, buf_h, x0, ty - 1, w_sel.min(max_w), sel_h, 3.0, 0x0025_63EB, 85);
                }
            }
        }
    }

    if !vis_str.is_empty() {
        draw_text_styled_clipped(buffer, buf_w, buf_h, text_x, ty, clip_r, &vis_str, style, fg_col);
    }

    if focused {
        let pre: String = chars[vis_start..cur].iter().collect();
        let cx_pos = (text_x + measure_text_styled(&pre, style).round() as i32).clamp(text_x, clip_r.saturating_sub(2));
        let caret_h = (style.size_px + 3.0).round() as u32;
        fill_rect(buffer, buf_w, buf_h, cx_pos, ty - 1, 2, caret_h, caret_col);
    }
}

/// Maps a mouse click X coordinate inside a single-line editable input to a character cursor index.
pub(super) fn hit_test_singleline_cursor(
    mx: f64,
    bx: i32,
    bw: u32,
    pad_l: i32,
    pad_r: i32,
    text: &str,
    prev_cursor: usize,
    style: TextStyle,
) -> usize {
    let text_x = bx + pad_l;
    let clip_r = (bx + bw as i32 - pad_r).max(text_x + 8);
    let avail_w = (clip_r - text_x) as f32;
    let vis_start = singleline_visible_start(text, prev_cursor, avail_w, style);
    let vis_str: String = text.chars().skip(vis_start).collect();
    let rel_x = mx as f32 - text_x as f32;
    (vis_start + nearest_char_in_line(&vis_str, rel_x, style)).min(text.chars().count())
}

/// Maps a mouse click `(mx, my)` inside a multiline editable box to a character cursor index.
#[allow(clippy::too_many_arguments)]
pub(super) fn hit_test_multiline_cursor(
    mx: f64,
    my: f64,
    bx: i32,
    by: i32,
    bw: u32,
    text: &str,
    scroll: f32,
    style: TextStyle,
    lh: i32,
    s: f32,
) -> usize {
    let pad_l = (12.0 * s).round() as i32;
    let inner_w = (bw as f32 - 28.0 * s).max(60.0);
    let lines = wrap_lines_with_ranges(text, inner_w, style);
    if lines.is_empty() {
        return 0;
    }
    let top_y = by + (10.0 * s).round() as i32 - scroll.max(0.0) as i32;
    let row_i = if (my as i32) <= top_y {
        0
    } else {
        (((my as i32) - top_y) / lh.max(1) as i32)
            .clamp(0, (lines.len() - 1) as i32) as usize
    };
    let (ref line, c_start, c_end) = lines[row_i];
    let rel_x = mx as f32 - (bx + pad_l) as f32;
    let col = nearest_char_in_line(line, rel_x, style);
    (c_start + col).min(c_end)
}

/// Moves `cursor` up (`delta = -1`) or down (`delta = 1`) by one visual wrapped line.
pub(super) fn move_cursor_vertical(
    text: &str,
    cursor: usize,
    delta: isize,
    inner_w: f32,
    style: TextStyle,
) -> usize {
    let lines = wrap_lines_with_ranges(text, inner_w.max(60.0), style);
    if lines.is_empty() {
        return 0;
    }
    let len = text.chars().count();
    let cur = cursor.min(len);
    let mut cur_row = lines.len() - 1;
    for (idx, (_, c_start, c_end)) in lines.iter().enumerate() {
        let is_last = idx + 1 == lines.len();
        if cur >= *c_start && (cur < *c_end || (cur == *c_end && (is_last || lines[idx + 1].1 > *c_end))) {
            cur_row = idx;
            break;
        }
    }
    let target_row = (cur_row as isize + delta).clamp(0, (lines.len() - 1) as isize) as usize;
    if target_row == cur_row {
        return cur;
    }
    let (ref cur_line, cur_start, _) = lines[cur_row];
    let pre: String = cur_line.chars().take(cur.saturating_sub(cur_start)).collect();
    let target_x = measure_text_styled(&pre, style);
    let (ref dst_line, dst_start, dst_end) = lines[target_row];
    let col = nearest_char_in_line(dst_line, target_x, style);
    let next_start = lines.get(target_row + 1).map(|l| l.1);
    let max_col_idx = if next_start == Some(dst_end) && dst_end > dst_start {
        dst_end - 1
    } else {
        dst_end
    };
    (dst_start + col).min(max_col_idx)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_centered_label(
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
    let tx = bx + ((bw as f32 - tw).max(0.0) * 0.5).round() as i32;
    draw_text_vcenter(buffer, buf_w, buf_h, tx, by, bh, bx + bw as i32, text, size_px, color, bold);
}

/// Extra-bold display text for hero numerals (Clock, Prayer times, Focus Timer).
#[allow(clippy::too_many_arguments)]
fn draw_heavy_text_clipped(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    x: i32,
    y: i32,
    max_x: i32,
    text: &str,
    size_px: f32,
    color: u32,
) {
    draw_text_clipped(buffer, buf_w, buf_h, x, y, max_x, text, size_px, color, true);
    draw_text_clipped(buffer, buf_w, buf_h, x + 1, y, max_x, text, size_px, color, true);
}

/// Centered extra-bold display label for hero numerals (Prayer times).
#[allow(clippy::too_many_arguments)]
fn draw_centered_heavy_label(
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
) {
    let tw = measure_text(text, size_px, true) + 1.0;
    let tx = bx + ((bw as f32 - tw).max(0.0) * 0.5).round() as i32;
    draw_text_vcenter(buffer, buf_w, buf_h, tx, by, bh, bx + bw as i32, text, size_px, color, true);
    draw_text_vcenter(buffer, buf_w, buf_h, tx + 1, by, bh, bx + bw as i32, text, size_px, color, true);
}

#[allow(clippy::too_many_arguments)]
fn draw_centered_mono(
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
    let style = mono_style(size_px, bold);
    let tw = measure_text_styled(text, style);
    let tx = bx + ((bw as f32 - tw) * 0.5).round() as i32;
    let ty = by + ((bh as f32 - size_px) * 0.5).round() as i32;
    draw_text_styled_clipped(buffer, buf_w, buf_h, tx, ty, bx + bw as i32, text, style, color);
}

#[allow(clippy::too_many_arguments)]
fn draw_circle_dot(buffer: &mut [u32], buf_w: u32, buf_h: u32, cx: i32, cy: i32, r: f32, color: u32) {
    let ri = r.ceil() as i32 + 1;
    for dy in -ri..=ri {
        let py = cy + dy;
        if py < 0 || py >= buf_h as i32 {
            continue;
        }
        for dx in -ri..=ri {
            let px = cx + dx;
            if px < 0 || px >= buf_w as i32 {
                continue;
            }
            let dist = ((dx * dx + dy * dy) as f32).sqrt();
            if dist <= r - 0.5 {
                buffer[(py as u32 * buf_w + px as u32) as usize] = color;
            } else if dist < r + 0.5 {
                let a = ((r + 0.5 - dist) * 255.0).clamp(0.0, 255.0) as u8;
                put_pixel_alpha(buffer, buf_w, buf_h, px, py, color, a);
            }
        }
    }
}

/// Smooth anti-aliased tapered water glass with translucent body, top rim ellipse, gradient fill, and bubbles.
#[allow(clippy::too_many_arguments)]
fn draw_water_glass(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    gx: i32,
    gy: i32,
    gw: u32,
    gh: u32,
    fill_ratio: f32,
    dark: bool,
) {
    let w = gw as f32;
    let h = gh as f32;
    let ratio = fill_ratio.clamp(0.0, 1.0);
    let rim_y = 7.0 / 84.0 * h;
    let bot_y = 78.0 / 84.0 * h;
    let glass_h = (bot_y - rim_y).max(1.0);
    let water_top = bot_y - glass_h * (0.04 + 0.88 * ratio);

    let outline_col = if dark { 0x004B_7088 } else { 0x0093_C5FD };
    let glass_top_tint = if dark { 0x001E_303C } else { 0x00E0_F2FE };
    let glass_bot_tint = if dark { 0x0016_2530 } else { 0x00BA_E6FD };
    let top_water = (56.0f32, 189.0f32, 248.0f32);
    let bot_water = (2.0f32, 132.0f32, 199.0f32);

    for py_off in 0..gh as i32 {
        let py = gy + py_off;
        if py < 0 || py >= buf_h as i32 {
            continue;
        }
        let yf = py_off as f32;
        if yf < rim_y - 3.5 || yf > bot_y + 2.5 {
            continue;
        }
        let t_y = ((yf - rim_y) / glass_h).clamp(0.0, 1.0);
        // Subtle rounded taper near the bottom
        let bot_round = if t_y > 0.90 {
            let bt = (t_y - 0.90) / 0.10;
            bt * bt * 0.05
        } else {
            0.0
        };
        let half_w = w * (0.37 - 0.09 * t_y - bot_round);
        let cx = w * 0.5;
        let left_edge = cx - half_w;
        let right_edge = cx + half_w;

        for px_off in 0..gw as i32 {
            let px = gx + px_off;
            if px < 0 || px >= buf_w as i32 {
                continue;
            }
            let xf = px_off as f32;
            let dist_side = (xf - left_edge).min(right_edge - xf);
            let dist_bot = bot_y - yf;

            // Smooth anti-aliased interior mask
            let side_cov = (dist_side + 0.6).clamp(0.0, 1.2) / 1.2;
            let bot_cov = (dist_bot + 0.6).clamp(0.0, 1.2) / 1.2;
            let top_cov = (yf - rim_y + 0.5).clamp(0.0, 1.0);
            let inner_cov = side_cov.min(bot_cov).min(top_cov);

            if inner_cov > 0.01 {
                let glass_col = if t_y < 0.5 { glass_top_tint } else { glass_bot_tint };
                let base_alpha = ((if dark { 72.0 } else { 115.0 }) * inner_cov).round() as u8;
                put_pixel_alpha(buffer, buf_w, buf_h, px, py, glass_col, base_alpha);

                if ratio > 0.01 {
                    let wave = ((xf - cx) / half_w.max(1.0) * std::f32::consts::PI).sin() * 1.1;
                    let surf_y = water_top + wave;
                    let water_cov = ((yf - surf_y + 0.8) / 1.6).clamp(0.0, 1.0) * inner_cov;
                    if water_cov > 0.01 {
                        let wt = ((yf - surf_y) / (bot_y - surf_y).max(1.0)).clamp(0.0, 1.0);
                        let r = (top_water.0 + (bot_water.0 - top_water.0) * wt) as u32;
                        let g = (top_water.1 + (bot_water.1 - top_water.1) * wt) as u32;
                        let b = (top_water.2 + (bot_water.2 - top_water.2) * wt) as u32;
                        let col = (r << 16) | (g << 8) | b;
                        let alpha = (water_cov * 238.0).round() as u8;
                        put_pixel_alpha(buffer, buf_w, buf_h, px, py, col, alpha);
                        if (yf - surf_y).abs() < 1.2 {
                            let men_a = ((1.0 - (yf - surf_y).abs() / 1.2) * 165.0 * inner_cov).round() as u8;
                            put_pixel_alpha(buffer, buf_w, buf_h, px, py, 0x00BA_E6FD, men_a);
                        }
                    }
                }

                // Soft vertical glass specular sheen
                let shine_x = left_edge + w * 0.11;
                let shine_d = (xf - shine_x).abs();
                if shine_d < 2.4 && yf > rim_y + 5.0 && yf < bot_y - 6.0 {
                    let sa = ((1.0 - shine_d / 2.4) * (if dark { 42.0 } else { 85.0 }) * inner_cov).round() as u8;
                    put_pixel_alpha(buffer, buf_w, buf_h, px, py, 0x00FF_FFFF, sa);
                }
            }

            // Smooth anti-aliased glass outline
            if yf >= rim_y && yf <= bot_y + 1.5 {
                let side_ring = if yf <= bot_y {
                    (1.0 - (dist_side.abs() / 1.25)).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let bot_ring = if xf >= left_edge - 0.8 && xf <= right_edge + 0.8 {
                    (1.0 - (dist_bot.abs() / 1.25)).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let edge_cov = side_ring.max(bot_ring);
                if edge_cov > 0.02 {
                    let ea = (edge_cov * if dark { 155.0 } else { 190.0 }).round() as u8;
                    put_pixel_alpha(buffer, buf_w, buf_h, px, py, outline_col, ea);
                }
            }
        }
    }

    // Smooth anti-aliased top rim ellipse
    let rim_rx = w * 0.37;
    let rim_ry = (3.4 / 84.0 * h).max(2.2);
    let rcx = gx as f32 + w * 0.5;
    let rcy = gy as f32 + rim_y;
    for py_off in -(rim_ry.ceil() as i32 + 2)..=(rim_ry.ceil() as i32 + 2) {
        let py = rcy.round() as i32 + py_off;
        for px_off in -(rim_rx.ceil() as i32 + 2)..=(rim_rx.ceil() as i32 + 2) {
            let px = rcx.round() as i32 + px_off;
            let nx = px_off as f32 / rim_rx.max(1.0);
            let ny = py_off as f32 / rim_ry.max(1.0);
            let e = (nx * nx + ny * ny).sqrt();
            if e < 0.96 {
                let fill_a = ((1.0 - (e - 0.85).max(0.0) / 0.15).clamp(0.0, 1.0) * if dark { 95.0 } else { 150.0 }).round() as u8;
                put_pixel_alpha(buffer, buf_w, buf_h, px, py, if dark { 0x0024_3B4A } else { 0x00F0_F9FF }, fill_a);
            }
            let rim_d = (e - 0.98).abs();
            if rim_d < 0.14 {
                let ra = ((1.0 - rim_d / 0.14) * if dark { 165.0 } else { 205.0 }).round() as u8;
                put_pixel_alpha(buffer, buf_w, buf_h, px, py, outline_col, ra);
            }
        }
    }

    // Soft translucent bubbles when water is present
    if ratio >= 0.25 {
        for (bx, by, br) in [
            (0.40f32, 0.64f32, 2.0f32),
            (0.58, 0.74, 1.5),
            (0.48, 0.48, 1.3),
        ] {
            let cy_f = gy as f32 + by * h;
            if cy_f > gy as f32 + water_top + 4.0 {
                draw_circle_dot(buffer, buf_w, buf_h, (gx as f32 + bx * w) as i32, cy_f as i32, br, 0x00BA_E6FD);
            }
        }
    }

    // Subtle completion sparkle when goal met
    if ratio >= 0.99 {
        let sx = gx + (w * 0.78) as i32;
        let sy = gy + (h * 0.12) as i32;
        fill_rect(buffer, buf_w, buf_h, sx - 4, sy, 9, 1, 0x0038_BDF8);
        fill_rect(buffer, buf_w, buf_h, sx, sy - 4, 1, 9, 0x0038_BDF8);
    }
}

/// Crisp 4-corner expand (`⤢`) icon for Focus / Scratchpad / Work Diary headers.
fn draw_expand_icon(buffer: &mut [u32], buf_w: u32, buf_h: u32, x: i32, y: i32, sz: i32, color: u32) {
    let x1 = x + sz - 1;
    let y1 = y + sz - 1;
    let arm = (sz / 3).max(3);
    fill_rect(buffer, buf_w, buf_h, x, y, arm as u32, 1, color);
    fill_rect(buffer, buf_w, buf_h, x, y, 1, arm as u32, color);
    fill_rect(buffer, buf_w, buf_h, x1 - arm + 1, y, arm as u32, 1, color);
    fill_rect(buffer, buf_w, buf_h, x1, y, 1, arm as u32, color);
    fill_rect(buffer, buf_w, buf_h, x, y1, arm as u32, 1, color);
    fill_rect(buffer, buf_w, buf_h, x, y1 - arm + 1, 1, arm as u32, color);
    fill_rect(buffer, buf_w, buf_h, x1 - arm + 1, y1, arm as u32, 1, color);
    fill_rect(buffer, buf_w, buf_h, x1, y1 - arm + 1, 1, arm as u32, color);
    for i in 1..=(arm - 1).min(3) {
        fill_rect(buffer, buf_w, buf_h, x + i, y + i, 1, 1, color);
        fill_rect(buffer, buf_w, buf_h, x1 - i, y + i, 1, 1, color);
        fill_rect(buffer, buf_w, buf_h, x + i, y1 - i, 1, 1, color);
        fill_rect(buffer, buf_w, buf_h, x1 - i, y1 - i, 1, 1, color);
    }
}

/// Crisp open-book icon for Reading Momentum header.
fn draw_book_icon(buffer: &mut [u32], buf_w: u32, buf_h: u32, x: i32, y: i32, sz: i32, color: u32) {
    let mid = x + sz / 2;
    let h = (sz - 2).max(6) as u32;
    let half = (sz / 2 - 1).max(3) as u32;
    stroke_rounded_rect(buffer, buf_w, buf_h, x, y + 1, half + 1, h, 2.0, color);
    stroke_rounded_rect(buffer, buf_w, buf_h, mid, y + 1, half + 1, h, 2.0, color);
}

#[inline]
const fn mono_style(size_px: f32, bold: bool) -> TextStyle {
    TextStyle {
        family: FontFamily::CodeMono,
        size_px,
        bold,
        italic: false,
    }
}

/// Unified crisp calendar icon with top rings, header bar, and subtle date grid dots.
fn draw_calendar_icon(buffer: &mut [u32], buf_w: u32, buf_h: u32, x: i32, y: i32, sz: i32, color: u32) {
    let s = sz.max(11) as u32;
    let body_y = y + 2;
    let body_h = s.saturating_sub(2);
    stroke_rounded_rect(buffer, buf_w, buf_h, x, body_y, s, body_h, 2.5, color);
    fill_rect(buffer, buf_w, buf_h, x + 3, y, 2, 3, color);
    fill_rect(buffer, buf_w, buf_h, x + s as i32 - 5, y, 2, 3, color);
    fill_rect(buffer, buf_w, buf_h, x + 1, body_y + 3, s.saturating_sub(2), 1, color);
    // Subtle 2x3 date dots inside
    if s >= 12 {
        let dx0 = x + 3;
        let dy0 = body_y + 6;
        let step_x = ((s as i32 - 6) / 2).max(3);
        let step_y = ((body_h as i32 - 8) / 2).max(2);
        for r in 0..2 {
            for c in 0..3 {
                let px = dx0 + c * step_x;
                let py = dy0 + r * step_y;
                if px < x + s as i32 - 2 && py < body_y + body_h as i32 - 2 {
                    fill_rect(buffer, buf_w, buf_h, px, py, 1, 1, color);
                }
            }
        }
    }
}

/// Crisp 8-tooth anti-aliased settings gear icon (`⚙`).
fn draw_gear_icon(buffer: &mut [u32], buf_w: u32, buf_h: u32, x: i32, y: i32, sz: i32, color: u32) {
    let cx = x as f32 + sz as f32 * 0.5;
    let cy = y as f32 + sz as f32 * 0.5;
    let outer_r = (sz as f32 * 0.46).max(4.5);
    let ring_r = (sz as f32 * 0.34).max(3.2);
    let inner_r = (sz as f32 * 0.17).max(1.6);

    for py_off in -1..=(sz + 1) {
        let py = y + py_off;
        if py < 0 || py >= buf_h as i32 {
            continue;
        }
        for px_off in -1..=(sz + 1) {
            let px = x + px_off;
            if px < 0 || px >= buf_w as i32 {
                continue;
            }
            let dx = px as f32 + 0.5 - cx;
            let dy = py as f32 + 0.5 - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist > outer_r + 1.0 || dist < inner_r - 0.6 {
                continue;
            }
            let angle = dy.atan2(dx);
            // 8 teeth around the perimeter
            let tooth_wave = (angle * 8.0).cos();
            let target_r = ring_r + if tooth_wave > 0.2 { (outer_r - ring_r) * ((tooth_wave - 0.2) / 0.8).min(1.0) } else { 0.0 };
            let outer_cov = ((target_r + 0.6 - dist) / 1.2).clamp(0.0, 1.0);
            let inner_cov = ((dist - (inner_r - 0.5)) / 1.1).clamp(0.0, 1.0);
            let cov = outer_cov.min(inner_cov);
            if cov > 0.05 {
                put_pixel_alpha(buffer, buf_w, buf_h, px, py, color, (cov * 235.0).round() as u8);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_scrollbar(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    scroll: f32,
    content_h: f32,
    track_col: u32,
    thumb_col: u32,
) {
    // Only render scrollbar when content actually overflows the viewport
    if content_h <= h as f32 + 2.0 {
        return;
    }
    let track_w = 5u32;
    let tx = x + w as i32 - track_w as i32 - 3;
    let ty = y + 3;
    let th = h.saturating_sub(6);
    if th < 16 {
        return;
    }
    fill_rounded_rect(buffer, buf_w, buf_h, tx, ty, track_w, th, 2.5, track_col);
    let ratio = (h as f32 / content_h).clamp(0.15, 0.92);
    let thumb_h = ((th as f32 * ratio).round() as u32).max(20).min(th);
    let max_s = (content_h - h as f32).max(1.0);
    let frac = (scroll / max_s).clamp(0.0, 1.0);
    let thumb_y = ty + ((th - thumb_h) as f32 * frac).round() as i32;
    fill_rounded_rect(buffer, buf_w, buf_h, tx, thumb_y, track_w, thumb_h, 2.5, thumb_col);
}

#[allow(clippy::too_many_arguments)]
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
    // Show bottom card resize handle only on hover or active drag
    if !active {
        return;
    }
    let bar_w = 36u32.min(w.saturating_sub(24));
    let bar_x = x + ((w.saturating_sub(bar_w)) / 2) as i32;
    let bar_y = y + (h as i32 / 2) - 1;
    fill_rounded_rect(buffer, buf_w, buf_h, bar_x, bar_y, bar_w, 3, 1.5, pal.accent);
}

impl<'a> PdfViewerApp<'a> {
    pub(super) fn tick_today_timers(&mut self) {
        let now = std::time::Instant::now();
        let (y, m, d, _, _, sec) = local_now_civil_hms();
        let today_ymd = format_ymd(y, m, d);

        if self.today.pomodoro_running {
            let elapsed = now.duration_since(self.today.pomodoro_last_tick).as_secs() as u32;
            if elapsed >= 1 {
                self.today.pomodoro_last_tick = now;
                if self.today.pomodoro_remaining_secs > elapsed {
                    self.today.pomodoro_remaining_secs -= elapsed;
                } else {
                    self.today.pomodoro_remaining_secs = 0;
                    self.today.pomodoro_running = false;
                    if self.today.pomodoro_mode == PomodoroMode::Focus {
                        if self.vault.data.pomodoro_day != today_ymd {
                            self.vault.data.pomodoro_day = today_ymd.clone();
                            self.vault.data.pomodoro_mins = 0;
                        }
                        self.vault.data.pomodoro_mins = self.vault.data.pomodoro_mins.saturating_add(25);
                        self.today.pomodoro_cycles_done = (self.today.pomodoro_cycles_done + 1).min(4);
                        self.save_vault();
                        self.today.pomodoro_mode = if self.today.pomodoro_cycles_done >= 4 {
                            PomodoroMode::LongBreak
                        } else {
                            PomodoroMode::ShortBreak
                        };
                        self.today.pomodoro_remaining_secs = if self.today.pomodoro_mode == PomodoroMode::LongBreak {
                            15 * 60
                        } else {
                            5 * 60
                        };
                        if !self.today.pomodoro_muted {
                            crate::sound::play_pomodoro_chime(true);
                            self.status_notice = Some("Focus session complete! Time for a break.".to_string());
                        }
                    } else {
                        self.today.pomodoro_mode = PomodoroMode::Focus;
                        self.today.pomodoro_remaining_secs = 25 * 60;
                        if !self.today.pomodoro_muted {
                            crate::sound::play_pomodoro_chime(false);
                            self.status_notice = Some("Break complete! Ready for next Focus session.".to_string());
                        }
                    }
                }
                if self.showing_today_tab && self.vault.unlocked {
                    self.request_redraw();
                }
            }
        }

        if self.showing_today_tab && self.vault.unlocked && sec != self.today.clock_last_sec {
            self.today.clock_last_sec = sec;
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
            1 => lay.notes_rect,
            _ => lay.books_rect,
        };
        let min_h = if idx == 3 { 250.0 } else { 230.0 };
        let new_h = ((py as f32 - rect.1 as f32) / s).clamp(min_h, 860.0);
        self.vault.data.card_heights[idx] = new_h;
        self.request_redraw();
    }

    pub(super) fn handle_today_col_resize_drag(&mut self, col_idx: u8, px: f64, win_w: u32, sf: f64) {
        let s = sf as f32;
        let pad_x = (16.0 * s).round() as i32;
        let content_w = win_w.saturating_sub((pad_x * 2) as u32).max(600) as f32;
        let gap = (12.0 * s).round();
        let rel_x = (px as f32 - pad_x as f32).clamp(0.0, content_w);
        if col_idx == 1 {
            // Splitter between Middle column (Scratchpad/Diary) and Right column
            let ratio = ((rel_x - gap * 0.5) / (content_w - gap).max(1.0)).clamp(0.45, 0.82);
            self.vault.data.col_widths[0] = ratio;
        } else {
            // Splitter between Left tall slot (To-Do) and Middle column (Scratchpad/Diary)
            let left_ratio = self.vault.data.col_widths[0].clamp(0.45, 0.82);
            let left_w = ((content_w - gap) * left_ratio).max(320.0 * s);
            let col1_ratio = ((rel_x - gap * 0.5) / (left_w - gap).max(1.0)).clamp(0.25, 0.75);
            self.vault.data.col_widths[1] = col1_ratio;
        }
        self.request_redraw();
    }

    /// Records a single unique EPUB page visit into the unlocked vault (0-cost when locked).
    pub(super) fn record_epub_page_visit(&mut self) {
        if !self.vault.unlocked || self.active_doc_kind() != super::theme::DocKind::Epub {
            return;
        }
        let (y, m, d, _, _) = local_now_civil();
        let ymd = format_ymd(y, m, d);
        let book_key = self
            .file_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("epub");
        let visit_key = format!("{ymd}|{book_key}|{}", self.view.current_page_index);
        if self.vault.data.epub_visited_pages.insert(visit_key) {
            let entry = self.vault.data.epub_daily_pages.entry(ymd).or_insert(0);
            *entry = entry.saturating_add(1);
            self.save_vault();
        }
    }

    pub(super) fn open_mark_finished_modal(&mut self) {
        if !self.vault.unlocked {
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
                            .unwrap_or("")
                            .replace('_', " ")
                    }),
                pg.to_string(),
            ),
            None => (String::new(), String::new()),
        };
        let author = active_meta
            .and_then(|m| m.author.clone())
            .filter(|a| !a.trim().is_empty())
            .unwrap_or_default();
        let genre = active_meta
            .and_then(|m| m.genre.clone())
            .filter(|g| !g.trim().is_empty())
            .unwrap_or_default();
        let (y, m, d, hr, mn) = local_now_civil();
        self.today.mark_finished_modal = Some(MarkFinishedModal {
            title,
            author,
            genre,
            pages,
            finish_date: format_ymd(y, m, d),
            finish_time: format!("{hr:02}:{mn:02}"),
            rating: 5,
            active_field: 0,
            error: None,
        });
        self.request_redraw();
    }

    fn compute_epub_momentum(&self) -> (u32, f32, u32, u32) {
        let (y, m, d, _, _) = local_now_civil();
        let today_str = format_ymd(y, m, d);
        let month_prefix = format!("{y:04}-{m:02}-");
        let year_prefix = format!("{y:04}-");

        let today = *self.vault.data.epub_daily_pages.get(&today_str).unwrap_or(&0);
        let mut week_sum = 0u32;
        let mut month = 0u32;
        let mut year = 0u32;

        for (k, &v) in &self.vault.data.epub_daily_pages {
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

    /// Returns true if `item` belongs to the active `TodoFilterMode` relative to `today_ymd`.
    pub(super) fn todo_matches_filter(item: &TodoItem, filter: TodoFilterMode, today_ymd: &str) -> bool {
        if filter == TodoFilterMode::All {
            return true;
        }
        let Some((ty, tm, td)) = parse_ymd_strict(today_ymd) else {
            return true;
        };
        let today_days = days_from_civil(ty, tm, td);
        // Monday=0 .. Sunday=6 (weekday_from_ymd returns Sun=0..Sat=6)
        let dow_sun0 = weekday_from_ymd(ty, tm as u8, td as u8) as i64;
        let dow_mon0 = (dow_sun0 + 6) % 7;
        let this_week_start = today_days - dow_mon0;
        let this_week_end = this_week_start + 6;
        let next_week_start = this_week_end + 1;
        let next_week_end = next_week_start + 6;
        let month_end = days_from_civil(ty, tm, crate::vault::days_in_month_civil(ty, tm));

        let dl_parsed = parse_ymd_strict(&item.deadline);
        match filter {
            TodoFilterMode::All => true,
            TodoFilterMode::Today => match dl_parsed {
                // Undated tasks stay visible in Today (per user preference)
                None => true,
                Some((y, m, d)) => {
                    let dd = days_from_civil(y, m, d);
                    if item.done {
                        dd == today_days
                    } else {
                        // Today + overdue open tasks
                        dd <= today_days
                    }
                }
            },
            TodoFilterMode::ThisWeek => match dl_parsed {
                Some((y, m, d)) => {
                    let dd = days_from_civil(y, m, d);
                    dd >= this_week_start && dd <= this_week_end
                }
                None => false,
            },
            TodoFilterMode::NextWeek => match dl_parsed {
                Some((y, m, d)) => {
                    let dd = days_from_civil(y, m, d);
                    dd >= next_week_start && dd <= next_week_end
                }
                None => false,
            },
            TodoFilterMode::ThisMonth => match dl_parsed {
                Some((y, m, _)) => y == ty && m == tm,
                None => false,
            },
            TodoFilterMode::Later => match dl_parsed {
                Some((y, m, d)) => days_from_civil(y, m, d) > month_end,
                None => false,
            },
        }
    }

    /// Formats a task's deadline for compact row display: `(label, is_overdue, is_today)`.
    fn format_deadline_short(deadline: &str, today_ymd: &str) -> Option<(String, bool, bool)> {
        let (y, m, d) = parse_ymd_strict(deadline)?;
        let (ty, tm, td) = parse_ymd_strict(today_ymd)?;
        let diff = days_from_civil(y, m, d) - days_from_civil(ty, tm, td);
        const MON: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
        let mon = MON.get(m.saturating_sub(1) as usize).copied().unwrap_or("?");
        if diff < 0 {
            Some((format!("{mon} {d}"), true, false))
        } else if diff == 0 {
            Some(("Today".to_string(), false, true))
        } else if diff == 1 {
            Some(("Tomorrow".to_string(), false, false))
        } else if y == ty {
            Some((format!("{mon} {d}"), false, false))
        } else {
            Some((format!("{mon} {d}, {y}"), false, false))
        }
    }

    fn deadline_sort_key(deadline: &str) -> i64 {
        parse_ymd_strict(deadline)
            .map(|(y, m, d)| days_from_civil(y, m, d))
            .unwrap_or(i64::MAX)
    }

    /// Returns filtered indices into `self.vault.data.todos` ordered by Importance + nearest deadline.
    pub(super) fn sorted_todo_indices(&self) -> Vec<usize> {
        let (y, m, d, _, _) = local_now_civil();
        let today = format_ymd(y, m, d);
        self.sorted_todo_indices_for_date(&today)
    }

    pub(super) fn sorted_todo_indices_for_date(&self, today_ymd: &str) -> Vec<usize> {
        let mut idxs: Vec<usize> = (0..self.vault.data.todos.len())
            .filter(|&i| {
                let t = &self.vault.data.todos[i];
                !t.archived && Self::todo_matches_filter(t, self.today.todo_filter, today_ymd)
            })
            .collect();
        match self.today.todo_sort {
            TodoSortMode::Priority => {
                idxs.sort_by(|&a, &b| {
                    let ta = &self.vault.data.todos[a];
                    let tb = &self.vault.data.todos[b];
                    ta.done
                        .cmp(&tb.done)
                        .then_with(|| ta.priority.cmp(&tb.priority))
                        .then_with(|| Self::deadline_sort_key(&ta.deadline).cmp(&Self::deadline_sort_key(&tb.deadline)))
                        .then_with(|| a.cmp(&b))
                });
            }
            TodoSortMode::OpenFirst => {
                idxs.sort_by(|&a, &b| {
                    let ta = &self.vault.data.todos[a];
                    let tb = &self.vault.data.todos[b];
                    ta.done
                        .cmp(&tb.done)
                        .then_with(|| Self::deadline_sort_key(&ta.deadline).cmp(&Self::deadline_sort_key(&tb.deadline)))
                        .then_with(|| ta.priority.cmp(&tb.priority))
                        .then_with(|| a.cmp(&b))
                });
            }
            TodoSortMode::CompletedFirst => {
                idxs.sort_by(|&a, &b| {
                    let ta = &self.vault.data.todos[a];
                    let tb = &self.vault.data.todos[b];
                    tb.done
                        .cmp(&ta.done)
                        .then_with(|| ta.priority.cmp(&tb.priority))
                        .then_with(|| Self::deadline_sort_key(&ta.deadline).cmp(&Self::deadline_sort_key(&tb.deadline)))
                        .then_with(|| a.cmp(&b))
                });
            }
        }
        idxs
    }

    pub(super) fn scratchpad_is_dirty(&self) -> bool {
        !self.vault.data.scratchpad.trim().is_empty()
            && self.vault.data.scratchpad != self.today.scratch_last_saved
    }

    fn scratchpad_total_notes(&self) -> usize {
        if !self.vault.data.scratchpad_notes.is_empty() {
            self.vault.data.scratchpad_notes.len()
        } else {
            self.vault.data
                .scratchpad_history
                .values()
                .filter(|v| !v.trim().is_empty())
                .count()
        }
    }

    fn earliest_year_for_card(&self, card_idx: u8, cur_year: i32) -> i32 {
        let mut min_y = cur_year;
        match card_idx {
            0 => {
                for t in &self.vault.data.todos {
                    if let Some((y, _, _)) = parse_ymd(&t.date) {
                        min_y = min_y.min(y);
                    }
                }
            }
            1 => {
                for n in &self.vault.data.scratchpad_notes {
                    if let Some((y, _, _)) = parse_ymd(&n.date) {
                        min_y = min_y.min(y);
                    }
                }
                for k in self.vault.data.scratchpad_history.keys() {
                    if let Some((y, _, _)) = parse_ymd(k) {
                        min_y = min_y.min(y);
                    }
                }
            }
            2 => {
                for d in &self.vault.data.diary {
                    if let Some((y, _, _)) = parse_ymd(&d.date) {
                        min_y = min_y.min(y);
                    }
                }
            }
            _ => {
                for b in &self.vault.data.finished_epubs {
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
            0 => self.vault.data.todos.iter().filter(|t| t.date.starts_with(&prefix)).count(),
            1 => {
                let n = self
                    .vault.data
                    .scratchpad_notes
                    .iter()
                    .filter(|s| s.date.starts_with(&prefix))
                    .count();
                if n > 0 {
                    n
                } else {
                    self.vault.data
                        .scratchpad_history
                        .iter()
                        .filter(|(k, v)| k.starts_with(&prefix) && !v.trim().is_empty())
                        .count()
                }
            }
            2 => self.vault.data.diary.iter().filter(|d| d.date.starts_with(&prefix)).count(),
            _ => self
                .vault.data
                .finished_epubs
                .iter()
                .filter(|b| b.finish_date.starts_with(&prefix))
                .count(),
        }
    }

    fn card_count_for_day(&self, card_idx: u8, year: i32, month: u8, day: u8) -> usize {
        let ymd = format_ymd(year, month, day);
        match card_idx {
            0 => self.vault.data.todos.iter().filter(|t| t.date == ymd).count(),
            1 => {
                let n = self.vault.data.scratchpad_notes.iter().filter(|s| s.date == ymd).count();
                if n > 0 {
                    n
                } else {
                    usize::from(
                        self.vault.data
                            .scratchpad_history
                            .get(&ymd)
                            .is_some_and(|s| !s.trim().is_empty()),
                    )
                }
            }
            2 => self.vault.data.diary.iter().filter(|d| d.date == ymd).count(),
            _ => self.vault.data.finished_epubs.iter().filter(|b| b.finish_date == ymd).count(),
        }
    }

    /// Returns `(date_ymd, meta, body_text)` search results for Focus (0), Scratchpad (1), or Diary (2).
    fn finder_results(&self, card_idx: u8) -> Vec<(String, String, String)> {
        let q = self.today.finder_queries[card_idx as usize].trim().to_lowercase();
        let mut out = Vec::new();
        match card_idx {
            0 => {
                for t in &self.vault.data.todos {
                    let hay = format!(
                        "{} {} {} {} {} {} {}",
                        t.text,
                        t.task_note,
                        t.ending_note,
                        t.deadline,
                        t.priority.label(),
                        t.recurrence.label(),
                        t.tag,
                    )
                    .to_lowercase();
                    if q.is_empty() || hay.contains(&q) {
                        let d = if !t.deadline.is_empty() {
                            t.deadline.clone()
                        } else if !t.date.is_empty() {
                            t.date.clone()
                        } else {
                            "Undated".to_string()
                        };
                        let status = if t.done { "Done" } else { t.priority.label() };
                        let mut meta = format!("[{}] {}", t.priority.short_letter(), status);
                        if !t.deadline.is_empty() {
                            meta.push_str(&format!(" • Due {}", t.deadline));
                        }
                        if t.recurrence.is_recurring() {
                            meta.push_str(&format!(" • {}", t.recurrence.label()));
                        }
                        let mut body = t.text.clone();
                        if !q.is_empty() && !t.text.to_lowercase().contains(&q) {
                            if t.task_note.to_lowercase().contains(&q) {
                                body.push_str(&format!(" — Note: {}", t.task_note.replace('\n', " ")));
                            } else if t.ending_note.to_lowercase().contains(&q) {
                                body.push_str(&format!(" — Ending: {}", t.ending_note.replace('\n', " ")));
                            }
                        }
                        out.push((d, meta, body));
                    }
                }
            }
            1 => {
                if !self.vault.data.scratchpad_notes.is_empty() {
                    let total = self.vault.data.scratchpad_notes.len();
                    for (idx, n) in self.vault.data.scratchpad_notes.iter().enumerate() {
                        if q.is_empty() || n.text.to_lowercase().contains(&q) {
                            let num = total.saturating_sub(idx);
                            let meta = format!("Saved {} • Scratch #{}", format_pretty_date(&n.date), num);
                            out.push((n.date.clone(), meta, n.text.clone()));
                        }
                    }
                } else {
                    let total = self.vault.data.scratchpad_history.len();
                    for (idx, (d, txt)) in self.vault.data.scratchpad_history.iter().rev().enumerate() {
                        if !txt.trim().is_empty() && (q.is_empty() || txt.to_lowercase().contains(&q)) {
                            let num = total.saturating_sub(idx);
                            let meta = format!("Saved {} • Scratch #{}", format_pretty_date(d), num);
                            out.push((d.clone(), meta, txt.clone()));
                        }
                    }
                }
            }
            _ => {
                for d in &self.vault.data.diary {
                    if q.is_empty() || d.text.to_lowercase().contains(&q) {
                        out.push((d.date.clone(), d.time.clone(), d.text.clone()));
                    }
                }
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn push_prod_card_hits(
        &self,
        hits: &mut Vec<HomeHitBox>,
        rect: (i32, i32, u32, u32),
        card_idx: u8,
        slot_idx: u8,
        collapse_idx: u8,
        resize_idx: u8,
        mode: &CardDrillMode,
        is_expanded: bool,
        s: f32,
        priority_menu_rect: &mut Option<(i32, i32, u32, u32)>,
    ) {
        let (cx, cy, cw, ch) = rect;
        let b_sz = (24.0 * s).round() as u32;
        let by = cy + (10.0 * s).round() as i32;
        let pad = (14.0 * s).round() as i32;
        let mut rx = cx + cw as i32 - pad - b_sz as i32;

        // Segmented [ Scratchpad | Diary ] toggle pill in header for the Notes card (normal + expanded)
        if card_idx == 1 || card_idx == 2 {
            let seg_x = cx + pad + (14.0 * s).round() as i32;
            let seg_h = (22.0 * s).round() as u32;
            let seg_y = by + ((b_sz as i32 - seg_h as i32) / 2);
            let scratch_w = (76.0 * s).round() as u32;
            let diary_w = (48.0 * s).round() as u32;
            hits.push(HomeHitBox {
                x: seg_x,
                y: seg_y,
                w: scratch_w,
                h: seg_h,
                hit: HomeHit::NotesSelectTab(false),
            });
            hits.push(HomeHitBox {
                x: seg_x + scratch_w as i32,
                y: seg_y,
                w: diary_w,
                h: seg_h,
                hit: HomeHit::NotesSelectTab(true),
            });
        }

        if is_expanded {
            // Top-right Close button for expanded overlay
            let close_w = (72.0 * s).round() as u32;
            hits.push(HomeHitBox {
                x: cx + cw as i32 - pad - close_w as i32,
                y: by,
                w: close_w,
                h: b_sz,
                hit: HomeHit::CardExpandClose,
            });
            rx = cx + cw as i32 - pad - close_w as i32 - (6.0 * s).round() as i32 - b_sz as i32;
            hits.push(HomeHitBox { x: rx, y: by, w: b_sz, h: b_sz, hit: HomeHit::CardFinderBtn(card_idx) });
            rx -= b_sz as i32 + (5.0 * s).round() as i32;
            hits.push(HomeHitBox { x: rx, y: by, w: b_sz, h: b_sz, hit: HomeHit::CardCalendarBtn(card_idx) });
        } else if *mode == CardDrillMode::Finder {
            // Search mode header: [ + Add Task / + New Note / + New Entry ] [ Cal ] [ Search(active) ]
            hits.push(HomeHitBox { x: rx, y: by, w: b_sz, h: b_sz, hit: HomeHit::CardFinderBtn(card_idx) });
            rx -= b_sz as i32 + (5.0 * s).round() as i32;
            hits.push(HomeHitBox { x: rx, y: by, w: b_sz, h: b_sz, hit: HomeHit::CardCalendarBtn(card_idx) });
            let new_w = (82.0 * s).round() as u32;
            rx -= new_w as i32 + (6.0 * s).round() as i32;
            hits.push(HomeHitBox { x: rx, y: by, w: new_w, h: b_sz, hit: HomeHit::CardNewEntry(card_idx) });
        } else {
            // Default & Calendar header: [ Left / Right ] [ Expand ] [ Search ] [ Calendar ] [ Collapse ]
            hits.push(HomeHitBox { x: rx, y: by, w: b_sz, h: b_sz, hit: HomeHit::ToggleCollapse(collapse_idx) });
            if !self.today.collapsed[collapse_idx as usize] {
                rx -= b_sz as i32 + (4.0 * s).round() as i32;
                hits.push(HomeHitBox { x: rx, y: by, w: b_sz, h: b_sz, hit: HomeHit::CardCalendarBtn(card_idx) });
                rx -= b_sz as i32 + (4.0 * s).round() as i32;
                hits.push(HomeHitBox { x: rx, y: by, w: b_sz, h: b_sz, hit: HomeHit::CardFinderBtn(card_idx) });
                rx -= b_sz as i32 + (4.0 * s).round() as i32;
                hits.push(HomeHitBox { x: rx, y: by, w: b_sz, h: b_sz, hit: HomeHit::CardExpandBtn(card_idx) });

                // Single compact Left / Right column-swap pill
                let sw_h = (20.0 * s).round() as u32;
                let sw_y = by + ((b_sz as i32 - sw_h as i32) / 2);
                let target_slot = if slot_idx == 0 { 1u8 } else { 0u8 };
                let base_w = if target_slot == 0 { 36.0 } else { 42.0 };
                let sw_w = (base_w * s).round() as u32;
                let slot_kind = if card_idx == 0 { 0u8 } else { 1u8 };
                rx -= sw_w as i32 + (4.0 * s).round() as i32;
                hits.push(HomeHitBox {
                    x: rx,
                    y: sw_y,
                    w: sw_w,
                    h: sw_h,
                    hit: HomeHit::CardSwapSlot(slot_kind, target_slot),
                });
            }
        }

        if !is_expanded && self.today.collapsed[collapse_idx as usize] {
            return;
        }

        match mode {
            CardDrillMode::Default => {
                match card_idx {
                    0 => {
                        // Today's Focus default mode: `+` button + time-range filter strip
                        let bar_y = cy + (48.0 * s).round() as i32;
                        let pill_h = (26.0 * s).round() as u32;
                        let add_w = (32.0 * s).round() as u32;
                        let add_x = cx + cw as i32 - pad - add_w as i32;
                        hits.push(HomeHitBox {
                            x: add_x,
                            y: bar_y,
                            w: add_w,
                            h: pill_h,
                            hit: HomeHit::TodoAdd,
                        });

                        let filter_max_x = add_x - (6.0 * s).round() as i32;
                        let f_sz = (10.0 * s).max(9.0);
                        let mut fx = cx + pad;
                        let mut fy = bar_y;
                        for &flt in &TodoFilterMode::ALL {
                            let fw = (measure_text(flt.label(), f_sz, true) + 12.0 * s).round() as u32;
                            if fx + fw as i32 > filter_max_x && fx > cx + pad {
                                fx = cx + pad;
                                fy += pill_h as i32 + (4.0 * s).round() as i32;
                            }
                            hits.push(HomeHitBox {
                                x: fx,
                                y: fy,
                                w: fw,
                                h: pill_h,
                                hit: HomeHit::TodoFilter(flt),
                            });
                            fx += fw as i32 + (4.0 * s).round() as i32;
                        }
                        let list_y = fy + pill_h as i32 + (8.0 * s).round() as i32;

                        let foot_y = cy + ch as i32 - (36.0 * s).round() as i32;
                        hits.push(HomeHitBox { x: cx + pad, y: foot_y, w: (184.0 * s).round() as u32, h: (22.0 * s).round() as u32, hit: HomeHit::TodoSortCycle });
                        hits.push(HomeHitBox { x: cx + cw as i32 - pad - (94.0 * s).round() as i32, y: foot_y, w: (94.0 * s).round() as u32, h: (22.0 * s).round() as u32, hit: HomeHit::TodoClearDone });

                        let list_h = ((cy + ch as i32 - (44.0 * s).round() as i32) - list_y).max(40) as u32;
                        let row_h = (36.0 * s).round() as i32;
                        let sub_row_h = (25.0 * s).round() as i32;
                        let sorted = self.sorted_todo_indices();
                        let mut total_h_i32 = 0i32;
                        for &orig_i in &sorted {
                            total_h_i32 += row_h;
                            let item = &self.vault.data.todos[orig_i];
                            if !item.subtasks.is_empty() && self.today.expanded_todos.contains(&item.id) {
                                total_h_i32 += item.subtasks.len() as i32 * sub_row_h + (4.0 * s).round() as i32;
                            }
                        }
                        let total_list_h = total_h_i32 as f32;
                        let sb_reserve = if total_list_h > list_h as f32 + 2.0 { (12.0 * s).round() as i32 } else { 0 };
                        let row_w = cw.saturating_sub((pad * 2 + sb_reserve) as u32);
                        let chev_hit_w = (20.0 * s).round() as u32;
                        let chk_hit_w = (26.0 * s).round() as u32;
                        let sub_indent = (24.0 * s).round() as i32;
                        let mut ry = list_y - self.today.todo_scroll.max(0.0) as i32;
                        for orig_i in sorted {
                            let item = &self.vault.data.todos[orig_i];
                            let has_subs = !item.subtasks.is_empty();
                            let expanded = has_subs && self.today.expanded_todos.contains(&item.id);
                            if ry + row_h > list_y && ry < list_y + list_h as i32 {
                                let row_y = ry.max(list_y);
                                let row_draw_h = (row_h - 6).max(16) as u32;
                                let mut left_off = 0u32;
                                if has_subs {
                                    hits.push(HomeHitBox {
                                        x: cx + pad,
                                        y: row_y,
                                        w: chev_hit_w,
                                        h: row_draw_h,
                                        hit: HomeHit::TodoExpandToggle(item.id),
                                    });
                                    left_off = chev_hit_w;
                                }
                                hits.push(HomeHitBox {
                                    x: cx + pad + left_off as i32,
                                    y: row_y,
                                    w: chk_hit_w,
                                    h: row_draw_h,
                                    hit: HomeHit::TodoToggle(orig_i),
                                });
                                let detail_off = left_off + chk_hit_w;
                                hits.push(HomeHitBox {
                                    x: cx + pad + detail_off as i32,
                                    y: row_y,
                                    w: row_w.saturating_sub(detail_off).max(20),
                                    h: row_draw_h,
                                    hit: HomeHit::TodoOpenDetail(orig_i),
                                });
                            }
                            ry += row_h;
                            if expanded {
                                for sub_i in 0..item.subtasks.len() {
                                    if ry + sub_row_h > list_y && ry < list_y + list_h as i32 {
                                        let sr_y = ry.max(list_y);
                                        let sr_h = (sub_row_h - 3).max(14) as u32;
                                        hits.push(HomeHitBox {
                                            x: cx + pad + sub_indent,
                                            y: sr_y,
                                            w: row_w.saturating_sub(sub_indent as u32).max(20),
                                            h: sr_h,
                                            hit: HomeHit::TodoSubtaskToggle(orig_i, sub_i),
                                        });
                                    }
                                    ry += sub_row_h;
                                }
                                ry += (4.0 * s).round() as i32;
                            }
                        }
                        let _ = priority_menu_rect;
                        hits.push(HomeHitBox { x: cx + pad, y: list_y, w: cw.saturating_sub((28.0 * s).round() as u32), h: list_h, hit: HomeHit::TodoScrollArea });
                    }
                    1 => {
                        // Scratchpad default mode
                        let body_y = cy + (48.0 * s).round() as i32;
                        let body_h = ch.saturating_sub((104.0 * s).round() as u32);
                        hits.push(HomeHitBox { x: cx + pad, y: body_y, w: cw.saturating_sub((28.0 * s).round() as u32), h: body_h, hit: HomeHit::Scratchpad });
                        hits.push(HomeHitBox { x: cx + pad, y: body_y, w: cw.saturating_sub((28.0 * s).round() as u32), h: body_h, hit: HomeHit::ScratchScrollArea });
                        let foot_y = cy + ch as i32 - (44.0 * s).round() as i32;
                        let save_w = (76.0 * s).round() as u32;
                        let clr_w = (76.0 * s).round() as u32;
                        let fb_w = (22.0 * s).round() as u32;
                        let fb_h = (24.0 * s).round() as u32;
                        let fb_y = foot_y + (2.0 * s).round() as i32;
                        for k in 0..4u8 {
                            hits.push(HomeHitBox {
                                x: cx + pad + k as i32 * (fb_w as i32 + (4.0 * s).round() as i32),
                                y: fb_y,
                                w: fb_w,
                                h: fb_h,
                                hit: HomeHit::FormatText(1, k),
                            });
                        }
                        hits.push(HomeHitBox { x: cx + cw as i32 - pad - save_w as i32, y: foot_y, w: save_w, h: (28.0 * s).round() as u32, hit: HomeHit::ScratchpadSave });
                        hits.push(HomeHitBox { x: cx + cw as i32 - pad - save_w as i32 - (6.0 * s).round() as i32 - clr_w as i32, y: foot_y, w: clr_w, h: (28.0 * s).round() as u32, hit: HomeHit::ScratchpadClear });
                    }
                    _ => {
                        // Work Diary default mode
                        let box_y = cy + (48.0 * s).round() as i32;
                        let box_h = ch.saturating_sub((104.0 * s).round() as u32);
                        hits.push(HomeHitBox { x: cx + pad, y: box_y, w: cw.saturating_sub((28.0 * s).round() as u32), h: box_h, hit: HomeHit::DiaryInput });
                        hits.push(HomeHitBox { x: cx + pad, y: box_y, w: cw.saturating_sub((28.0 * s).round() as u32), h: box_h, hit: HomeHit::DiaryScrollArea });
                        let foot_y = cy + ch as i32 - (44.0 * s).round() as i32;
                        let save_w = (96.0 * s).round() as u32;
                        let clr_w = (56.0 * s).round() as u32;
                        let fb_w = (22.0 * s).round() as u32;
                        let fb_h = (24.0 * s).round() as u32;
                        let fb_y = foot_y + (2.0 * s).round() as i32;
                        for k in 0..4u8 {
                            hits.push(HomeHitBox {
                                x: cx + pad + k as i32 * (fb_w as i32 + (4.0 * s).round() as i32),
                                y: fb_y,
                                w: fb_w,
                                h: fb_h,
                                hit: HomeHit::FormatText(2, k),
                            });
                        }
                        hits.push(HomeHitBox { x: cx + cw as i32 - pad - save_w as i32, y: foot_y, w: save_w, h: (28.0 * s).round() as u32, hit: HomeHit::DiarySave });
                        hits.push(HomeHitBox { x: cx + cw as i32 - pad - save_w as i32 - (6.0 * s).round() as i32 - clr_w as i32, y: foot_y, w: clr_w, h: (28.0 * s).round() as u32, hit: HomeHit::DiaryClear });
                    }
                }
            }
            CardDrillMode::CalendarMonths(_) => {
                let nav_y = cy + (39.0 * s).round() as i32;
                let nav_h = (20.0 * s).round() as u32;
                hits.push(HomeHitBox { x: cx + cw as i32 - pad - (72.0 * s).round() as i32, y: nav_y, w: (22.0 * s).round() as u32, h: nav_h, hit: HomeHit::CardYearDelta(card_idx, -1) });
                hits.push(HomeHitBox { x: cx + cw as i32 - pad - (22.0 * s).round() as i32, y: nav_y, w: (22.0 * s).round() as u32, h: nav_h, hit: HomeHit::CardYearDelta(card_idx, 1) });
                let gx0 = cx + pad;
                let gy0 = cy + (63.0 * s).round() as i32;
                let foot_div_y = cy + ch as i32 - (32.0 * s).round() as i32;
                let g_gap = (5.0 * s).round() as i32;
                // Wide short cards (e.g. bottom-wide slot on 720p) use 6x2; taller cards use 4x3
                let (cols, rows) = if (cw as f32) > (ch as f32) * 2.2 { (6i32, 2i32) } else { (4i32, 3i32) };
                let cell_w = ((cw as i32 - pad * 2 - g_gap * (cols - 1)) / cols).max(36) as u32;
                let avail_grid_h = (foot_div_y - gy0 - (5.0 * s).round() as i32).max(34);
                let cell_h = ((avail_grid_h - g_gap * (rows - 1)) / rows).clamp((16.0 * s).round() as i32, (62.0 * s).round() as i32) as u32;
                for m in 1u8..=12 {
                    let col = ((m as i32 - 1) % cols) as i32;
                    let row = ((m as i32 - 1) / cols) as i32;
                    hits.push(HomeHitBox {
                        x: gx0 + col * (cell_w as i32 + g_gap),
                        y: gy0 + row * (cell_h as i32 + g_gap),
                        w: cell_w,
                        h: cell_h,
                        hit: HomeHit::CardSelectMonth(card_idx, m),
                    });
                }
                let foot_y = cy + ch as i32 - (28.0 * s).round() as i32;
                hits.push(HomeHitBox { x: cx + pad, y: foot_y, w: (92.0 * s).round() as u32, h: (22.0 * s).round() as u32, hit: HomeHit::CardBackBtn(card_idx) });
            }
            CardDrillMode::CalendarDays(yr, mo) => {
                let days = days_in_month(*yr, *mo);
                let first_wd = weekday_from_ymd(*yr, *mo, 1) as i32;
                let num_rows = ((first_wd + days as i32 + 6) / 7).max(4);
                let gx0 = cx + pad;
                let gy0 = cy + (72.0 * s).round() as i32;
                let foot_div_y = cy + ch as i32 - (32.0 * s).round() as i32;
                let g_gap = (3.0 * s).round() as i32;
                let cell_w = ((cw as i32 - pad * 2 - g_gap * 6) / 7).max(20) as u32;
                let avail_grid_h = (foot_div_y - gy0 - (4.0 * s).round() as i32).max(48);
                let cell_h = ((avail_grid_h - g_gap * (num_rows - 1)) / num_rows).clamp((12.0 * s).round() as i32, (26.0 * s).round() as i32) as u32;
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
                let foot_y = cy + ch as i32 - (28.0 * s).round() as i32;
                hits.push(HomeHitBox { x: cx + pad, y: foot_y, w: (96.0 * s).round() as u32, h: (22.0 * s).round() as u32, hit: HomeHit::CardBackBtn(card_idx) });
            }
            CardDrillMode::DayEntries(_) => {
                let foot_y = cy + ch as i32 - (28.0 * s).round() as i32;
                hits.push(HomeHitBox { x: cx + pad, y: foot_y, w: (96.0 * s).round() as u32, h: (22.0 * s).round() as u32, hit: HomeHit::CardBackBtn(card_idx) });
            }
            CardDrillMode::Finder => {
                let in_y = cy + (46.0 * s).round() as i32;
                let in_w = cw.saturating_sub((pad * 2) as u32);
                let clr_w = (24.0 * s).round() as u32;
                hits.push(HomeHitBox { x: cx + pad, y: in_y, w: in_w.saturating_sub(clr_w + 4), h: (28.0 * s).round() as u32, hit: HomeHit::CardFinderInput(card_idx) });
                hits.push(HomeHitBox { x: cx + pad + in_w as i32 - clr_w as i32 - 2, y: in_y + 2, w: clr_w, h: (24.0 * s).round() as u32, hit: HomeHit::CardFinderClear(card_idx) });
                let list_y = cy + (96.0 * s).round() as i32;
                let list_h = ch.saturating_sub((132.0 * s).round() as u32) as i32;
                if cw > (520.0 * s).round() as u32 {
                    let col_gap = (10.0 * s).round() as i32;
                    let col_w = ((cw as i32 - pad * 2 - col_gap) / 2).max(120) as u32;
                    let card_h = (list_h - 4).clamp((44.0 * s).round() as i32, (88.0 * s).round() as i32);
                    let rows = (list_h / (card_h + 6)).max(1) as usize;
                    for idx in 0..(rows * 2) {
                        let c = (idx % 2) as i32;
                        let r = (idx / 2) as i32;
                        hits.push(HomeHitBox {
                            x: cx + pad + c * (col_w as i32 + col_gap),
                            y: list_y + r * (card_h + 6),
                            w: col_w,
                            h: card_h as u32,
                            hit: HomeHit::CardFinderPickDate(card_idx, idx),
                        });
                    }
                } else {
                    let row_h = (48.0 * s).round() as i32;
                    let vis_rows = (list_h / row_h).max(1) as usize;
                    for r in 0..vis_rows {
                        hits.push(HomeHitBox {
                            x: cx + pad,
                            y: list_y + (r as i32) * row_h,
                            w: cw.saturating_sub((pad * 2) as u32),
                            h: (row_h - 6).max(20) as u32,
                            hit: HomeHit::CardFinderPickDate(card_idx, r),
                        });
                    }
                }
                let foot_y = cy + ch as i32 - (28.0 * s).round() as i32;
                hits.push(HomeHitBox { x: cx + pad, y: foot_y, w: (108.0 * s).round() as u32, h: (22.0 * s).round() as u32, hit: HomeHit::CardBackBtn(card_idx) });
            }
        }

        if !is_expanded {
            hits.push(HomeHitBox {
                x: cx,
                y: cy + ch as i32 - (12.0 * s).round() as i32,
                w: cw,
                h: (12.0 * s).round() as u32,
                hit: HomeHit::ResizeCard(resize_idx),
            });
        }
    }

    pub(super) fn layout_today_page(
        &self,
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) -> TodayLayout {
        let s = sf as f32;
        let rail_w = self.format_rail_width_px(sf);
        let avail_w = buf_w.saturating_sub(rail_w);
        let avail_h = buf_h.saturating_sub(top_bars_h + status_bar_h);
        let pad_x = (14.0 * s).round() as i32;
        let pad_y = (10.0 * s).round() as i32;
        let gap = (10.0 * s).round() as i32;
        let content_w = avail_w.saturating_sub((pad_x * 2) as u32).min((1680.0 * s).round() as u32);
        let x0 = rail_w as i32 + ((avail_w.saturating_sub(content_w)) / 2) as i32;
        let scroll = self.today.page_scroll.max(0.0).round() as i32;
        let y0 = top_bars_h as i32 + pad_y - scroll;
        let collapsed_h = (40.0 * s).round() as u32;

        let mut hits = Vec::new();
        let mut priority_menu_rect: Option<(i32, i32, u32, u32)> = None;

        // ---------------------------------------------------------------------
        // TOP VITAL ROW — 4 Cards across 12 columns (3 : 4 : 2 : 3)
        // Compact 176px height fits 720p @ 100% zoom while keeping large display numerals
        // ---------------------------------------------------------------------
        let top_row_h = (176.0 * s).round() as u32;
        let top_avail = (content_w as i32 - gap * 3).max(600) as f32;
        let w_clock = (top_avail * (3.0 / 12.0)).round() as u32;
        let w_prayer = (top_avail * (4.0 / 12.0)).round() as u32;
        let w_hyd = (top_avail * (2.0 / 12.0)).round() as u32;
        let w_timer = content_w.saturating_sub(w_clock + w_prayer + w_hyd + (gap * 3) as u32);

        let x_clock = x0;
        let x_prayer = x_clock + w_clock as i32 + gap;
        let x_hyd = x_prayer + w_prayer as i32 + gap;
        let x_timer = x_hyd + w_hyd as i32 + gap;

        let greeting_rect = (x_clock, y0, w_clock, top_row_h);
        let prayer_rect = (x_prayer, y0, w_prayer, top_row_h);
        let hydration_rect = (x_hyd, y0, w_hyd, top_row_h);
        let timer_rect = (x_timer, y0, w_timer, top_row_h);

        // Good Morning card color wheel settings gear button
        let gear_sz = (22.0 * s).round() as u32;
        let greet_gear_x = x_clock + w_clock as i32 - (12.0 * s).round() as i32 - gear_sz as i32;
        hits.push(HomeHitBox {
            x: greet_gear_x,
            y: y0 + (10.0 * s).round() as i32,
            w: gear_sz,
            h: gear_sz,
            hit: HomeHit::GreetingColorSettings,
        });

        // Prayer settings gear button
        let gear_x = x_prayer + w_prayer as i32 - (12.0 * s).round() as i32 - gear_sz as i32;
        hits.push(HomeHitBox {
            x: gear_x,
            y: y0 + (8.0 * s).round() as i32,
            w: gear_sz,
            h: gear_sz,
            hit: HomeHit::PrayerSettings,
        });
        // Small `Quran` toggle pill beside the `Prayer & Sun` card header
        let hdr_title = format!(
            "PRAYER & SUN ({})",
            self.vault.data.prayer.mazhab.short_label().to_ascii_uppercase()
        );
        let title_w = measure_text(&hdr_title, (11.5 * s).max(10.0), true).ceil() as i32;
        let q_w = (50.0 * s).round() as u32;
        let q_h = (19.0 * s).round() as u32;
        let q_x = x_prayer + (12.0 * s).round() as i32 + (14.0 * s).round() as i32 + title_w + (8.0 * s).round() as i32;
        let max_q_right = gear_x - (8.0 * s).round() as i32;
        if q_x + q_w as i32 <= max_q_right {
            hits.push(HomeHitBox {
                x: q_x,
                y: y0 + (9.0 * s).round() as i32,
                w: q_w,
                h: q_h,
                hit: HomeHit::OpenQuranTab,
            });
        } else if max_q_right - q_w as i32 > x_prayer + (120.0 * s).round() as i32 {
            hits.push(HomeHitBox {
                x: max_q_right - q_w as i32,
                y: y0 + (9.0 * s).round() as i32,
                w: q_w,
                h: q_h,
                hit: HomeHit::OpenQuranTab,
            });
        }

        // Hydration controls: settings gear + clickable water glass + compact [+][-][Reset] pill row
        let h_pad = (12.0 * s).round() as i32;
        let hyd_gear_x = x_hyd + w_hyd as i32 - h_pad - gear_sz as i32;
        hits.push(HomeHitBox {
            x: hyd_gear_x,
            y: y0 + (8.0 * s).round() as i32,
            w: gear_sz,
            h: gear_sz,
            hit: HomeHit::HydrationSettings,
        });
        let glass_w = (48.0 * s).round() as u32;
        let glass_h = (64.0 * s).round() as u32;
        hits.push(HomeHitBox {
            x: x_hyd + h_pad,
            y: y0 + (34.0 * s).round() as i32,
            w: glass_w,
            h: glass_h,
            hit: HomeHit::WaterDelta(1),
        });
        let hb_y = y0 + top_row_h as i32 - (56.0 * s).round() as i32;
        let hb_h = (25.0 * s).round() as u32;
        let hb_gap = (6.0 * s).round() as i32;
        let avail_hb = (w_hyd as i32 - h_pad * 2 - hb_gap * 2).max(90);
        let pm_w = ((avail_hb as f32 * 0.29).round() as i32).clamp((28.0 * s).round() as i32, (44.0 * s).round() as i32) as u32;
        let rst_w = ((avail_hb as f32 * 0.42).round() as i32).clamp((42.0 * s).round() as i32, (64.0 * s).round() as i32) as u32;
        let row_tot = pm_w * 2 + rst_w + (hb_gap * 2) as u32;
        let hb_x0 = x_hyd + ((w_hyd.saturating_sub(row_tot)) / 2) as i32;
        hits.push(HomeHitBox { x: hb_x0, y: hb_y, w: pm_w, h: hb_h, hit: HomeHit::WaterDelta(1) });
        hits.push(HomeHitBox { x: hb_x0 + pm_w as i32 + hb_gap, y: hb_y, w: pm_w, h: hb_h, hit: HomeHit::WaterDelta(-1) });
        hits.push(HomeHitBox { x: hb_x0 + (pm_w as i32 + hb_gap) * 2, y: hb_y, w: rst_w, h: hb_h, hit: HomeHit::WaterReset });

        // Focus Timer controls: mute toggle + 3 segmented mode tabs + [Start] [Reset] [>]
        let t_pad = (14.0 * s).round() as i32;
        let cw_pill = (40.0 * s).round() as u32;
        let mute_sz = (20.0 * s).round() as u32;
        let mute_x = x_timer + w_timer as i32 - t_pad - cw_pill as i32 - (6.0 * s).round() as i32 - mute_sz as i32;
        hits.push(HomeHitBox {
            x: mute_x,
            y: y0 + (9.0 * s).round() as i32,
            w: mute_sz,
            h: mute_sz,
            hit: HomeHit::TimerMuteToggle,
        });
        let seg_x = x_timer + t_pad;
        let seg_w = w_timer.saturating_sub((t_pad * 2) as u32);
        let seg_y = y0 + (34.0 * s).round() as i32;
        let seg_h = (26.0 * s).round() as u32;
        let seg_each = (seg_w / 3).max(40);
        for (mi, mode) in [(0, PomodoroMode::Focus), (1, PomodoroMode::ShortBreak), (2, PomodoroMode::LongBreak)] {
            hits.push(HomeHitBox { x: seg_x + mi * seg_each as i32, y: seg_y, w: seg_each, h: seg_h, hit: HomeHit::TimerMode(mode) });
        }
        let act_y = y0 + top_row_h as i32 - (36.0 * s).round() as i32;
        let act_h = (26.0 * s).round() as u32;
        let skp_w = (30.0 * s).round() as u32;
        let rst_w = (54.0 * s).round() as u32;
        let act_gap = (6.0 * s).round() as i32;
        let start_w = seg_w.saturating_sub(rst_w + skp_w + (act_gap * 2) as u32);
        hits.push(HomeHitBox { x: seg_x, y: act_y, w: start_w, h: act_h, hit: HomeHit::TimerStartPause });
        hits.push(HomeHitBox { x: seg_x + start_w as i32 + act_gap, y: act_y, w: rst_w, h: act_h, hit: HomeHit::TimerReset });
        hits.push(HomeHitBox { x: seg_x + start_w as i32 + rst_w as i32 + act_gap * 2, y: act_y, w: skp_w, h: act_h, hit: HomeHit::TimerSkip });

        // ---------------------------------------------------------------------
        // MIDDLE GRID — Adjustable 3-column layout (Left | Middle | Right)
        // Auto-fits viewport height so 720p @ 100% zoom needs zero vertical scroll
        // ---------------------------------------------------------------------
        let mid_y = y0 + top_row_h as i32 + gap;
        let left_ratio = self.vault.data.col_widths[0].clamp(0.45, 0.82);
        let left_w = ((content_w as i32 - gap) as f32 * left_ratio)
            .round()
            .clamp(340.0 * s, (content_w as f32 - 220.0 * s).max(340.0 * s)) as u32;
        let right_x = x0 + left_w as i32 + gap;
        let right_w = content_w.saturating_sub(left_w + gap as u32);

        let rem_h = avail_h.saturating_sub(top_row_h + (pad_y * 2 + gap) as u32);
        let fit_mid_total_h = rem_h.clamp((310.0 * s).round() as u32, (620.0 * s).round() as u32);

        let is_default_h = |val: f32, def: f32| (val - def).abs() < 1.0;

        // Left/Center area:
        //   Slot 0 = Full-Height Left Column
        //   Slot 1 = Full-Height Right Column
        // Each slot holds either Focus (slot_kind 0 -> card 0) or Notes (slot_kind 1 -> Scratchpad 1 / Diary 2).
        let sk0 = self.today.card_slots[0].min(1);
        let sk1 = self.today.card_slots[1].min(1);
        let notes_card = if self.today.notes_show_diary { 2u8 } else { 1u8 };
        let c0 = if sk0 == 0 { 0u8 } else { notes_card };
        let c1 = if sk1 == 0 { 0u8 } else { notes_card };
        let col_idx0 = if sk0 == 0 { 1u8 } else { 2u8 };
        let col_idx1 = if sk1 == 0 { 1u8 } else { 2u8 };

        let col1_ratio = self.vault.data.col_widths[1].clamp(0.25, 0.75);
        let half_w = ((left_w as i32 - gap) as f32 * col1_ratio)
            .round()
            .clamp(180.0 * s, (left_w as f32 - gap as f32 - 180.0 * s).max(180.0 * s)) as u32;
        let col2_x = x0 + half_w as i32 + gap;
        let col2_w = left_w.saturating_sub(half_w + gap as u32);

        let slot0_h = if self.today.collapsed[col_idx0 as usize] {
            collapsed_h
        } else if is_default_h(self.vault.data.card_heights[0], 310.0) {
            fit_mid_total_h
        } else {
            (self.vault.data.card_heights[0] * s).clamp(220.0 * s, 860.0 * s).round() as u32
        };
        let slot1_h = if self.today.collapsed[col_idx1 as usize] {
            collapsed_h
        } else if is_default_h(self.vault.data.card_heights[1], 310.0) {
            fit_mid_total_h
        } else {
            (self.vault.data.card_heights[1] * s).clamp(220.0 * s, 860.0 * s).round() as u32
        };

        let focus_rect = (x0, mid_y, half_w, slot0_h);
        let notes_rect = (col2_x, mid_y, col2_w, slot1_h);

        if self.today.expanded_card != Some(c0) {
            self.push_prod_card_hits(&mut hits, focus_rect, c0, 0, col_idx0, 0, &self.today.card_modes[c0 as usize], false, s, &mut priority_menu_rect);
        }
        if self.today.expanded_card != Some(c1) {
            self.push_prod_card_hits(&mut hits, notes_rect, c1, 1, col_idx1, 1, &self.today.card_modes[c1 as usize], false, s, &mut priority_menu_rect);
        }
        let mid_col_h = slot0_h.max(slot1_h);
        let ly = mid_y + mid_col_h as i32 + gap;

        // Vertical column width splitters in the gaps between the 3 columns
        let sp_w = (gap as u32).max((10.0 * s).round() as u32);
        hits.push(HomeHitBox {
            x: x0 + half_w as i32,
            y: mid_y,
            w: sp_w,
            h: mid_col_h,
            hit: HomeHit::ResizeCol(0),
        });
        hits.push(HomeHitBox {
            x: x0 + left_w as i32,
            y: mid_y,
            w: sp_w,
            h: mid_col_h,
            hit: HomeHit::ResizeCol(1),
        });

        // Right Column: Single-row ePub Reading Momentum (4x1) + expanded Finished EPUBs
        let mut ry = mid_y;
        let r_btn = (22.0 * s).round() as u32;
        let mom_h = if self.today.collapsed[6] { collapsed_h } else { (104.0 * s).round() as u32 };
        let momentum_rect = (right_x, ry, right_w, mom_h);
        hits.push(HomeHitBox {
            x: right_x + right_w as i32 - (12.0 * s).round() as i32 - r_btn as i32,
            y: ry + (8.0 * s).round() as i32,
            w: r_btn,
            h: r_btn,
            hit: HomeHit::ToggleCollapse(6),
        });
        ry += mom_h as i32 + gap;

        // 2026 Finished EPUBs — utilizes all remaining vertical space flush with Work Diary
        let left_total_mid = (ly - mid_y - gap).max(0) as u32;
        let fit_books_h = left_total_mid
            .saturating_sub(mom_h + gap as u32)
            .max((196.0 * s).round() as u32);
        let books_h = if self.today.collapsed[7] {
            collapsed_h
        } else if is_default_h(self.vault.data.card_heights[3], 355.0) {
            fit_books_h
        } else {
            (self.vault.data.card_heights[3] * s).clamp(196.0 * s, 860.0 * s).round() as u32
        };
        let books_rect = (right_x, ry, right_w, books_h);
        let b_pad = (12.0 * s).round() as i32;
        let cal_sz = (24.0 * s).round() as u32;
        let log_w = (82.0 * s).round() as u32;
        let b_col_x = right_x + right_w as i32 - b_pad - r_btn as i32;
        hits.push(HomeHitBox {
            x: b_col_x,
            y: ry + (8.0 * s).round() as i32,
            w: r_btn,
            h: r_btn,
            hit: HomeHit::ToggleCollapse(7),
        });
        let b_cal_x = b_col_x - (6.0 * s).round() as i32 - cal_sz as i32;
        hits.push(HomeHitBox {
            x: b_cal_x,
            y: ry + (8.0 * s).round() as i32,
            w: cal_sz,
            h: cal_sz,
            hit: HomeHit::BooksCalendarToggle,
        });
        hits.push(HomeHitBox {
            x: b_cal_x - (6.0 * s).round() as i32 - log_w as i32,
            y: ry + (8.0 * s).round() as i32,
            w: log_w,
            h: cal_sz,
            hit: HomeHit::MarkCurrentEpubFinished,
        });

        if !self.today.collapsed[7] {
            // Goal progress bar +/- adjusters
            let goal_y = ry + (42.0 * s).round() as i32;
            hits.push(HomeHitBox { x: right_x + right_w as i32 - b_pad - (44.0 * s).round() as i32, y: goal_y + 5, w: (18.0 * s).round() as u32, h: (18.0 * s).round() as u32, hit: HomeHit::TargetDelta(-1) });
            hits.push(HomeHitBox { x: right_x + right_w as i32 - b_pad - (22.0 * s).round() as i32, y: goal_y + 5, w: (18.0 * s).round() as u32, h: (18.0 * s).round() as u32, hit: HomeHit::TargetDelta(1) });

            let foot_y = ry + books_h as i32 - (32.0 * s).round() as i32;
            match self.today.books_mode {
                BooksDrillMode::Default | BooksDrillMode::MonthFiltered(_, _) => {
                    let list_y = ry + (94.0 * s).round() as i32;
                    let list_h = books_h.saturating_sub((132.0 * s).round() as u32);
                    hits.push(HomeHitBox { x: right_x + b_pad, y: list_y, w: right_w.saturating_sub((b_pad * 2) as u32), h: list_h, hit: HomeHit::BooksScrollArea });
                    if matches!(self.today.books_mode, BooksDrillMode::MonthFiltered(_, _)) {
                        hits.push(HomeHitBox { x: right_x + b_pad, y: foot_y, w: (96.0 * s).round() as u32, h: (22.0 * s).round() as u32, hit: HomeHit::BooksBackDefault });
                    }
                    hits.push(HomeHitBox {
                        x: right_x + right_w as i32 - b_pad - (108.0 * s).round() as i32,
                        y: foot_y,
                        w: (108.0 * s).round() as u32,
                        h: (22.0 * s).round() as u32,
                        hit: HomeHit::BooksCalendarToggle,
                    });
                }
                BooksDrillMode::CalendarMonths(_) => {
                    let nav_y = ry + (92.0 * s).round() as i32;
                    hits.push(HomeHitBox { x: right_x + right_w as i32 - b_pad - (74.0 * s).round() as i32, y: nav_y, w: (22.0 * s).round() as u32, h: (22.0 * s).round() as u32, hit: HomeHit::BooksYearDelta(-1) });
                    hits.push(HomeHitBox { x: right_x + right_w as i32 - b_pad - (22.0 * s).round() as i32, y: nav_y, w: (22.0 * s).round() as u32, h: (22.0 * s).round() as u32, hit: HomeHit::BooksYearDelta(1) });
                    let gx0 = right_x + b_pad;
                    let gy0 = ry + (118.0 * s).round() as i32;
                    let g_gap = (6.0 * s).round() as i32;
                    let cw = ((right_w as i32 - b_pad * 2 - g_gap * 3) / 4).max(40) as u32;
                    let cal_avail_h = books_h.saturating_sub((158.0 * s).round() as u32) as i32;
                    let ch = ((cal_avail_h - g_gap * 2) / 3).clamp((28.0 * s).round() as i32, (62.0 * s).round() as i32) as u32;
                    for m in 1u8..=12 {
                        let col = ((m - 1) % 4) as i32;
                        let row = ((m - 1) / 4) as i32;
                        hits.push(HomeHitBox {
                            x: gx0 + col * (cw as i32 + g_gap),
                            y: gy0 + row * (ch as i32 + g_gap),
                            w: cw,
                            h: ch,
                            hit: HomeHit::BooksSelectMonth(m),
                        });
                    }
                    hits.push(HomeHitBox { x: right_x + b_pad, y: foot_y, w: (92.0 * s).round() as u32, h: (22.0 * s).round() as u32, hit: HomeHit::BooksBackDefault });
                }
            }
            hits.push(HomeHitBox {
                x: right_x,
                y: ry + books_h as i32 - (12.0 * s).round() as i32,
                w: right_w,
                h: (12.0 * s).round() as u32,
                hit: HomeHit::ResizeCard(3),
            });
        }
        ry += books_h as i32 + gap;

        // ---------------------------------------------------------------------
        // OVERLAYS (Expanded Card, Priority Dropdown, Scratchpad Clear Confirm)
        // ---------------------------------------------------------------------
        let mut expanded_rect = None;
        if let Some(exp_c) = self.today.expanded_card {
            let ew = ((920.0 * s).round() as u32).min(avail_w.saturating_sub((48.0 * s).round() as u32));
            let eh = ((620.0 * s).round() as u32).min(avail_h.saturating_sub((36.0 * s).round() as u32));
            let ex = rail_w as i32 + ((avail_w.saturating_sub(ew)) / 2) as i32;
            let ey = top_bars_h as i32 + ((avail_h.saturating_sub(eh)) / 2) as i32;
            let er = (ex, ey, ew, eh);
            expanded_rect = Some(er);
            let ci = (exp_c as usize).min(2);
            self.push_prod_card_hits(&mut hits, er, exp_c, exp_c, exp_c + 1, exp_c, &self.today.card_modes[ci], true, s, &mut priority_menu_rect);
        }

        if let (Some(todo_idx), Some((mx, my, mw, mh))) = (self.today.todo_priority_dropdown, priority_menu_rect) {
            let item_h = ((mh as i32 - 8) / 3).max(20) as u32;
            for (pi, prio) in TodoPriority::ALL.iter().enumerate() {
                hits.push(HomeHitBox {
                    x: mx + 4,
                    y: my + 4 + (pi as i32) * item_h as i32,
                    w: mw.saturating_sub(8),
                    h: item_h,
                    hit: HomeHit::TodoSetPriority(todo_idx, *prio),
                });
            }
        }

        let clear_confirm_rect = if self.today.scratch_clear_confirm {
            let cw = ((460.0 * s).round() as u32).min(avail_w.saturating_sub(32));
            let ch = (176.0 * s).round() as u32;
            let cx = rail_w as i32 + ((avail_w.saturating_sub(cw)) / 2) as i32;
            let cy = top_bars_h as i32 + ((avail_h.saturating_sub(ch)) / 2) as i32;
            let by = cy + ch as i32 - (46.0 * s).round() as i32;
            let bh = (30.0 * s).round() as u32;
            let b_gap = (8.0 * s).round() as i32;
            let pad = (18.0 * s).round() as i32;
            let w_cancel = (78.0 * s).round() as u32;
            let w_discard = (156.0 * s).round() as u32;
            let w_save = (112.0 * s).round() as u32;
            let mut bx = cx + cw as i32 - pad - w_save as i32;
            hits.push(HomeHitBox { x: bx, y: by, w: w_save, h: bh, hit: HomeHit::ScratchClearConfirmSave });
            bx -= b_gap + w_discard as i32;
            hits.push(HomeHitBox { x: bx, y: by, w: w_discard, h: bh, hit: HomeHit::ScratchClearConfirmDiscard });
            bx -= b_gap + w_cancel as i32;
            hits.push(HomeHitBox { x: bx, y: by, w: w_cancel, h: bh, hit: HomeHit::ScratchClearConfirmCancel });
            Some((cx, cy, cw, ch))
        } else {
            None
        };

        let max_bottom = ly.max(ry) - gap + scroll - top_bars_h as i32 + pad_y;
        TodayLayout {
            hits,
            content_total_h: max_bottom.max(0) as u32,
            greeting_rect,
            prayer_rect,
            hydration_rect,
            timer_rect,
            focus_rect,
            notes_rect,
            momentum_rect,
            books_rect,
            expanded_rect,
            priority_menu_rect,
            clear_confirm_rect,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_prod_card(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        lay: &TodayLayout,
        rect: (i32, i32, u32, u32),
        card_idx: u8,
        collapse_idx: u8,
        resize_idx: u8,
        is_expanded: bool,
        pal: &DashboardPalette,
        dark: bool,
        s: f32,
        cur_y: i32,
        cur_m: u8,
    ) {
        let (cx, cy, cw, ch) = rect;
        let pad = (14.0 * s).round() as i32;
        let r_card = 14.0 * s;
        let card_bg = today_card_bg_color(
            self.vault.data.card_tints.get(4 + card_idx as usize).copied().flatten(),
            pal.card,
            dark,
        );
        fill_rounded_rect(buffer, buf_w, buf_h, cx, cy, cw, ch, r_card, card_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, cx, cy, cw, ch, r_card, pal.border);

        let mode = &self.today.card_modes[card_idx as usize];
        let collapsed = !is_expanded && self.today.collapsed[collapse_idx as usize];

        let (dot_col, title, badge_txt, badge_bg, badge_fg, accent_col, accent_soft, new_lbl) = match card_idx {
            0 => {
                let active_done = self.vault.data.todos.iter().filter(|t| !t.archived && t.done).count();
                let active_tot = self.vault.data.todos.iter().filter(|t| !t.archived).count();
                let all_done = self.vault.data.todos.iter().filter(|t| t.done).count();
                let b = if *mode == CardDrillMode::Finder {
                    format!("{all_done} done")
                } else {
                    format!("{active_done}/{active_tot} done")
                };
                (
                    0x0025_63EB,
                    "TODAY'S FOCUS",
                    b,
                    if *mode == CardDrillMode::Finder { pal.accent_soft } else { pal.pill },
                    if *mode == CardDrillMode::Finder { pal.accent } else { pal.muted },
                    0x0025_63EB,
                    if dark { 0x001E_2F4D } else { 0x00EF_F6FF },
                    "+ Add Task",
                )
            }
            1 => {
                let b = if *mode == CardDrillMode::Finder {
                    format!("{} notes", self.scratchpad_total_notes())
                } else {
                    format!("{} chars", self.vault.data.scratchpad.chars().count())
                };
                (
                    0x0010_B981,
                    "SCRATCHPAD",
                    b,
                    if *mode == CardDrillMode::Finder { pal.success_soft } else { pal.pill },
                    if *mode == CardDrillMode::Finder { pal.success } else { pal.muted },
                    0x0005_9669,
                    if dark { 0x0017_3328 } else { 0x00EC_FDF5 },
                    "+ New Note",
                )
            }
            _ => {
                let b = if *mode == CardDrillMode::Finder {
                    format!("{} logged", self.vault.data.diary.len())
                } else {
                    String::new()
                };
                (
                    0x0063_66F1,
                    "DIARY",
                    b,
                    if dark { 0x0027_294D } else { 0x00EE_F2FF },
                    if dark { 0x00A5_B4FC } else { 0x0043_38CA },
                    0x004F_46E5,
                    if dark { 0x0023_2545 } else { 0x00EE_F2FF },
                    "+ New Entry",
                )
            }
        };

        // Header right controls helper
        let in_card = |h: &HomeHitBox| h.x >= cx && h.x < cx + cw as i32 && h.y >= cy && h.y < cy + ch as i32;

        // Header dot + title (or segmented [ Scratchpad | Diary ] toggle pill) + count badge
        draw_circle_dot(buffer, buf_w, buf_h, cx + pad + 4, cy + (22.0 * s).round() as i32, 4.0 * s, dot_col);
        let t_sz = (12.0 * s).max(11.0);
        let tx = cx + pad + (14.0 * s).round() as i32;
        let badge_start_x = if card_idx == 1 || card_idx == 2 {
            let s_hit = lay.hits.iter().find(|h| h.hit == HomeHit::NotesSelectTab(false) && in_card(h));
            let d_hit = lay.hits.iter().find(|h| h.hit == HomeHit::NotesSelectTab(true) && in_card(h));
            if let (Some(sh), Some(dh)) = (s_hit, d_hit) {
                let tot_w = (dh.x + dh.w as i32 - sh.x).max(20) as u32;
                fill_rounded_rect(buffer, buf_w, buf_h, sh.x, sh.y, tot_w, sh.h, 7.0 * s, pal.pill);
                stroke_rounded_rect(buffer, buf_w, buf_h, sh.x, sh.y, tot_w, sh.h, 7.0 * s, pal.border);

                let is_diary = card_idx == 2;
                let s_hov = self.hovered_widget == Some(UiHit::Home(HomeHit::NotesSelectTab(false)));
                let d_hov = self.hovered_widget == Some(UiHit::Home(HomeHit::NotesSelectTab(true)));
                if !is_diary {
                    fill_rounded_rect(buffer, buf_w, buf_h, sh.x + 1, sh.y + 1, sh.w.saturating_sub(2), sh.h.saturating_sub(2), 6.0 * s, accent_col);
                } else if s_hov {
                    fill_rounded_rect(buffer, buf_w, buf_h, sh.x + 1, sh.y + 1, sh.w.saturating_sub(2), sh.h.saturating_sub(2), 6.0 * s, pal.card_inner);
                }
                if is_diary {
                    fill_rounded_rect(buffer, buf_w, buf_h, dh.x + 1, dh.y + 1, dh.w.saturating_sub(2), dh.h.saturating_sub(2), 6.0 * s, accent_col);
                } else if d_hov {
                    fill_rounded_rect(buffer, buf_w, buf_h, dh.x + 1, dh.y + 1, dh.w.saturating_sub(2), dh.h.saturating_sub(2), 6.0 * s, pal.card_inner);
                }
                let seg_sz = (11.0 * s).max(10.0);
                draw_centered_label(buffer, buf_w, buf_h, sh.x, sh.y, sh.w, sh.h, "Scratchpad", seg_sz, if !is_diary { 0x00FF_FFFF } else if s_hov { pal.fg } else { pal.muted }, !is_diary);
                draw_centered_label(buffer, buf_w, buf_h, dh.x, dh.y, dh.w, dh.h, "Diary", seg_sz, if is_diary { 0x00FF_FFFF } else if d_hov { pal.fg } else { pal.muted }, is_diary);
                dh.x + dh.w as i32 + (8.0 * s).round() as i32
            } else {
                draw_text_vcenter(buffer, buf_w, buf_h, tx, cy + (10.0 * s).round() as i32, (24.0 * s).round() as u32, cx + cw as i32 - (170.0 * s).round() as i32, title, t_sz, pal.fg, true);
                tx + measure_text(title, t_sz, true).round() as i32 + (8.0 * s).round() as i32
            }
        } else {
            draw_text_vcenter(buffer, buf_w, buf_h, tx, cy + (10.0 * s).round() as i32, (24.0 * s).round() as u32, cx + cw as i32 - (170.0 * s).round() as i32, title, t_sz, pal.fg, true);
            tx + measure_text(title, t_sz, true).round() as i32 + (8.0 * s).round() as i32
        };
        if !badge_txt.is_empty() {
            let bw = (measure_text(&badge_txt, (10.5 * s).max(9.5), true) + 14.0 * s).round() as u32;
            if badge_start_x + (bw as i32) < cx + cw as i32 - (155.0 * s).round() as i32 {
                fill_rounded_rect(buffer, buf_w, buf_h, badge_start_x, cy + (13.0 * s).round() as i32, bw, (18.0 * s).round() as u32, 9.0 * s, badge_bg);
                draw_centered_label(buffer, buf_w, buf_h, badge_start_x, cy + (13.0 * s).round() as i32, bw, (18.0 * s).round() as u32, &badge_txt, (10.5 * s).max(9.5), badge_fg, true);
            }
        }

        if let Some(cb) = lay.hits.iter().find(|h| h.hit == HomeHit::CardExpandClose && in_card(h)) {
            fill_rounded_rect(buffer, buf_w, buf_h, cb.x, cb.y, cb.w, cb.h, 7.0 * s, pal.pill);
            stroke_rounded_rect(buffer, buf_w, buf_h, cb.x, cb.y, cb.w, cb.h, 7.0 * s, pal.border);
            draw_centered_label(buffer, buf_w, buf_h, cb.x, cb.y, cb.w, cb.h, "Close", (11.0 * s).max(10.0), pal.fg, true);
        }
        if let Some(nb) = lay.hits.iter().find(|h| h.hit == HomeHit::CardNewEntry(card_idx) && in_card(h)) {
            let btn_bg = if card_idx == 2 { 0x001D_4838 } else { accent_col };
            fill_rounded_rect(buffer, buf_w, buf_h, nb.x, nb.y, nb.w, nb.h, 7.0 * s, btn_bg);
            draw_centered_label(buffer, buf_w, buf_h, nb.x, nb.y, nb.w, nb.h, new_lbl, (10.5 * s).max(9.5), 0x00FF_FFFF, true);
        }
        let slot_kind = if card_idx == 0 { 0u8 } else { 1u8 };
        for sb in lay.hits.iter().filter(|h| matches!(h.hit, HomeHit::CardSwapSlot(c, _) if c == slot_kind) && in_card(h)) {
            if let HomeHit::CardSwapSlot(_, target_slot) = sb.hit {
                let hov = self.hovered_widget == Some(UiHit::Home(sb.hit));
                fill_rounded_rect(buffer, buf_w, buf_h, sb.x, sb.y, sb.w, sb.h, 5.0 * s, if hov { accent_soft } else { pal.card_inner });
                stroke_rounded_rect(buffer, buf_w, buf_h, sb.x, sb.y, sb.w, sb.h, 5.0 * s, if hov { accent_col } else { pal.border });
                let lbl = if target_slot == 0 { "Left" } else { "Right" };
                draw_centered_label(buffer, buf_w, buf_h, sb.x, sb.y, sb.w, sb.h, lbl, (10.5 * s).max(9.5), if hov { accent_col } else { pal.muted }, true);
            }
        }
        if let Some(eb) = lay.hits.iter().find(|h| h.hit == HomeHit::CardExpandBtn(card_idx) && in_card(h)) {
            let hov = self.hovered_widget == Some(UiHit::Home(HomeHit::CardExpandBtn(card_idx)));
            if hov {
                fill_rounded_rect(buffer, buf_w, buf_h, eb.x, eb.y, eb.w, eb.h, 6.0 * s, pal.pill);
            }
            let ic = (12.0 * s).round() as i32;
            draw_expand_icon(buffer, buf_w, buf_h, eb.x + (eb.w as i32 - ic) / 2, eb.y + (eb.h as i32 - ic) / 2, ic, if hov { pal.fg } else { pal.muted });
        }
        if let Some(fb) = lay.hits.iter().find(|h| h.hit == HomeHit::CardFinderBtn(card_idx) && in_card(h)) {
            let active = *mode == CardDrillMode::Finder;
            if active || self.hovered_widget == Some(UiHit::Home(HomeHit::CardFinderBtn(card_idx))) {
                fill_rounded_rect(buffer, buf_w, buf_h, fb.x, fb.y, fb.w, fb.h, 6.0 * s, if active { accent_soft } else { pal.pill });
                if active {
                    stroke_rounded_rect(buffer, buf_w, buf_h, fb.x, fb.y, fb.w, fb.h, 6.0 * s, accent_col);
                }
            }
            draw_icon(buffer, buf_w, buf_h, UiIcon::Search, fb.x + (5.0 * s).round() as i32, fb.y + (5.0 * s).round() as i32, (14.0 * s).round() as u32, if active { accent_col } else { pal.muted });
        }
        if let Some(cb) = lay.hits.iter().find(|h| h.hit == HomeHit::CardCalendarBtn(card_idx) && in_card(h)) {
            let active = matches!(mode, CardDrillMode::CalendarMonths(_) | CardDrillMode::CalendarDays(_, _) | CardDrillMode::DayEntries(_));
            if active || self.hovered_widget == Some(UiHit::Home(HomeHit::CardCalendarBtn(card_idx))) {
                fill_rounded_rect(buffer, buf_w, buf_h, cb.x, cb.y, cb.w, cb.h, 6.0 * s, if active { accent_soft } else { pal.pill });
                if active {
                    stroke_rounded_rect(buffer, buf_w, buf_h, cb.x, cb.y, cb.w, cb.h, 6.0 * s, accent_col);
                }
            }
            draw_calendar_icon(buffer, buf_w, buf_h, cb.x + (5.0 * s).round() as i32, cb.y + (5.0 * s).round() as i32, (14.0 * s).round() as i32, if active { accent_col } else { pal.muted });
        }
        if let Some(col_b) = lay.hits.iter().find(|h| h.hit == HomeHit::ToggleCollapse(collapse_idx) && in_card(h)) {
            if self.hovered_widget == Some(UiHit::Home(HomeHit::ToggleCollapse(collapse_idx))) {
                fill_rounded_rect(buffer, buf_w, buf_h, col_b.x, col_b.y, col_b.w, col_b.h, 6.0 * s, pal.pill);
            }
            let ic = (12.0 * s).round() as u32;
            let ix = col_b.x + (col_b.w as i32 - ic as i32) / 2;
            let iy = col_b.y + (col_b.h as i32 - ic as i32) / 2;
            draw_icon(buffer, buf_w, buf_h, if collapsed { UiIcon::ChevronRight } else { UiIcon::ChevronDown }, ix, iy, ic, pal.muted);
        }

        if collapsed {
            return;
        }

        // Header divider
        fill_rect(buffer, buf_w, buf_h, cx + pad, cy + (40.0 * s).round() as i32, cw.saturating_sub((pad * 2) as u32), 1, pal.border);

        let ctx = ProdCardCtx {
            cx,
            cy,
            cw,
            ch,
            pad,
            s,
            dark,
            accent_col,
            accent_soft,
            pal: *pal,
        };

        match mode {
            CardDrillMode::Default => match card_idx {
                0 => self.draw_prod_card_todo_body(buffer, buf_w, buf_h, lay, &ctx),
                1 => self.draw_prod_card_scratchpad_body(buffer, buf_w, buf_h, lay, &ctx),
                _ => self.draw_prod_card_diary_body(buffer, buf_w, buf_h, lay, &ctx),
            },
            CardDrillMode::CalendarMonths(yr) => {
                self.draw_prod_card_calendar_months(buffer, buf_w, buf_h, lay, card_idx, *yr, cur_y, cur_m, &ctx);
            }
            CardDrillMode::CalendarDays(yr, mo) => {
                self.draw_prod_card_calendar_days(buffer, buf_w, buf_h, lay, card_idx, *yr, *mo, &ctx);
            }
            CardDrillMode::DayEntries(ymd) => {
                self.draw_prod_card_day_entries(buffer, buf_w, buf_h, lay, card_idx, ymd, &ctx);
            }
            CardDrillMode::Finder => {
                self.draw_prod_card_finder(buffer, buf_w, buf_h, lay, card_idx, &ctx);
            }
        }

        if !is_expanded {
            let active = self.today.drag_resize == Some(resize_idx)
                || self.hovered_widget == Some(UiHit::Home(HomeHit::ResizeCard(resize_idx)));
            draw_resize_grip(buffer, buf_w, buf_h, cx, cy + ch as i32 - (10.0 * s).round() as i32, cw, (10.0 * s).round() as u32, active, pal);
        }
    }

    fn draw_prod_card_todo_body(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        lay: &TodayLayout,
        ctx: &ProdCardCtx,
    ) {
        let &ProdCardCtx { cx, cy, cw, ch, pad, s, dark, accent_col, pal, .. } = ctx;
        let f_sz = (10.0 * s).max(9.0);
        let mut filter_bottom_y = cy + (74.0 * s).round() as i32;
        for h in &lay.hits {
            if !ctx.contains(h) {
                continue;
            }
            if let HomeHit::TodoFilter(flt) = h.hit {
                let active = self.today.todo_filter == flt;
                let bg = if active { accent_col } else { pal.card_inner };
                let fg = if active { 0x00FF_FFFF } else { pal.muted };
                fill_rounded_rect(buffer, buf_w, buf_h, h.x, h.y, h.w, h.h, 6.0 * s, bg);
                stroke_rounded_rect(buffer, buf_w, buf_h, h.x, h.y, h.w, h.h, 6.0 * s, if active { accent_col } else { pal.border });
                draw_centered_label(buffer, buf_w, buf_h, h.x, h.y, h.w, h.h, flt.label(), f_sz, fg, active);
                filter_bottom_y = filter_bottom_y.max(h.y + h.h as i32);
            }
        }
        if let Some(ab) = lay.hits.iter().find(|h| h.hit == HomeHit::TodoAdd && ctx.contains(h)) {
            fill_rounded_rect(buffer, buf_w, buf_h, ab.x, ab.y, ab.w, ab.h, 7.0 * s, accent_col);
            draw_centered_label(buffer, buf_w, buf_h, ab.x, ab.y, ab.w, ab.h, "+", (16.0 * s).max(13.0), 0x00FF_FFFF, true);
        }

        let (ty, tm, td, _, _) = local_now_civil();
        let today = format_ymd(ty, tm, td);
        let list_y = filter_bottom_y + (8.0 * s).round() as i32;
        let list_h = ((cy + ch as i32 - (44.0 * s).round() as i32) - list_y).max(40) as u32;
        let row_h = (36.0 * s).round() as i32;
        let sub_row_h = (25.0 * s).round() as i32;
        let sorted = self.sorted_todo_indices_for_date(&today);
        let mut total_h_i32 = 0i32;
        for &orig_i in &sorted {
            total_h_i32 += row_h;
            let item = &self.vault.data.todos[orig_i];
            if !item.subtasks.is_empty() && self.today.expanded_todos.contains(&item.id) {
                total_h_i32 += item.subtasks.len() as i32 * sub_row_h + (4.0 * s).round() as i32;
            }
        }
        let total_list_h = total_h_i32 as f32;
        let has_scroll = total_list_h > list_h as f32 + 2.0;
        if sorted.is_empty() {
            let empty_msg = if self.vault.data.todos.iter().all(|t| t.archived) {
                "No active tasks — click + to add a task."
            } else {
                "No tasks match this filter."
            };
            draw_centered_label(buffer, buf_w, buf_h, cx + pad, list_y + 18, cw.saturating_sub((pad * 2) as u32), 24, empty_msg, (11.5 * s).max(10.5), pal.muted, false);
        } else {
            let prio_w = (22.0 * s).round() as u32;
            let prio_h = (20.0 * s).round() as u32;
            let sb_reserve = if has_scroll { (12.0 * s).round() as i32 } else { 0 };
            let chev_hit_w = (20.0 * s).round() as i32;
            let sub_indent = (24.0 * s).round() as i32;
            let mut ry = list_y - self.today.todo_scroll.max(0.0) as i32;
            for orig_i in &sorted {
                let item = &self.vault.data.todos[*orig_i];
                let has_subs = !item.subtasks.is_empty();
                let expanded = has_subs && self.today.expanded_todos.contains(&item.id);
                let row_w = cw.saturating_sub((pad * 2 + sb_reserve) as u32);
                if ry + row_h > list_y && ry < list_y + list_h as i32 {
                    let row_y = ry.max(list_y);
                    let row_draw_h = (row_h - 6).max(18) as u32;
                    let hovered = self.hovered_widget == Some(UiHit::Home(HomeHit::TodoOpenDetail(*orig_i)));
                    let row_bg = if item.done { pal.card_inner } else { pal.card };
                    fill_rounded_rect(buffer, buf_w, buf_h, cx + pad, row_y, row_w, row_draw_h, 8.0 * s, row_bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, cx + pad, row_y, row_w, row_draw_h, 8.0 * s, if hovered { accent_col } else { pal.border });

                    let mut left_off = 0i32;
                    if has_subs {
                        let chev_hov = self.hovered_widget == Some(UiHit::Home(HomeHit::TodoExpandToggle(item.id)));
                        let ic_sz = (11.0 * s).round() as u32;
                        let ix = cx + pad + ((chev_hit_w - ic_sz as i32) / 2);
                        let iy = row_y + ((row_draw_h as i32 - ic_sz as i32) / 2);
                        draw_icon(
                            buffer,
                            buf_w,
                            buf_h,
                            if expanded { UiIcon::ChevronDown } else { UiIcon::ChevronRight },
                            ix,
                            iy,
                            ic_sz,
                            if chev_hov { pal.fg } else { pal.muted },
                        );
                        left_off = chev_hit_w;
                    }

                    let cbx = cx + pad + left_off + if has_subs { (2.0 * s).round() as i32 } else { (9.0 * s).round() as i32 };
                    let cbs = (15.0 * s).round() as u32;
                    let cby = row_y + ((row_draw_h as i32 - cbs as i32) / 2);
                    if item.done {
                        fill_rounded_rect(buffer, buf_w, buf_h, cbx, cby, cbs, cbs, 4.0 * s, accent_col);
                        let chk_sz = (11.0 * s).round() as u32;
                        draw_icon(buffer, buf_w, buf_h, UiIcon::Check, cbx + (cbs as i32 - chk_sz as i32) / 2, cby + (cbs as i32 - chk_sz as i32) / 2, chk_sz, 0x00FF_FFFF);
                    } else {
                        fill_rounded_rect(buffer, buf_w, buf_h, cbx, cby, cbs, cbs, 4.0 * s, pal.card);
                        stroke_rounded_rect(buffer, buf_w, buf_h, cbx, cby, cbs, cbs, 4.0 * s, pal.border);
                    }

                    // Single-letter importance badge (E, H, M, L) on right
                    let prio_x = cx + pad + row_w as i32 - (8.0 * s).round() as i32 - prio_w as i32;
                    let prio_y = row_y + ((row_draw_h as i32 - prio_h as i32) / 2);
                    let (p_bg, p_fg, p_bd) = match item.priority {
                        TodoPriority::Emergency => (
                            if dark { 0x0045_1515 } else { 0x00FE_E2E2 },
                            if dark { 0x00FC_A5A5 } else { 0x00DC_2626 },
                            if dark { 0x0099_1B1B } else { 0x00FC_A5A5 },
                        ),
                        TodoPriority::High => (
                            if dark { 0x003B_2A16 } else { 0x00FF_FBEB },
                            if dark { 0x00FB_BF24 } else { 0x00D9_7706 },
                            if dark { 0x006B_481E } else { 0x00FD_E68A },
                        ),
                        TodoPriority::Medium => (
                            if dark { 0x001E_293B } else { 0x00EF_F6FF },
                            if dark { 0x0093_C5FD } else { 0x0025_63EB },
                            if dark { 0x0037_465C } else { 0x00BF_DBFE },
                        ),
                        TodoPriority::Low => (pal.pill, pal.muted, pal.border),
                    };
                    fill_rounded_rect(buffer, buf_w, buf_h, prio_x, prio_y, prio_w, prio_h, 5.0 * s, p_bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, prio_x, prio_y, prio_w, prio_h, 5.0 * s, p_bd);
                    draw_centered_label(buffer, buf_w, buf_h, prio_x, prio_y, prio_w, prio_h, item.priority.short_letter(), (10.5 * s).max(9.5), p_fg, true);

                    // Deadline pill to the left of importance badge
                    let mut text_max_x = prio_x - (6.0 * s).round() as i32;
                    if let Some((dl_lbl, is_overdue, is_today)) = Self::format_deadline_short(&item.deadline, &today) {
                        let dl_sz = (9.8 * s).max(9.0);
                        let dl_w = (measure_text(&dl_lbl, dl_sz, is_overdue || is_today) + 10.0 * s).round() as i32;
                        let dl_x = prio_x - dl_w - (6.0 * s).round() as i32;
                        if dl_x > cbx + cbs as i32 + 56 {
                            let dl_col = if is_overdue && !item.done {
                                if dark { 0x00FC_A5A5 } else { 0x00DC_2626 }
                            } else if is_today && !item.done {
                                accent_col
                            } else {
                                pal.muted
                            };
                            draw_text_vcenter(buffer, buf_w, buf_h, dl_x + (4.0 * s).round() as i32, row_y, row_draw_h, prio_x - 4, &dl_lbl, dl_sz, dl_col, is_overdue || is_today);
                            text_max_x = dl_x - (4.0 * s).round() as i32;
                        }
                    }

                    // Subtask progress pill (`done/total` + mini progress bar) to the left of deadline
                    if has_subs {
                        let done_cnt = item.subtasks.iter().filter(|st| st.done).count();
                        let tot_cnt = item.subtasks.len();
                        let all_done = done_cnt == tot_cnt;
                        let sub_lbl = format!("{done_cnt}/{tot_cnt}");
                        let sub_sz = (9.2 * s).max(8.5);
                        let lbl_w = measure_text(&sub_lbl, sub_sz, true).ceil() as i32;
                        let bar_w = (22.0 * s).round() as u32;
                        let pill_w = (lbl_w + bar_w as i32 + (14.0 * s).round() as i32) as u32;
                        let pill_h = (16.0 * s).round() as u32;
                        let pill_x = text_max_x - pill_w as i32 - (2.0 * s).round() as i32;
                        let pill_y = row_y + ((row_draw_h as i32 - pill_h as i32) / 2);
                        if pill_x > cbx + cbs as i32 + 44 {
                            let (sp_bg, sp_fg) = if all_done {
                                (pal.success_soft, pal.success)
                            } else {
                                (pal.pill, pal.muted)
                            };
                            fill_rounded_rect(buffer, buf_w, buf_h, pill_x, pill_y, pill_w, pill_h, (pill_h as f32) * 0.5, sp_bg);
                            draw_text_vcenter(buffer, buf_w, buf_h, pill_x + (5.0 * s).round() as i32, pill_y, pill_h, pill_x + pill_w as i32 - bar_w as i32 - 4, &sub_lbl, sub_sz, sp_fg, true);
                            let bx = pill_x + pill_w as i32 - bar_w as i32 - (5.0 * s).round() as i32;
                            let bh = (4.0 * s).round().max(3.0) as u32;
                            let by = pill_y + ((pill_h as i32 - bh as i32) / 2);
                            fill_rounded_rect(buffer, buf_w, buf_h, bx, by, bar_w, bh, (bh as f32) * 0.5, pal.border);
                            let fill_w = ((bar_w as f32) * (done_cnt as f32 / tot_cnt.max(1) as f32)).round() as u32;
                            if fill_w > 0 {
                                fill_rounded_rect(buffer, buf_w, buf_h, bx, by, fill_w.min(bar_w), bh, (bh as f32) * 0.5, pal.success);
                            }
                            text_max_x = pill_x - (5.0 * s).round() as i32;
                        }
                    }

                    // Task title only
                    let tx_task = cbx + cbs as i32 + (9.0 * s).round() as i32;
                    let t_col = if item.done { pal.muted } else { pal.fg };
                    let t_avail = (text_max_x - tx_task).max(20) as f32;
                    let label = truncate_ellipsis(&item.text, t_avail, (11.8 * s).max(10.5), !item.done);
                    draw_text_vcenter(buffer, buf_w, buf_h, tx_task, row_y, row_draw_h, text_max_x, &label, (11.8 * s).max(10.5), t_col, !item.done);
                    if item.done {
                        let tw = measure_text(&label, (11.8 * s).max(10.5), false).min(t_avail).round() as u32;
                        fill_rect(buffer, buf_w, buf_h, tx_task, row_y + (row_draw_h as i32 / 2), tw, 1, pal.muted);
                    }
                }
                ry += row_h;

                // Indented inline subtask rows when expanded
                if expanded {
                    let rail_x = cx + pad + (12.0 * s).round() as i32;
                    let sub_start_y = ry;
                    for (sub_i, sub) in item.subtasks.iter().enumerate() {
                        if ry + sub_row_h > list_y && ry < list_y + list_h as i32 {
                            let sr_y = ry.max(list_y);
                            let sr_h = (sub_row_h - 3).max(14) as u32;
                            let sr_x = cx + pad + sub_indent;
                            let sr_w = row_w.saturating_sub(sub_indent as u32).max(20);
                            let sub_hov = self.hovered_widget == Some(UiHit::Home(HomeHit::TodoSubtaskToggle(*orig_i, sub_i)));
                            fill_rounded_rect(buffer, buf_w, buf_h, sr_x, sr_y, sr_w, sr_h, 6.0 * s, if sub_hov { pal.pill } else { pal.card_inner });
                            let scbx = sr_x + (7.0 * s).round() as i32;
                            let scbs = (12.0 * s).round() as u32;
                            let scby = sr_y + ((sr_h as i32 - scbs as i32) / 2);
                            if sub.done {
                                fill_rounded_rect(buffer, buf_w, buf_h, scbx, scby, scbs, scbs, 3.0 * s, pal.success);
                                let chk_sz = (9.0 * s).round() as u32;
                                draw_icon(buffer, buf_w, buf_h, UiIcon::Check, scbx + (scbs as i32 - chk_sz as i32) / 2, scby + (scbs as i32 - chk_sz as i32) / 2, chk_sz, 0x00FF_FFFF);
                            } else {
                                fill_rounded_rect(buffer, buf_w, buf_h, scbx, scby, scbs, scbs, 3.0 * s, pal.card);
                                stroke_rounded_rect(buffer, buf_w, buf_h, scbx, scby, scbs, scbs, 3.0 * s, pal.border);
                            }
                            let stx = scbx + scbs as i32 + (7.0 * s).round() as i32;
                            let st_max = sr_x + sr_w as i32 - (8.0 * s).round() as i32;
                            let st_avail = (st_max - stx).max(20) as f32;
                            let st_sz = (10.8 * s).max(9.8);
                            let st_lbl = truncate_ellipsis(&sub.text, st_avail, st_sz, false);
                            draw_text_vcenter(buffer, buf_w, buf_h, stx, sr_y, sr_h, st_max, &st_lbl, st_sz, if sub.done { pal.muted } else { pal.fg }, false);
                            if sub.done {
                                let stw = measure_text(&st_lbl, st_sz, false).min(st_avail).round() as u32;
                                fill_rect(buffer, buf_w, buf_h, stx, sr_y + (sr_h as i32 / 2), stw, 1, pal.muted);
                            }
                        }
                        ry += sub_row_h;
                    }
                    let rail_top = sub_start_y.max(list_y);
                    let rail_bot = (ry - 3).min(list_y + list_h as i32);
                    if rail_bot > rail_top {
                        fill_rect(buffer, buf_w, buf_h, rail_x, rail_top, 2, (rail_bot - rail_top) as u32, pal.border);
                    }
                    ry += (4.0 * s).round() as i32;
                }
            }
        }
        draw_scrollbar(buffer, buf_w, buf_h, cx + pad, list_y, cw.saturating_sub((pad * 2) as u32), list_h, self.today.todo_scroll, total_list_h, pal.pill, pal.muted);

        let foot_div_y = cy + ch as i32 - (42.0 * s).round() as i32;
        fill_rect(buffer, buf_w, buf_h, cx + pad, foot_div_y, cw.saturating_sub((pad * 2) as u32), 1, pal.border);
        if let Some(sb) = lay.hits.iter().find(|h| h.hit == HomeHit::TodoSortCycle && ctx.contains(h)) {
            let s_lbl = format!("Sorted by {}", self.today.todo_sort.label());
            let hov = self.hovered_widget == Some(UiHit::Home(HomeHit::TodoSortCycle));
            draw_text_vcenter(buffer, buf_w, buf_h, sb.x, sb.y, sb.h, sb.x + sb.w as i32, &s_lbl, (10.5 * s).max(9.5), if hov { accent_col } else { pal.muted }, hov);
        }
        if let Some(cb) = lay.hits.iter().find(|h| h.hit == HomeHit::TodoClearDone && ctx.contains(h)) {
            draw_centered_label(buffer, buf_w, buf_h, cb.x, cb.y, cb.w, cb.h, "Clear completed", (10.5 * s).max(9.5), accent_col, true);
        }
    }

    fn draw_prod_card_scratchpad_body(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        lay: &TodayLayout,
        ctx: &ProdCardCtx,
    ) {
        let &ProdCardCtx { cx, cy, cw, ch, pad, s, accent_col, pal, .. } = ctx;
        if let Some(sb) = lay.hits.iter().find(|h| h.hit == HomeHit::Scratchpad && ctx.contains(h)) {
            let focused = self.today.focus == HomeFocusField::Scratchpad;
            fill_rounded_rect(buffer, buf_w, buf_h, sb.x, sb.y, sb.w, sb.h, 10.0 * s, pal.card_inner);
            stroke_rounded_rect(buffer, buf_w, buf_h, sb.x, sb.y, sb.w, sb.h, 10.0 * s, if focused { accent_col } else { pal.border });
            let style = mono_style((12.0 * s).max(11.0), false);
            let lh = (19.0 * s).round() as i32;
            let line_cnt = draw_editable_multiline(
                buffer, buf_w, buf_h, sb.x, sb.y, sb.w, sb.h,
                &self.vault.data.scratchpad,
                "Type quick notes, quotes, or snippets...",
                focused, self.today.edit_cursor, self.today.edit_anchor,
                self.today.scratch_scroll, style, lh, pal.fg, pal.muted, accent_col, s,
            );
            draw_scrollbar(buffer, buf_w, buf_h, sb.x, sb.y, sb.w, sb.h, self.today.scratch_scroll, (line_cnt as i32 * lh + 20) as f32, pal.pill, pal.muted);
        }
        let foot_div_y = cy + ch as i32 - (50.0 * s).round() as i32;
        fill_rect(buffer, buf_w, buf_h, cx + pad, foot_div_y, cw.saturating_sub((pad * 2) as u32), 1, pal.border);
        let fmt_labels = ["B", "I", "U", "•"];
        let mut fmt_right = cx + pad;
        for (k, lbl) in fmt_labels.iter().enumerate() {
            if let Some(fb) = lay.hits.iter().find(|h| h.hit == HomeHit::FormatText(1, k as u8) && ctx.contains(h)) {
                let hov = self.hovered_widget == Some(UiHit::Home(HomeHit::FormatText(1, k as u8)));
                fill_rounded_rect(buffer, buf_w, buf_h, fb.x, fb.y, fb.w, fb.h, 6.0 * s, if hov { pal.accent_soft } else { pal.card_inner });
                stroke_rounded_rect(buffer, buf_w, buf_h, fb.x, fb.y, fb.w, fb.h, 6.0 * s, if hov { accent_col } else { pal.border });
                let col = if hov { accent_col } else { pal.fg };
                draw_centered_label(buffer, buf_w, buf_h, fb.x, fb.y, fb.w, fb.h, lbl, (11.0 * s).max(10.0), col, k == 0);
                if k == 2 {
                    let uy = fb.y + fb.h as i32 - (5.0 * s).round() as i32;
                    fill_rect(buffer, buf_w, buf_h, fb.x + (6.0 * s).round() as i32, uy, fb.w.saturating_sub((12.0 * s).round() as u32), 1, col);
                }
                fmt_right = fmt_right.max(fb.x + fb.w as i32);
            }
        }
        let dirty = self.scratchpad_is_dirty();
        let status_col = if dirty { 0x00D9_7706 } else { 0x0010_B981 };
        let status_txt = if dirty { "Unsaved" } else { "Saved" };
        let sy = cy + ch as i32 - (30.0 * s).round() as i32;
        let status_x = fmt_right + (8.0 * s).round() as i32;
        let status_max_x = cx + cw as i32 - (168.0 * s).round() as i32;
        if status_x + (48.0 * s).round() as i32 <= status_max_x {
            draw_circle_dot(buffer, buf_w, buf_h, status_x + 4, sy, 3.0 * s, status_col);
            draw_text_vcenter(buffer, buf_w, buf_h, status_x + 12, sy - 10, 20, status_max_x, status_txt, (10.5 * s).max(9.5), pal.muted, false);
        }
        if let Some(cb) = lay.hits.iter().find(|h| h.hit == HomeHit::ScratchpadClear && ctx.contains(h)) {
            fill_rounded_rect(buffer, buf_w, buf_h, cb.x, cb.y, cb.w, cb.h, 8.0 * s, pal.pill);
            stroke_rounded_rect(buffer, buf_w, buf_h, cb.x, cb.y, cb.w, cb.h, 8.0 * s, pal.border);
            draw_centered_label(buffer, buf_w, buf_h, cb.x, cb.y, cb.w, cb.h, "Clear pad", (11.0 * s).max(10.0), pal.fg, true);
        }
        if let Some(sb) = lay.hits.iter().find(|h| h.hit == HomeHit::ScratchpadSave && ctx.contains(h)) {
            fill_rounded_rect(buffer, buf_w, buf_h, sb.x, sb.y, sb.w, sb.h, 8.0 * s, accent_col);
            draw_centered_label(buffer, buf_w, buf_h, sb.x, sb.y, sb.w, sb.h, "Save pad", (11.0 * s).max(10.0), 0x00FF_FFFF, true);
        }
    }

    fn draw_prod_card_diary_body(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        lay: &TodayLayout,
        ctx: &ProdCardCtx,
    ) {
        let &ProdCardCtx { cx, cy, cw, ch, pad, s, accent_col, pal, .. } = ctx;
        if let Some(db) = lay.hits.iter().find(|h| h.hit == HomeHit::DiaryInput && ctx.contains(h)) {
            let focused = self.today.focus == HomeFocusField::DiaryInput;
            fill_rounded_rect(buffer, buf_w, buf_h, db.x, db.y, db.w, db.h, 10.0 * s, pal.card_inner);
            stroke_rounded_rect(buffer, buf_w, buf_h, db.x, db.y, db.w, db.h, 10.0 * s, if focused { accent_col } else { pal.border });
            let style = TextStyle::ui((12.0 * s).max(11.0), false);
            let lh = (19.0 * s).round() as i32;
            let line_cnt = draw_editable_multiline(
                buffer, buf_w, buf_h, db.x, db.y, db.w, db.h,
                &self.today.diary_input,
                "Capture daily takeaways, reading revelations, blockers, and next steps...",
                focused, self.today.edit_cursor, self.today.edit_anchor,
                self.today.diary_scroll, style, lh, pal.fg, pal.muted, accent_col, s,
            );
            draw_scrollbar(buffer, buf_w, buf_h, db.x, db.y, db.w, db.h, self.today.diary_scroll, (line_cnt as i32 * lh + 20) as f32, pal.pill, pal.muted);
        }
        let foot_y = cy + ch as i32 - (44.0 * s).round() as i32;
        let fmt_labels = ["B", "I", "U", "•"];
        let mut fmt_right = cx + pad;
        for (k, lbl) in fmt_labels.iter().enumerate() {
            if let Some(fb) = lay.hits.iter().find(|h| h.hit == HomeHit::FormatText(2, k as u8) && ctx.contains(h)) {
                let hov = self.hovered_widget == Some(UiHit::Home(HomeHit::FormatText(2, k as u8)));
                fill_rounded_rect(buffer, buf_w, buf_h, fb.x, fb.y, fb.w, fb.h, 6.0 * s, if hov { pal.accent_soft } else { pal.card_inner });
                stroke_rounded_rect(buffer, buf_w, buf_h, fb.x, fb.y, fb.w, fb.h, 6.0 * s, if hov { accent_col } else { pal.border });
                let col = if hov { accent_col } else { pal.fg };
                draw_centered_label(buffer, buf_w, buf_h, fb.x, fb.y, fb.w, fb.h, lbl, (11.0 * s).max(10.0), col, k == 0);
                if k == 2 {
                    let uy = fb.y + fb.h as i32 - (5.0 * s).round() as i32;
                    fill_rect(buffer, buf_w, buf_h, fb.x + (6.0 * s).round() as i32, uy, fb.w.saturating_sub((12.0 * s).round() as u32), 1, col);
                }
                fmt_right = fmt_right.max(fb.x + fb.w as i32);
            }
        }
        let hint_x = fmt_right + (8.0 * s).round() as i32;
        let hint_max_x = cx + cw as i32 - (168.0 * s).round() as i32;
        if hint_x + (70.0 * s).round() as i32 <= hint_max_x {
            draw_text_vcenter(buffer, buf_w, buf_h, hint_x, foot_y, (28.0 * s).round() as u32, hint_max_x, "Archived to logbook", (10.5 * s).max(9.5), pal.muted, false);
        }
        if let Some(cb) = lay.hits.iter().find(|h| h.hit == HomeHit::DiaryClear && ctx.contains(h)) {
            fill_rounded_rect(buffer, buf_w, buf_h, cb.x, cb.y, cb.w, cb.h, 8.0 * s, pal.pill);
            draw_centered_label(buffer, buf_w, buf_h, cb.x, cb.y, cb.w, cb.h, "Clear", (11.0 * s).max(10.0), pal.fg, true);
        }
        if let Some(sb) = lay.hits.iter().find(|h| h.hit == HomeHit::DiarySave && ctx.contains(h)) {
            fill_rounded_rect(buffer, buf_w, buf_h, sb.x, sb.y, sb.w, sb.h, 8.0 * s, 0x001D_4838);
            draw_centered_label(buffer, buf_w, buf_h, sb.x, sb.y, sb.w, sb.h, "Save Entry", (11.0 * s).max(10.0), 0x00FF_FFFF, true);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_prod_card_calendar_months(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        lay: &TodayLayout,
        card_idx: u8,
        yr: i32,
        cur_y: i32,
        cur_m: u8,
        ctx: &ProdCardCtx,
    ) {
        let &ProdCardCtx { cx, cy, cw, ch, pad, s, dark, accent_col, pal, .. } = ctx;
        let nav_y = cy + (39.0 * s).round() as i32;
        let nav_h = (20.0 * s).round() as u32;
        draw_text_vcenter(buffer, buf_w, buf_h, cx + pad, nav_y, nav_h, cx + cw as i32 - (96.0 * s).round() as i32, &format!("{yr} Monthly Archive"), (11.5 * s).max(10.5), pal.fg, true);
        for (delta, lbl) in [(-1i8, "<"), (1i8, ">")] {
            if let Some(yb) = lay.hits.iter().find(|h| h.hit == HomeHit::CardYearDelta(card_idx, delta) && ctx.contains(h)) {
                fill_rounded_rect(buffer, buf_w, buf_h, yb.x, yb.y, yb.w, yb.h, 5.0 * s, pal.pill);
                draw_centered_label(buffer, buf_w, buf_h, yb.x, yb.y, yb.w, yb.h, lbl, (10.5 * s).max(9.5), pal.fg, true);
            }
        }
        let yr_lbl = format!("{yr}");
        draw_centered_mono(buffer, buf_w, buf_h, cx + cw as i32 - pad - (50.0 * s).round() as i32, nav_y, (28.0 * s).round() as u32, nav_h, &yr_lbl, (10.5 * s).max(9.5), pal.fg, true);

        let mut year_total = 0usize;
        for mo in 1u8..=12 {
            if let Some(mb) = lay.hits.iter().find(|h| h.hit == HomeHit::CardSelectMonth(card_idx, mo) && ctx.contains(h)) {
                let cnt = self.card_count_for_month(card_idx, yr, mo);
                year_total += cnt;
                let is_cur = yr == cur_y && mo == cur_m;
                let bg = if is_cur { pal.success_soft } else if cnt > 0 { pal.card } else { pal.card_inner };
                let bd = if is_cur { 0x0010_B981 } else if cnt > 0 { pal.border } else { pal.pill };
                fill_rounded_rect(buffer, buf_w, buf_h, mb.x, mb.y, mb.w, mb.h, 7.0 * s, bg);
                stroke_rounded_rect(buffer, buf_w, buf_h, mb.x, mb.y, mb.w, mb.h, 7.0 * s, bd);
                let m_col = if is_cur { pal.success } else if cnt > 0 { pal.fg } else { pal.muted };
                let cnt_col = if is_cur { pal.success } else if cnt > 0 { accent_col } else { pal.muted };
                if mb.h < (34.0 * s).round() as u32 {
                    draw_text_vcenter(buffer, buf_w, buf_h, mb.x + (7.0 * s).round() as i32, mb.y, mb.h, mb.x + mb.w as i32 - 20, month_upper(mo), (9.5 * s).max(8.5), m_col, true);
                    let c_str = cnt.to_string();
                    let c_w = measure_text(&c_str, (10.5 * s).max(9.5), cnt > 0).round() as i32;
                    draw_text_vcenter(buffer, buf_w, buf_h, mb.x + mb.w as i32 - c_w - (7.0 * s).round() as i32, mb.y, mb.h, mb.x + mb.w as i32 - 4, &c_str, (10.5 * s).max(9.5), cnt_col, cnt > 0);
                } else {
                    draw_centered_label(buffer, buf_w, buf_h, mb.x, mb.y + 3, mb.w, (15.0 * s).round() as u32, month_upper(mo), (10.0 * s).max(9.0), m_col, true);
                    if is_cur {
                        draw_circle_dot(buffer, buf_w, buf_h, mb.x + mb.w as i32 - 7, mb.y + 9, 2.2 * s, 0x0010_B981);
                    }
                    draw_centered_mono(buffer, buf_w, buf_h, mb.x, mb.y + mb.h as i32 / 2 - 2, mb.w, (16.0 * s).round() as u32, &cnt.to_string(), (12.0 * s).max(11.0), cnt_col, cnt > 0);
                }
            }
        }
        let foot_div_y = cy + ch as i32 - (32.0 * s).round() as i32;
        fill_rect(buffer, buf_w, buf_h, cx + pad, foot_div_y, cw.saturating_sub((pad * 2) as u32), 1, pal.border);
        let link_col = if dark { 0x0060_A5FA } else { 0x0025_63EB };
        if let Some(bb) = lay.hits.iter().find(|h| h.hit == HomeHit::CardBackBtn(card_idx) && ctx.contains(h)) {
            let ic = (10.0 * s).round() as u32;
            draw_icon(buffer, buf_w, buf_h, UiIcon::ChevronLeft, bb.x, bb.y + (bb.h as i32 - ic as i32) / 2, ic, link_col);
            draw_text_vcenter(buffer, buf_w, buf_h, bb.x + ic as i32 + 3, bb.y, bb.h, bb.x + bb.w as i32, "Back", (10.5 * s).max(9.5), link_col, true);
        }
        let summary = format!("{year_total} items recorded in {yr}");
        let sw = measure_text(&summary, (10.0 * s).max(9.0), false).round() as i32;
        draw_text_vcenter(buffer, buf_w, buf_h, cx + cw as i32 - pad - sw, foot_div_y + 4, (22.0 * s).round() as u32, cx + cw as i32 - pad, &summary, (10.0 * s).max(9.0), pal.muted, false);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_prod_card_calendar_days(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        lay: &TodayLayout,
        card_idx: u8,
        yr: i32,
        mo: u8,
        ctx: &ProdCardCtx,
    ) {
        let &ProdCardCtx { cx, cy, cw, ch, pad, s, dark, accent_col, accent_soft, pal } = ctx;
        let hdr_y = cy + (39.0 * s).round() as i32;
        draw_text_vcenter(buffer, buf_w, buf_h, cx + pad, hdr_y, (18.0 * s).round() as u32, cx + cw as i32 - pad, &format!("{} {yr} — Select a day", month_short(mo)), (11.5 * s).max(10.5), pal.fg, true);
        let g_gap = (3.0 * s).round() as i32;
        let cell_w = ((cw as i32 - pad * 2 - g_gap * 6) / 7).max(20) as u32;
        for (wi, wd) in ["S", "M", "T", "W", "T", "F", "S"].iter().enumerate() {
            draw_centered_label(buffer, buf_w, buf_h, cx + pad + (wi as i32) * (cell_w as i32 + g_gap), cy + (57.0 * s).round() as i32, cell_w, 14, wd, (9.5 * s).max(8.5), pal.muted, true);
        }
        let days = days_in_month(yr, mo);
        for day in 1u8..=days {
            if let Some(db) = lay.hits.iter().find(|h| h.hit == HomeHit::CardSelectDay(card_idx, day) && ctx.contains(h)) {
                let cnt = self.card_count_for_day(card_idx, yr, mo, day);
                let bg = if cnt > 0 { accent_soft } else { pal.card_inner };
                fill_rounded_rect(buffer, buf_w, buf_h, db.x, db.y, db.w, db.h, 5.0 * s, bg);
                if cnt > 0 {
                    stroke_rounded_rect(buffer, buf_w, buf_h, db.x, db.y, db.w, db.h, 5.0 * s, accent_col);
                }
                let lbl = if cnt > 0 { format!("{day} ({cnt})") } else { format!("{day}") };
                draw_centered_label(buffer, buf_w, buf_h, db.x, db.y, db.w, db.h, &lbl, (9.5 * s).max(8.5), if cnt > 0 { accent_col } else { pal.muted }, cnt > 0);
            }
        }
        let foot_div_y = cy + ch as i32 - (32.0 * s).round() as i32;
        fill_rect(buffer, buf_w, buf_h, cx + pad, foot_div_y, cw.saturating_sub((pad * 2) as u32), 1, pal.border);
        let link_col = if dark { 0x0060_A5FA } else { 0x0025_63EB };
        if let Some(bb) = lay.hits.iter().find(|h| h.hit == HomeHit::CardBackBtn(card_idx) && ctx.contains(h)) {
            let ic = (10.0 * s).round() as u32;
            draw_icon(buffer, buf_w, buf_h, UiIcon::ChevronLeft, bb.x, bb.y + (bb.h as i32 - ic as i32) / 2, ic, link_col);
            draw_text_vcenter(buffer, buf_w, buf_h, bb.x + ic as i32 + 3, bb.y, bb.h, bb.x + bb.w as i32, "Months", (10.5 * s).max(9.5), link_col, true);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_prod_card_day_entries(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        lay: &TodayLayout,
        card_idx: u8,
        ymd: &str,
        ctx: &ProdCardCtx,
    ) {
        let &ProdCardCtx { cx, cy, cw, ch, pad, s, dark, accent_col, pal, .. } = ctx;
        let hdr_y = cy + (42.0 * s).round() as i32;
        draw_text_vcenter(buffer, buf_w, buf_h, cx + pad, hdr_y, (20.0 * s).round() as u32, cx + cw as i32 - pad, &format_pretty_date(ymd), (11.5 * s).max(10.5), pal.fg, true);
        let mut ey = cy + (66.0 * s).round() as i32;
        let max_y = cy + ch as i32 - (38.0 * s).round() as i32;
        let inner_w = cw.saturating_sub((pad * 2) as u32);
        let mut found = false;
        match card_idx {
            0 => {
                for t in self.vault.data.todos.iter().filter(|t| t.date == ymd) {
                    found = true;
                    if ey + 26 > max_y { break; }
                    fill_rounded_rect(buffer, buf_w, buf_h, cx + pad, ey, inner_w, 24, 6.0 * s, pal.card_inner);
                    let mark = if t.done { "[x]" } else { "[ ]" };
                    let line = format!("{mark} {}  ({})", t.text, t.priority.label());
                    draw_text_vcenter(buffer, buf_w, buf_h, cx + pad + 8, ey, 24, cx + cw as i32 - pad - 8, &line, (11.0 * s).max(10.0), pal.fg, false);
                    ey += 28;
                }
            }
            1 => {
                let notes: Vec<String> = self.vault.data.scratchpad_notes.iter().filter(|n| n.date == ymd).map(|n| format!("{} — {}", n.time, n.text)).collect();
                if !notes.is_empty() {
                    for note in notes {
                        found = true;
                        for ln in wrap_lines(&note, inner_w as f32 - 16.0, (11.5 * s).max(10.5)) {
                            if ey + 18 > max_y { break; }
                            draw_text_clipped(buffer, buf_w, buf_h, cx + pad + 6, ey, cx + cw as i32 - pad - 6, &ln, (11.5 * s).max(10.5), pal.fg, false);
                            ey += 18;
                        }
                        ey += 6;
                    }
                } else if let Some(txt) = self.vault.data.scratchpad_history.get(ymd) {
                    if !txt.trim().is_empty() {
                        found = true;
                        for ln in wrap_lines(txt, inner_w as f32 - 16.0, (11.5 * s).max(10.5)) {
                            if ey + 18 > max_y { break; }
                            draw_text_clipped(buffer, buf_w, buf_h, cx + pad + 6, ey, cx + cw as i32 - pad - 6, &ln, (11.5 * s).max(10.5), pal.fg, false);
                            ey += 18;
                        }
                    }
                }
            }
            _ => {
                for d in self.vault.data.diary.iter().filter(|d| d.date == ymd) {
                    found = true;
                    if ey + 20 > max_y { break; }
                    draw_text_clipped(buffer, buf_w, buf_h, cx + pad + 4, ey, cx + cw as i32 - pad, &d.time, (10.5 * s).max(9.5), accent_col, true);
                    ey += 16;
                    for ln in wrap_lines(&d.text, inner_w as f32 - 12.0, (11.5 * s).max(10.5)) {
                        if ey + 18 > max_y { break; }
                        draw_text_clipped(buffer, buf_w, buf_h, cx + pad + 4, ey, cx + cw as i32 - pad - 4, &ln, (11.5 * s).max(10.5), pal.fg, false);
                        ey += 18;
                    }
                    ey += 6;
                }
            }
        }
        if !found {
            draw_centered_label(buffer, buf_w, buf_h, cx + pad, ey + 8, inner_w, 22, "No archived entries for this date.", (11.5 * s).max(10.5), pal.muted, false);
        }
        let foot_div_y = cy + ch as i32 - (32.0 * s).round() as i32;
        fill_rect(buffer, buf_w, buf_h, cx + pad, foot_div_y, cw.saturating_sub((pad * 2) as u32), 1, pal.border);
        let link_col = if dark { 0x0060_A5FA } else { 0x0025_63EB };
        if let Some(bb) = lay.hits.iter().find(|h| h.hit == HomeHit::CardBackBtn(card_idx) && ctx.contains(h)) {
            let ic = (10.0 * s).round() as u32;
            draw_icon(buffer, buf_w, buf_h, UiIcon::ChevronLeft, bb.x, bb.y + (bb.h as i32 - ic as i32) / 2, ic, link_col);
            draw_text_vcenter(buffer, buf_w, buf_h, bb.x + ic as i32 + 3, bb.y, bb.h, bb.x + bb.w as i32, "Days", (10.5 * s).max(9.5), link_col, true);
        }
    }

    fn draw_prod_card_finder(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        lay: &TodayLayout,
        card_idx: u8,
        ctx: &ProdCardCtx,
    ) {
        let &ProdCardCtx { cx, cy, cw, ch, pad, s, dark, accent_col, accent_soft, pal } = ctx;
        let q = &self.today.finder_queries[card_idx as usize];
        let focused = self.today.focus == HomeFocusField::Finder(card_idx);
        if let Some(ib) = lay.hits.iter().find(|h| h.hit == HomeHit::CardFinderInput(card_idx) && ctx.contains(h)) {
            let full_w = cw.saturating_sub((pad * 2) as u32);
            fill_rounded_rect(buffer, buf_w, buf_h, ib.x, ib.y, full_w, ib.h, 9.0 * s, accent_soft);
            stroke_rounded_rect(buffer, buf_w, buf_h, ib.x, ib.y, full_w, ib.h, 9.0 * s, if focused { accent_col } else { pal.border });
            draw_icon(buffer, buf_w, buf_h, UiIcon::Search, ib.x + (9.0 * s).round() as i32, ib.y + (7.0 * s).round() as i32, (14.0 * s).round() as u32, accent_col);
            let ph = match card_idx {
                0 => "Search tasks by title or priority...",
                1 => "Search scratch notes, quotes, snippets...",
                _ => "Search reflection logbook, takeaways...",
            };
            let style = TextStyle::ui((11.5 * s).max(10.5), false);
            draw_editable_singleline(
                buffer,
                buf_w,
                buf_h,
                ib.x,
                ib.y,
                full_w,
                ib.h,
                (28.0 * s).round() as i32,
                28,
                q,
                ph,
                focused,
                self.today.edit_cursor,
                self.today.edit_anchor,
                style,
                pal.fg,
                pal.muted,
                accent_col,
            );
        }
        if let Some(cb) = lay.hits.iter().find(|h| h.hit == HomeHit::CardFinderClear(card_idx) && ctx.contains(h)) {
            draw_centered_label(buffer, buf_w, buf_h, cb.x, cb.y, cb.w, cb.h, "x", (11.0 * s).max(10.0), pal.muted, true);
        }

        let results = self.finder_results(card_idx);
        let total_pool = match card_idx {
            0 => self.vault.data.todos.len(),
            1 => self.scratchpad_total_notes(),
            _ => self.vault.data.diary.len(),
        };
        let status_y = cy + (77.0 * s).round() as i32;
        let noun = match card_idx {
            0 => "matching tasks",
            1 => "matching notes",
            _ => "matching log entries",
        };
        draw_text_vcenter(buffer, buf_w, buf_h, cx + pad, status_y, 16, cx + cw as i32 - pad, &format!("Found {} {noun}", results.len()), (10.5 * s).max(9.5), pal.muted, true);

        let wide_mode = cw > (520.0 * s).round() as u32;
        for (idx, (d_ymd, meta, body)) in results.iter().enumerate() {
            let Some(rb) = lay.hits.iter().find(|h| h.hit == HomeHit::CardFinderPickDate(card_idx, idx) && ctx.contains(h)) else {
                break;
            };
            let bg = if idx == 0 { accent_soft } else { pal.card };
            fill_rounded_rect(buffer, buf_w, buf_h, rb.x, rb.y, rb.w, rb.h, 8.0 * s, bg);
            stroke_rounded_rect(buffer, buf_w, buf_h, rb.x, rb.y, rb.w, rb.h, 8.0 * s, if idx == 0 { accent_col } else { pal.border });

            if wide_mode && rb.h >= (58.0 * s).round() as u32 {
                draw_text_clipped(buffer, buf_w, buf_h, rb.x + 10, rb.y + 6, rb.x + rb.w as i32 - 54, &format_pretty_date(d_ymd), (10.5 * s).max(9.5), pal.fg, true);
                draw_text_clipped(buffer, buf_w, buf_h, rb.x + rb.w as i32 - 46, rb.y + 6, rb.x + rb.w as i32 - 8, meta, (10.0 * s).max(9.0), pal.muted, false);
                fill_rect(buffer, buf_w, buf_h, rb.x + 10, rb.y + 21, rb.w.saturating_sub(20), 1, pal.border);
                let lines = wrap_lines(body, (rb.w as f32 - 20.0).max(60.0), (10.5 * s).max(9.5));
                let mut ly = rb.y + 26;
                for ln in lines.iter().take(2) {
                    if ly + 14 <= rb.y + rb.h as i32 {
                        draw_text_clipped(buffer, buf_w, buf_h, rb.x + 10, ly, rb.x + rb.w as i32 - 10, ln, (10.5 * s).max(9.5), pal.fg, false);
                    }
                    ly += 15;
                }
            } else {
                let line1 = truncate_ellipsis(body, (rb.w as f32 - 22.0).max(60.0), (11.0 * s).max(10.0), true);
                draw_text_clipped(buffer, buf_w, buf_h, rb.x + 10, rb.y + 5, rb.x + rb.w as i32 - 10, &line1, (11.0 * s).max(10.0), pal.fg, true);
                let sub = format!("{meta} • {}", format_pretty_date(d_ymd));
                let line2 = truncate_ellipsis(&sub, (rb.w as f32 - 22.0).max(60.0), (9.5 * s).max(8.5), false);
                draw_text_clipped(buffer, buf_w, buf_h, rb.x + 10, rb.y + rb.h as i32 - 16, rb.x + rb.w as i32 - 10, &line2, (9.5 * s).max(8.5), pal.muted, false);
            }
        }
        if results.is_empty() {
            draw_centered_label(buffer, buf_w, buf_h, cx + pad, cy + (104.0 * s).round() as i32, cw.saturating_sub((pad * 2) as u32), 22, "No matching records found.", (11.0 * s).max(10.0), pal.muted, false);
        }

        let foot_div_y = cy + ch as i32 - (32.0 * s).round() as i32;
        fill_rect(buffer, buf_w, buf_h, cx + pad, foot_div_y, cw.saturating_sub((pad * 2) as u32), 1, pal.border);
        let link_col = if dark { 0x0060_A5FA } else { 0x0025_63EB };
        if let Some(bb) = lay.hits.iter().find(|h| h.hit == HomeHit::CardBackBtn(card_idx) && ctx.contains(h)) {
            let ic = (10.0 * s).round() as u32;
            draw_icon(buffer, buf_w, buf_h, UiIcon::ChevronLeft, bb.x, bb.y + (bb.h as i32 - ic as i32) / 2, ic, link_col);
            draw_text_vcenter(buffer, buf_w, buf_h, bb.x + ic as i32 + 3, bb.y, bb.h, bb.x + bb.w as i32, "Close Search", (10.5 * s).max(9.5), link_col, true);
        }
        let foot_r = format!("{} of {total_pool} matching", results.len());
        let frw = measure_text(&foot_r, (10.0 * s).max(9.0), false).round() as i32;
        draw_text_vcenter(buffer, buf_w, buf_h, cx + cw as i32 - pad - frw, foot_div_y + 4, (22.0 * s).round() as u32, cx + cw as i32 - pad, &foot_r, (10.0 * s).max(9.0), pal.muted, false);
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
        let pal = DashboardPalette::from_reading_filter_and_theme(self.reading_filter, self.ui_theme_mode);
        let dark = DashboardPalette::is_dark(self.reading_filter, self.ui_theme_mode);
        let lay = self.layout_today_page(buf_w, buf_h, top_bars_h, status_bar_h, sf);
        let avail_h = buf_h.saturating_sub(top_bars_h + status_bar_h);
        let rail_w = self.format_rail_width_px(sf);
        let clip_top = top_bars_h as i32;
        let clip_bot = (top_bars_h + avail_h) as i32;
        let r_card = 14.0 * s;

        fill_rect(buffer, buf_w, buf_h, rail_w as i32, clip_top, buf_w.saturating_sub(rail_w), avail_h, pal.bg);

        let (y, m, d, hr, mn, sec) = local_now_civil_hms();
        let wd = weekday_from_ymd(y, m, d);
        let today = format_ymd(y, m, d);
        let now_min = hr as u16 * 60 + mn as u16;
        let sage_brand = if dark { 0x001A_4A3A } else { 0x001D_4838 };
        let sage_fg = if dark { 0x006E_E7B7 } else { 0x001D_4838 };
        let coral_brand = 0x00E1_4D3F;

        self.draw_today_vital_row(
            buffer, buf_w, buf_h, &lay, &pal, dark, s, r_card, clip_top, clip_bot, y, m, d, hr,
            mn, sec, wd, &today, now_min, sage_brand, sage_fg, coral_brand,
        );

        // =====================================================================
        // MIDDLE LEFT/CENTER CARDS: SWAPPABLE 2-COLUMN GRID (Focus | Scratchpad/Diary)
        // =====================================================================
        let notes_card = if self.today.notes_show_diary { 2u8 } else { 1u8 };
        for (slot_idx, rect) in [
            (0u8, lay.focus_rect),
            (1u8, lay.notes_rect),
        ] {
            let sk = self.today.card_slots[slot_idx as usize].min(1);
            let card_idx = if sk == 0 { 0u8 } else { notes_card };
            let collapse_idx = if sk == 0 { 1u8 } else { 2u8 };
            if rect.1 + rect.3 as i32 > clip_top && rect.1 < clip_bot {
                self.draw_prod_card(
                    buffer,
                    buf_w,
                    buf_h,
                    &lay,
                    rect,
                    card_idx,
                    collapse_idx,
                    slot_idx,
                    false,
                    &pal,
                    dark,
                    s,
                    y,
                    m,
                );
            }
        }

        self.draw_today_books_section(
            buffer, buf_w, buf_h, &lay, &pal, dark, s, r_card, clip_top, clip_bot, y, m,
        );

        // Vertical column resize splitter handles
        for sp_idx in 0..2u8 {
            if let Some(sp) = lay.hits.iter().find(|h| h.hit == HomeHit::ResizeCol(sp_idx)) {
                let active = self.today.drag_col_resize == Some(sp_idx)
                    || self.hovered_widget == Some(UiHit::Home(HomeHit::ResizeCol(sp_idx)));
                let pill_w = if active { (4.0 * s).round().max(3.0) as u32 } else { (2.0 * s).round().max(2.0) as u32 };
                let pill_h = (38.0 * s).round().min(sp.h as f32) as u32;
                let px = sp.x + (sp.w as i32 - pill_w as i32) / 2;
                let py = sp.y + (sp.h as i32 - pill_h as i32) / 2;
                if py + pill_h as i32 > clip_top && py < clip_bot {
                    let col = if active { pal.accent } else { pal.border };
                    fill_rounded_rect(buffer, buf_w, buf_h, px, py, pill_w, pill_h, pill_w as f32 * 0.5, col);
                }
            }
        }

        // Page-level vertical scrollbar
        if lay.content_total_h > avail_h + 2 {
            draw_scrollbar(
                buffer,
                buf_w,
                buf_h,
                0,
                clip_top,
                buf_w,
                avail_h,
                self.today.page_scroll,
                lay.content_total_h as f32,
                pal.pill,
                pal.muted,
            );
        }

        self.draw_today_overlays(
            buffer,
            buf_w,
            buf_h,
            &lay,
            &pal,
            dark,
            s,
            clip_top,
            avail_h,
            y,
            m,
            coral_brand,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_today_vital_row(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        lay: &TodayLayout,
        pal: &DashboardPalette,
        dark: bool,
        s: f32,
        r_card: f32,
        clip_top: i32,
        clip_bot: i32,
        y: i32,
        m: u8,
        d: u8,
        hr: u8,
        mn: u8,
        sec: u8,
        wd: u8,
        today: &str,
        now_min: u16,
        sage_brand: u32,
        sage_fg: u32,
        coral_brand: u32,
    ) {
        // =====================================================================
        // TOP CARD 1: CLOCK & GREETING (Heavy Display Numerals, 720p-Ready)
        // =====================================================================
        {
            let (cx, cy, cw, ch) = lay.greeting_rect;
            if cy + ch as i32 > clip_top && cy < clip_bot {
                let bg0 = today_card_bg_color(self.vault.data.card_tints[0], pal.card, dark);
                fill_rounded_rect(buffer, buf_w, buf_h, cx, cy, cw, ch, r_card, bg0);
                stroke_rounded_rect(buffer, buf_w, buf_h, cx, cy, cw, ch, r_card, pal.border);

                let pad = (14.0 * s).round() as i32;
                let gear_reserve = (28.0 * s).round() as u32;
                let pill_y = cy + (12.0 * s).round() as i32;
                let pill_h = (24.0 * s).round() as u32;
                let date_str = format!("{}, {} {}, {}", weekday_short(wd), month_short(m), d, y);
                let date_sz = (11.5 * s).max(10.5);
                let max_pill_w = cw.saturating_sub((pad * 2) as u32 + gear_reserve);
                let pill_w = ((measure_text(&date_str, date_sz, true) + 32.0 * s).round() as u32).min(max_pill_w);
                fill_rounded_rect(buffer, buf_w, buf_h, cx + pad, pill_y, pill_w, pill_h, (pill_h as f32) * 0.5, pal.card_inner);
                stroke_rounded_rect(buffer, buf_w, buf_h, cx + pad, pill_y, pill_w, pill_h, (pill_h as f32) * 0.5, pal.border);
                draw_circle_dot(buffer, buf_w, buf_h, cx + pad + (12.0 * s).round() as i32, pill_y + (pill_h as i32 / 2), 3.5 * s, 0x00F5_9E0B);
                draw_text_vcenter(buffer, buf_w, buf_h, cx + pad + (22.0 * s).round() as i32, pill_y, pill_h, cx + pad + pill_w as i32 - 8, &date_str, date_sz, pal.fg, true);

                if let Some(gb) = lay.hits.iter().find(|h| h.hit == HomeHit::GreetingColorSettings) {
                    if self.hovered_widget == Some(UiHit::Home(HomeHit::GreetingColorSettings)) {
                        fill_rounded_rect(buffer, buf_w, buf_h, gb.x, gb.y, gb.w, gb.h, 6.0 * s, pal.pill);
                    }
                    let g_ic = (15.0 * s).round() as i32;
                    draw_gear_icon(buffer, buf_w, buf_h, gb.x + (gb.w as i32 - g_ic) / 2, gb.y + (gb.h as i32 - g_ic) / 2, g_ic, pal.muted);
                }

                let hr12 = match hr % 12 { 0 => 12, h => h };
                let ampm = if hr < 12 { "AM" } else { "PM" };
                let hm_str = format!("{hr12:02}:{mn:02}");
                let sec_str = format!(":{sec:02}");
                let hm_sz = (64.0 * s).min((cw as f32 * 0.28).max(40.0));
                let sec_sz = (27.0 * s).min(hm_sz * 0.46);
                let ap_sz = (19.0 * s).min(hm_sz * 0.34);
                let clock_y = cy + (48.0 * s).round() as i32;
                draw_heavy_text_clipped(buffer, buf_w, buf_h, cx + pad, clock_y, cx + cw as i32 - pad, &hm_str, hm_sz, sage_fg);
                let hm_w = (measure_text(&hm_str, hm_sz, true) + 1.0).round() as i32;
                let sec_x = cx + pad + hm_w + (4.0 * s).round() as i32;
                let sec_y = clock_y + (hm_sz - sec_sz).round() as i32 - (6.0 * s).round() as i32;
                draw_heavy_text_clipped(buffer, buf_w, buf_h, sec_x, sec_y, cx + cw as i32 - pad, &sec_str, sec_sz, pal.muted);
                let sec_w = (measure_text(&sec_str, sec_sz, true) + 1.0).round() as i32;
                let ap_x = sec_x + sec_w + (5.0 * s).round() as i32;
                let ap_y = clock_y + (hm_sz - ap_sz).round() as i32 - (7.0 * s).round() as i32;
                draw_heavy_text_clipped(buffer, buf_w, buf_h, ap_x, ap_y, cx + cw as i32 - pad, ampm, ap_sz, pal.fg);

                let greet = match hr {
                    5..=11 => "Good Morning",
                    12..=16 => "Good Afternoon",
                    _ => "Good Evening",
                };
                let greet_y = (clock_y + hm_sz.round() as i32 + (8.0 * s).round() as i32).min(cy + ch as i32 - (28.0 * s).round() as i32);
                draw_text_clipped(buffer, buf_w, buf_h, cx + pad, greet_y, cx + cw as i32 - pad, greet, (20.0 * s).max(16.0), pal.fg, true);
            }
        }

        // =====================================================================
        // TOP CARD 2: PRAYER & SUN (70% 3x2 Grid + 30% Forbidden Salah Times)
        // =====================================================================
        {
            let (px, py, pw, ph) = lay.prayer_rect;
            if py + ph as i32 > clip_top && py < clip_bot {
                let bg1 = today_card_bg_color(self.vault.data.card_tints[1], pal.card, dark);
                fill_rounded_rect(buffer, buf_w, buf_h, px, py, pw, ph, r_card, bg1);
                stroke_rounded_rect(buffer, buf_w, buf_h, px, py, pw, ph, r_card, pal.border);

                let pad = (12.0 * s).round() as i32;
                let pt = compute_prayer_times(y, m, d, &self.vault.data.prayer);
                let now_i32 = now_min as i32;
                let five = [
                    ("FAJR", pt.fajr),
                    ("DHUHR", pt.dhuhr),
                    ("ASR", pt.asr),
                    ("MAGHRIB", pt.maghrib),
                    ("ISHA", pt.isha),
                ];
                // Fajr stops being highlighted after Sunrise; between Sunrise and Dhuhr no prayer is Active.
                let active_idx: Option<usize> = if now_i32 < pt.fajr {
                    Some(4)
                } else if now_i32 < pt.sunrise {
                    Some(0)
                } else if now_i32 < pt.dhuhr {
                    None
                } else if now_i32 < pt.asr {
                    Some(1)
                } else if now_i32 < pt.maghrib {
                    Some(2)
                } else if now_i32 < pt.isha {
                    Some(3)
                } else {
                    Some(4)
                };
                let next_idx: usize = if now_i32 < pt.fajr {
                    0
                } else if now_i32 < pt.dhuhr {
                    1
                } else if now_i32 < pt.asr {
                    2
                } else if now_i32 < pt.maghrib {
                    3
                } else if now_i32 < pt.isha {
                    4
                } else {
                    0
                };

                draw_circle_dot(buffer, buf_w, buf_h, px + pad + 4, py + (18.0 * s).round() as i32, 3.8 * s, 0x0005_9669);
                let hdr_title = format!("PRAYER & SUN ({})", self.vault.data.prayer.mazhab.short_label().to_ascii_uppercase());
                let q_hit = lay.hits.iter().find(|h| h.hit == HomeHit::OpenQuranTab);
                let title_max_x = q_hit.map(|qb| qb.x - 4).unwrap_or(px + pw as i32 - (40.0 * s).round() as i32);
                draw_text_vcenter(buffer, buf_w, buf_h, px + pad + 14, py + (7.0 * s).round() as i32, (22.0 * s).round() as u32, title_max_x, &hdr_title, (11.5 * s).max(10.0), pal.fg, true);
                if let Some(qb) = q_hit {
                    let hov = self.hovered_widget == Some(UiHit::Home(HomeHit::OpenQuranTab));
                    fill_rounded_rect(buffer, buf_w, buf_h, qb.x, qb.y, qb.w, qb.h, 9.5 * s, pal.accent_soft);
                    if hov {
                        stroke_rounded_rect(buffer, buf_w, buf_h, qb.x, qb.y, qb.w, qb.h, 9.5 * s, pal.accent);
                    }
                    draw_centered_label(buffer, buf_w, buf_h, qb.x, qb.y, qb.w, qb.h, "Quran", (10.5 * s).max(9.5), pal.accent, true);
                }

                if let Some(gb) = lay.hits.iter().find(|h| h.hit == HomeHit::PrayerSettings) {
                    if self.hovered_widget == Some(UiHit::Home(HomeHit::PrayerSettings)) {
                        fill_rounded_rect(buffer, buf_w, buf_h, gb.x, gb.y, gb.w, gb.h, 6.0 * s, pal.pill);
                    }
                    let g_ic = (15.0 * s).round() as i32;
                    draw_gear_icon(buffer, buf_w, buf_h, gb.x + (gb.w as i32 - g_ic) / 2, gb.y + (gb.h as i32 - g_ic) / 2, g_ic, pal.muted);
                }

                // 70% Left (3x2 Prayer Grid) + 30% Right (Forbidden Salah Times)
                let inner_w = (pw as i32 - pad * 2).max(180);
                let col_gap = (7.0 * s).round() as i32;
                let left_w = (((inner_w - col_gap) as f32) * 0.70).round() as i32;
                let right_w = (inner_w - col_gap - left_w).max(60) as u32;
                let g_x0 = px + pad;
                let g_y0 = py + (34.0 * s).round() as i32;
                let g_gap = (5.0 * s).round() as i32;
                let cell_w = ((left_w - g_gap * 2) / 3).max(48) as u32;
                let cell_h = (52.0 * s).round() as u32;

                let orange_next_bg = if dark { 0x009A_3412 } else { 0x00B4_5309 };
                let orange_badge_bg = if dark { 0x007C_2D12 } else { 0x0092_400E };

                for (idx, &(name, mins)) in five.iter().enumerate() {
                    let col = (idx % 3) as i32;
                    let row = (idx / 3) as i32;
                    let cx = g_x0 + col * (cell_w as i32 + g_gap);
                    let cy = g_y0 + row * (cell_h as i32 + g_gap);
                    let is_act = active_idx == Some(idx);
                    let is_next = !is_act && idx == next_idx;
                    let bg = if is_act {
                        sage_brand
                    } else if is_next {
                        orange_next_bg
                    } else {
                        pal.card_inner
                    };
                    fill_rounded_rect(buffer, buf_w, buf_h, cx, cy, cell_w, cell_h, 9.0 * s, bg);
                    if !is_act && !is_next {
                        stroke_rounded_rect(buffer, buf_w, buf_h, cx, cy, cell_w, cell_h, 9.0 * s, pal.border);
                    }
                    let lbl_col = if is_act {
                        0x00EC_FDF5
                    } else if is_next {
                        0x00FF_F7ED
                    } else {
                        pal.muted
                    };
                    let tm_col = if is_act || is_next { 0x00FF_FFFF } else { pal.fg };
                    let hdr_y = cy + (4.0 * s).round() as i32;
                    let hdr_h = (15.0 * s).round() as u32;
                    if is_act || is_next {
                        let n_sz = (9.5 * s).max(8.5);
                        let b_sz = (7.8 * s).max(7.2);
                        let badge_txt = if is_act { "Active" } else { "Next" };
                        let n_w = measure_text(name, n_sz, true).round() as i32;
                        let badge_w = (measure_text(badge_txt, b_sz, true) + 7.0 * s).round() as u32;
                        let dot_sp = (7.0 * s).round() as i32;
                        let gap_nb = (3.0 * s).round() as i32;
                        let tot_w = dot_sp + n_w + gap_nb + badge_w as i32;
                        if tot_w + 4 <= cell_w as i32 {
                            let sx = cx + ((cell_w as i32 - tot_w) / 2).max(3);
                            let dot_c = if is_act { 0x0034_D399 } else { 0x00FB_BF24 };
                            draw_circle_dot(buffer, buf_w, buf_h, sx + (2.5 * s).round() as i32, hdr_y + hdr_h as i32 / 2, 2.3 * s, dot_c);
                            draw_text_vcenter(buffer, buf_w, buf_h, sx + dot_sp, hdr_y, hdr_h, cx + cell_w as i32 - 3, name, n_sz, lbl_col, true);
                            let bx = sx + dot_sp + n_w + gap_nb;
                            let bh = (12.5 * s).round() as u32;
                            let by = hdr_y + ((hdr_h as i32 - bh as i32) / 2);
                            fill_rounded_rect(buffer, buf_w, buf_h, bx, by, badge_w, bh, (bh as f32) * 0.5, if is_act { 0x0026_6B52 } else { orange_badge_bg });
                            draw_centered_label(buffer, buf_w, buf_h, bx, by, badge_w, bh, badge_txt, b_sz, if is_act { 0x00A7_F3D0 } else { 0x00FE_D7AA }, true);
                        } else {
                            draw_centered_label(buffer, buf_w, buf_h, cx, hdr_y, cell_w, hdr_h, name, n_sz, lbl_col, true);
                        }
                    } else {
                        draw_centered_label(buffer, buf_w, buf_h, cx, hdr_y, cell_w, hdr_h, name, (9.5 * s).max(8.5), lbl_col, true);
                    }
                    let tm_sz = (22.0 * s).min(cell_w as f32 * 0.28).max(13.0);
                    draw_centered_heavy_label(buffer, buf_w, buf_h, cx, cy + (20.0 * s).round() as i32, cell_w, (28.0 * s).round() as u32, &format_hhmm(mins), tm_sz, tm_col);
                }

                // 6th cell: Stacked Sunrise / Sunset
                let s6_x = g_x0 + 2 * (cell_w as i32 + g_gap);
                let s6_y = g_y0 + cell_h as i32 + g_gap;
                let mini_gap = (4.0 * s).round() as i32;
                let mini_h = ((cell_h as i32 - mini_gap) / 2).max(20) as u32;
                for (si, (lbl, mins)) in [("SUNRISE", pt.sunrise), ("SUNSET", pt.sunset)].iter().enumerate() {
                    let my = s6_y + (si as i32) * (mini_h as i32 + mini_gap);
                    fill_rounded_rect(buffer, buf_w, buf_h, s6_x, my, cell_w, mini_h, 7.0 * s, pal.card_inner);
                    stroke_rounded_rect(buffer, buf_w, buf_h, s6_x, my, cell_w, mini_h, 7.0 * s, pal.border);
                    let t_str = format_hhmm(*mins);
                    let t_sz = (11.2 * s).max(9.8);
                    let tw = measure_text(&t_str, t_sz, true).round() as i32;
                    let tx = s6_x + cell_w as i32 - tw - (5.0 * s).round() as i32;
                    draw_text_vcenter(buffer, buf_w, buf_h, s6_x + (5.0 * s).round() as i32, my, mini_h, tx - 2, lbl, (8.0 * s).max(7.2), pal.muted, true);
                    draw_text_vcenter(buffer, buf_w, buf_h, tx, my, mini_h, s6_x + cell_w as i32 - 3, &t_str, t_sz, pal.fg, true);
                }

                // Right 30% Column: Forbidden Salah Times box
                let f_x = g_x0 + left_w + col_gap;
                let f_y = g_y0;
                let f_h = cell_h * 2 + g_gap as u32;
                let f_bg = if dark { 0x002B_1618 } else { 0x00FE_F2F2 };
                let f_bd = if dark { 0x005C_2326 } else { 0x00FE_CACA };
                fill_rounded_rect(buffer, buf_w, buf_h, f_x, f_y, right_w, f_h, 9.0 * s, f_bg);
                stroke_rounded_rect(buffer, buf_w, buf_h, f_x, f_y, right_w, f_h, 9.0 * s, f_bd);

                let fh_h = (16.0 * s).round() as u32;
                let f_hdr_col = if dark { 0x00FC_A5A5 } else { 0x0099_1B1B };
                draw_circle_dot(buffer, buf_w, buf_h, f_x + (8.0 * s).round() as i32, f_y + (2.0 * s).round() as i32 + (fh_h as i32 / 2), 2.5 * s, 0x00DC_2626);
                draw_text_vcenter(buffer, buf_w, buf_h, f_x + (15.0 * s).round() as i32, f_y + (2.0 * s).round() as i32, fh_h, f_x + right_w as i32 - 4, "FORBIDDEN", (8.6 * s).max(7.8), f_hdr_col, true);

                let forbidden_spans = [
                    ("Sun Rise", pt.sunrise, pt.sunrise + 15),
                    ("Zawal", pt.dhuhr - 10, pt.dhuhr),
                    ("Sun Set", pt.sunset - 15, pt.sunset),
                ];
                let f_pad = (4.0 * s).round() as i32;
                let f_gap = (4.0 * s).round() as i32;
                let f_list_y = f_y + (2.0 * s).round() as i32 + fh_h as i32 + (3.0 * s).round() as i32;
                let f_avail_h = (f_h as i32 - (f_list_y - f_y) - f_pad).max(48);
                let f_row_h = ((f_avail_h - f_gap * 2) / 3).max(16) as u32;
                let f_row_w = right_w.saturating_sub((f_pad * 2) as u32).max(20);
                let mut active_forbidden_name: Option<&str> = None;

                for (fi, &(fname, start_m, end_m)) in forbidden_spans.iter().enumerate() {
                    let ry = f_list_y + (fi as i32) * (f_row_h as i32 + f_gap);
                    let in_span = now_i32 >= start_m && now_i32 < end_m;
                    if in_span {
                        active_forbidden_name = Some(fname);
                    }
                    let (r_bg, r_bd, t_col) = if in_span {
                        (0x00DC_2626, 0x00EF_4444, 0x00FF_FFFF)
                    } else if dark {
                        (0x0021_191A, 0x004A_2224, 0x00F5_E6E6)
                    } else {
                        (0x00FF_FFFF, 0x00FE_D7D7, 0x0045_0A0A)
                    };
                    fill_rounded_rect(buffer, buf_w, buf_h, f_x + f_pad, ry, f_row_w, f_row_h, 6.0 * s, r_bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, f_x + f_pad, ry, f_row_w, f_row_h, 6.0 * s, r_bd);
                    let line_str = format!("{fname}: {}-{}", format_hhmm(start_m), format_hhmm(end_m));
                    let max_txt_w = (f_row_w as f32 - 8.0 * s).max(24.0);
                    let mut f_sz = (10.2 * s).max(9.0);
                    let measured = measure_text(&line_str, f_sz, true);
                    if measured > max_txt_w && measured > 1.0 {
                        f_sz = (f_sz * (max_txt_w / measured)).max(7.2);
                    }
                    draw_centered_label(buffer, buf_w, buf_h, f_x + f_pad, ry, f_row_w, f_row_h, &line_str, f_sz, t_col, true);
                }

                let foot_y = py + ph as i32 - (22.0 * s).round() as i32;
                fill_rect(buffer, buf_w, buf_h, px + pad, foot_y - 3, pw.saturating_sub((pad * 2) as u32), 1, pal.border);
                let (qibla_deg, q_dir) = qibla_bearing(self.vault.data.prayer.lat, self.vault.data.prayer.lon);
                let left_meta = format!("Auto-calculated • {} • Qibla {qibla_deg}° {q_dir}", self.vault.data.prayer.mazhab.short_label());
                let (right_meta, right_col, right_bold) = if let Some(fnm) = active_forbidden_name {
                    (format!("Forbidden now ({fnm})"), 0x00DC_2626, true)
                } else {
                    (format!("Local: {} {d}, {y}", month_short(m)), pal.muted, false)
                };
                let rm_w = measure_text(&right_meta, (10.0 * s).max(9.0), right_bold).round() as i32;
                draw_text_vcenter(buffer, buf_w, buf_h, px + pad, foot_y, 18, px + pw as i32 - pad - rm_w - 8, &left_meta, (10.0 * s).max(9.0), pal.muted, false);
                draw_text_vcenter(buffer, buf_w, buf_h, px + pw as i32 - pad - rm_w, foot_y, 18, px + pw as i32 - pad, &right_meta, (10.0 * s).max(9.0), right_col, right_bold);
            }
        }

        // =====================================================================
        // TOP CARD 3: HYDRATION (Procedural Water Glass + [+][-][Reset])
        // =====================================================================
        {
            let (hx, hy, hw, hh) = lay.hydration_rect;
            if hy + hh as i32 > clip_top && hy < clip_bot {
                let bg2 = today_card_bg_color(self.vault.data.card_tints[2], pal.card, dark);
                fill_rounded_rect(buffer, buf_w, buf_h, hx, hy, hw, hh, r_card, bg2);
                stroke_rounded_rect(buffer, buf_w, buf_h, hx, hy, hw, hh, r_card, pal.border);

                let pad = (12.0 * s).round() as i32;
                let hyd_gear_sz = (22.0 * s).round() as i32;
                draw_circle_dot(buffer, buf_w, buf_h, hx + pad + 4, hy + (18.0 * s).round() as i32, 3.8 * s, 0x000E_A5E9);
                draw_text_vcenter(buffer, buf_w, buf_h, hx + pad + 14, hy + (7.0 * s).round() as i32, (22.0 * s).round() as u32, hx + hw as i32 - pad - hyd_gear_sz - 4, "HYDRATION", (11.5 * s).max(10.5), pal.fg, true);

                if let Some(gb) = lay.hits.iter().find(|h| h.hit == HomeHit::HydrationSettings) {
                    if self.hovered_widget == Some(UiHit::Home(HomeHit::HydrationSettings)) {
                        fill_rounded_rect(buffer, buf_w, buf_h, gb.x, gb.y, gb.w, gb.h, 6.0 * s, pal.pill);
                    }
                    let g_ic = (15.0 * s).round() as i32;
                    draw_gear_icon(buffer, buf_w, buf_h, gb.x + (gb.w as i32 - g_ic) / 2, gb.y + (gb.h as i32 - g_ic) / 2, g_ic, pal.muted);
                }

                let cups = *self.vault.data.water_cups.get(today).unwrap_or(&0);
                let goal = self.vault.data.water_goal.max(1);
                let ratio = (cups as f32 / goal as f32).clamp(0.0, 1.0);

                let glass_w = (48.0 * s).round() as u32;
                let glass_h = (64.0 * s).round() as u32;
                let gx = hx + pad;
                let gy = hy + (34.0 * s).round() as i32;
                draw_water_glass(buffer, buf_w, buf_h, gx, gy, glass_w, glass_h, ratio, dark);

                let mx = gx + glass_w as i32 + (10.0 * s).round() as i32;
                let big_str = format!("{cups}");
                let big_sz = (36.0 * s).max(26.0);
                draw_text_clipped(buffer, buf_w, buf_h, mx, gy + (8.0 * s).round() as i32, hx + hw as i32 - pad, &big_str, big_sz, pal.fg, true);
                let bw = measure_text(&big_str, big_sz, true).round() as i32;
                draw_text_clipped(buffer, buf_w, buf_h, mx + bw + 4, gy + (23.0 * s).round() as i32, hx + hw as i32 - pad, &format!("/ {goal}"), (14.0 * s).max(12.0), pal.muted, false);
                draw_text_clipped(buffer, buf_w, buf_h, mx, gy + (46.0 * s).round() as i32, hx + hw as i32 - pad, "GLASSES", (10.0 * s).max(9.0), pal.muted, true);

                let hb_y = hy + hh as i32 - (56.0 * s).round() as i32;
                for (hit, lbl, primary) in [
                    (HomeHit::WaterDelta(1), "+", true),
                    (HomeHit::WaterDelta(-1), "-", false),
                    (HomeHit::WaterReset, "Reset", false),
                ] {
                    if let Some(b) = lay.hits.iter().find(|h| h.hit == hit && h.y == hb_y) {
                        fill_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, (b.h as f32) * 0.5, if primary { 0x000E_A5E9 } else { pal.pill });
                        draw_centered_label(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, lbl, if lbl == "Reset" { (10.5 * s).max(9.5) } else { (15.0 * s).max(12.5) }, if primary { 0x00FF_FFFF } else { pal.fg }, true);
                    }
                }

                let foot_y = hy + hh as i32 - (22.0 * s).round() as i32;
                fill_rect(buffer, buf_w, buf_h, hx + pad, foot_y - 3, hw.saturating_sub((pad * 2) as u32), 1, pal.border);
                let month_prefix = format!("{y:04}-{m:02}-");
                let days_met = self.vault.data.water_cups.iter().filter(|(k, v)| k.starts_with(&month_prefix) && **v >= goal).count();
                let d_lbl = format!("{days_met} Days");
                let dw = measure_text(&d_lbl, (10.5 * s).max(9.5), true).round() as i32;
                draw_text_vcenter(buffer, buf_w, buf_h, hx + pad, foot_y, 18, hx + hw as i32 - pad - dw - 4, "Goal met in this month", (10.0 * s).max(9.0), pal.muted, false);
                draw_text_vcenter(buffer, buf_w, buf_h, hx + hw as i32 - pad - dw, foot_y, 18, hx + hw as i32 - pad, &d_lbl, (10.5 * s).max(9.5), pal.fg, true);
            }
        }

        // =====================================================================
        // TOP CARD 4: FOCUS TIMER (POMODORO — Heavy Display Countdown)
        // =====================================================================
        {
            let (tx, ty, tw, th) = lay.timer_rect;
            if ty + th as i32 > clip_top && ty < clip_bot {
                let bg3 = today_card_bg_color(self.vault.data.card_tints[3], pal.card, dark);
                fill_rounded_rect(buffer, buf_w, buf_h, tx, ty, tw, th, r_card, bg3);
                stroke_rounded_rect(buffer, buf_w, buf_h, tx, ty, tw, th, r_card, pal.border);

                let pad = (14.0 * s).round() as i32;
                draw_circle_dot(buffer, buf_w, buf_h, tx + pad + 4, ty + (18.0 * s).round() as i32, 3.8 * s, coral_brand);
                draw_text_vcenter(buffer, buf_w, buf_h, tx + pad + 14, ty + (7.0 * s).round() as i32, (22.0 * s).round() as u32, tx + tw as i32 - (82.0 * s).round() as i32, "FOCUS TIMER", (11.5 * s).max(10.5), pal.fg, true);

                if let Some(mb) = lay.hits.iter().find(|h| h.hit == HomeHit::TimerMuteToggle) {
                    let hov = self.hovered_widget == Some(UiHit::Home(HomeHit::TimerMuteToggle));
                    if hov || self.today.pomodoro_muted {
                        fill_rounded_rect(buffer, buf_w, buf_h, mb.x, mb.y, mb.w, mb.h, 6.0 * s, pal.pill);
                    }
                    let ic = (14.0 * s).round() as i32;
                    draw_speaker_icon(
                        buffer,
                        buf_w,
                        buf_h,
                        mb.x + (mb.w as i32 - ic) / 2,
                        mb.y + (mb.h as i32 - ic) / 2,
                        ic,
                        if self.today.pomodoro_muted { pal.muted } else { pal.fg },
                        self.today.pomodoro_muted,
                    );
                }

                let cyc_cur = (self.today.pomodoro_cycles_done + 1).min(4);
                let cyc_lbl = format!("{cyc_cur} / 4");
                let cw_pill = (40.0 * s).round() as u32;
                fill_rounded_rect(buffer, buf_w, buf_h, tx + tw as i32 - pad - cw_pill as i32, ty + (9.0 * s).round() as i32, cw_pill, (19.0 * s).round() as u32, 9.5 * s, if dark { 0x003B_1D1D } else { 0x00FE_F2F2 });
                draw_centered_label(buffer, buf_w, buf_h, tx + tw as i32 - pad - cw_pill as i32, ty + (9.0 * s).round() as i32, cw_pill, (19.0 * s).round() as u32, &cyc_lbl, (10.5 * s).max(9.5), coral_brand, true);

                let seg_y = ty + (34.0 * s).round() as i32;
                let seg_h = (26.0 * s).round() as u32;
                fill_rounded_rect(buffer, buf_w, buf_h, tx + pad, seg_y, tw.saturating_sub((pad * 2) as u32), seg_h, 9.0 * s, pal.pill);
                let active_tab_bg = if dark { 0x0036_3028 } else { pal.card };
                for (mode, lbl) in [(PomodoroMode::Focus, "Focus"), (PomodoroMode::ShortBreak, "Short"), (PomodoroMode::LongBreak, "Long")] {
                    if let Some(b) = lay.hits.iter().find(|h| h.hit == HomeHit::TimerMode(mode)) {
                        let active = self.today.pomodoro_mode == mode;
                        if active {
                            fill_rounded_rect(buffer, buf_w, buf_h, b.x + 2, b.y + 2, b.w.saturating_sub(4), b.h.saturating_sub(4), 7.0 * s, active_tab_bg);
                            stroke_rounded_rect(buffer, buf_w, buf_h, b.x + 2, b.y + 2, b.w.saturating_sub(4), b.h.saturating_sub(4), 7.0 * s, pal.border);
                        }
                        draw_centered_label(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, lbl, (11.5 * s).max(10.5), if active { pal.fg } else { pal.muted }, active);
                    }
                }

                let mm = self.today.pomodoro_remaining_secs / 60;
                let ss = self.today.pomodoro_remaining_secs % 60;
                let t_str = format!("{mm:02}:{ss:02}");
                let t_sz = (56.0 * s).min((tw as f32 * 0.25).max(36.0));
                let t_y = ty + (68.0 * s).round() as i32;
                draw_heavy_text_clipped(buffer, buf_w, buf_h, tx + pad + 4, t_y, tx + tw as i32 - (74.0 * s).round() as i32, &t_str, t_sz, if dark { 0x006E_E7B7 } else { 0x0006_5F46 });

                let dot_y = t_y + (t_sz * 0.50).round() as i32;
                for di in 0..4u8 {
                    let dx = tx + tw as i32 - pad - (54.0 * s).round() as i32 + (di as i32) * (14.0 * s).round() as i32;
                    let filled = di < cyc_cur;
                    draw_circle_dot(buffer, buf_w, buf_h, dx, dot_y, 4.2 * s, if filled { coral_brand } else { pal.border });
                }

                let act_div = ty + th as i32 - (44.0 * s).round() as i32;
                fill_rect(buffer, buf_w, buf_h, tx + pad, act_div, tw.saturating_sub((pad * 2) as u32), 1, pal.border);
                if let Some(sb) = lay.hits.iter().find(|h| h.hit == HomeHit::TimerStartPause) {
                    fill_rounded_rect(buffer, buf_w, buf_h, sb.x, sb.y, sb.w, sb.h, (sb.h as f32) * 0.5, coral_brand);
                    draw_centered_label(buffer, buf_w, buf_h, sb.x, sb.y, sb.w, sb.h, if self.today.pomodoro_running { "Pause" } else { "Start" }, (12.0 * s).max(11.0), 0x00FF_FFFF, true);
                }
                if let Some(rb) = lay.hits.iter().find(|h| h.hit == HomeHit::TimerReset) {
                    fill_rounded_rect(buffer, buf_w, buf_h, rb.x, rb.y, rb.w, rb.h, (rb.h as f32) * 0.5, pal.pill);
                    draw_centered_label(buffer, buf_w, buf_h, rb.x, rb.y, rb.w, rb.h, "Reset", (11.5 * s).max(10.5), pal.fg, true);
                }
                if let Some(kb) = lay.hits.iter().find(|h| h.hit == HomeHit::TimerSkip) {
                    fill_rounded_rect(buffer, buf_w, buf_h, kb.x, kb.y, kb.w, kb.h, (kb.h as f32) * 0.5, pal.pill);
                    let ic = (12.0 * s).round() as u32;
                    draw_icon(buffer, buf_w, buf_h, UiIcon::ChevronRight, kb.x + (kb.w as i32 - ic as i32) / 2, kb.y + (kb.h as i32 - ic as i32) / 2, ic, pal.fg);
                }
            }
        }

    }

    #[allow(clippy::too_many_arguments)]
    fn draw_today_books_section(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        lay: &TodayLayout,
        pal: &DashboardPalette,
        dark: bool,
        s: f32,
        r_card: f32,
        clip_top: i32,
        clip_bot: i32,
        y: i32,
        m: u8,
    ) {
        // =====================================================================
        // RIGHT COLUMN 1: ePub Reading Momentum (Single 4x1 Row — Frees Space for EPUBs)
        // =====================================================================
        {
            let (mx, my, mw, mh) = lay.momentum_rect;
            if my + mh as i32 > clip_top && my < clip_bot {
                let bg7 = today_card_bg_color(self.vault.data.card_tints[7], pal.card, dark);
                fill_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, r_card, bg7);
                stroke_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, r_card, pal.border);

                let pad = (12.0 * s).round() as i32;
                let year_blue = if dark { 0x0060_A5FA } else { 0x0025_63EB };
                draw_book_icon(buffer, buf_w, buf_h, mx + pad, my + (12.0 * s).round() as i32, (14.0 * s).round() as i32, year_blue);
                draw_text_vcenter(buffer, buf_w, buf_h, mx + pad + (20.0 * s).round() as i32, my + (7.0 * s).round() as i32, (22.0 * s).round() as u32, mx + mw as i32 - (120.0 * s).round() as i32, "ePub Reading Momentum", (11.5 * s).max(10.5), pal.fg, true);

                let badge_w = (74.0 * s).round() as u32;
                let badge_x = mx + mw as i32 - pad - (26.0 * s).round() as i32 - badge_w as i32;
                fill_rounded_rect(buffer, buf_w, buf_h, badge_x, my + (9.0 * s).round() as i32, badge_w, (19.0 * s).round() as u32, 9.5 * s, pal.success_soft);
                draw_centered_label(buffer, buf_w, buf_h, badge_x, my + (9.0 * s).round() as i32, badge_w, (19.0 * s).round() as u32, "Auto-tracked", (9.5 * s).max(8.5), pal.success, true);

                if let Some(cb) = lay.hits.iter().find(|h| h.hit == HomeHit::ToggleCollapse(6)) {
                    if self.hovered_widget == Some(UiHit::Home(HomeHit::ToggleCollapse(6))) {
                        fill_rounded_rect(buffer, buf_w, buf_h, cb.x, cb.y, cb.w, cb.h, 6.0 * s, pal.pill);
                    }
                    let ic = (12.0 * s).round() as u32;
                    draw_icon(buffer, buf_w, buf_h, if self.today.collapsed[6] { UiIcon::ChevronRight } else { UiIcon::ChevronDown }, cb.x + (cb.w as i32 - ic as i32) / 2, cb.y + (cb.h as i32 - ic as i32) / 2, ic, pal.muted);
                }

                if !self.today.collapsed[6] {
                    fill_rect(buffer, buf_w, buf_h, mx + pad, my + (33.0 * s).round() as i32, mw.saturating_sub((pad * 2) as u32), 1, pal.border);
                    let (p_today, p_week, p_month, p_year) = self.compute_epub_momentum();
                    let metrics = [
                        ("TODAY".to_string(), format_thousands(p_today), "pages", pal.fg),
                        ("WEEK".to_string(), format!("{p_week:.1}"), "p/day", pal.fg),
                        (month_upper(m).to_string(), format_thousands(p_month), "pages", pal.fg),
                        (format!("{y}"), format_thousands(p_year), "pages", year_blue),
                    ];
                    let g_gap = (6.0 * s).round() as i32;
                    let tile_w = ((mw as i32 - pad * 2 - g_gap * 3) / 4).max(52) as u32;
                    let tile_h = mh.saturating_sub((48.0 * s).round() as u32).max((50.0 * s).round() as u32);
                    let gy0 = my + (40.0 * s).round() as i32;
                    for (idx, (lbl, val, unit, v_col)) in metrics.iter().enumerate() {
                        let tx = mx + pad + (idx as i32) * (tile_w as i32 + g_gap);
                        fill_rounded_rect(buffer, buf_w, buf_h, tx, gy0, tile_w, tile_h, 9.0 * s, pal.card_inner);
                        stroke_rounded_rect(buffer, buf_w, buf_h, tx, gy0, tile_w, tile_h, 9.0 * s, pal.border);
                        draw_centered_label(buffer, buf_w, buf_h, tx, gy0 + (3.0 * s).round() as i32, tile_w, (13.0 * s).round() as u32, lbl, (9.0 * s).max(8.5), pal.muted, true);
                        let val_sz = (24.0 * s).min((tile_w as f32 * 0.30).max(18.0));
                        draw_centered_heavy_label(buffer, buf_w, buf_h, tx, gy0 + (16.0 * s).round() as i32, tile_w, (24.0 * s).round() as u32, val, val_sz, *v_col);
                        draw_centered_label(buffer, buf_w, buf_h, tx, gy0 + tile_h as i32 - (14.0 * s).round() as i32, tile_w, (12.0 * s).round() as u32, unit, (9.5 * s).max(8.5), pal.muted, false);
                    }
                }
            }
        }

        // =====================================================================
        // RIGHT COLUMN 2: 2026 FINISHED EPUBS (List View + 12-Month Calendar Grid)
        // =====================================================================
        {
            let (bx, by, bw, bh) = lay.books_rect;
            if by + bh as i32 > clip_top && by < clip_bot {
                let bg8 = today_card_bg_color(self.vault.data.card_tints[8], pal.card, dark);
                fill_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, r_card, bg8);
                stroke_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, r_card, pal.border);

                let pad = (12.0 * s).round() as i32;
                let year_prefix = format!("{y:04}-");
                let year_books_count = self.vault.data.finished_epubs.iter().filter(|b| b.finish_date.starts_with(&year_prefix)).count();
                let target = self.vault.data.yearly_book_target.max(1);
                let pct = ((year_books_count as f32 / target as f32) * 100.0).round() as u32;
                let books_blue = 0x0025_63EB;

                draw_circle_dot(buffer, buf_w, buf_h, bx + pad + 4, by + (19.0 * s).round() as i32, 3.8 * s, 0x00F5_9E0B);
                let b_title = format!("{y} FINISHED EPUBS");
                draw_text_vcenter(buffer, buf_w, buf_h, bx + pad + 14, by + (8.0 * s).round() as i32, (22.0 * s).round() as u32, bx + bw as i32 - (184.0 * s).round() as i32, &b_title, (11.5 * s).max(10.5), pal.fg, true);

                let cnt_lbl = format!("{year_books_count} finished");
                let cnt_x = bx + pad + 14 + measure_text(&b_title, (11.5 * s).max(10.5), true).round() as i32 + 8;
                let cnt_w = (measure_text(&cnt_lbl, (10.0 * s).max(9.0), true) + 12.0 * s).round() as u32;
                if cnt_x + (cnt_w as i32) < bx + bw as i32 - (146.0 * s).round() as i32 {
                    fill_rounded_rect(buffer, buf_w, buf_h, cnt_x, by + (10.0 * s).round() as i32, cnt_w, (18.0 * s).round() as u32, 9.0 * s, pal.success_soft);
                    draw_centered_label(buffer, buf_w, buf_h, cnt_x, by + (10.0 * s).round() as i32, cnt_w, (18.0 * s).round() as u32, &cnt_lbl, (10.0 * s).max(9.0), pal.success, true);
                }

                if let Some(lb) = lay.hits.iter().find(|h| h.hit == HomeHit::MarkCurrentEpubFinished) {
                    fill_rounded_rect(buffer, buf_w, buf_h, lb.x, lb.y, lb.w, lb.h, 8.0 * s, books_blue);
                    draw_centered_label(buffer, buf_w, buf_h, lb.x, lb.y, lb.w, lb.h, "+ Log Book", (11.0 * s).max(10.0), 0x00FF_FFFF, true);
                }
                if let Some(cal_b) = lay.hits.iter().find(|h| h.hit == HomeHit::BooksCalendarToggle && h.y < by + (36.0 * s).round() as i32) {
                    let active = matches!(self.today.books_mode, BooksDrillMode::CalendarMonths(_));
                    fill_rounded_rect(buffer, buf_w, buf_h, cal_b.x, cal_b.y, cal_b.w, cal_b.h, 8.0 * s, if active { pal.accent_soft } else { pal.card_inner });
                    stroke_rounded_rect(buffer, buf_w, buf_h, cal_b.x, cal_b.y, cal_b.w, cal_b.h, 8.0 * s, if active { books_blue } else { pal.border });
                    draw_calendar_icon(buffer, buf_w, buf_h, cal_b.x + (5.0 * s).round() as i32, cal_b.y + (5.0 * s).round() as i32, (14.0 * s).round() as i32, if active { books_blue } else { pal.muted });
                }
                if let Some(cb) = lay.hits.iter().find(|h| h.hit == HomeHit::ToggleCollapse(7)) {
                    if self.hovered_widget == Some(UiHit::Home(HomeHit::ToggleCollapse(7))) {
                        fill_rounded_rect(buffer, buf_w, buf_h, cb.x, cb.y, cb.w, cb.h, 6.0 * s, pal.pill);
                    }
                    let ic = (12.0 * s).round() as u32;
                    draw_icon(buffer, buf_w, buf_h, if self.today.collapsed[7] { UiIcon::ChevronRight } else { UiIcon::ChevronDown }, cb.x + (cb.w as i32 - ic as i32) / 2, cb.y + (cb.h as i32 - ic as i32) / 2, ic, pal.muted);
                }

                if !self.today.collapsed[7] {
                    fill_rect(buffer, buf_w, buf_h, bx + pad, by + (36.0 * s).round() as i32, bw.saturating_sub((pad * 2) as u32), 1, pal.border);

                    let goal_y = by + (42.0 * s).round() as i32;
                    let goal_h = (44.0 * s).round() as u32;
                    let goal_w = bw.saturating_sub((pad * 2) as u32);
                    fill_rounded_rect(buffer, buf_w, buf_h, bx + pad, goal_y, goal_w, goal_h, 9.0 * s, pal.bookmark_soft);
                    stroke_rounded_rect(buffer, buf_w, buf_h, bx + pad, goal_y, goal_w, goal_h, 9.0 * s, if dark { 0x006B_4A1A } else { 0x00FD_E68A });
                    draw_text_clipped(buffer, buf_w, buf_h, bx + pad + 10, goal_y + 7, bx + bw as i32 - 140, "Yearly Target Goal:", (11.0 * s).max(10.0), pal.fg, true);
                    let pct_lbl = format!("{year_books_count} / {target} ({pct}%)");
                    let pct_style = mono_style((11.0 * s).max(10.0), true);
                    let pw_txt = measure_text_styled(&pct_lbl, pct_style).round() as i32;
                    draw_text_styled_clipped(buffer, buf_w, buf_h, bx + bw as i32 - pad - (52.0 * s).round() as i32 - pw_txt, goal_y + 7, bx + bw as i32 - pad - (48.0 * s).round() as i32, &pct_lbl, pct_style, pal.bookmark);

                    for (hit, lbl) in [(HomeHit::TargetDelta(-1), "-"), (HomeHit::TargetDelta(1), "+")] {
                        if let Some(tb) = lay.hits.iter().find(|h| h.hit == hit) {
                            fill_rounded_rect(buffer, buf_w, buf_h, tb.x, tb.y, tb.w, tb.h, 4.0 * s, pal.card);
                            stroke_rounded_rect(buffer, buf_w, buf_h, tb.x, tb.y, tb.w, tb.h, 4.0 * s, pal.border);
                            draw_centered_label(buffer, buf_w, buf_h, tb.x, tb.y, tb.w, tb.h, lbl, (10.5 * s).max(9.5), pal.fg, true);
                        }
                    }

                    let bar_x = bx + pad + 10;
                    let bar_y = goal_y + (28.0 * s).round() as i32;
                    let bar_w = goal_w.saturating_sub(20);
                    let bar_h = (7.0 * s).round() as u32;
                    fill_rounded_rect(buffer, buf_w, buf_h, bar_x, bar_y, bar_w, bar_h, 3.5 * s, pal.border);
                    let fill_w = ((bar_w as f32) * (year_books_count as f32 / target as f32).clamp(0.0, 1.0)).round() as u32;
                    if fill_w > 0 {
                        fill_rounded_rect(buffer, buf_w, buf_h, bar_x, bar_y, fill_w.max(8), bar_h, 3.5 * s, 0x00F5_9E0B);
                    }

                    let foot_div_y = by + bh as i32 - (36.0 * s).round() as i32;
                    match self.today.books_mode {
                        BooksDrillMode::Default | BooksDrillMode::MonthFiltered(_, _) => {
                            let list_y = by + (94.0 * s).round() as i32;
                            let list_h = bh.saturating_sub((132.0 * s).round() as u32);
                            let filtered: Vec<&FinishedEpub> = match self.today.books_mode {
                                BooksDrillMode::MonthFiltered(fy, fm) => {
                                    let pref = format!("{fy:04}-{fm:02}-");
                                    self.vault.data.finished_epubs.iter().filter(|b| b.finish_date.starts_with(&pref)).collect()
                                }
                                _ => self.vault.data.finished_epubs.iter().collect(),
                            };

                            if filtered.is_empty() {
                                draw_centered_label(buffer, buf_w, buf_h, bx + pad, list_y + 18, bw.saturating_sub((pad * 2) as u32), 22, "No finished books logged yet.", (12.0 * s).max(11.0), pal.muted, false);
                                draw_centered_label(buffer, buf_w, buf_h, bx + pad, list_y + 42, bw.saturating_sub((pad * 2) as u32), 20, "Click '+ Log Book' to record one.", (11.0 * s).max(10.0), pal.muted, false);
                            } else {
                                let row_h = (48.0 * s).round() as i32;
                                let total_books_h = (filtered.len() as i32 * row_h) as f32;
                                let sb_reserve = if total_books_h > list_h as f32 + 2.0 { 10u32 } else { 0u32 };
                                let row_w = bw.saturating_sub((pad * 2) as u32 + sb_reserve);
                                let mut ry = list_y - self.today.books_scroll.max(0.0) as i32;
                                for book in &filtered {
                                    if ry + row_h > list_y && ry < list_y + list_h as i32 {
                                        let card_y = ry.max(list_y);
                                        let card_h = (row_h - 5).max(20) as u32;
                                        fill_rounded_rect(buffer, buf_w, buf_h, bx + pad, card_y, row_w, card_h, 9.0 * s, pal.card);
                                        stroke_rounded_rect(buffer, buf_w, buf_h, bx + pad, card_y, row_w, card_h, 9.0 * s, pal.border);

                                        let right_col_w = (90.0 * s).round() as i32;
                                        let title_max_x = bx + pad + row_w as i32 - right_col_w;
                                        let title_s = truncate_ellipsis(&book.title, (title_max_x - (bx + pad + 10)).max(40) as f32, (11.5 * s).max(10.5), true);
                                        draw_text_clipped(buffer, buf_w, buf_h, bx + pad + 10, card_y + 6, title_max_x, &title_s, (11.5 * s).max(10.5), pal.fg, true);
                                        let sub = format!("{} • {}", book.author, book.genre);
                                        let sub_s = truncate_ellipsis(&sub, (title_max_x - (bx + pad + 10)).max(40) as f32, (10.0 * s).max(9.0), false);
                                        draw_text_clipped(buffer, buf_w, buf_h, bx + pad + 10, card_y + 22, title_max_x, &sub_s, (10.0 * s).max(9.0), pal.muted, false);

                                        let star_sz = (11.0 * s).round() as u32;
                                        let sx0 = bx + pad + row_w as i32 - (star_sz as i32 * 5 + 14);
                                        for si in 0..5u8 {
                                            let filled = si < book.rating.clamp(1, 5);
                                            draw_star_icon(buffer, buf_w, buf_h, sx0 + (si as i32) * (star_sz as i32 + 1), card_y + 6, star_sz, if filled { Some(0x00F5_9E0B) } else { None }, if filled { 0x00F5_9E0B } else { pal.border });
                                        }
                                        let dt = format_pretty_date(&book.finish_date);
                                        let dtw = measure_text(&dt, (9.5 * s).max(8.5), false).round() as i32;
                                        draw_text_clipped(buffer, buf_w, buf_h, bx + pad + row_w as i32 - dtw - 8, card_y + 23, bx + pad + row_w as i32 - 4, &dt, (9.5 * s).max(8.5), pal.muted, false);
                                    }
                                    ry += row_h;
                                }
                                draw_scrollbar(buffer, buf_w, buf_h, bx + pad, list_y, bw.saturating_sub((pad * 2) as u32), list_h, self.today.books_scroll, total_books_h, pal.pill, pal.muted);
                            }

                            fill_rect(buffer, buf_w, buf_h, bx + pad, foot_div_y, bw.saturating_sub((pad * 2) as u32), 1, pal.border);
                            let link_col = if dark { 0x0060_A5FA } else { 0x0025_63EB };
                            if let BooksDrillMode::MonthFiltered(fy, fm) = self.today.books_mode {
                                if let Some(bb) = lay.hits.iter().find(|h| h.hit == HomeHit::BooksBackDefault) {
                                    let ic = (10.0 * s).round() as u32;
                                    draw_icon(buffer, buf_w, buf_h, UiIcon::ChevronLeft, bb.x, bb.y + (bb.h as i32 - ic as i32) / 2, ic, link_col);
                                    draw_text_vcenter(buffer, buf_w, buf_h, bb.x + ic as i32 + 3, bb.y, bb.h, bb.x + bb.w as i32, &format!("All ({} {fy})", month_short(fm)), (10.5 * s).max(9.5), link_col, true);
                                }
                            } else {
                                let status_str = if year_books_count as u32 >= target {
                                    "Goal status: Target achieved"
                                } else {
                                    "Goal status: In progress"
                                };
                                draw_text_vcenter(buffer, buf_w, buf_h, bx + pad, foot_div_y + 5, 22, bx + bw as i32 - (120.0 * s).round() as i32, status_str, (10.5 * s).max(9.5), pal.muted, false);
                            }
                            if let Some(cal_link) = lay.hits.iter().find(|h| h.hit == HomeHit::BooksCalendarToggle && h.y >= foot_div_y) {
                                let l_sz = (10.5 * s).max(9.5);
                                let l_txt = "View Archive";
                                let l_tw = measure_text(l_txt, l_sz, true).round() as i32;
                                let ic = (10.0 * s).round() as u32;
                                let lx = cal_link.x + cal_link.w as i32 - l_tw - ic as i32 - 4;
                                draw_text_vcenter(buffer, buf_w, buf_h, lx, cal_link.y, cal_link.h, cal_link.x + cal_link.w as i32 - ic as i32 - 2, l_txt, l_sz, link_col, true);
                                draw_icon(buffer, buf_w, buf_h, UiIcon::ChevronRight, lx + l_tw + 3, cal_link.y + (cal_link.h as i32 - ic as i32) / 2, ic, link_col);
                            }
                        }
                        BooksDrillMode::CalendarMonths(yr) => {
                            let nav_y = by + (92.0 * s).round() as i32;
                            draw_text_vcenter(buffer, buf_w, buf_h, bx + pad, nav_y, 22, bx + bw as i32 - 90, &format!("{yr} Reading Calendar"), (11.0 * s).max(10.0), pal.fg, true);
                            for (delta, lbl) in [(-1i8, "<"), (1i8, ">")] {
                                if let Some(yb) = lay.hits.iter().find(|h| h.hit == HomeHit::BooksYearDelta(delta)) {
                                    fill_rounded_rect(buffer, buf_w, buf_h, yb.x, yb.y, yb.w, yb.h, 6.0 * s, pal.pill);
                                    draw_centered_label(buffer, buf_w, buf_h, yb.x, yb.y, yb.w, yb.h, lbl, (10.5 * s).max(9.5), pal.fg, true);
                                }
                            }
                            draw_centered_mono(buffer, buf_w, buf_h, bx + bw as i32 - pad - (50.0 * s).round() as i32, nav_y, (26.0 * s).round() as u32, 22, &format!("{yr}"), (10.5 * s).max(9.5), pal.fg, true);

                            let mut yr_total = 0usize;
                            for mo in 1u8..=12 {
                                if let Some(mb) = lay.hits.iter().find(|h| h.hit == HomeHit::BooksSelectMonth(mo)) {
                                    let cnt = self.card_count_for_month(3, yr, mo);
                                    yr_total += cnt;
                                    let is_cur = yr == y && mo == m;
                                    let bg = if is_cur { pal.success_soft } else if cnt > 0 { pal.card } else { pal.card_inner };
                                    let bd = if is_cur { 0x0010_B981 } else if cnt > 0 { pal.border } else { pal.pill };
                                    fill_rounded_rect(buffer, buf_w, buf_h, mb.x, mb.y, mb.w, mb.h, 8.0 * s, bg);
                                    stroke_rounded_rect(buffer, buf_w, buf_h, mb.x, mb.y, mb.w, mb.h, 8.0 * s, bd);
                                    let m_col = if is_cur { pal.success } else if cnt > 0 { pal.fg } else { pal.muted };
                                    draw_centered_label(buffer, buf_w, buf_h, mb.x, mb.y + 3, mb.w, 14, month_upper(mo), (9.5 * s).max(8.5), m_col, true);
                                    if is_cur {
                                        draw_circle_dot(buffer, buf_w, buf_h, mb.x + mb.w as i32 - 7, mb.y + 9, 2.2 * s, 0x0010_B981);
                                    }
                                    let c_col = if is_cur { pal.success } else if cnt > 0 { pal.bookmark } else { pal.muted };
                                    draw_centered_mono(buffer, buf_w, buf_h, mb.x, mb.y + mb.h as i32 / 2 - 2, mb.w, 16, &cnt.to_string(), (12.0 * s).max(11.0), c_col, cnt > 0);
                                }
                            }
                            fill_rect(buffer, buf_w, buf_h, bx + pad, foot_div_y, bw.saturating_sub((pad * 2) as u32), 1, pal.border);
                            let link_col = if dark { 0x0060_A5FA } else { 0x0025_63EB };
                            if let Some(bb) = lay.hits.iter().find(|h| h.hit == HomeHit::BooksBackDefault) {
                                let ic = (10.0 * s).round() as u32;
                                draw_icon(buffer, buf_w, buf_h, UiIcon::ChevronLeft, bb.x, bb.y + (bb.h as i32 - ic as i32) / 2, ic, link_col);
                                draw_text_vcenter(buffer, buf_w, buf_h, bb.x + ic as i32 + 3, bb.y, bb.h, bb.x + bb.w as i32, "List View", (10.5 * s).max(9.5), link_col, true);
                            }
                            let foot_r = format!("{yr_total} books recorded across {yr}");
                            let frw = measure_text(&foot_r, (10.0 * s).max(9.0), false).round() as i32;
                            draw_text_vcenter(buffer, buf_w, buf_h, bx + bw as i32 - pad - frw, foot_div_y + 5, 22, bx + bw as i32 - pad, &foot_r, (10.0 * s).max(9.0), pal.muted, false);
                        }
                    }

                    let active_r = self.today.drag_resize == Some(3)
                        || self.hovered_widget == Some(UiHit::Home(HomeHit::ResizeCard(3)));
                    draw_resize_grip(buffer, buf_w, buf_h, bx, by + bh as i32 - (10.0 * s).round() as i32, bw, (10.0 * s).round() as u32, active_r, &pal);
                }
            }
        }

    }

    #[allow(clippy::too_many_arguments)]
    fn draw_today_overlays(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        lay: &TodayLayout,
        pal: &DashboardPalette,
        dark: bool,
        s: f32,
        clip_top: i32,
        avail_h: u32,
        y: i32,
        m: u8,
        coral_brand: u32,
    ) {
        // =====================================================================
        // OVERLAY 1: EXPANDED CARD MODAL (Focus / Scratchpad / Work Diary)
        // =====================================================================
        if let (Some(exp_c), Some(er)) = (self.today.expanded_card, lay.expanded_rect) {
            fill_rounded_rect_alpha(buffer, buf_w, buf_h, 0, clip_top, buf_w, avail_h, 0.0, 0x000F_172A, 130);
            self.draw_prod_card(buffer, buf_w, buf_h, lay, er, exp_c, exp_c + 1, exp_c, true, pal, dark, s, y, m);
        }

        // =====================================================================
        // OVERLAY 2: TASK PRIORITY DROPDOWN POPOVER (High / Medium / Low)
        // =====================================================================
        if let (Some(todo_idx), Some((mx, my, mw, mh))) = (self.today.todo_priority_dropdown, lay.priority_menu_rect) {
            fill_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, 9.0 * s, pal.card);
            stroke_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, 9.0 * s, pal.border);
            let cur_p = self.vault.data.todos.get(todo_idx).map(|t| t.priority).unwrap_or(TodoPriority::Medium);
            for prio in TodoPriority::ALL {
                if let Some(opt) = lay.hits.iter().find(|h| h.hit == HomeHit::TodoSetPriority(todo_idx, prio)) {
                    let is_sel = prio == cur_p;
                    let hov = self.hovered_widget == Some(UiHit::Home(HomeHit::TodoSetPriority(todo_idx, prio)));
                    if is_sel || hov {
                        fill_rounded_rect(buffer, buf_w, buf_h, opt.x, opt.y, opt.w, opt.h, 6.0 * s, if is_sel { pal.accent_soft } else { pal.pill });
                    }
                    let dot_c = match prio {
                        TodoPriority::Emergency => 0x00DC_2626,
                        TodoPriority::High => 0x00D9_7706,
                        TodoPriority::Medium => 0x0025_63EB,
                        TodoPriority::Low => 0x0064_748B,
                    };
                    draw_circle_dot(buffer, buf_w, buf_h, opt.x + 10, opt.y + opt.h as i32 / 2, 3.5 * s, dot_c);
                    draw_text_vcenter(buffer, buf_w, buf_h, opt.x + 20, opt.y, opt.h, opt.x + opt.w as i32 - 4, prio.label(), (11.5 * s).max(10.5), pal.fg, is_sel);
                }
            }
        }

        // =====================================================================
        // OVERLAY 3: SCRATCHPAD UNSAVED CLEAR CONFIRMATION MODAL
        // =====================================================================
        if let Some((cx, cy, cw, ch)) = lay.clear_confirm_rect {
            fill_rounded_rect_alpha(buffer, buf_w, buf_h, 0, clip_top, buf_w, avail_h, 0.0, 0x000F_172A, 145);
            fill_rounded_rect(buffer, buf_w, buf_h, cx, cy, cw, ch, 14.0 * s, pal.card);
            stroke_rounded_rect(buffer, buf_w, buf_h, cx, cy, cw, ch, 14.0 * s, pal.border);
            let pad = (18.0 * s).round() as i32;
            draw_circle_dot(buffer, buf_w, buf_h, cx + pad + 5, cy + (26.0 * s).round() as i32, 4.5 * s, 0x00D9_7706);
            draw_text_clipped(buffer, buf_w, buf_h, cx + pad + 16, cy + (18.0 * s).round() as i32, cx + cw as i32 - pad, "Clear Unsaved Scratchpad?", (14.5 * s).max(13.0), pal.fg, true);
            let msg = "Your Scratchpad has unsaved changes. Save it to the searchable archive before clearing, or discard it?";
            let mut my = cy + (48.0 * s).round() as i32;
            for ln in wrap_lines(msg, (cw as f32 - (pad * 2) as f32).max(120.0), (12.0 * s).max(11.0)) {
                draw_text_clipped(buffer, buf_w, buf_h, cx + pad, my, cx + cw as i32 - pad, &ln, (12.0 * s).max(11.0), pal.muted, false);
                my += (18.0 * s).round() as i32;
            }
            if let Some(b) = lay.hits.iter().find(|h| h.hit == HomeHit::ScratchClearConfirmCancel) {
                fill_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, 8.0 * s, pal.pill);
                stroke_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, 8.0 * s, pal.border);
                draw_centered_label(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, "Cancel", (11.5 * s).max(10.5), pal.fg, true);
            }
            if let Some(b) = lay.hits.iter().find(|h| h.hit == HomeHit::ScratchClearConfirmDiscard) {
                fill_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, 8.0 * s, coral_brand);
                draw_centered_label(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, "Clear Without Saving", (11.0 * s).max(10.0), 0x00FF_FFFF, true);
            }
            if let Some(b) = lay.hits.iter().find(|h| h.hit == HomeHit::ScratchClearConfirmSave) {
                fill_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, 8.0 * s, 0x0005_9669);
                draw_centered_label(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, "Save & Clear", (11.5 * s).max(10.5), 0x00FF_FFFF, true);
            }
        }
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
        let rail_w = self.format_rail_width_px(sf);
        if mx < rail_w as f64 || my < top_bars_h as f64 || my >= (buf_h.saturating_sub(status_bar_h)) as f64 {
            return None;
        }
        let lay = self.layout_today_page(buf_w, buf_h, top_bars_h, status_bar_h, sf);

        // Topmost modal: Scratchpad Clear Confirmation traps all clicks
        if let Some((cx, cy, cw, ch)) = lay.clear_confirm_rect {
            for h in lay.hits.iter().rev() {
                if matches!(
                    h.hit,
                    HomeHit::ScratchClearConfirmSave
                        | HomeHit::ScratchClearConfirmDiscard
                        | HomeHit::ScratchClearConfirmCancel
                ) && pt_in(mx, my, h.x, h.y, h.w, h.h)
                {
                    return Some(h.hit);
                }
            }
            if !pt_in(mx, my, cx, cy, cw, ch) {
                return Some(HomeHit::ScratchClearConfirmCancel);
            }
            return Some(HomeHit::PageScrollArea);
        }

        // Priority dropdown popover sits above everything else
        if let Some((px, py, pw, ph)) = lay.priority_menu_rect {
            for h in lay.hits.iter().rev() {
                if matches!(h.hit, HomeHit::TodoSetPriority(_, _)) && pt_in(mx, my, h.x, h.y, h.w, h.h) {
                    return Some(h.hit);
                }
            }
            if !pt_in(mx, my, px, py, pw, ph) {
                if let Some(orig) = self.today.todo_priority_dropdown {
                    return Some(HomeHit::TodoPriorityToggle(orig));
                }
            }
        }

        // Expanded card overlay traps clicks outside its bounds to close
        if let Some((ex, ey, ew, eh)) = lay.expanded_rect {
            if !pt_in(mx, my, ex, ey, ew, eh) {
                return Some(HomeHit::CardExpandClose);
            }
            for h in lay.hits.iter().rev() {
                if !pt_in(h.x as f64 + 1.0, h.y as f64 + 1.0, ex, ey, ew, eh) {
                    continue;
                }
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
                if pt_in(h.x as f64 + 1.0, h.y as f64 + 1.0, ex, ey, ew, eh) && pt_in(mx, my, h.x, h.y, h.w, h.h) {
                    return Some(h.hit);
                }
            }
            return Some(HomeHit::PageScrollArea);
        }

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

    #[allow(clippy::too_many_arguments)]
    pub(super) fn handle_today_click_at(
        &mut self,
        mx: f64,
        my: f64,
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) {
        let Some(hh) = self.hit_test_today_page(mx, my, buf_w, buf_h, top_bars_h, status_bar_h, sf) else {
            self.today.focus = HomeFocusField::None;
            self.request_redraw();
            return;
        };
        let prev_focus = self.today.focus;
        let prev_cursor = self.today.edit_cursor;
        let lay = self.layout_today_page(buf_w, buf_h, top_bars_h, status_bar_h, sf);
        let s = sf as f32;
        let hit_rect = lay
            .hits
            .iter()
            .rev()
            .find(|h| h.hit == hh && pt_in(mx, my, h.x, h.y, h.w, h.h))
            .map(|h| (h.x, h.y, h.w, h.h));

        self.handle_today_click(hh);

        if let Some((hx, hy, hw, _hh)) = hit_rect {
            match hh {
                HomeHit::Scratchpad => {
                    let style = mono_style((12.0 * s).max(11.0), false);
                    let lh = (19.0 * s).round() as i32;
                    self.today.edit_cursor = hit_test_multiline_cursor(
                        mx,
                        my,
                        hx,
                        hy,
                        hw,
                        &self.vault.data.scratchpad,
                        self.today.scratch_scroll,
                        style,
                        lh,
                        s,
                    );
                    self.today.edit_anchor = None;
                }
                HomeHit::DiaryInput => {
                    let style = TextStyle::ui((12.0 * s).max(11.0), false);
                    let lh = (19.0 * s).round() as i32;
                    self.today.edit_cursor = hit_test_multiline_cursor(
                        mx,
                        my,
                        hx,
                        hy,
                        hw,
                        &self.today.diary_input,
                        self.today.diary_scroll,
                        style,
                        lh,
                        s,
                    );
                    self.today.edit_anchor = None;
                }
                HomeHit::CardFinderInput(c) => {
                    let ci = (c as usize).min(2);
                    let style = TextStyle::ui((11.5 * s).max(10.5), false);
                    let cur_for_scroll = if prev_focus == HomeFocusField::Finder(c) {
                        prev_cursor
                    } else {
                        self.today.finder_queries[ci].chars().count()
                    };
                    self.today.edit_cursor = hit_test_singleline_cursor(
                        mx,
                        hx,
                        hw,
                        (28.0 * s).round() as i32,
                        28,
                        &self.today.finder_queries[ci],
                        cur_for_scroll,
                        style,
                    );
                    self.today.edit_anchor = None;
                }
                _ => {}
            }
            self.request_redraw();
        }
    }

    pub(super) fn handle_today_click(&mut self, hit: HomeHit) {
        let (y, m, d, hr, mn) = local_now_civil();
        let today = format_ymd(y, m, d);

        if !matches!(hit, HomeHit::TodoPriorityToggle(_) | HomeHit::TodoSetPriority(_, _)) {
            self.today.todo_priority_dropdown = None;
        }

        match hit {
            HomeHit::PrayerSettings => {
                let countries = unique_countries();
                let c_idx = countries.iter().position(|c| c.eq_ignore_ascii_case(&self.vault.data.prayer.country)).unwrap_or(0);
                let cities = cities_for_country(countries[c_idx]);
                let ci_idx = cities.iter().position(|p| p.city.eq_ignore_ascii_case(&self.vault.data.prayer.city)).unwrap_or(0);
                self.today.prayer_modal = Some(PrayerSettingsModal {
                    country_idx: c_idx,
                    city_idx: ci_idx,
                    mazhab: self.vault.data.prayer.mazhab,
                    method: self.vault.data.prayer.method,
                    dst_mode: self.vault.data.prayer.dst_mode,
                    open_dropdown: None,
                    dropdown_scroll: 0,
                });
            }
            HomeHit::GreetingColorSettings => {
                self.today.card_colors_modal = Some(CardColorsModalState {
                    selected_card: 0,
                    dragging_wheel: false,
                });
            }
            HomeHit::HydrationSettings => {
                self.today.hydration_modal = Some(HydrationSettingsModal {
                    goal: self.vault.data.water_goal.clamp(1, 24),
                });
            }
            HomeHit::OpenQuranTab => {
                self.showing_today_tab = false;
                self.showing_quran_tab = true;
                self.showing_landing_tab = false;
                self.ensure_quran_loaded();
                self.update_title_bar();
            }
            HomeHit::WaterDelta(delta) => {
                let cur = *self.vault.data.water_cups.get(&today).unwrap_or(&0) as i32;
                let next = (cur + delta as i32).clamp(0, 24) as u8;
                self.vault.data.water_cups.insert(today, next);
                self.save_vault();
            }
            HomeHit::WaterReset => {
                self.vault.data.water_cups.insert(today, 0);
                self.save_vault();
            }
            HomeHit::TodoAdd => {
                self.open_todo_modal_new();
            }
            HomeHit::TodoFilter(flt) => {
                self.today.todo_filter = flt;
                self.today.todo_scroll = 0.0;
            }
            HomeHit::TodoOpenDetail(idx) => {
                self.open_todo_modal_edit(idx);
            }
            HomeHit::TodoExpandToggle(id) => {
                if !self.today.expanded_todos.remove(&id) {
                    self.today.expanded_todos.insert(id);
                }
            }
            HomeHit::TodoSubtaskToggle(idx, sub_i) => {
                let mut spawn_next: Option<TodoItem> = None;
                let mut changed = false;
                if let Some(t) = self.vault.data.todos.get_mut(idx) {
                    if let Some(sub) = t.subtasks.get_mut(sub_i) {
                        sub.done = !sub.done;
                        changed = true;
                        let all_done = !t.subtasks.is_empty() && t.subtasks.iter().all(|s| s.done);
                        let was_done = t.done;
                        t.done = all_done;
                        if all_done && !was_done {
                            t.tag = format!("{hr:02}:{mn:02}");
                            t.date = today.clone();
                            if t.recurrence.is_recurring() {
                                let rec = t.recurrence;
                                let next_dl = rec.next_deadline(&t.deadline, &today);
                                let reset_subs = t
                                    .subtasks
                                    .iter()
                                    .map(|s| TodoSubtask { text: s.text.clone(), done: false })
                                    .collect();
                                spawn_next = Some(TodoItem {
                                    id: 0,
                                    text: t.text.clone(),
                                    done: false,
                                    date: today.clone(),
                                    tag: String::new(),
                                    priority: t.priority,
                                    deadline: next_dl,
                                    recurrence: rec,
                                    task_note: t.task_note.clone(),
                                    ending_note: String::new(),
                                    subtasks: reset_subs,
                                    archived: false,
                                });
                                t.recurrence = TodoRecurrence::None;
                            }
                        }
                    }
                }
                if let Some(mut next_item) = spawn_next {
                    next_item.id = self.vault.data.todos.iter().map(|it| it.id).max().unwrap_or(0) + 1;
                    self.vault.data.todos.insert(0, next_item);
                }
                if changed {
                    self.save_vault();
                }
            }
            HomeHit::TodoToggle(idx) => {
                let mut spawn_next: Option<TodoItem> = None;
                if let Some(t) = self.vault.data.todos.get_mut(idx) {
                    t.done = !t.done;
                    if t.done {
                        t.tag = format!("{hr:02}:{mn:02}");
                        t.date = today.clone();
                        if t.recurrence.is_recurring() {
                            let rec = t.recurrence;
                            let next_dl = rec.next_deadline(&t.deadline, &today);
                            let reset_subs = t
                                .subtasks
                                .iter()
                                .map(|s| TodoSubtask { text: s.text.clone(), done: false })
                                .collect();
                            spawn_next = Some(TodoItem {
                                id: 0,
                                text: t.text.clone(),
                                done: false,
                                date: today.clone(),
                                tag: String::new(),
                                priority: t.priority,
                                deadline: next_dl,
                                recurrence: rec,
                                task_note: t.task_note.clone(),
                                ending_note: String::new(),
                                subtasks: reset_subs,
                                archived: false,
                            });
                            t.recurrence = TodoRecurrence::None;
                        }
                    }
                    if let Some(mut next_item) = spawn_next {
                        next_item.id = self.vault.data.todos.iter().map(|it| it.id).max().unwrap_or(0) + 1;
                        self.vault.data.todos.insert(0, next_item);
                    }
                    self.save_vault();
                }
            }
            HomeHit::TodoClearDone => {
                let mut archived_count = 0usize;
                for t in &mut self.vault.data.todos {
                    if t.done && !t.archived {
                        t.archived = true;
                        if t.date.is_empty() {
                            t.date = today.clone();
                        }
                        archived_count += 1;
                    }
                }
                if archived_count > 0 {
                    self.save_vault();
                    self.status_notice = Some(format!(
                        "Archived {archived_count} completed task{} (searchable in Calendar & Finder)",
                        if archived_count == 1 { "" } else { "s" }
                    ));
                }
            }
            HomeHit::TodoSortCycle => {
                self.today.todo_sort = self.today.todo_sort.next();
            }
            HomeHit::TodoPriorityToggle(idx) => {
                self.today.todo_priority_dropdown = if self.today.todo_priority_dropdown == Some(idx) {
                    None
                } else {
                    Some(idx)
                };
            }
            HomeHit::TodoSetPriority(idx, prio) => {
                if let Some(t) = self.vault.data.todos.get_mut(idx) {
                    t.priority = prio;
                    self.save_vault();
                }
                self.today.todo_priority_dropdown = None;
            }
            HomeHit::Scratchpad => {
                self.today.focus = HomeFocusField::Scratchpad;
                self.today.edit_cursor = self.vault.data.scratchpad.chars().count();
                self.today.edit_anchor = None;
            }
            HomeHit::ScratchpadSave => {
                let txt = self.vault.data.scratchpad.trim().to_string();
                if !txt.is_empty() {
                    self.vault.data.scratchpad_notes.insert(
                        0,
                        ScratchNote {
                            date: today.clone(),
                            time: format!("{hr:02}:{mn:02}"),
                            text: txt,
                        },
                    );
                    self.vault.data.scratchpad_history.insert(today, self.vault.data.scratchpad.clone());
                    self.today.scratch_last_saved = self.vault.data.scratchpad.clone();
                    self.save_vault();
                    self.status_notice = Some("Saved Scratchpad note to searchable archive".to_string());
                }
            }
            HomeHit::ScratchpadClear => {
                if self.scratchpad_is_dirty() {
                    self.today.scratch_clear_confirm = true;
                } else {
                    self.vault.data.scratchpad.clear();
                    self.today.scratch_last_saved.clear();
                    self.today.edit_cursor = 0;
                    self.today.edit_anchor = None;
                    self.save_vault();
                }
            }
            HomeHit::ScratchClearConfirmSave => {
                let txt = self.vault.data.scratchpad.trim().to_string();
                if !txt.is_empty() {
                    self.vault.data.scratchpad_notes.insert(
                        0,
                        ScratchNote {
                            date: today.clone(),
                            time: format!("{hr:02}:{mn:02}"),
                            text: txt,
                        },
                    );
                    self.vault.data.scratchpad_history.insert(today, self.vault.data.scratchpad.clone());
                }
                self.vault.data.scratchpad.clear();
                self.today.scratch_last_saved.clear();
                self.today.scratch_clear_confirm = false;
                self.today.edit_cursor = 0;
                self.today.edit_anchor = None;
                self.save_vault();
                self.status_notice = Some("Saved Scratchpad note and cleared pad".to_string());
            }
            HomeHit::ScratchClearConfirmDiscard => {
                self.vault.data.scratchpad.clear();
                self.today.scratch_last_saved.clear();
                self.today.scratch_clear_confirm = false;
                self.today.edit_cursor = 0;
                self.today.edit_anchor = None;
                self.save_vault();
            }
            HomeHit::ScratchClearConfirmCancel => {
                self.today.scratch_clear_confirm = false;
            }
            HomeHit::DiaryInput => {
                self.today.focus = HomeFocusField::DiaryInput;
                self.today.edit_cursor = self.today.diary_input.chars().count();
                self.today.edit_anchor = None;
            }
            HomeHit::DiaryClear => {
                self.today.diary_input.clear();
                self.today.edit_cursor = 0;
                self.today.edit_anchor = None;
            }
            HomeHit::DiarySave => {
                let txt = self.today.diary_input.trim().to_string();
                if !txt.is_empty() {
                    self.vault.data.diary.insert(
                        0,
                        DiaryEntry {
                            date: today,
                            time: format!("{hr:02}:{mn:02}"),
                            text: txt,
                        },
                    );
                    self.today.diary_input.clear();
                    self.today.edit_cursor = 0;
                    self.today.edit_anchor = None;
                    self.save_vault();
                    self.status_notice = Some("Saved entry to Diary logbook".to_string());
                }
            }
            HomeHit::TargetDelta(delta) => {
                let next = (self.vault.data.yearly_book_target as i32 + delta as i32).clamp(1, 200) as u32;
                self.vault.data.yearly_book_target = next;
                self.save_vault();
            }
            HomeHit::MarkCurrentEpubFinished => self.open_mark_finished_modal(),
            HomeHit::BooksCalendarToggle => {
                self.today.books_mode = match self.today.books_mode {
                    BooksDrillMode::CalendarMonths(_) => BooksDrillMode::Default,
                    _ => BooksDrillMode::CalendarMonths(y),
                };
            }
            HomeHit::BooksYearDelta(delta) => {
                if let BooksDrillMode::CalendarMonths(cur_y) = self.today.books_mode {
                    let min_y = self.earliest_year_for_card(3, y);
                    let next_y = (cur_y + delta as i32).clamp(min_y, y);
                    self.today.books_mode = BooksDrillMode::CalendarMonths(next_y);
                }
            }
            HomeHit::BooksSelectMonth(mo) => {
                if let BooksDrillMode::CalendarMonths(cur_y) = self.today.books_mode {
                    self.today.books_mode = BooksDrillMode::MonthFiltered(cur_y, mo);
                    self.today.books_scroll = 0.0;
                }
            }
            HomeHit::BooksBackDefault => {
                self.today.books_mode = BooksDrillMode::Default;
                self.today.books_scroll = 0.0;
            }
            HomeHit::TimerMode(mode) => {
                self.today.pomodoro_mode = mode;
                self.today.pomodoro_running = false;
                self.today.pomodoro_remaining_secs = match mode {
                    PomodoroMode::Focus => 25 * 60,
                    PomodoroMode::ShortBreak => 5 * 60,
                    PomodoroMode::LongBreak => 15 * 60,
                };
            }
            HomeHit::TimerStartPause => {
                self.today.pomodoro_running = !self.today.pomodoro_running;
                self.today.pomodoro_last_tick = std::time::Instant::now();
            }
            HomeHit::TimerReset => {
                self.today.pomodoro_running = false;
                self.today.pomodoro_remaining_secs = match self.today.pomodoro_mode {
                    PomodoroMode::Focus => 25 * 60,
                    PomodoroMode::ShortBreak => 5 * 60,
                    PomodoroMode::LongBreak => 15 * 60,
                };
            }
            HomeHit::TimerSkip => {
                self.today.pomodoro_running = false;
                self.today.pomodoro_mode = match self.today.pomodoro_mode {
                    PomodoroMode::Focus => PomodoroMode::ShortBreak,
                    PomodoroMode::ShortBreak | PomodoroMode::LongBreak => PomodoroMode::Focus,
                };
                self.today.pomodoro_remaining_secs = match self.today.pomodoro_mode {
                    PomodoroMode::Focus => 25 * 60,
                    PomodoroMode::ShortBreak => 5 * 60,
                    PomodoroMode::LongBreak => 15 * 60,
                };
            }
            HomeHit::TimerMuteToggle => {
                self.today.pomodoro_muted = !self.today.pomodoro_muted;
                self.vault.data.pomodoro_muted = self.today.pomodoro_muted;
                self.save_vault();
                self.status_notice = Some(if self.today.pomodoro_muted {
                    "Focus Timer chime muted".to_string()
                } else {
                    "Focus Timer chime unmuted".to_string()
                });
            }
            HomeHit::ToggleCollapse(idx) => {
                if let Some(slot) = self.today.collapsed.get_mut(idx as usize) {
                    *slot = !*slot;
                }
            }
            HomeHit::ResizeCard(idx) => {
                self.today.drag_resize = Some(idx);
            }
            HomeHit::ResizeCol(idx) => {
                self.today.drag_col_resize = Some(idx);
            }
            HomeHit::FormatText(card_idx, kind) => {
                let target_focus = if card_idx == 1 {
                    HomeFocusField::Scratchpad
                } else {
                    HomeFocusField::DiaryInput
                };
                if self.today.focus != target_focus {
                    self.today.focus = target_focus;
                    let len = if card_idx == 1 {
                        self.vault.data.scratchpad.chars().count()
                    } else {
                        self.today.diary_input.chars().count()
                    };
                    self.today.edit_cursor = len;
                    self.today.edit_anchor = None;
                }
                let mut cur = self.today.edit_cursor;
                let mut anc = self.today.edit_anchor;
                if card_idx == 1 {
                    apply_inline_format(&mut self.vault.data.scratchpad, &mut cur, &mut anc, kind);
                    self.today.edit_cursor = cur;
                    self.today.edit_anchor = anc;
                    self.save_vault();
                } else {
                    apply_inline_format(&mut self.today.diary_input, &mut cur, &mut anc, kind);
                    self.today.edit_cursor = cur;
                    self.today.edit_anchor = anc;
                }
                self.ensure_today_caret_visible();
            }
            HomeHit::CardExpandBtn(c) => {
                self.today.expanded_card = if self.today.expanded_card == Some(c) { None } else { Some(c) };
            }
            HomeHit::CardExpandClose => {
                self.today.expanded_card = None;
            }
            HomeHit::CardCalendarBtn(c) => {
                let ci = (c as usize).min(2);
                self.today.card_modes[ci] = match self.today.card_modes[ci] {
                    CardDrillMode::CalendarMonths(_) | CardDrillMode::CalendarDays(_, _) | CardDrillMode::DayEntries(_) => CardDrillMode::Default,
                    _ => CardDrillMode::CalendarMonths(y),
                };
            }
            HomeHit::CardFinderBtn(c) => {
                let ci = (c as usize).min(2);
                self.today.card_modes[ci] = if matches!(self.today.card_modes[ci], CardDrillMode::Finder) {
                    CardDrillMode::Default
                } else {
                    self.today.focus = HomeFocusField::Finder(c);
                    self.today.edit_cursor = self.today.finder_queries[ci].chars().count();
                    self.today.edit_anchor = None;
                    CardDrillMode::Finder
                };
            }
            HomeHit::CardFinderClear(c) => {
                let ci = (c as usize).min(2);
                self.today.finder_queries[ci].clear();
                self.today.focus = HomeFocusField::Finder(c);
                self.today.edit_cursor = 0;
                self.today.edit_anchor = None;
            }
            HomeHit::CardNewEntry(c) => {
                let ci = (c as usize).min(2);
                self.today.card_modes[ci] = CardDrillMode::Default;
                match ci {
                    0 => {
                        self.open_todo_modal_new();
                    }
                    1 => {
                        self.today.edit_cursor = self.vault.data.scratchpad.chars().count();
                        self.today.focus = HomeFocusField::Scratchpad;
                        self.today.edit_anchor = None;
                    }
                    _ => {
                        self.today.edit_cursor = self.today.diary_input.chars().count();
                        self.today.focus = HomeFocusField::DiaryInput;
                        self.today.edit_anchor = None;
                    }
                }
            }
            HomeHit::CardBackBtn(c) => {
                let ci = (c as usize).min(2);
                self.today.card_modes[ci] = match &self.today.card_modes[ci] {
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
                if let CardDrillMode::CalendarMonths(cur_y) = self.today.card_modes[ci] {
                    let min_y = self.earliest_year_for_card(c, y);
                    self.today.card_modes[ci] = CardDrillMode::CalendarMonths((cur_y + delta as i32).clamp(min_y, y));
                }
            }
            HomeHit::CardSelectMonth(c, mo) => {
                let ci = (c as usize).min(2);
                if let CardDrillMode::CalendarMonths(cur_y) = self.today.card_modes[ci] {
                    self.today.card_modes[ci] = CardDrillMode::CalendarDays(cur_y, mo);
                }
            }
            HomeHit::CardSelectDay(c, day) => {
                let ci = (c as usize).min(2);
                if let CardDrillMode::CalendarDays(cur_y, mo) = self.today.card_modes[ci] {
                    self.today.card_modes[ci] = CardDrillMode::DayEntries(format_ymd(cur_y, mo, day));
                }
            }
            HomeHit::CardFinderInput(c) => {
                self.today.focus = HomeFocusField::Finder(c);
                self.today.edit_cursor = self.today.finder_queries[(c as usize).min(2)].chars().count();
                self.today.edit_anchor = None;
            }
            HomeHit::CardFinderPickDate(c, r) => {
                if c == 0 {
                    let q = self.today.finder_queries[0].trim().to_lowercase();
                    let matching_idx = self.vault.data.todos.iter().enumerate().filter(|(_, t)| {
                        if q.is_empty() {
                            return true;
                        }
                        let hay = format!(
                            "{} {} {} {} {} {} {}",
                            t.text,
                            t.task_note,
                            t.ending_note,
                            t.deadline,
                            t.priority.label(),
                            t.recurrence.label(),
                            t.tag,
                        )
                        .to_lowercase();
                        hay.contains(&q)
                    }).nth(r).map(|(i, _)| i);
                    if let Some(orig_i) = matching_idx {
                        self.open_todo_modal_edit(orig_i);
                    }
                } else {
                    let results = self.finder_results(c);
                    if let Some((d, _, _)) = results.get(r) {
                        self.today.card_modes[(c as usize).min(2)] = CardDrillMode::DayEntries(d.clone());
                    }
                }
            }
            HomeHit::CardSwapSlot(slot_kind, target_slot) => {
                let sk = slot_kind.min(1);
                let t = (target_slot as usize).min(1);
                if let Some(cur_slot) = self.today.card_slots.iter().position(|&c| c == sk) {
                    if cur_slot != t {
                        self.today.card_slots.swap(cur_slot, t);
                    }
                }
            }
            HomeHit::NotesSelectTab(show_diary) => {
                self.today.notes_show_diary = show_diary;
                let new_card = if show_diary { 2u8 } else { 1u8 };
                if matches!(self.today.expanded_card, Some(1 | 2)) {
                    self.today.expanded_card = Some(new_card);
                }
                if matches!(self.today.focus, HomeFocusField::Scratchpad | HomeFocusField::DiaryInput) {
                    self.today.focus = if show_diary {
                        HomeFocusField::DiaryInput
                    } else {
                        HomeFocusField::Scratchpad
                    };
                    let len = if show_diary {
                        self.today.diary_input.len()
                    } else {
                        self.vault.data.scratchpad.len()
                    };
                    self.today.edit_cursor = len;
                    self.today.edit_anchor = None;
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
            Some(HomeHit::TodoScrollArea)
            | Some(HomeHit::TodoToggle(_))
            | Some(HomeHit::TodoOpenDetail(_))
            | Some(HomeHit::TodoPriorityToggle(_)) => {
                self.today.todo_scroll = (self.today.todo_scroll + step).max(0.0);
            }
            Some(HomeHit::ScratchScrollArea) | Some(HomeHit::Scratchpad) => {
                self.today.scratch_scroll = (self.today.scratch_scroll + step).max(0.0);
            }
            Some(HomeHit::DiaryScrollArea) | Some(HomeHit::DiaryInput) => {
                self.today.diary_scroll = (self.today.diary_scroll + step).max(0.0);
            }
            Some(HomeHit::BooksScrollArea) => {
                self.today.books_scroll = (self.today.books_scroll + step).max(0.0);
            }
            _ => {
                let lay = self.layout_today_page(win_w, win_h, top_bars_h, status_bar_h, sf);
                let avail_h = win_h.saturating_sub(top_bars_h + status_bar_h) as f32;
                let max_scroll = (lay.content_total_h as f32 - avail_h).max(0.0);
                self.today.page_scroll = (self.today.page_scroll + step).clamp(0.0, max_scroll);
            }
        }
        self.request_redraw();
        true
    }

    fn focused_today_text_mut(&mut self) -> Option<(&mut String, bool)> {
        match self.today.focus {
            HomeFocusField::Scratchpad => Some((&mut self.vault.data.scratchpad, true)),
            HomeFocusField::DiaryInput => Some((&mut self.today.diary_input, true)),
            HomeFocusField::Finder(c) => Some((&mut self.today.finder_queries[(c as usize).min(2)], false)),
            HomeFocusField::None => None,
        }
    }

    /// Returns `(inner_w, box_h, style, line_h)` for the currently focused multiline Today card
    /// (`Scratchpad` or `DiaryInput`), falling back to sensible defaults when headless.
    fn today_multiline_box_metrics(&self) -> Option<(f32, f32, TextStyle, i32)> {
        let target_hit = match self.today.focus {
            HomeFocusField::Scratchpad => HomeHit::Scratchpad,
            HomeFocusField::DiaryInput => HomeHit::DiaryInput,
            _ => return None,
        };
        let (win_w, win_h, sf) = if let Some(w) = self.window.as_ref() {
            let sz = w.inner_size();
            (sz.width.max(1), sz.height.max(1), self.effective_scale_factor(w.scale_factor()))
        } else {
            (1280, 720, 1.0)
        };
        let s = sf as f32;
        let top_bars_h = self.top_bars_height_px(sf).min(win_h.saturating_sub(32));
        let status_bar_h = self.status_bar_height_px(sf).min(win_h.saturating_sub(top_bars_h));
        let lay = self.layout_today_page(win_w, win_h, top_bars_h, status_bar_h, sf);
        let style = if self.today.focus == HomeFocusField::Scratchpad {
            mono_style((12.0 * s).max(11.0), false)
        } else {
            TextStyle::ui((12.0 * s).max(11.0), false)
        };
        let lh = (19.0 * s).round() as i32;
        let (bw, bh) = lay
            .hits
            .iter()
            .rev()
            .find(|h| h.hit == target_hit)
            .map(|h| (h.w as f32, h.h as f32))
            .unwrap_or((360.0 * s, 160.0 * s));
        let inner_w = (bw - 28.0 * s).max(60.0);
        Some((inner_w, bh, style, lh))
    }

    /// Keeps the active caret line inside the visible scroll window for Scratchpad / Work Diary.
    fn ensure_today_caret_visible(&mut self) {
        let Some((inner_w, box_h, style, lh)) = self.today_multiline_box_metrics() else {
            return;
        };
        let (text_ref, scroll_ref) = match self.today.focus {
            HomeFocusField::Scratchpad => (&self.vault.data.scratchpad, &mut self.today.scratch_scroll),
            HomeFocusField::DiaryInput => (&self.today.diary_input, &mut self.today.diary_scroll),
            _ => return,
        };
        let lines = wrap_lines_with_ranges(text_ref, inner_w, style);
        if lines.is_empty() {
            *scroll_ref = 0.0;
            return;
        }
        let cur = self.today.edit_cursor.min(text_ref.chars().count());
        let mut caret_row = lines.len() - 1;
        for (idx, (_, c_start, c_end)) in lines.iter().enumerate() {
            let is_last = idx + 1 == lines.len();
            if cur >= *c_start && (cur < *c_end || (cur == *c_end && (is_last || lines[idx + 1].1 > *c_end))) {
                caret_row = idx;
                break;
            }
        }
        let row_top = (caret_row as i32 * lh) as f32;
        let row_bot = row_top + lh as f32;
        let vis_h = (box_h - 20.0).max(lh as f32);
        if row_top < *scroll_ref {
            *scroll_ref = row_top.max(0.0);
        } else if row_bot > *scroll_ref + vis_h {
            *scroll_ref = (row_bot - vis_h).max(0.0);
        }
    }

    pub(super) fn handle_today_key(&mut self, event: &winit::event::KeyEvent) -> bool {
        use winit::keyboard::{Key, NamedKey};
        if event.state != winit::event::ElementState::Pressed {
            return self.today.focus != HomeFocusField::None
                || self.today.scratch_clear_confirm
                || self.today.expanded_card.is_some()
                || self.today.todo_priority_dropdown.is_some();
        }
        if matches!(&event.logical_key, Key::Named(NamedKey::Escape)) {
            if self.today.scratch_clear_confirm {
                self.today.scratch_clear_confirm = false;
                self.request_redraw();
                return true;
            }
            if self.today.todo_priority_dropdown.is_some() {
                self.today.todo_priority_dropdown = None;
                self.request_redraw();
                return true;
            }
            if self.today.focus != HomeFocusField::None {
                self.today.focus = HomeFocusField::None;
                self.today.edit_anchor = None;
                self.request_redraw();
                return true;
            }
            if self.today.expanded_card.is_some() {
                self.today.expanded_card = None;
                self.request_redraw();
                return true;
            }
            return false;
        }
        if self.today.scratch_clear_confirm {
            return true;
        }
        if self.today.focus == HomeFocusField::None {
            return false;
        }

        let ctrl = self.cmd_or_ctrl_pressed;
        let shift = self.shift_pressed;
        let is_scratch = self.today.focus == HomeFocusField::Scratchpad;

        let char_to_byte = |s: &str, ci: usize| -> usize {
            s.char_indices().nth(ci).map(|(b, _)| b).unwrap_or(s.len())
        };

        // Ctrl/Cmd + A / C / X / V
        if ctrl {
            if let Key::Character(ch) = &event.logical_key {
                let lower = ch.to_ascii_lowercase();
                match lower.as_str() {
                    "a" => {
                        if let Some((buf, _)) = self.focused_today_text_mut() {
                            let len = buf.chars().count();
                            self.today.edit_anchor = Some(0);
                            self.today.edit_cursor = len;
                            self.request_redraw();
                        }
                        return true;
                    }
                    "c" => {
                        let cursor = self.today.edit_cursor;
                        let anchor = self.today.edit_anchor;
                        if let Some((buf, _)) = self.focused_today_text_mut() {
                            let len = buf.chars().count();
                            let c = cursor.min(len);
                            let (s0, s1) = match anchor.map(|a| a.min(len)) {
                                Some(a) if a != c => (a.min(c), a.max(c)),
                                _ => (0, len),
                            };
                            let b0 = char_to_byte(buf, s0);
                            let b1 = char_to_byte(buf, s1);
                            let slice = buf[b0..b1].to_string();
                            if !slice.is_empty() {
                                let _ = Self::copy_text_to_os_clipboard(&slice);
                                self.status_notice = Some(format!("Copied {} character(s)", slice.chars().count()));
                                self.request_redraw();
                            }
                        }
                        return true;
                    }
                    "x" => {
                        let cursor = self.today.edit_cursor;
                        let anchor = self.today.edit_anchor;
                        let mut cut_len = 0usize;
                        if let Some((buf, _)) = self.focused_today_text_mut() {
                            let len = buf.chars().count();
                            let c = cursor.min(len);
                            let (s0, s1) = match anchor.map(|a| a.min(len)) {
                                Some(a) if a != c => (a.min(c), a.max(c)),
                                _ => (0, len),
                            };
                            let b0 = char_to_byte(buf, s0);
                            let b1 = char_to_byte(buf, s1);
                            let slice = buf[b0..b1].to_string();
                            if !slice.is_empty() {
                                cut_len = slice.chars().count();
                                let _ = Self::copy_text_to_os_clipboard(&slice);
                                buf.replace_range(b0..b1, "");
                                self.today.edit_cursor = s0;
                                self.today.edit_anchor = None;
                            }
                        }
                        if cut_len > 0 {
                            if is_scratch {
                                self.save_vault();
                            }
                            self.status_notice = Some(format!("Cut {cut_len} character(s)"));
                            self.request_redraw();
                        }
                        return true;
                    }
                    "v" => {
                        if let Ok(raw) = Self::read_text_from_os_clipboard() {
                            let norm = raw.replace("\r\n", "\n").replace('\r', "\n");
                            let cursor = self.today.edit_cursor;
                            let anchor = self.today.edit_anchor;
                            let mut changed = false;
                            if let Some((buf, multiline)) = self.focused_today_text_mut() {
                                let paste: String = if multiline {
                                    norm.chars().filter(|c| !c.is_control() || *c == '\n' || *c == '\t').collect()
                                } else {
                                    norm.chars().map(|c| if c == '\n' || c == '\t' { ' ' } else { c }).filter(|c| !c.is_control()).collect()
                                };
                                if !paste.is_empty() {
                                    let len = buf.chars().count();
                                    let c = cursor.min(len);
                                    let (s0, s1) = match anchor.map(|a| a.min(len)) {
                                        Some(a) if a != c => (a.min(c), a.max(c)),
                                        _ => (c, c),
                                    };
                                    let b0 = char_to_byte(buf, s0);
                                    let b1 = char_to_byte(buf, s1);
                                    let added = paste.chars().count();
                                    buf.replace_range(b0..b1, &paste);
                                    self.today.edit_cursor = s0 + added;
                                    self.today.edit_anchor = None;
                                    changed = true;
                                }
                            }
                            if changed {
                                if is_scratch {
                                    self.save_vault();
                                }
                                self.request_redraw();
                            }
                        }
                        return true;
                    }
                    "b" | "i" | "u" => {
                        if matches!(self.today.focus, HomeFocusField::Scratchpad | HomeFocusField::DiaryInput) {
                            let kind = match lower.as_str() {
                                "b" => 0,
                                "i" => 1,
                                _ => 2,
                            };
                            let mut cur = self.today.edit_cursor;
                            let mut anc = self.today.edit_anchor;
                            if let Some((buf, _)) = self.focused_today_text_mut() {
                                apply_inline_format(buf, &mut cur, &mut anc, kind);
                            }
                            self.today.edit_cursor = cur;
                            self.today.edit_anchor = anc;
                            if is_scratch {
                                self.save_vault();
                            }
                            self.ensure_today_caret_visible();
                            self.request_redraw();
                        }
                        return true;
                    }
                    _ => return true,
                }
            }
            return true;
        }

        match &event.logical_key {
            Key::Named(NamedKey::ArrowLeft) => {
                if let Some((buf, _)) = self.focused_today_text_mut() {
                    let len = buf.chars().count();
                    let cur = self.today.edit_cursor.min(len);
                    if shift {
                        if self.today.edit_anchor.is_none() {
                            self.today.edit_anchor = Some(cur);
                        }
                        self.today.edit_cursor = cur.saturating_sub(1);
                    } else if let Some(a) = self.today.edit_anchor {
                        self.today.edit_cursor = a.min(cur);
                        self.today.edit_anchor = None;
                    } else {
                        self.today.edit_cursor = cur.saturating_sub(1);
                    }
                }
                self.ensure_today_caret_visible();
                self.request_redraw();
                true
            }
            Key::Named(NamedKey::ArrowRight) => {
                if let Some((buf, _)) = self.focused_today_text_mut() {
                    let len = buf.chars().count();
                    let cur = self.today.edit_cursor.min(len);
                    if shift {
                        if self.today.edit_anchor.is_none() {
                            self.today.edit_anchor = Some(cur);
                        }
                        self.today.edit_cursor = (cur + 1).min(len);
                    } else if let Some(a) = self.today.edit_anchor {
                        self.today.edit_cursor = a.max(cur).min(len);
                        self.today.edit_anchor = None;
                    } else {
                        self.today.edit_cursor = (cur + 1).min(len);
                    }
                }
                self.ensure_today_caret_visible();
                self.request_redraw();
                true
            }
            Key::Named(NamedKey::ArrowUp) | Key::Named(NamedKey::ArrowDown) => {
                let delta: isize = if matches!(&event.logical_key, Key::Named(NamedKey::ArrowUp)) { -1 } else { 1 };
                if let Some((inner_w, _, style, _)) = self.today_multiline_box_metrics() {
                    let cur = self.today.edit_cursor;
                    let next = match self.today.focus {
                        HomeFocusField::Scratchpad => move_cursor_vertical(&self.vault.data.scratchpad, cur, delta, inner_w, style),
                        HomeFocusField::DiaryInput => move_cursor_vertical(&self.today.diary_input, cur, delta, inner_w, style),
                        _ => cur,
                    };
                    if shift {
                        if self.today.edit_anchor.is_none() {
                            self.today.edit_anchor = Some(cur);
                        }
                    } else {
                        self.today.edit_anchor = None;
                    }
                    self.today.edit_cursor = next;
                    self.ensure_today_caret_visible();
                    self.request_redraw();
                }
                true
            }
            Key::Named(NamedKey::Home) => {
                if let Some((buf, _)) = self.focused_today_text_mut() {
                    let len = buf.chars().count();
                    let cur = self.today.edit_cursor.min(len);
                    if shift {
                        if self.today.edit_anchor.is_none() {
                            self.today.edit_anchor = Some(cur);
                        }
                    } else {
                        self.today.edit_anchor = None;
                    }
                    self.today.edit_cursor = 0;
                }
                self.ensure_today_caret_visible();
                self.request_redraw();
                true
            }
            Key::Named(NamedKey::End) => {
                if let Some((buf, _)) = self.focused_today_text_mut() {
                    let len = buf.chars().count();
                    let cur = self.today.edit_cursor.min(len);
                    if shift {
                        if self.today.edit_anchor.is_none() {
                            self.today.edit_anchor = Some(cur);
                        }
                    } else {
                        self.today.edit_anchor = None;
                    }
                    self.today.edit_cursor = len;
                }
                self.ensure_today_caret_visible();
                self.request_redraw();
                true
            }
            Key::Named(NamedKey::Backspace) => {
                let cursor = self.today.edit_cursor;
                let anchor = self.today.edit_anchor;
                let mut changed = false;
                if let Some((buf, _)) = self.focused_today_text_mut() {
                    let len = buf.chars().count();
                    let c = cursor.min(len);
                    if let Some(a) = anchor.map(|x| x.min(len)).filter(|&x| x != c) {
                        let (s0, s1) = (a.min(c), a.max(c));
                        let b0 = char_to_byte(buf, s0);
                        let b1 = char_to_byte(buf, s1);
                        buf.replace_range(b0..b1, "");
                        self.today.edit_cursor = s0;
                        self.today.edit_anchor = None;
                        changed = true;
                    } else if c > 0 {
                        let b0 = char_to_byte(buf, c - 1);
                        let b1 = char_to_byte(buf, c);
                        buf.replace_range(b0..b1, "");
                        self.today.edit_cursor = c - 1;
                        self.today.edit_anchor = None;
                        changed = true;
                    }
                }
                if changed && is_scratch {
                    self.save_vault();
                }
                self.request_redraw();
                true
            }
            Key::Named(NamedKey::Delete) => {
                let cursor = self.today.edit_cursor;
                let anchor = self.today.edit_anchor;
                let mut changed = false;
                if let Some((buf, _)) = self.focused_today_text_mut() {
                    let len = buf.chars().count();
                    let c = cursor.min(len);
                    if let Some(a) = anchor.map(|x| x.min(len)).filter(|&x| x != c) {
                        let (s0, s1) = (a.min(c), a.max(c));
                        let b0 = char_to_byte(buf, s0);
                        let b1 = char_to_byte(buf, s1);
                        buf.replace_range(b0..b1, "");
                        self.today.edit_cursor = s0;
                        self.today.edit_anchor = None;
                        changed = true;
                    } else if c < len {
                        let b0 = char_to_byte(buf, c);
                        let b1 = char_to_byte(buf, c + 1);
                        buf.replace_range(b0..b1, "");
                        self.today.edit_cursor = c;
                        self.today.edit_anchor = None;
                        changed = true;
                    }
                }
                if changed && is_scratch {
                    self.save_vault();
                }
                self.request_redraw();
                true
            }
            Key::Named(NamedKey::Enter) => {
                let mut cur = self.today.edit_cursor;
                let mut anc = self.today.edit_anchor;
                let mut changed = false;
                if let Some((buf, multiline)) = self.focused_today_text_mut() {
                    if multiline {
                        insert_newline_with_bullet_continue(buf, &mut cur, &mut anc);
                        changed = true;
                    }
                }
                if changed {
                    self.today.edit_cursor = cur;
                    self.today.edit_anchor = anc;
                    if is_scratch {
                        self.save_vault();
                    }
                    self.ensure_today_caret_visible();
                    self.request_redraw();
                }
                true
            }
            _ => {
                if let Some(txt) = &event.text {
                    let clean: String = txt.chars().filter(|c| !c.is_control()).collect();
                    if !clean.is_empty() {
                        let cursor = self.today.edit_cursor;
                        let anchor = self.today.edit_anchor;
                        if let Some((buf, _)) = self.focused_today_text_mut() {
                            let len = buf.chars().count();
                            let c = cursor.min(len);
                            let (s0, s1) = match anchor.map(|a| a.min(len)) {
                                Some(a) if a != c => (a.min(c), a.max(c)),
                                _ => (c, c),
                            };
                            let b0 = char_to_byte(buf, s0);
                            let b1 = char_to_byte(buf, s1);
                            let added = clean.chars().count();
                            buf.replace_range(b0..b1, &clean);
                            self.today.edit_cursor = s0 + added;
                            self.today.edit_anchor = None;
                        }
                        if is_scratch {
                            self.save_vault();
                        }
                        self.request_redraw();
                    }
                }
                true
            }
        }
    }
}

pub(super) fn parse_ymd(s: &str) -> Option<(i32, u8, u8)> {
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
    use crate::viewer::state::{MarkFinishedHit, ReadingFilter};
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
        app.vault.unlocked = true;
        app.vault.stealth_hidden = false;
        let (y, m, d, _, _) = local_now_civil();
        let today = format_ymd(y, m, d);

        app.vault.data.todos = vec![
            TodoItem { id: 1, text: "Read 35 pages of Clean Architecture EPUB".into(), done: true, date: today.clone(), tag: "09:30".into(), priority: TodoPriority::Medium, deadline: today.clone(), recurrence: TodoRecurrence::None, task_note: String::new(), ending_note: String::new(), subtasks: Vec::new(), archived: false },
            TodoItem { id: 2, text: "Annotate Chapter 4 highlights".into(), done: true, date: today.clone(), tag: "11:15".into(), priority: TodoPriority::Low, deadline: today.clone(), recurrence: TodoRecurrence::None, task_note: String::new(), ending_note: String::new(), subtasks: Vec::new(), archived: false },
            TodoItem { id: 3, text: "Review quarterly reading milestones".into(), done: false, date: today.clone(), tag: "14:00".into(), priority: TodoPriority::Emergency, deadline: today.clone(), recurrence: TodoRecurrence::Quarterly, task_note: "Check annual reading target.".into(), ending_note: String::new(), subtasks: Vec::new(), archived: false },
            TodoItem { id: 4, text: "Write evening reflection notes in Diary".into(), done: false, date: today.clone(), tag: "19:30".into(), priority: TodoPriority::High, deadline: today.clone(), recurrence: TodoRecurrence::Daily, task_note: String::new(), ending_note: String::new(), subtasks: Vec::new(), archived: false },
        ];
        app.vault.data.scratchpad = "• \"Architecture is about the intent of the system, not the framework used.\" (Martin)\n• Check Chapter 7 before tomorrow's synthesis session.".into();
        app.today.scratch_last_saved = app.vault.data.scratchpad.clone();
        app.vault.data.water_cups.insert(today.clone(), 8);
        app.vault.data.pomodoro_day = today.clone();
        app.vault.data.pomodoro_mins = 50;
        app.today.pomodoro_cycles_done = 0;
        app.vault.data.epub_daily_pages.insert(today.clone(), 35);
        app.vault.data.finished_epubs = vec![
            FinishedEpub { title: "Designing Data-Intensive Applications".into(), author: "Martin Kleppmann".into(), genre: "Engineering".into(), finish_date: format!("{y:04}-{m:02}-18"), finish_time: "21:15".into(), pages: 616, rating: 5 },
            FinishedEpub { title: "Clean Architecture".into(), author: "Robert C. Martin".into(), genre: "Software Design".into(), finish_date: format!("{y:04}-{m:02}-04"), finish_time: "18:40".into(), pages: 432, rating: 5 },
            FinishedEpub { title: "A Philosophy of Software Design".into(), author: "John Ousterhout".into(), genre: "Computer Science".into(), finish_date: format!("{y:04}-10-22"), finish_time: "22:05".into(), pages: 190, rating: 5 },
            FinishedEpub { title: "Staff Engineer".into(), author: "Will Larson".into(), genre: "Leadership".into(), finish_date: format!("{y:04}-09-15"), finish_time: "20:00".into(), pages: 280, rating: 5 },
        ];

        let (w, h) = (1440u32, 980u32);
        let mut buf = vec![0u32; (w * h) as usize];

        app.reading_filter = ReadingFilter::Normal;
        app.today.focus = HomeFocusField::None;
        app.render_frame_into_buffer(&mut buf, w, h, 1.0);
        save_argb_png(&buf, w, h, &PathBuf::from(&out_dir).join("today_v2_light.png"));

        app.reading_filter = ReadingFilter::DarkInvert;
        app.render_frame_into_buffer(&mut buf, w, h, 1.0);
        save_argb_png(&buf, w, h, &PathBuf::from(&out_dir).join("today_v2_dark.png"));

        // Capture 720p maximized window (1280x680 @ 100% UI zoom) in Light & Dark
        let (w720, h720) = (1280u32, 680u32);
        let mut buf720 = vec![0u32; (w720 * h720) as usize];
        app.reading_filter = ReadingFilter::Normal;
        app.today.focus = HomeFocusField::None;
        app.render_frame_into_buffer(&mut buf720, w720, h720, 1.0);
        save_argb_png(&buf720, w720, h720, &PathBuf::from(&out_dir).join("today_v2_720p_light.png"));

        app.reading_filter = ReadingFilter::DarkInvert;
        app.render_frame_into_buffer(&mut buf720, w720, h720, 1.0);
        save_argb_png(&buf720, w720, h720, &PathBuf::from(&out_dir).join("today_v2_720p_dark.png"));

        // Capture Log Finished Book 7-field modal on 720p Light
        app.reading_filter = ReadingFilter::Normal;
        app.open_mark_finished_modal();
        app.render_frame_into_buffer(&mut buf720, w720, h720, 1.0);
        save_argb_png(&buf720, w720, h720, &PathBuf::from(&out_dir).join("today_v2_log_book_modal.png"));
        app.today.mark_finished_modal = None;

        // Capture 720p Calendar view across all 3 cards (verify zero overlap!)
        app.reading_filter = ReadingFilter::Normal;
        app.today.card_modes = [
            CardDrillMode::CalendarMonths(y),
            CardDrillMode::CalendarMonths(y),
            CardDrillMode::CalendarMonths(y),
        ];
        app.render_frame_into_buffer(&mut buf720, w720, h720, 1.0);
        save_argb_png(&buf720, w720, h720, &PathBuf::from(&out_dir).join("today_v2_720p_cal.png"));

        // Also capture Search + Books Calendar mode in Light theme (1440x980)
        app.reading_filter = ReadingFilter::Normal;
        app.today.card_modes = [CardDrillMode::Finder, CardDrillMode::Finder, CardDrillMode::Finder];
        app.today.books_mode = BooksDrillMode::CalendarMonths(y);
        app.render_frame_into_buffer(&mut buf, w, h, 1.0);
        save_argb_png(&buf, w, h, &PathBuf::from(&out_dir).join("today_v2_search_cal.png"));
    }

    #[test]
    fn test_today_view_v2_interactions() {
        let Ok(engine) = PdfEngine::new() else {
            return;
        };
        let mut app = PdfViewerApp::new(&engine, None).expect("app");
        app.showing_today_tab = true;
        app.vault.unlocked = true;
        let (y, m, d, _, _) = local_now_civil();
        let today = format_ymd(y, m, d);

        // 0. 720p @ 100% zoom fits without vertical scrolling & Calendar tiles never overlap footer
        let top_h = app.menu_bar_height_px(1.0) + app.tab_bar_height_px(1.0);
        let stat_h = app.status_bar_height_px(1.0);
        let lay720 = app.layout_today_page(1280, 680, top_h, stat_h, 1.0);
        let avail720 = 680u32.saturating_sub(top_h + stat_h);
        assert!(
            lay720.content_total_h <= avail720 + 2,
            "720p @ 100% zoom should fit without vertical scroll: content={} avail={}",
            lay720.content_total_h,
            avail720
        );
        app.today.card_modes = [
            CardDrillMode::CalendarMonths(y),
            CardDrillMode::CalendarMonths(y),
            CardDrillMode::CalendarMonths(y),
        ];
        let lay_cal = app.layout_today_page(1280, 680, top_h, stat_h, 1.0);
        for (card_i, rect) in [(0u8, lay_cal.focus_rect), (1u8, lay_cal.notes_rect)] {
            let foot_div_y = rect.1 + rect.3 as i32 - 32;
            for h in &lay_cal.hits {
                if matches!(h.hit, HomeHit::CardSelectMonth(c, _) if c == card_i) {
                    assert!(
                        h.y + h.h as i32 <= foot_div_y,
                        "Calendar month tile overlapped footer on card {card_i}: tile_bot={} > foot_div_y={}",
                        h.y + h.h as i32,
                        foot_div_y
                    );
                }
            }
        }
        app.today.card_modes = [CardDrillMode::Default, CardDrillMode::Default, CardDrillMode::Default];

        // 0b. Swappable 2-column Left/Right slots (Focus | Scratchpad/Diary) + Segmented Toggle
        assert_eq!(app.today.card_slots, [0, 1]);
        assert!(!app.today.notes_show_diary);
        app.handle_today_click(HomeHit::CardSwapSlot(1, 0));
        assert_eq!(app.today.card_slots, [1, 0]);
        app.handle_today_click(HomeHit::CardSwapSlot(1, 1));
        assert_eq!(app.today.card_slots, [0, 1]);
        app.handle_today_click(HomeHit::NotesSelectTab(true));
        assert!(app.today.notes_show_diary);
        app.handle_today_click(HomeHit::NotesSelectTab(false));
        assert!(!app.today.notes_show_diary);

        // 1. Priority + Deadline sorting (Priority / OpenFirst / CompletedFirst)
        app.vault.data.todos = vec![
            TodoItem { id: 1, text: "Low task".into(), done: false, date: today.clone(), tag: "09:00".into(), priority: TodoPriority::Low, deadline: today.clone(), recurrence: TodoRecurrence::None, task_note: String::new(), ending_note: String::new(), subtasks: Vec::new(), archived: false },
            TodoItem { id: 2, text: "Done task".into(), done: true, date: today.clone(), tag: "10:00".into(), priority: TodoPriority::High, deadline: today.clone(), recurrence: TodoRecurrence::None, task_note: String::new(), ending_note: String::new(), subtasks: Vec::new(), archived: false },
            TodoItem { id: 3, text: "High task".into(), done: false, date: today.clone(), tag: "11:00".into(), priority: TodoPriority::High, deadline: today.clone(), recurrence: TodoRecurrence::None, task_note: String::new(), ending_note: String::new(), subtasks: Vec::new(), archived: false },
        ];
        assert_eq!(app.sorted_todo_indices(), vec![2, 0, 1]);
        app.handle_today_click(HomeHit::TodoPriorityToggle(0));
        assert_eq!(app.today.todo_priority_dropdown, Some(0));
        app.handle_today_click(HomeHit::TodoSetPriority(0, TodoPriority::Medium));
        assert_eq!(app.vault.data.todos[0].priority, TodoPriority::Medium);
        assert_eq!(app.today.todo_priority_dropdown, None);
        app.handle_today_click(HomeHit::TodoSortCycle);
        assert_eq!(app.today.todo_sort, TodoSortMode::OpenFirst);
        app.handle_today_click(HomeHit::TodoSortCycle);
        assert_eq!(app.today.todo_sort, TodoSortMode::CompletedFirst);
        assert_eq!(app.sorted_todo_indices()[0], 1);

        // 2. Scratchpad Save pad (archives without clearing) + Unsaved Clear pad confirmation
        app.vault.data.scratchpad = "Important architecture note".to_string();
        assert!(app.scratchpad_is_dirty());
        // Clicking Clear pad while unsaved prompts confirmation instead of clearing
        app.handle_today_click(HomeHit::ScratchpadClear);
        assert!(app.today.scratch_clear_confirm);
        assert_eq!(app.vault.data.scratchpad, "Important architecture note");
        // Cancel keeps text
        app.handle_today_click(HomeHit::ScratchClearConfirmCancel);
        assert!(!app.today.scratch_clear_confirm);
        assert_eq!(app.vault.data.scratchpad, "Important architecture note");
        // Save pad archives without clearing
        app.handle_today_click(HomeHit::ScratchpadSave);
        assert_eq!(app.vault.data.scratchpad_notes.len(), 1);
        assert_eq!(app.vault.data.scratchpad, "Important architecture note");
        assert!(!app.scratchpad_is_dirty());
        // Clear pad when already saved clears immediately without modal
        app.handle_today_click(HomeHit::ScratchpadClear);
        assert!(!app.today.scratch_clear_confirm);
        assert!(app.vault.data.scratchpad.is_empty());
        // Save & Clear archives and clears
        app.vault.data.scratchpad = "Second unsaved note".to_string();
        app.handle_today_click(HomeHit::ScratchpadClear);
        assert!(app.today.scratch_clear_confirm);
        app.handle_today_click(HomeHit::ScratchClearConfirmSave);
        assert!(!app.today.scratch_clear_confirm);
        assert!(app.vault.data.scratchpad.is_empty());
        assert_eq!(app.vault.data.scratchpad_notes.len(), 2);

        // 3. Calendar 12-month -> month -> day drill-down on Focus/Scratchpad/Diary
        app.handle_today_click(HomeHit::CardCalendarBtn(1));
        assert_eq!(app.today.card_modes[1], CardDrillMode::CalendarMonths(y));
        app.handle_today_click(HomeHit::CardSelectMonth(1, m));
        assert_eq!(app.today.card_modes[1], CardDrillMode::CalendarDays(y, m));
        app.handle_today_click(HomeHit::CardSelectDay(1, d));
        assert_eq!(app.today.card_modes[1], CardDrillMode::DayEntries(today));

        // 4. Expand & Collapse toggles
        app.handle_today_click(HomeHit::CardExpandBtn(2));
        assert_eq!(app.today.expanded_card, Some(2));
        app.handle_today_click(HomeHit::CardExpandClose);
        assert_eq!(app.today.expanded_card, None);
        app.handle_today_click(HomeHit::ToggleCollapse(6));
        assert!(app.today.collapsed[6]);

        // 5. Log Book 7-field editable modal validation & save
        app.handle_today_click(HomeHit::MarkCurrentEpubFinished);
        assert!(app.today.mark_finished_modal.is_some());
        // Saving with empty title shows validation error and keeps modal open
        app.handle_mark_finished_click(MarkFinishedHit::Save);
        assert!(app.today.mark_finished_modal.is_some());
        assert!(app.today.mark_finished_modal.as_ref().unwrap().error.is_some());
        // Fill all fields + click 4th star + save
        if let Some(ref mut mf) = app.today.mark_finished_modal {
            mf.title = "Deep Work".into();
            mf.author = "Cal Newport".into();
            mf.genre = "Productivity".into();
            mf.pages = "304".into();
            mf.finish_date = "2026-12-06".into();
            mf.finish_time = "21:30".into();
        }
        app.handle_mark_finished_click(MarkFinishedHit::Star(4));
        app.handle_mark_finished_click(MarkFinishedHit::Save);
        assert!(app.today.mark_finished_modal.is_none());
        let saved = &app.vault.data.finished_epubs[0];
        assert_eq!(saved.title, "Deep Work");
        assert_eq!(saved.author, "Cal Newport");
        assert_eq!(saved.genre, "Productivity");
        assert_eq!(saved.pages, 304);
        assert_eq!(saved.rating, 4);
        assert_eq!(saved.finish_date, "2026-12-06");
        assert_eq!(saved.finish_time, "21:30");
    }

    #[test]
    fn test_today_editable_caret_position_click_and_vertical_nav() {
        let style = TextStyle::ui(12.0, false);
        let text = "Hello world";
        let bw = 240u32;
        let bh = 32u32;
        let caret_col = 0x00FF_00AA;

        // Render with caret at index 2 ("He|llo world") and verify the caret color lands
        // well left of the end of the string (regression guard against hardcoded trailing `|`).
        let mut buf_mid = vec![0x00FF_FFFFu32; (bw * bh) as usize];
        draw_editable_singleline(
            &mut buf_mid, bw, bh, 0, 0, bw, bh, 10, 8,
            text, "", true, 2, None, style, 0x0011_1111, 0x0088_8888, caret_col,
        );
        let mut buf_end = vec![0x00FF_FFFFu32; (bw * bh) as usize];
        draw_editable_singleline(
            &mut buf_end, bw, bh, 0, 0, bw, bh, 10, 8,
            text, "", true, text.chars().count(), None, style, 0x0011_1111, 0x0088_8888, caret_col,
        );
        let first_caret_x = |buf: &[u32]| -> Option<u32> {
            (0..bw).find(|&x| (0..bh).any(|y| buf[(y * bw + x) as usize] == caret_col))
        };
        let x_mid = first_caret_x(&buf_mid).expect("caret must render at cursor=2");
        let x_end = first_caret_x(&buf_end).expect("caret must render at cursor=end");
        assert!(x_mid < x_end, "visible caret must move backward when cursor moves backward ({x_mid} < {x_end})");

        // Click-to-position on single-line and multiline inputs
        let click_x = 10.0 + measure_text_styled("He", style) as f64;
        assert_eq!(hit_test_singleline_cursor(click_x, 0, bw, 10, 8, text, text.len(), style), 2);
        let multi = "First line\nSecond line";
        let pos_line2 = hit_test_multiline_cursor(12.0 + measure_text_styled("Sec", style) as f64, 10.0 + 19.0 + 4.0, 0, 0, 300, multi, 0.0, style, 19, 1.0);
        assert_eq!(pos_line2, "First line\nSec".chars().count());

        // Vertical ArrowUp / ArrowDown navigation
        let moved_up = move_cursor_vertical(multi, pos_line2, -1, 260.0, style);
        assert!(moved_up < "First line".chars().count(), "ArrowUp must move cursor onto line 0 (got {moved_up})");
        let moved_down = move_cursor_vertical(multi, moved_up, 1, 260.0, style);
        assert!(moved_down >= "First line\n".chars().count(), "ArrowDown must move cursor onto line 1 (got {moved_down})");
    }

    #[test]
    fn test_enhanced_todo_manager_sort_filters_search_and_modal() {
        let Ok(engine) = PdfEngine::new() else {
            return;
        };
        let mut app = PdfViewerApp::new(&engine, None).expect("app");
        app.showing_today_tab = true;
        app.vault.unlocked = true;

        // Anchor date: Friday 2026-12-11 (This week: Mon Dec 7..Sun Dec 13; Next week: Mon Dec 14..Sun Dec 20)
        let today = "2026-12-11";
        let mk = |id, text: &str, prio, dl: &str, rec, note: &str, end: &str, done| TodoItem {
            id,
            text: text.to_string(),
            done,
            date: today.to_string(),
            tag: String::new(),
            priority: prio,
            deadline: dl.to_string(),
            recurrence: rec,
            task_note: note.to_string(),
            ending_note: end.to_string(),
            subtasks: Vec::new(),
            archived: false,
        };

        app.vault.data.todos = vec![
            mk(1, "High later", TodoPriority::High, "2026-12-20", TodoRecurrence::None, "Budget sheet", "", false),
            mk(2, "Emergency tomorrow", TodoPriority::Emergency, "2026-12-12", TodoRecurrence::None, "Server patch", "", false),
            mk(3, "High today", TodoPriority::High, "2026-12-11", TodoRecurrence::Quarterly, "Quarterly audit", "", false),
            mk(4, "Undated medium", TodoPriority::Medium, "", TodoRecurrence::None, "", "Finished earlier note", false),
            mk(5, "Overdue low", TodoPriority::Low, "2026-12-09", TodoRecurrence::None, "Call clinic", "", false),
            mk(6, "Next year", TodoPriority::Low, "2027-02-01", TodoRecurrence::HalfYearly, "Renewal", "", false),
        ];

        // 1. Default sort: Emergency -> High (nearest deadline first: Dec 11 before Dec 20) -> Medium -> Low (Dec 9 before Feb 1)
        app.today.todo_filter = TodoFilterMode::All;
        assert_eq!(app.sorted_todo_indices_for_date(today), vec![1, 2, 0, 3, 4, 5]);

        // 2. Today filter includes due today (2), overdue open (4), and undated (3)
        app.today.todo_filter = TodoFilterMode::Today;
        assert_eq!(app.sorted_todo_indices_for_date(today), vec![2, 3, 4]);

        // 3. This Week (Dec 7..Dec 13): Dec 12 (1), Dec 11 (2), Dec 9 (4)
        app.today.todo_filter = TodoFilterMode::ThisWeek;
        assert_eq!(app.sorted_todo_indices_for_date(today), vec![1, 2, 4]);

        // 4. Next Week (Dec 14..Dec 20): Dec 20 (0)
        app.today.todo_filter = TodoFilterMode::NextWeek;
        assert_eq!(app.sorted_todo_indices_for_date(today), vec![0]);

        // 5. This Month (Dec 2026): 0, 1, 2, 4
        app.today.todo_filter = TodoFilterMode::ThisMonth;
        assert_eq!(app.sorted_todo_indices_for_date(today), vec![1, 2, 0, 4]);

        // 6. Later (> Dec 31, 2026): Feb 1 2027 (5)
        app.today.todo_filter = TodoFilterMode::Later;
        assert_eq!(app.sorted_todo_indices_for_date(today), vec![5]);

        // 7. Search includes task_note AND ending_note
        app.today.finder_queries[0] = "budget".to_string();
        let res_note = app.finder_results(0);
        assert_eq!(res_note.len(), 1);
        assert!(res_note[0].2.contains("High later"));

        app.today.finder_queries[0] = "earlier note".to_string();
        let res_end = app.finder_results(0);
        assert_eq!(res_end.len(), 1);
        assert!(res_end[0].2.contains("Undated medium"));

        // 8. Full-screen modal edit & update: change High -> Medium, update deadline + recurrence + notes
        app.open_todo_modal_edit(2);
        assert!(app.today.todo_modal.is_some());
        if let Some(ref mut tm) = app.today.todo_modal {
            tm.priority = TodoPriority::Medium;
            tm.deadline = "2026-12-15".to_string();
            tm.recurring = true;
            tm.recurrence = TodoRecurrence::EveryNDays(10);
            tm.custom_days_text = "10".to_string();
            tm.ending_note = "Updated via modal".to_string();
        }
        app.save_todo_modal();
        assert!(app.today.todo_modal.is_none());
        let updated = app.vault.data.todos.iter().find(|t| t.id == 3).unwrap();
        assert_eq!(updated.priority, TodoPriority::Medium);
        assert_eq!(updated.deadline, "2026-12-15");
        assert_eq!(updated.recurrence, TodoRecurrence::EveryNDays(10));
        assert_eq!(updated.ending_note, "Updated via modal");

        // 9. Completing a recurring task spawns the next occurrence with deadline shifted by cycle
        let idx_3 = app.vault.data.todos.iter().position(|t| t.id == 3).unwrap();
        app.handle_today_click(HomeHit::TodoToggle(idx_3));
        assert_eq!(app.vault.data.todos.len(), 7);
        assert_eq!(app.vault.data.todos[0].text, "High today");
        assert!(!app.vault.data.todos[0].done);
        assert_eq!(app.vault.data.todos[0].deadline, "2026-12-25");
        assert_eq!(app.vault.data.todos[0].recurrence, TodoRecurrence::EveryNDays(10));

        // 10. Render modal in Light & Dark without panicking
        app.open_todo_modal_new();
        let mut buf = vec![0u32; 1280 * 720];
        app.reading_filter = ReadingFilter::Normal;
        app.draw_todo_modal(&mut buf, 1280, 720, 1.0);
        app.reading_filter = ReadingFilter::DarkInvert;
        app.draw_todo_modal(&mut buf, 1280, 720, 1.0);
    }

    #[test]
    fn test_today_formatting_col_resize_and_finished_epubs_collapse() {
        // 1. Inline formatting: Bold wrap/unwrap, Italic, Underline, Bullet toggle
        let mut s = "hello world".to_string();
        let mut cur = 5;
        let mut anc = Some(0);
        apply_inline_format(&mut s, &mut cur, &mut anc, 0);
        assert_eq!(s, "**hello** world");
        assert_eq!(anc, Some(0));
        assert_eq!(cur, 9);
        // Unwrap bold
        apply_inline_format(&mut s, &mut cur, &mut anc, 0);
        assert_eq!(s, "hello world");
        assert_eq!(cur, 5);
        // Italic & underline
        apply_inline_format(&mut s, &mut cur, &mut anc, 1);
        assert_eq!(s, "*hello* world");
        apply_inline_format(&mut s, &mut cur, &mut anc, 1);
        apply_inline_format(&mut s, &mut cur, &mut anc, 2);
        assert_eq!(s, "__hello__ world");

        // 2. Multi-line bullet toggle and Enter continuation
        let mut b = "first\nsecond".to_string();
        let mut b_cur = b.chars().count();
        let mut b_anc = Some(0);
        apply_inline_format(&mut b, &mut b_cur, &mut b_anc, 3);
        assert_eq!(b, "• first\n• second");
        // Pressing Enter at end of bulleted line continues with "• "
        b_anc = None;
        b_cur = b.chars().count();
        insert_newline_with_bullet_continue(&mut b, &mut b_cur, &mut b_anc);
        assert_eq!(b, "• first\n• second\n• ");
        // Pressing Enter on an empty bullet exits the bullet list
        insert_newline_with_bullet_continue(&mut b, &mut b_cur, &mut b_anc);
        assert_eq!(b, "• first\n• second\n");

        // 3. Column resize drag + Finished EPUBs minimize/collapse toggle (index 7)
        let Ok(engine) = PdfEngine::new() else {
            return;
        };
        let mut app = PdfViewerApp::new(&engine, None).expect("app");
        app.showing_today_tab = true;
        app.vault.unlocked = true;
        app.today.drag_col_resize = Some(0);
        app.handle_today_col_resize_drag(0, 700.0, 1400, 1.0);
        assert!(app.vault.data.col_widths[1] >= 0.25 && app.vault.data.col_widths[1] <= 0.75);
        app.today.drag_col_resize = Some(1);
        app.handle_today_col_resize_drag(1, 1050.0, 1400, 1.0);
        assert!(app.vault.data.col_widths[0] >= 0.45 && app.vault.data.col_widths[0] <= 0.82);

        // 4. Finished EPUBs minimize/collapse toggle (index 7)
        assert!(!app.today.collapsed[7]);
        app.handle_today_click(HomeHit::ToggleCollapse(7));
        assert!(app.today.collapsed[7]);
        let lay_collapsed = app.layout_today_page(1400, 900, 36, 0, 1.0);
        assert!(lay_collapsed.books_rect.3 <= 44);
        app.handle_today_click(HomeHit::ToggleCollapse(7));
        assert!(!app.today.collapsed[7]);
    }

    #[test]
    fn test_today_card_tints_subtasks_and_pomodoro_mute() {
        // 1. Pastel tint helper keeps Light mode bright/pastel and Dark mode subtle/dark
        let light = today_card_bg_color(Some((210, 90)), 0x00FF_FFFF, false);
        let dark = today_card_bg_color(Some((210, 90)), 0x0021_1F1C, true);
        let l_r = (light >> 16) & 0xFF;
        let l_g = (light >> 8) & 0xFF;
        let l_b = light & 0xFF;
        let d_r = (dark >> 16) & 0xFF;
        let d_g = (dark >> 8) & 0xFF;
        let d_b = dark & 0xFF;
        assert!(l_r >= 195 && l_g >= 200 && l_b >= 240, "Light tint should remain a soft pastel: {light:#08x}");
        assert!(d_r <= 80 && d_g <= 80 && d_b <= 80, "Dark tint should remain a subtle dark shade: {dark:#08x}");
        assert_eq!(today_card_bg_color(None, 0x00AB_CDEF, false), 0x00AB_CDEF);

        let Ok(engine) = PdfEngine::new() else {
            return;
        };
        let mut app = PdfViewerApp::new(&engine, None).expect("app");
        app.showing_today_tab = true;
        app.vault.unlocked = true;

        // 2. Color wheel modal opens via Good Morning gear icon
        app.handle_today_click(HomeHit::GreetingColorSettings);
        assert!(app.today.card_colors_modal.is_some());
        assert!(app.has_blocking_modal());
        app.today.card_colors_modal = None;

        // 3. Inline subtask toggle auto-marks parent task Done / Open
        app.vault.data.todos = vec![TodoItem {
            id: 10,
            text: "Ship v1.9.11".into(),
            done: false,
            date: "2026-12-31".into(),
            tag: String::new(),
            priority: TodoPriority::High,
            deadline: "2026-12-31".into(),
            recurrence: TodoRecurrence::None,
            task_note: String::new(),
            ending_note: String::new(),
            subtasks: vec![
                TodoSubtask { text: "Verify Windows build".into(), done: false },
                TodoSubtask { text: "Verify macOS build".into(), done: false },
            ],
            archived: false,
        }];
        app.handle_today_click(HomeHit::TodoExpandToggle(10));
        assert!(app.today.expanded_todos.contains(&10));
        app.handle_today_click(HomeHit::TodoSubtaskToggle(0, 0));
        assert!(app.vault.data.todos[0].subtasks[0].done);
        assert!(!app.vault.data.todos[0].done);
        app.handle_today_click(HomeHit::TodoSubtaskToggle(0, 1));
        assert!(app.vault.data.todos[0].done, "All subtasks done should auto-complete parent");
        // Clearing completed archives the task (hidden from active list, kept in vault for Calendar & Finder)
        app.handle_today_click(HomeHit::TodoClearDone);
        assert_eq!(app.vault.data.todos.len(), 1);
        assert!(app.vault.data.todos[0].archived);
        assert!(app.sorted_todo_indices_for_date("2026-12-31").is_empty());
        // Unchecking a subtask restores parent to open
        app.vault.data.todos[0].archived = false;
        app.handle_today_click(HomeHit::TodoSubtaskToggle(0, 0));
        assert!(!app.vault.data.todos[0].done, "Unchecking a subtask should uncheck parent");

        // 4. Focus Timer mute toggle syncs to vault
        assert!(!app.today.pomodoro_muted);
        app.handle_today_click(HomeHit::TimerMuteToggle);
        assert!(app.today.pomodoro_muted);
        assert!(app.vault.data.pomodoro_muted);
        app.handle_today_click(HomeHit::TimerMuteToggle);
        assert!(!app.today.pomodoro_muted);
        assert!(!app.vault.data.pomodoro_muted);
    }
}

