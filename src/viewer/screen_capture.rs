//! Document Screen Capture tool (`Annotate -> Capture`).
//!
//! Zero GPU, zero new Cargo dependencies, and zero idle RAM (`self.screen_capture` is `None` when
//! inactive). Dragging a crosshair box over any opened document captures the exact rendered pixels
//! from the `softbuffer` canvas, automatically copies the image to the OS clipboard (`CF_DIB` on
//! Windows, `PNGf` on macOS, `wl-copy`/`xclip` on Linux), and displays a floating `Copy | Save PNG | ×`
//! action pill right below the selection.

use anyhow::{Context, Result};
use std::io::Cursor;

use super::render::{blend_rect_rgba, fill_rect_clipped};
use super::state::{MouseMode, PdfViewerApp, UiHit};
use super::ui_draw::*;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum ScreenCapturePillHit {
    Copy,
    SavePng,
    Cancel,
}

#[derive(Clone, Debug, Default)]
pub(super) struct ScreenCaptureState {
    pub(super) drag_start: Option<(f64, f64)>,
    pub(super) drag_cur: Option<(f64, f64)>,
    /// Finalized capture rectangle in window pixels `(x, y, w, h)`.
    pub(super) rect: Option<(i32, i32, u32, u32)>,
    /// Captured `0x00RRGGBB` pixels (held only while the floating pill is open; freed on Esc/Cancel).
    pub(super) pixels: Vec<u32>,
    pub(super) width: u32,
    pub(super) height: u32,
    /// When true, the next frame grabs clean pixels from `buffer` before drawing the overlay and auto-copies to clipboard.
    pub(super) pending_grab: bool,
}

impl ScreenCaptureState {
    pub(super) fn active_drag_rect(&self, buf_w: u32, buf_h: u32) -> Option<(i32, i32, u32, u32)> {
        let ((x0, y0), (x1, y1)) = (self.drag_start?, self.drag_cur?);
        let lx = (x0.min(x1).round() as i32).clamp(0, buf_w as i32);
        let rx = (x0.max(x1).round() as i32).clamp(0, buf_w as i32);
        let ty = (y0.min(y1).round() as i32).clamp(0, buf_h as i32);
        let by = (y0.max(y1).round() as i32).clamp(0, buf_h as i32);
        let w = (rx - lx).max(0) as u32;
        let h = (by - ty).max(0) as u32;
        Some((lx, ty, w, h))
    }
}

/// Encodes a `0x00RRGGBB` pixel buffer into PNG bytes using the existing `image` crate.
pub(super) fn encode_xrgb_to_png_bytes(w: u32, h: u32, pixels: &[u32]) -> Result<Vec<u8>> {
    if w == 0 || h == 0 || pixels.len() < (w as usize).saturating_mul(h as usize) {
        anyhow::bail!("Capture image is empty");
    }
    let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
    for &px in &pixels[..(w as usize) * (h as usize)] {
        rgb.push(((px >> 16) & 0xFF) as u8);
        rgb.push(((px >> 8) & 0xFF) as u8);
        rgb.push((px & 0xFF) as u8);
    }
    let img = image::RgbImage::from_raw(w, h, rgb)
        .context("Failed to construct RGB image from capture buffer")?;
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png)
        .context("Failed to encode capture PNG")?;
    Ok(out.into_inner())
}

/// Copies a `0x00RRGGBB` bitmap to the OS clipboard as an image with zero external crates.
pub(super) fn copy_xrgb_image_to_os_clipboard(w: u32, h: u32, pixels: &[u32]) -> Result<()> {
    if w == 0 || h == 0 || pixels.len() < (w as usize).saturating_mul(h as usize) {
        anyhow::bail!("Capture image is empty");
    }

    #[cfg(target_os = "windows")]
    {
        #[repr(C)]
        struct BitmapInfoHeader {
            bi_size: u32,
            bi_width: i32,
            bi_height: i32,
            bi_planes: u16,
            bi_bit_count: u16,
            bi_compression: u32,
            bi_size_image: u32,
            bi_x_pels_per_meter: i32,
            bi_y_pels_per_meter: i32,
            bi_clr_used: u32,
            bi_clr_important: u32,
        }
        #[link(name = "user32")]
        unsafe extern "system" {
            fn OpenClipboard(hwnd_new_owner: *mut std::ffi::c_void) -> i32;
            fn EmptyClipboard() -> i32;
            fn SetClipboardData(u_format: u32, h_mem: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
            fn CloseClipboard() -> i32;
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GlobalAlloc(u_flags: u32, dw_bytes: usize) -> *mut std::ffi::c_void;
            fn GlobalLock(h_mem: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
            fn GlobalUnlock(h_mem: *mut std::ffi::c_void) -> i32;
            fn GlobalFree(h_mem: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
        }
        const CF_DIB: u32 = 8;
        const GMEM_MOVEABLE: u32 = 0x0002;

        let row_stride = ((w as usize) * 3 + 3) & !3;
        let img_bytes = row_stride
            .checked_mul(h as usize)
            .context("Capture image too large")?;
        let hdr_size = std::mem::size_of::<BitmapInfoHeader>();
        let total_size = hdr_size
            .checked_add(img_bytes)
            .context("Capture DIB size overflow")?;

        let hdr = BitmapInfoHeader {
            bi_size: hdr_size as u32,
            bi_width: w as i32,
            bi_height: h as i32, // positive = bottom-up DIB
            bi_planes: 1,
            bi_bit_count: 24,
            bi_compression: 0, // BI_RGB
            bi_size_image: img_bytes as u32,
            bi_x_pels_per_meter: 3780,
            bi_y_pels_per_meter: 3780,
            bi_clr_used: 0,
            bi_clr_important: 0,
        };

        unsafe {
            let hmem = GlobalAlloc(GMEM_MOVEABLE, total_size);
            if hmem.is_null() {
                anyhow::bail!("GlobalAlloc failed for clipboard DIB");
            }
            let ptr = GlobalLock(hmem) as *mut u8;
            if ptr.is_null() {
                GlobalFree(hmem);
                anyhow::bail!("GlobalLock failed for clipboard DIB");
            }
            std::ptr::copy_nonoverlapping(
                (&hdr as *const BitmapInfoHeader) as *const u8,
                ptr,
                hdr_size,
            );
            let dst = std::slice::from_raw_parts_mut(ptr.add(hdr_size), img_bytes);
            dst.fill(0);
            let wu = w as usize;
            let hu = h as usize;
            for row in 0..hu {
                let src_row = (hu - 1 - row) * wu;
                let dst_row = row * row_stride;
                for col in 0..wu {
                    let px = pixels[src_row + col];
                    dst[dst_row + col * 3] = (px & 0xFF) as u8; // B
                    dst[dst_row + col * 3 + 1] = ((px >> 8) & 0xFF) as u8; // G
                    dst[dst_row + col * 3 + 2] = ((px >> 16) & 0xFF) as u8; // R
                }
            }
            GlobalUnlock(hmem);

            if OpenClipboard(std::ptr::null_mut()) == 0 {
                GlobalFree(hmem);
                anyhow::bail!("OpenClipboard failed");
            }
            EmptyClipboard();
            let res = SetClipboardData(CF_DIB, hmem);
            CloseClipboard();
            if res.is_null() {
                GlobalFree(hmem);
                anyhow::bail!("SetClipboardData(CF_DIB) failed");
            }
        }
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    {
        let png = encode_xrgb_to_png_bytes(w, h, pixels)?;
        let tmp = std::env::temp_dir().join(format!(
            "micropdf_cap_{}_{}.png",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::write(&tmp, &png)?;
        let escaped = tmp.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!(
            "set the clipboard to (read (POSIX file \"{escaped}\") as «class PNGf»)"
        );
        let status = std::process::Command::new("osascript")
            .arg("-e")
            .arg(&script)
            .status();
        let _ = std::fs::remove_file(&tmp);
        if status.is_ok_and(|s| s.success()) {
            return Ok(());
        }
        anyhow::bail!("osascript clipboard image copy failed");
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let png = encode_xrgb_to_png_bytes(w, h, pixels)?;
        let candidates: &[(&str, &[&str])] = &[
            ("wl-copy", &["--type", "image/png"]),
            ("xclip", &["-selection", "clipboard", "-t", "image/png"]),
        ];
        for &(bin, args) in candidates {
            if let Ok(mut child) = Command::new(bin)
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(&png);
                }
                if child.wait().is_ok_and(|s| s.success()) {
                    return Ok(());
                }
            }
        }
        anyhow::bail!("No image clipboard utility found (install wl-copy or xclip)");
    }
}

fn pt_in(px: i32, py: i32, r: (i32, i32, u32, u32)) -> bool {
    px >= r.0 && px < r.0 + r.2 as i32 && py >= r.1 && py < r.1 + r.3 as i32
}

impl<'a> PdfViewerApp<'a> {
    pub(super) fn toggle_screen_capture_mode(&mut self) {
        if self.mouse_mode == MouseMode::ScreenCapture || self.screen_capture.is_some() {
            self.cancel_screen_capture();
        } else {
            self.close_all_popovers();
            self.mouse_mode = MouseMode::ScreenCapture;
            self.screen_capture = Some(ScreenCaptureState::default());
            self.status_notice = Some(
                "Screen Capture: Drag a box over the document to copy to clipboard & save PNG (Esc exits)"
                    .to_string(),
            );
            self.request_redraw();
        }
    }

    pub(super) fn cancel_screen_capture(&mut self) {
        self.screen_capture = None;
        if self.mouse_mode == MouseMode::ScreenCapture {
            self.mouse_mode = MouseMode::Select;
        }
        self.request_redraw();
    }

    /// Grabs clean rendered pixels from `buffer` before the capture scrim/pill are painted,
    /// and automatically copies the captured image to the OS clipboard.
    pub(super) fn grab_screen_capture_from_buffer(
        &mut self,
        buffer: &[u32],
        buf_w: u32,
        buf_h: u32,
    ) {
        let Some(cap) = self.screen_capture.as_mut() else {
            return;
        };
        if !cap.pending_grab {
            return;
        }
        cap.pending_grab = false;
        let Some((rx, ry, rw, rh)) = cap.rect else {
            return;
        };
        let x0 = rx.clamp(0, buf_w as i32) as u32;
        let y0 = ry.clamp(0, buf_h as i32) as u32;
        let x1 = (rx + rw as i32).clamp(0, buf_w as i32) as u32;
        let y1 = (ry + rh as i32).clamp(0, buf_h as i32) as u32;
        let cw = x1.saturating_sub(x0);
        let ch = y1.saturating_sub(y0);
        if cw == 0 || ch == 0 {
            cap.rect = None;
            return;
        }
        let mut pixels = Vec::with_capacity((cw as usize) * (ch as usize));
        for row in y0..y1 {
            let start = (row as usize) * (buf_w as usize) + (x0 as usize);
            let end = start + (cw as usize);
            if end <= buffer.len() {
                pixels.extend_from_slice(&buffer[start..end]);
            }
        }
        cap.width = cw;
        cap.height = ch;
        cap.pixels = pixels;
        let copy_res = copy_xrgb_image_to_os_clipboard(cap.width, cap.height, &cap.pixels);
        self.status_notice = Some(match copy_res {
            Ok(()) => format!(
                "Captured {cw}×{ch} px — copied to clipboard (click Save PNG or press Esc)"
            ),
            Err(_) => format!(
                "Captured {cw}×{ch} px — click Copy or Save PNG (Esc to close)"
            ),
        });
    }

    fn screen_capture_pill_rects(
        &self,
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) -> Option<((i32, i32, u32, u32), [(ScreenCapturePillHit, (i32, i32, u32, u32), &'static str); 3])> {
        let cap = self.screen_capture.as_ref()?;
        let (rx, ry, rw, rh) = cap.rect?;
        if cap.drag_start.is_some() || cap.pixels.is_empty() {
            return None;
        }
        let s = sf as f32;
        let pad = (6.0 * s).round() as i32;
        let gap = (6.0 * s).round() as i32;
        let btn_h = (26.0 * s).round().max(22.0) as u32;
        let copy_w = (68.0 * s).round() as u32;
        let save_w = (96.0 * s).round() as u32;
        let cancel_w = (54.0 * s).round() as u32;
        let pill_w = (pad * 2) as u32 + copy_w + save_w + cancel_w + (gap * 2) as u32;
        let pill_h = btn_h + (pad * 2) as u32;

        let cx = rx + (rw as i32 / 2);
        let max_px = (buf_w as i32 - pill_w as i32 - 8).max(8);
        let px = (cx - pill_w as i32 / 2).clamp(8, max_px);
        let below_y = ry + rh as i32 + (8.0 * s).round() as i32;
        let py = if below_y + pill_h as i32 + 8 <= buf_h as i32 {
            below_y
        } else {
            (ry - pill_h as i32 - (8.0 * s).round() as i32).max(8)
        };

        let by = py + pad;
        let r_copy = (px + pad, by, copy_w, btn_h);
        let r_save = (r_copy.0 + copy_w as i32 + gap, by, save_w, btn_h);
        let r_cancel = (r_save.0 + save_w as i32 + gap, by, cancel_w, btn_h);
        Some((
            (px, py, pill_w, pill_h),
            [
                (ScreenCapturePillHit::Copy, r_copy, "Copy"),
                (ScreenCapturePillHit::SavePng, r_save, "Save PNG"),
                (ScreenCapturePillHit::Cancel, r_cancel, "Esc"),
            ],
        ))
    }

    pub(super) fn hit_test_screen_capture_pill(
        &self,
        mx: f64,
        my: f64,
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) -> Option<ScreenCapturePillHit> {
        let (pill_r, btns) = self.screen_capture_pill_rects(buf_w, buf_h, sf)?;
        let ix = mx.round() as i32;
        let iy = my.round() as i32;
        if !pt_in(ix, iy, pill_r) {
            return None;
        }
        for (hit, r, _) in btns {
            if pt_in(ix, iy, r) {
                return Some(hit);
            }
        }
        Some(ScreenCapturePillHit::Copy)
    }

    pub(super) fn execute_screen_capture_pill_hit(&mut self, hit: ScreenCapturePillHit) {
        match hit {
            ScreenCapturePillHit::Copy => {
                if let Some(cap) = self.screen_capture.as_ref() {
                    if !cap.pixels.is_empty() {
                        match copy_xrgb_image_to_os_clipboard(cap.width, cap.height, &cap.pixels) {
                            Ok(()) => {
                                self.status_notice = Some(format!(
                                    "Copied {}×{} px capture to clipboard",
                                    cap.width, cap.height
                                ));
                            }
                            Err(e) => {
                                self.status_notice = Some(format!("Clipboard copy failed: {e}"));
                            }
                        }
                    }
                }
                self.request_redraw();
            }
            ScreenCapturePillHit::SavePng => {
                let png_res = self.screen_capture.as_ref().map(|cap| {
                    encode_xrgb_to_png_bytes(cap.width, cap.height, &cap.pixels)
                });
                let Some(Ok(png_bytes)) = png_res else {
                    self.status_notice = Some("Nothing captured to save".to_string());
                    self.request_redraw();
                    return;
                };
                if let Some(out_path) = rfd::FileDialog::new()
                    .set_title("Save Screen Capture as PNG")
                    .set_file_name("capture.png")
                    .add_filter("PNG Image", &["png"])
                    .save_file()
                {
                    match crate::engine::PdfEngine::write_atomic(&out_path, &png_bytes) {
                        Ok(()) => {
                            let name = out_path
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("capture.png");
                            self.status_notice = Some(format!("Saved capture to '{name}'"));
                            self.cancel_screen_capture();
                        }
                        Err(e) => {
                            self.status_notice = Some(format!("Failed to save capture PNG: {e}"));
                            self.request_redraw();
                        }
                    }
                }
            }
            ScreenCapturePillHit::Cancel => {
                self.cancel_screen_capture();
            }
        }
    }

    pub(super) fn draw_screen_capture_overlay(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) {
        let Some(cap) = self.screen_capture.as_ref() else {
            return;
        };
        let sel = cap
            .active_drag_rect(buf_w, buf_h)
            .or(cap.rect);
        let theme = self.ui_theme();
        let s = sf as f32;
        let scrim: (u32, u32, u32, u32) = (0, 0, 0, 0x58);
        let canvas_top = top_bars_h as i32;
        let canvas_bot = buf_h.saturating_sub(status_bar_h) as i32;

        if let Some((rx, ry, rw, rh)) = sel {
            if rw >= 2 && rh >= 2 {
                // Dim only outside the selection rectangle so the captured region stays bright & crisp
                let top_h = (ry - canvas_top).max(0) as u32;
                if top_h > 0 {
                    blend_rect_rgba(buffer, buf_w, buf_h, 0, canvas_top.max(0) as u32, buf_w, top_h, scrim);
                }
                let bot_y = ry + rh as i32;
                let bot_h = (canvas_bot - bot_y).max(0) as u32;
                if bot_h > 0 {
                    blend_rect_rgba(buffer, buf_w, buf_h, 0, bot_y.max(0) as u32, buf_w, bot_h, scrim);
                }
                if rx > 0 {
                    blend_rect_rgba(buffer, buf_w, buf_h, 0, ry.max(0) as u32, rx as u32, rh, scrim);
                }
                let right_x = rx + rw as i32;
                let right_w = (buf_w as i32 - right_x).max(0) as u32;
                if right_w > 0 {
                    blend_rect_rgba(buffer, buf_w, buf_h, right_x.max(0) as u32, ry.max(0) as u32, right_w, rh, scrim);
                }

                // Crisp 2px accent border around selection
                fill_rect_clipped(buffer, buf_w, buf_h, rx, ry, rw, 2, theme.accent);
                fill_rect_clipped(buffer, buf_w, buf_h, rx, ry + rh as i32 - 2, rw, 2, theme.accent);
                fill_rect_clipped(buffer, buf_w, buf_h, rx, ry, 2, rh, theme.accent);
                fill_rect_clipped(buffer, buf_w, buf_h, rx + rw as i32 - 2, ry, 2, rh, theme.accent);

                // Live `W × H px` badge at top-left of selection
                let dim_lbl = format!("{rw} × {rh} px");
                let badge_sz = (10.5 * s).clamp(9.0, 15.0);
                let bw = measure_text(&dim_lbl, badge_sz, true).ceil() as u32 + (14.0 * s).round() as u32;
                let bh = (20.0 * s).round() as u32;
                let bx = rx.clamp(6, (buf_w as i32 - bw as i32 - 6).max(6));
                let by = if ry - bh as i32 - 4 >= canvas_top {
                    ry - bh as i32 - 4
                } else {
                    ry + 4
                };
                fill_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, 4.0, theme.accent);
                draw_text_vcenter(buffer, buf_w, buf_h, bx + (7.0 * s).round() as i32, by, bh, bx + bw as i32 - 4, &dim_lbl, badge_sz, theme.text_on_accent, true);
            }
        }

        // Draw floating action pill (`Copy | Save PNG | Esc`) once capture is complete
        if let Some((pill_r, btns)) = self.screen_capture_pill_rects(buf_w, buf_h, sf) {
            let rad = (8.0 * s).clamp(6.0, 11.0);
            let btn_sz = (11.0 * s).clamp(9.5, 16.0);
            draw_soft_shadow(
                buffer,
                buf_w,
                buf_h,
                pill_r.0,
                pill_r.1,
                pill_r.2,
                pill_r.3,
                rad,
                (10.0 * s).round() as i32,
                (4.0 * s).round() as i32,
                theme.shadow_rgb,
                theme.shadow_max_alpha,
            );
            fill_rounded_rect(buffer, buf_w, buf_h, pill_r.0, pill_r.1, pill_r.2, pill_r.3, rad, theme.surface_bg);
            stroke_rounded_rect(buffer, buf_w, buf_h, pill_r.0, pill_r.1, pill_r.2, pill_r.3, rad, theme.border_subtle);
            for (hit, r, lbl) in btns {
                let hov = self.hovered_widget == Some(UiHit::ScreenCapturePill(hit));
                let primary = hit == ScreenCapturePillHit::Copy;
                let (bg, border, fg) = if primary {
                    (theme.accent, theme.accent, theme.text_on_accent)
                } else if hov {
                    (theme.hover_bg, theme.accent, theme.text_primary)
                } else {
                    (theme.surface_elevated, theme.border_subtle, theme.text_primary)
                };
                fill_rounded_rect(buffer, buf_w, buf_h, r.0, r.1, r.2, r.3, 5.0, bg);
                stroke_rounded_rect(buffer, buf_w, buf_h, r.0, r.1, r.2, r.3, 5.0, border);
                let tw = measure_text(lbl, btn_sz, primary);
                draw_text_vcenter(
                    buffer,
                    buf_w,
                    buf_h,
                    r.0 + ((r.2 as f32 - tw) * 0.5).round() as i32,
                    r.1,
                    r.3,
                    r.0 + r.2 as i32,
                    lbl,
                    btn_sz,
                    fg,
                    primary,
                );
            }
        }
    }
}
