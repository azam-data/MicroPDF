mod a11y;
mod bidi_shaper;
mod book_ui;
mod bookmarks;
mod bottom_bar;
mod combine_modal;
mod comic_view;
mod command_palette;
mod compare_mode;
mod deskew;
mod doc_props_modal;
mod doc_tools_modal;
mod docubench_chrome;
mod docubench_row2;
mod excel_export_modal;
mod favorites_modal;
mod font_dropdown;
mod grid;
mod home_page;
mod image_tools_modal;
mod input;
mod inspector;
mod left_rail;
mod markdown_export_modal;
mod markdown_view;
mod measure;
mod menu;
mod ocr_modal;
mod object_editor;
mod overlays;
mod pointer_events;
mod print_preview;
mod quran_landing;
pub(crate) mod render;
mod scrape_inspector;
mod screen_capture;
mod screen;
mod split_pages_modal;
mod stamp_manager_modal;
mod start_hub;
mod state;
mod statusbar;
mod tabs;
mod text_editor;
mod text_view;
mod theme;
mod today_modals;
mod toolbar;
pub(crate) mod ui_draw;
mod user_guide;
mod vault_ui;
mod watermark_modal;

use crate::engine::PdfEngine;
use anyhow::{Context, Result};
use std::path::Path;
use winit::event_loop::EventLoop;

#[allow(unused_imports)]
pub use state::{
    is_acceptable_forwarded_document, MenuCategory, MouseMode, PdfViewerApp, ReadingFilter,
    ScrollMode, ViewMode,
};

/// Returns the current resident memory (RSS) of the process in megabytes (MB).
pub fn get_current_rss_mb() -> Option<f64> {
    #[cfg(target_os = "macos")]
    {
        #[repr(C)]
        struct MachTaskBasicInfo {
            virtual_size: u64,
            resident_size: u64,
            resident_size_max: u64,
            user_time: [u32; 2],
            system_time: [u32; 2],
            policy: i32,
            suspend_count: i32,
        }

        unsafe extern "C" {
            fn mach_task_self() -> u32;
            fn task_info(
                target_task: u32,
                flavor: u32,
                task_info_out: *mut MachTaskBasicInfo,
                task_info_outCnt: *mut u32,
            ) -> i32;
        }

        const MACH_TASK_BASIC_INFO: u32 = 20;
        const MACH_TASK_BASIC_INFO_COUNT: u32 =
            (std::mem::size_of::<MachTaskBasicInfo>() / std::mem::size_of::<u32>()) as u32;

        let mut info = unsafe { std::mem::zeroed::<MachTaskBasicInfo>() };
        let mut count = MACH_TASK_BASIC_INFO_COUNT;
        let kr = unsafe {
            task_info(
                mach_task_self(),
                MACH_TASK_BASIC_INFO,
                &mut info,
                &mut count,
            )
        };
        if kr == 0 {
            return Some(info.resident_size as f64 / (1024.0 * 1024.0));
        }
        None
    }

    #[cfg(target_os = "linux")]
    {
        if let Ok(statm) = std::fs::read_to_string("/proc/self/statm") {
            if let Some(rss_pages) = statm.split_whitespace().nth(1) {
                if let Ok(pages) = rss_pages.parse::<u64>() {
                    return Some((pages * 4096) as f64 / (1024.0 * 1024.0));
                }
            }
        }
        None
    }

    #[cfg(target_os = "windows")]
    {
        #[repr(C)]
        struct ProcessMemoryCounters {
            cb: u32,
            page_fault_count: u32,
            peak_working_set_size: usize,
            working_set_size: usize,
            quota_peak_paged_pool_usage: usize,
            quota_paged_pool_usage: usize,
            quota_peak_non_paged_pool_usage: usize,
            quota_non_paged_pool_usage: usize,
            pagefile_usage: usize,
            peak_pagefile_usage: usize,
        }

        #[link(name = "psapi")]
        unsafe extern "system" {
            fn K32GetProcessMemoryInfo(
                process: *mut std::ffi::c_void,
                ppsmemCounters: *mut ProcessMemoryCounters,
                cb: u32,
            ) -> i32;
        }
        unsafe extern "system" {
            fn GetCurrentProcess() -> *mut std::ffi::c_void;
        }

        let mut pmc = unsafe { std::mem::zeroed::<ProcessMemoryCounters>() };
        pmc.cb = std::mem::size_of::<ProcessMemoryCounters>() as u32;
        let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut pmc, pmc.cb) };
        if ok != 0 {
            return Some(pmc.working_set_size as f64 / (1024.0 * 1024.0));
        }
        None
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        None
    }
}

/// Attempts to forward `pdf_path` to an already-running MicroPDF instance over the local loopback socket.
/// Brings `window` to the foreground (un-minimizing if needed) across Windows, macOS, and Linux.
pub(super) fn bring_window_to_foreground(window: &winit::window::Window) {
    window.set_minimized(false);
    window.set_visible(true);
    window.focus_window();
    #[cfg(target_os = "windows")]
    {
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        #[link(name = "user32")]
        unsafe extern "system" {
            fn IsIconic(hwnd: isize) -> i32;
            fn ShowWindow(hwnd: isize, n_cmd_show: i32) -> i32;
            fn BringWindowToTop(hwnd: isize) -> i32;
            fn SetForegroundWindow(hwnd: isize) -> i32;
        }
        const SW_RESTORE: i32 = 9;
        if let Ok(handle) = window.window_handle() {
            if let RawWindowHandle::Win32(h) = handle.as_raw() {
                let hwnd = h.hwnd.get();
                unsafe {
                    if IsIconic(hwnd) != 0 {
                        ShowWindow(hwnd, SW_RESTORE);
                    }
                    BringWindowToTop(hwnd);
                    SetForegroundWindow(hwnd);
                }
            }
        }
    }
}

/// Returns `true` if a running instance accepted the connection and payload (completes in < 10 ms, well under 200 ms).
pub fn try_forward_to_running_instance(doc_path: &Path, custom_lock_path: Option<&Path>) -> bool {
    use std::io::Write;
    use std::net::{Shutdown, SocketAddr, TcpStream};
    use std::time::Duration;

    let lock_path = custom_lock_path
        .map(|p| p.to_path_buf())
        .unwrap_or_else(PdfViewerApp::default_single_instance_lock_path);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let Ok(meta) = std::fs::symlink_metadata(&lock_path) else {
            return false;
        };
        if !meta.file_type().is_file()
            || meta.uid() != state::unix_effective_uid()
            || (meta.mode() & 0o077) != 0
        {
            return false;
        }
    }
    let Ok(lock_content) = std::fs::read_to_string(&lock_path) else {
        return false;
    };
    let trimmed = lock_content.trim();
    let mut parts = trimmed.split('|');
    let Some(port_str) = parts.next() else {
        return false;
    };
    let Some(token) = parts.next() else {
        return false;
    };
    let target_pid: Option<u32> = parts.next().and_then(|s| s.trim().parse::<u32>().ok());
    let Ok(port) = port_str.trim().parse::<u16>() else {
        return false;
    };
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(100)) else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(Duration::from_millis(80)));

    #[cfg(target_os = "windows")]
    {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn AllowSetForegroundWindow(dw_process_id: u32) -> i32;
        }
        const ASFW_ANY: u32 = u32::MAX;
        unsafe {
            let _ = AllowSetForegroundWindow(target_pid.unwrap_or(ASFW_ANY));
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = target_pid;

    let abs_path = std::fs::canonicalize(doc_path).unwrap_or_else(|_| doc_path.to_path_buf());
    let tok_trimmed = token.trim();
    let payload = format!(
        "{}|{}\n",
        tok_trimmed,
        abs_path.to_string_lossy().replace('\n', "").replace('\r', "")
    );
    if stream.write_all(payload.as_bytes()).is_err() || stream.flush().is_err() {
        return false;
    }
    if custom_lock_path.is_none() {
        use std::io::Read;
        let _ = stream.set_read_timeout(Some(Duration::from_millis(120)));
        let expected_ack = format!("OK|{tok_trimmed}");
        let mut ack_buf = [0u8; 256];
        let mut n_total = 0usize;
        while n_total < ack_buf.len() {
            match stream.read(&mut ack_buf[n_total..]) {
                Ok(0) => break,
                Ok(n) => {
                    n_total += n;
                    if ack_buf[..n_total].contains(&b'\n') {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        let ack_line = std::str::from_utf8(&ack_buf[..n_total])
            .unwrap_or("")
            .lines()
            .next()
            .unwrap_or("")
            .trim_end_matches('\r');
        let _ = stream.shutdown(Shutdown::Both);
        return crate::config_crypto::constant_time_eq(
            ack_line.as_bytes(),
            expected_ack.as_bytes(),
        );
    }
    let _ = stream.shutdown(Shutdown::Both);
    true
}

pub fn run_viewer(engine: &PdfEngine, initial_pdf: Option<&Path>) -> Result<()> {
    let event_loop = EventLoop::<a11y::AppUserEvent>::with_user_event()
        .build()
        .context("Failed to create winit EventLoop")?;
    let mut app = PdfViewerApp::new(engine, initial_pdf.map(|p| p.to_path_buf()))?;
    let _ = app.start_single_instance_listener(None);
    app.event_loop_proxy = Some(event_loop.create_proxy());
    app.attach_ipc_event_wake(event_loop.create_proxy());
    event_loop
        .run_app(&mut app)
        .context("Error running winit application event loop")?;
    app.stop_single_instance_listener();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pdfium_render::prelude::*;

    #[test]
    fn test_phase0_manual_checks_suite() -> Result<()> {
        let engine = PdfEngine::new()?;
        let tmp = std::env::temp_dir();

        // Check 1: Scanned PDF redaction -> black under box, intact outside, no leftover .micropdf-tmp
        let scanned_path = tmp.join("phase0_scanned_check.pdf");
        {
            let mut doc = engine.pdfium()?.create_new_pdf()?;
            let mut page = doc.pages_mut().create_page_at_end(PdfPagePaperSize::a4())?;
            let scan_img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                300,
                300,
                image::Rgba([40, 180, 220, 255]),
            ));
            let mut io = PdfPageImageObject::new_with_size(
                &doc,
                &scan_img,
                PdfPoints::new(300.0),
                PdfPoints::new(300.0),
            )?;
            io.translate(PdfPoints::new(100.0), PdfPoints::new(400.0))?;
            page.objects_mut().add_image_object(io)?;
            PdfEngine::save_doc(&doc, &scanned_path)?;
        }

        let mut app = PdfViewerApp::new(&engine, Some(scanned_path.clone()))?;
        let box_rect = PdfRect::new_from_values(500.0, 150.0, 600.0, 250.0);
        if let Some(doc) = app.doc.as_mut() {
            let removed = PdfEngine::redact_rect_on_page(doc, 0, box_rect)?;
            assert!(removed >= 1);
            app.history.redacted = true;
        }
        // Check 4: Save over currently open file + verify no .micropdf-tmp left behind
        if let Some(doc) = app.doc.as_ref() {
            assert!(
                PdfEngine::save_doc_with_metadata(
                    doc,
                    &scanned_path,
                    app.outline.roman_end,
                    &app.outline.bookmarks,
                    app.history.redacted
                )?
                .is_none()
            );
        }
        let tmp_artifact = tmp.join(".phase0_scanned_check.pdf.micropdf-tmp");
        assert!(!tmp_artifact.exists(), ".micropdf-tmp file left behind");

        // Reopen and verify area under box is black (0,0,0) and outside is intact
        let reopened = engine.load_pdf_safe(&scanned_path)?;
        let p0 = reopened.pages().get(0)?;
        let mut intact_outside = 0usize;
        for obj in p0.objects().iter() {
            if let Some(io) = obj.as_image_object() {
                let rgba = io.get_raw_image()?.to_rgba8();
                // Box is x=150..250 (u=50/300..150/300 -> px 50..150), y=500..600 (v=100/300..200/300 -> py 100..200)
                let mid_px = rgba.get_pixel(100, 150);
                assert_eq!([mid_px[0], mid_px[1], mid_px[2]], [0, 0, 0]);
                let out_px = rgba.get_pixel(10, 10);
                if out_px[2] > 200 {
                    intact_outside += 1;
                }
            }
        }
        assert!(intact_outside >= 1);

        // Check 2: Make 3 edits in Tab A, switch to Tab B and back, press Ctrl/Cmd+Z repeatedly
        let tab_b_path = tmp.join("phase0_tab_b.pdf");
        engine.create_sample_pdf(&tab_b_path, 2)?;
        // Tab A currently has 1 page. Make 3 edits (insert 3 blank pages -> 2, 3, 4 pages)
        app.insert_blank_page_after_current();
        assert_eq!(app.total_pages(), 2);
        app.insert_blank_page_after_current();
        assert_eq!(app.total_pages(), 3);
        app.insert_blank_page_after_current();
        assert_eq!(app.total_pages(), 4);
        assert_eq!(app.history.undo_stack.len(), 3);

        // Open Tab B, switch back to Tab A, and undo 3 times
        app.open_document_in_new_tab(tab_b_path.clone())?;
        assert_eq!(app.active_tab, 1);
        assert_eq!(app.total_pages(), 2);
        app.switch_to_tab(0);
        assert_eq!(app.active_tab, 0);
        assert_eq!(app.total_pages(), 4);
        assert_eq!(app.history.undo_stack.len(), 3);

        app.perform_undo();
        assert_eq!(app.total_pages(), 3);
        app.perform_undo();
        assert_eq!(app.total_pages(), 2);
        app.perform_undo();
        assert_eq!(app.total_pages(), 1);

        // Check 3: Digitally signed PDF + U warning on first press, proceeds on second press within 5s
        let signed_path = tmp.join("phase0_signed.pdf");
        {
            let raw = std::fs::read(&tab_b_path)?;
            let mut ldoc = lopdf::Document::load_mem(&raw)?;
            // Add a /Sig field widget annotation and AcroForm SignatureFlags so PDFium reports signatures().len() > 0
            let page_id = *ldoc.get_pages().get(&1).unwrap();
            let mut sig_val = lopdf::Dictionary::new();
            sig_val.set("Type", lopdf::Object::Name(b"Sig".to_vec()));
            sig_val.set("Filter", lopdf::Object::Name(b"Adobe.PPKLite".to_vec()));
            sig_val.set("SubFilter", lopdf::Object::Name(b"adbe.pkcs7.detached".to_vec()));
            let sig_val_id = ldoc.add_object(lopdf::Object::Dictionary(sig_val));

            let mut sig_annot = lopdf::Dictionary::new();
            sig_annot.set("Type", lopdf::Object::Name(b"Annot".to_vec()));
            sig_annot.set("Subtype", lopdf::Object::Name(b"Widget".to_vec()));
            sig_annot.set("FT", lopdf::Object::Name(b"Sig".to_vec()));
            sig_annot.set("T", lopdf::Object::string_literal("Sig1"));
            sig_annot.set("V", lopdf::Object::Reference(sig_val_id));
            sig_annot.set(
                "Rect",
                lopdf::Object::Array(vec![
                    lopdf::Object::Integer(50),
                    lopdf::Object::Integer(50),
                    lopdf::Object::Integer(150),
                    lopdf::Object::Integer(100),
                ]),
            );
            sig_annot.set("P", lopdf::Object::Reference(page_id));
            let sig_annot_id = ldoc.add_object(lopdf::Object::Dictionary(sig_annot));

            if let Ok(lopdf::Object::Dictionary(pdict)) = ldoc.get_object_mut(page_id) {
                pdict.set(
                    "Annots",
                    lopdf::Object::Array(vec![lopdf::Object::Reference(sig_annot_id)]),
                );
            }
            let mut acro = lopdf::Dictionary::new();
            acro.set(
                "Fields",
                lopdf::Object::Array(vec![lopdf::Object::Reference(sig_annot_id)]),
            );
            acro.set("SigFlags", lopdf::Object::Integer(3));
            let acro_id = ldoc.add_object(lopdf::Object::Dictionary(acro));
            if let Ok(cat) = ldoc.catalog_mut() {
                cat.set("AcroForm", lopdf::Object::Reference(acro_id));
            }
            let mut signed_bytes = Vec::new();
            ldoc.save_to(&mut signed_bytes)?;
            std::fs::write(&signed_path, &signed_bytes)?;
        }

        app.open_document_in_new_tab(signed_path.clone())?;
        let sig_count = app.doc.as_ref().map(|d| d.signatures().len()).unwrap_or(0);
        assert_eq!(sig_count, 1, "PDFium should detect 1 digital signature");

        // First press of U: warns and sets flatten_confirm_at without flattening
        app.flatten_and_unlock_current_pdf();
        assert!(app.flatten_confirm_at.is_some());
        assert!(
            app.status_notice
                .as_deref()
                .unwrap_or("")
                .contains("INVALIDATE")
        );

        // Second press of U within 5s: proceeds and clears flatten_confirm_at
        app.flatten_and_unlock_current_pdf();
        assert!(app.flatten_confirm_at.is_none());
        assert!(
            app.status_notice
                .as_deref()
                .unwrap_or("")
                .contains("Flattened annotations/forms")
        );

        let _ = std::fs::remove_file(&scanned_path);
        let _ = std::fs::remove_file(PdfEngine::bookmarks_sidecar_path(&scanned_path));
        let _ = std::fs::remove_file(&tab_b_path);
        let _ = std::fs::remove_file(PdfEngine::bookmarks_sidecar_path(&tab_b_path));
        let _ = std::fs::remove_file(&signed_path);
        let _ = std::fs::remove_file(PdfEngine::bookmarks_sidecar_path(&signed_path));
        Ok(())
    }

    #[test]
    fn test_continuous_scroll_eviction_and_centre_tracking() -> Result<()> {
        let engine = PdfEngine::new()?;
        let tmp = std::env::temp_dir().join("test_cont_scroll.pdf");
        engine.create_sample_pdf(&tmp, 20)?;

        let mut app = PdfViewerApp::new(&engine, Some(tmp.clone()))?;
        let ram_before = get_current_rss_mb().unwrap_or(0.0);
        app.set_view_mode(ViewMode::ContinuousScroll);
        assert_eq!(app.view.view_mode, ViewMode::ContinuousScroll);

        // Render initial frame at 1024x1080
        app.ensure_current_page_rendered(1024, 1080, 0, 52, 22)?;
        assert_eq!(app.view.current_page_index, 0);
        let first_vis = app.continuous_draw_rects.first().unwrap().0;
        let last_vis = app.continuous_draw_rects.last().unwrap().0;
        assert!(app.continuous_page_cache.len() <= (last_vis - first_vis + 3) as usize);

        // Scroll down through 10 pages smoothly and verify cache eviction and page counter tracking
        for _ in 0..50 {
            app.scroll_or_turn_page_vertical(220.0);
            app.ensure_current_page_rendered(1024, 1080, 0, 52, 22)?;
            let fv = app.continuous_draw_rects.first().unwrap().0;
            let lv = app.continuous_draw_rects.last().unwrap().0;
            let keep_start = fv.saturating_sub(1);
            let keep_end = (lv + 1).min(19);
            for &cached_idx in app.continuous_page_cache.keys() {
                assert!(
                    cached_idx >= keep_start && cached_idx <= keep_end,
                    "Page {cached_idx} outside allowed range {keep_start}..={keep_end}"
                );
            }
        }
        assert!(app.view.current_page_index >= 8);
        let ram_after = get_current_rss_mb().unwrap_or(0.0);
        eprintln!(
            "[Feature 1 Continuous Scroll RAM] before: {:.2} MB, after scrolling 10+ pages: {:.2} MB (cached pages: {})",
            ram_before,
            ram_after,
            app.continuous_page_cache.len()
        );

        let _ = std::fs::remove_file(&tmp);
        Ok(())
    }

    #[test]
    fn test_zoom_tile_rendering_and_lru_48mb_cap() -> Result<()> {
        let engine = PdfEngine::new()?;
        let tmp = std::env::temp_dir().join("test_zoom_tiles.pdf");
        engine.create_sample_pdf(&tmp, 4)?;

        let mut app = PdfViewerApp::new(&engine, Some(tmp.clone()))?;
        app.ensure_current_page_rendered(1024, 1080, 0, 52, 22)?;
        let ram_before = get_current_rss_mb().unwrap_or(0.0);

        // Zoom to 400% around cursor (500, 500) -> above 2x screen size, must use 512x512 tiles only
        app.set_zoom_around_cursor(4.0, 500.0, 500.0);
        assert!((app.view.zoom_level - 4.0).abs() < 0.001);
        app.ensure_current_page_rendered(1024, 1080, 0, 52, 22)?;
        let cache = app.cached_page.as_ref().unwrap();
        assert!(
            cache.pixels.is_empty(),
            "Full page bitmap must NEVER be allocated above 2x screen size"
        );
        assert!(!app.tile_cache.is_empty(), "Visible tiles must be rendered");
        assert!(app.tile_cache.len() <= state::MAX_TILE_CACHE_ENTRIES);

        // Zoom to 800% (max) and pan across the entire huge virtual page to exceed 48 tiles and trigger LRU eviction
        app.set_zoom_around_cursor(10.0, 500.0, 500.0); // Clamps to 8.0 (800%)
        assert!((app.view.zoom_level - 8.0).abs() < 0.001);
        for x_step in 0..8 {
            for y_step in 0..8 {
                app.view.pan_x = (x_step * 512) as f32;
                app.view.scroll_y = (y_step * 512) as f32;
                app.ensure_current_page_rendered(1024, 1080, 0, 52, 22)?;
                assert!(
                    app.tile_cache.len() <= state::MAX_TILE_CACHE_ENTRIES,
                    "Tile cache exceeded 48 MB cap: {} entries",
                    app.tile_cache.len()
                );
            }
        }
        let ram_at_800_zoom = get_current_rss_mb().unwrap_or(0.0);
        eprintln!(
            "[Feature 2 Zoom RAM] before: {:.2} MB, after panning full page at 800% zoom: {:.2} MB (tiles cached: {}/{})",
            ram_before,
            ram_at_800_zoom,
            app.tile_cache.len(),
            state::MAX_TILE_CACHE_ENTRIES
        );

        // Reset zoom ('0')
        app.reset_zoom();
        assert!((app.view.zoom_level - 1.0).abs() < 0.001);
        assert!(app.tile_cache.is_empty());

        let _ = std::fs::remove_file(&tmp);
        Ok(())
    }

    #[test]
    fn test_links_and_history_cap() -> Result<()> {
        let engine = PdfEngine::new()?;
        let tmp = std::env::temp_dir().join("test_links_history.pdf");
        engine.create_sample_pdf(&tmp, 10)?;

        // Add an external URI link annotation on page 0 using PDFium
        {
            let mut doc = engine.load_pdf_safe(&tmp)?;
            let mut p0 = doc.pages_mut().get(0)?;
            let mut annot = p0
                .annotations_mut()
                .create_link_annotation("https://example.com/micropdf")?;
            annot.set_bounds(PdfRect::new_from_values(400.0, 100.0, 450.0, 300.0))?;
            PdfEngine::save_doc(&doc, &tmp)?;
        }

        let mut app = PdfViewerApp::new(&engine, Some(tmp.clone()))?;
        let ram_before = get_current_rss_mb().unwrap_or(0.0);
        app.ensure_current_page_rendered(1024, 1080, 0, 52, 22)?;

        // Convert PDF link midpoint (200, 425) to screen coordinates and verify link resolution
        let (dx, dy, bw, bh) = app.page_draw_rect;
        let sx = dx as f64 + (200.0 / 595.0) * (bw as f64);
        let sy = dy as f64 + (1.0 - (425.0 / 842.0)) * (bh as f64);
        let resolved = app.resolve_link_at_screen_pos(sx, sy);
        assert_eq!(
            resolved,
            Some(state::ResolvedLinkTarget::ExternalUrl(
                "https://example.com/micropdf".to_string()
            ))
        );

        // Push 65 navigation jumps and verify history is strictly capped at 50 entries
        for i in 0..65u16 {
            app.push_nav_history();
            app.view.current_page_index = (i + 1) % 10;
            app.view.scroll_y = (i as f32) * 3.5;
            assert!(
                app.view.nav_back_stack.len() + app.view.nav_forward_stack.len() <= state::MAX_NAV_HISTORY
            );
        }
        assert_eq!(app.view.nav_back_stack.len(), state::MAX_NAV_HISTORY);

        let cur_before_back = (app.view.current_page_index, app.view.scroll_y);
        app.navigate_back();
        assert_ne!((app.view.current_page_index, app.view.scroll_y), cur_before_back);
        assert!(app.view.nav_back_stack.len() + app.view.nav_forward_stack.len() <= state::MAX_NAV_HISTORY);

        app.navigate_forward();
        assert_eq!((app.view.current_page_index, app.view.scroll_y), cur_before_back);
        assert!(app.view.nav_back_stack.len() + app.view.nav_forward_stack.len() <= state::MAX_NAV_HISTORY);

        let ram_after = get_current_rss_mb().unwrap_or(0.0);
        eprintln!(
            "[Feature 3 Links + History RAM] before: {:.2} MB, after 65 history entries & link test: {:.2} MB",
            ram_before, ram_after
        );

        let _ = std::fs::remove_file(&tmp);
        Ok(())
    }

    #[test]
    fn test_text_selection_word_double_click_and_page_eviction() -> Result<()> {
        let engine = PdfEngine::new()?;
        let tmp = std::env::temp_dir().join("test_text_select.pdf");
        engine.create_sample_pdf(&tmp, 3)?;

        let mut app = PdfViewerApp::new(&engine, Some(tmp.clone()))?;
        let ram_before = get_current_rss_mb().unwrap_or(0.0);
        assert_eq!(
            app.mouse_mode,
            MouseMode::Select,
            "Select must be the default mouse mode"
        );
        app.ensure_current_page_rendered(1024, 1080, 0, 52, 22)?;

        // Drag-select text across the entire page 0
        let count = app.select_text_in_pdf_rect(
            0,
            PdfRect::new_from_values(0.0, 0.0, 842.0, 595.0),
        );
        assert!(count > 0, "Drag selection must select text on page 0");
        assert!(app.selected_text.contains("MicroPDF"));
        assert_eq!(app.selected_text_page, Some(0));
        assert!(!app.selected_text_rects.is_empty());
        assert_eq!(app.cached_char_boxes.as_ref().map(|(p, _)| *p), Some(0));

        // Double-click word selection at the first non-whitespace character's center
        let word_pt = app
            .cached_char_boxes
            .as_ref()
            .unwrap()
            .1
            .iter()
            .find(|c| c.ch.is_alphabetic() && c.rect.is_some())
            .and_then(|c| c.rect)
            .unwrap();
        let mid_x = PdfPoints::new((word_pt.left().value + word_pt.right().value) * 0.5);
        let mid_y = PdfPoints::new((word_pt.bottom().value + word_pt.top().value) * 0.5);
        assert!(app.select_word_at_pdf_point(0, mid_x, mid_y));
        assert!(!app.selected_text.is_empty());
        assert!(!app.selected_text.contains(' '));

        let ram_during = get_current_rss_mb().unwrap_or(0.0);

        // RAM rule: Navigating to another page immediately frees character boxes and clears selection
        app.navigate_to_page(1);
        assert!(
            app.cached_char_boxes.is_none(),
            "Character boxes must be freed immediately on page change"
        );
        assert!(app.selected_text.is_empty());
        assert!(app.selected_text_rects.is_empty());

        eprintln!(
            "[Feature 4 Text Selection RAM] before: {:.2} MB, during selection: {:.2} MB",
            ram_before, ram_during
        );

        let _ = std::fs::remove_file(&tmp);
        Ok(())
    }

    #[test]
    fn test_password_prompt_masked_3_attempts() -> Result<()> {
        let engine = PdfEngine::new()?;
        let tmp = std::env::temp_dir().join("test_encrypted_pwd.pdf");
        {
            // Create a valid PDF and attach a standard /Encrypt dictionary so PDFium returns PasswordError
            engine.create_sample_pdf(&tmp, 1)?;
            let raw = std::fs::read(&tmp)?;
            let mut ldoc = lopdf::Document::load_mem(&raw)?;
            let mut enc = lopdf::Dictionary::new();
            enc.set("Filter", lopdf::Object::Name(b"Standard".to_vec()));
            enc.set("V", lopdf::Object::Integer(2));
            enc.set("R", lopdf::Object::Integer(3));
            enc.set("Length", lopdf::Object::Integer(128));
            enc.set("P", lopdf::Object::Integer(-4));
            enc.set("O", lopdf::Object::String(vec![0x11; 32], lopdf::StringFormat::Hexadecimal));
            enc.set("U", lopdf::Object::String(vec![0x22; 32], lopdf::StringFormat::Hexadecimal));
            let enc_id = ldoc.add_object(lopdf::Object::Dictionary(enc));
            ldoc.trailer.set("Encrypt", lopdf::Object::Reference(enc_id));
            ldoc.trailer.set(
                "ID",
                lopdf::Object::Array(vec![
                    lopdf::Object::String(vec![0x33; 16], lopdf::StringFormat::Hexadecimal),
                    lopdf::Object::String(vec![0x33; 16], lopdf::StringFormat::Hexadecimal),
                ]),
            );
            let mut out = Vec::new();
            ldoc.save_to(&mut out)?;
            std::fs::write(&tmp, &out)?;
        }

        let ram_before = get_current_rss_mb().unwrap_or(0.0);
        let mut app = PdfViewerApp::new(&engine, Some(tmp.clone()))?;
        assert!(
            matches!(
                app.input_mode,
                state::InputMode::PasswordPrompt {
                    attempts_left: 3,
                    ..
                }
            ),
            "Opening encrypted PDF must enter PasswordPrompt with 3 attempts left"
        );

        // Type secret password characters and verify prompt text is masked with '*'
        app.handle_key_input(winit::keyboard::Key::Character("s".into()), Some("s"));
        app.handle_key_input(winit::keyboard::Key::Character("e".into()), Some("e"));
        app.handle_key_input(winit::keyboard::Key::Character("c".into()), Some("c"));
        let prompt_str = app.format_active_prompt_text().unwrap();
        assert!(prompt_str.contains("***_"));
        assert!(!prompt_str.contains("sec"));

        // Attempt 1 (wrong password) -> 2 attempts left
        app.handle_key_input(
            winit::keyboard::Key::Named(winit::keyboard::NamedKey::Enter),
            None,
        );
        assert!(matches!(
            app.input_mode,
            state::InputMode::PasswordPrompt {
                attempts_left: 2,
                ref password_input,
                ..
            } if password_input.is_empty()
        ));

        // Attempt 2 (wrong password) -> 1 attempt left
        app.handle_key_input(winit::keyboard::Key::Character("x".into()), Some("x"));
        app.handle_key_input(
            winit::keyboard::Key::Named(winit::keyboard::NamedKey::Enter),
            None,
        );
        assert!(matches!(
            app.input_mode,
            state::InputMode::PasswordPrompt {
                attempts_left: 1,
                ref password_input,
                ..
            } if password_input.is_empty()
        ));

        // Attempt 3 (wrong password) -> exits PasswordPrompt back to Normal
        app.handle_key_input(winit::keyboard::Key::Character("y".into()), Some("y"));
        app.handle_key_input(
            winit::keyboard::Key::Named(winit::keyboard::NamedKey::Enter),
            None,
        );
        assert_eq!(app.input_mode, state::InputMode::Normal);
        assert!(
            app.status_notice
                .as_deref()
                .unwrap_or("")
                .contains("maximum 3 password attempts exceeded")
        );

        let ram_after = get_current_rss_mb().unwrap_or(0.0);
        eprintln!(
            "[Feature 5 Password Prompt RAM] before: {:.2} MB, after 3 attempts: {:.2} MB",
            ram_before, ram_after
        );

        let _ = std::fs::remove_file(&tmp);
        Ok(())
    }

    #[test]
    fn test_session_restore_and_recent_files_ini() -> Result<()> {
        let engine = PdfEngine::new()?;
        let tmp_dir = std::env::temp_dir().join("micropdf_session_test");
        let _ = std::fs::create_dir_all(&tmp_dir);
        let ini_path = tmp_dir.join("micropdf.ini");
        let _ = std::fs::remove_file(&ini_path);

        // Create 12 small test PDFs to verify Recent Files cap at 10
        let mut pdf_paths = Vec::new();
        for i in 0..12 {
            let p = tmp_dir.join(format!("recent_{i}.pdf"));
            engine.create_sample_pdf(&p, 5)?;
            pdf_paths.push(p);
        }

        let ram_before = get_current_rss_mb().unwrap_or(0.0);
        let mut app = PdfViewerApp::new(&engine, Some(pdf_paths[0].clone()))?;
        app.custom_session_ini_path = Some(ini_path.clone());
        for p in &pdf_paths[1..12] {
            app.record_recent_file(p);
        }
        assert_eq!(
            app.recent_files.len(),
            state::MAX_RECENT_FILES,
            "Recent files must be capped at 10"
        );
        let file_menu_items = app.menu_items_for_category(state::MenuCategory::File);
        assert!(file_menu_items.iter().any(|s| s.starts_with("Recent 1:")));
        assert!(file_menu_items.iter().any(|s| s.starts_with("Recent 10:")));

        // Open a second tab, set different pages and view modes, and save session to micropdf.ini
        app.navigate_to_page(3);
        app.set_view_mode(ViewMode::FitWidth);
        app.open_document_in_new_tab(pdf_paths[1].clone())?;
        app.navigate_to_page(2);
        app.set_view_mode(ViewMode::ContinuousScroll);
        app.save_session_to_ini();
        assert!(ini_path.exists(), "micropdf.ini must be written on save_session_to_ini");

        // Launch a new empty viewer instance and load the saved session -> offers to restore
        let mut app2 = PdfViewerApp::new(&engine, None)?;
        app2.custom_session_ini_path = Some(ini_path.clone());
        app2.load_session_from_ini(true);
        assert_eq!(
            app2.input_mode,
            state::InputMode::RestoreSessionPrompt { tab_count: 2 }
        );
        assert_eq!(app2.recent_files.len(), 10);

        // Press Enter to confirm restoring the session
        app2.handle_key_input(
            winit::keyboard::Key::Named(winit::keyboard::NamedKey::Enter),
            None,
        );
        assert_eq!(app2.tabs.len(), 2);
        assert_eq!(app2.active_tab, 1);
        assert_eq!(app2.view.current_page_index, 2);
        assert_eq!(app2.view.view_mode, ViewMode::ContinuousScroll);
        app2.switch_to_tab(0);
        assert_eq!(app2.view.current_page_index, 3);
        assert_eq!(app2.view.view_mode, ViewMode::FitWidth);

        // Verify fallback to OS config folder when portable path is unwritable (e.g., points to a directory)
        app2.custom_session_ini_path = Some(tmp_dir.clone()); // Writing a file over a directory fails
        app2.save_session_to_ini();
        assert!(
            app2.status_notice
                .as_deref()
                .unwrap_or("")
                .contains("OS config folder"),
            "Fallback to OS config folder must notify the user in the status bar"
        );
        let _ = std::fs::remove_file(PdfViewerApp::fallback_os_config_ini_path());

        let ram_after = get_current_rss_mb().unwrap_or(0.0);
        eprintln!(
            "[Feature 6 Session Restore + Recent Files RAM] before: {:.2} MB, after restoring 2 tabs & 10 recent files: {:.2} MB",
            ram_before, ram_after
        );

        let _ = std::fs::remove_dir_all(&tmp_dir);
        Ok(())
    }

    #[test]
    fn test_single_instance_socket_forwarding_under_200ms() -> Result<()> {
        let engine = PdfEngine::new()?;
        let tmp_dir = std::env::temp_dir().join("micropdf_single_inst_test");
        let _ = std::fs::create_dir_all(&tmp_dir);
        let lock_path = tmp_dir.join("instance.lock");
        let pdf_a = tmp_dir.join("first.pdf");
        let pdf_b = tmp_dir.join("second.pdf");
        engine.create_sample_pdf(&pdf_a, 2)?;
        engine.create_sample_pdf(&pdf_b, 4)?;

        let ram_before = get_current_rss_mb().unwrap_or(0.0);
        let mut app = PdfViewerApp::new(&engine, Some(pdf_a.clone()))?;
        app.start_single_instance_listener(Some(lock_path.clone()))?;
        assert_eq!(app.tabs.len(), 1);

        // Simulate a second process forwarding pdf_b and verify it completes in < 200 ms
        let t0 = std::time::Instant::now();
        let forwarded = try_forward_to_running_instance(&pdf_b, Some(&lock_path));
        let elapsed = t0.elapsed();
        assert!(forwarded, "Second instance must successfully forward path to primary");
        assert!(
            elapsed < std::time::Duration::from_millis(200),
            "Second instance forwarding took {:?} (must be < 200 ms)",
            elapsed
        );

        // Primary instance polls listener and opens pdf_b in Tab 2. Reads are non-blocking
        // (Phase 4) and loopback data can arrive just after the client's write returns, so
        // poll until it opens, within the same 200 ms budget.
        let t_poll = std::time::Instant::now();
        let mut opened = 0;
        while opened == 0 && t_poll.elapsed() < std::time::Duration::from_millis(200) {
            opened += app.poll_single_instance_listener();
            if opened == 0 {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
        assert_eq!(opened, 1);
        // Further polls must not open the same file again.
        for _ in 0..5 {
            assert_eq!(app.poll_single_instance_listener(), 0, "forwarded file opened twice");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.active_tab, 1);
        assert_eq!(app.total_pages(), 4);

        app.stop_single_instance_listener();
        assert!(!lock_path.exists(), "Lock file must be cleaned up on stop");

        let ram_after = get_current_rss_mb().unwrap_or(0.0);
        eprintln!(
            "[Feature 7 Single Instance RAM] before: {:.2} MB, after forwarding new tab: {:.2} MB (forward latency: {:.2?})",
            ram_before, ram_after, elapsed
        );

        let _ = std::fs::remove_dir_all(&tmp_dir);
        Ok(())
    }

    #[test]
    fn test_auto_reload_preserves_page_scroll_and_respects_unsaved_edits() -> Result<()> {
        let engine = PdfEngine::new()?;
        let tmp = std::env::temp_dir().join("test_auto_reload.pdf");
        engine.create_sample_pdf(&tmp, 3)?;

        let ram_before = get_current_rss_mb().unwrap_or(0.0);
        let mut app = PdfViewerApp::new(&engine, Some(tmp.clone()))?;
        app.navigate_to_page(2);
        app.view.scroll_y = 145.5;
        assert_eq!(app.total_pages(), 3);
        assert!(!app.history.has_unsaved_edits);

        // Simulate external modification on disk (e.g. LaTeX recompile producing 6 pages)
        std::thread::sleep(std::time::Duration::from_millis(20));
        engine.create_sample_pdf(&tmp, 6)?;
        // Force stored mtime 2 seconds in the past so filesystem mtime granularity never flakes
        app.history.last_file_mtime = Some(
            std::time::SystemTime::now() - std::time::Duration::from_secs(2),
        );

        // 1. While unfocused, poll_auto_reload_if_due must not reload
        app.window_focused = false;
        app.last_mtime_poll = std::time::Instant::now() - std::time::Duration::from_secs(2);
        app.poll_auto_reload_if_due();
        assert_eq!(app.total_pages(), 3, "Must not poll/reload while window is unfocused");

        // 2. When focused and no unsaved edits, reloads and preserves page & scroll_y
        //    v1.2.1: a stale pre-reload snapshot must not survive (Ctrl+Z would revert the change)
        app.history.undo_stack.push_back(state::UndoSnapshot {
            pdf_bytes: Some(b"stale snapshot".to_vec()),
            bookmarks: Vec::new(),
            bw_pages: std::collections::HashSet::new(),
            roman_end: 0,
            skip_pages: 0,
            redacted: false,
            generation: 0,
            delta: None,
        });
        app.window_focused = true;
        app.poll_auto_reload_if_due();
        assert!(app.history.undo_stack.is_empty(), "undo history must be cleared on auto-reload");
        assert_eq!(app.total_pages(), 6, "Must auto-reload updated 6-page PDF from disk");
        assert_eq!(app.view.current_page_index, 2, "Must preserve current_page_index");
        assert!((app.view.scroll_y - 145.5).abs() < 0.01, "Must preserve scroll_y");
        assert!(
            app.status_notice
                .as_deref()
                .unwrap_or("")
                .contains("Auto-reloaded")
        );

        // 3. Make an unsaved edit (insert blank page -> 7 pages), then modify disk file (to 4 pages):
        // must NOT reload and must show status-bar notice about unsaved edits
        app.insert_blank_page_after_current();
        assert_eq!(app.total_pages(), 7);
        assert!(app.history.has_unsaved_edits);

        engine.create_sample_pdf(&tmp, 4)?;
        app.history.last_file_mtime = Some(
            std::time::SystemTime::now() - std::time::Duration::from_secs(2),
        );
        app.last_mtime_poll = std::time::Instant::now() - std::time::Duration::from_secs(2);
        app.poll_auto_reload_if_due();
        assert_eq!(
            app.total_pages(),
            7,
            "Must NOT overwrite unsaved in-memory edits on disk change"
        );
        assert!(
            app.status_notice
                .as_deref()
                .unwrap_or("")
                .contains("unsaved edits")
        );

        let ram_after = get_current_rss_mb().unwrap_or(0.0);
        eprintln!(
            "[Feature 8 Auto-Reload RAM] before: {:.2} MB, after auto-reload & unsaved check: {:.2} MB",
            ram_before, ram_after
        );

        let _ = std::fs::remove_file(&tmp);
        Ok(())
    }

    #[test]
    fn test_fullscreen_and_presentation_mode() -> Result<()> {
        let engine = PdfEngine::new()?;
        let tmp = std::env::temp_dir().join("test_fullscreen_presentation.pdf");
        engine.create_sample_pdf(&tmp, 5)?;

        let mut app = PdfViewerApp::new(&engine, Some(tmp.clone()))?;
        app.ui_skin = super::theme::UiSkin::Distinct;
        app.show_bookmarks = true;
        app.set_view_mode(ViewMode::ContinuousScroll);
        app.view.zoom_level = 1.75;
        app.view.scroll_y = 140.0;
        app.view.pan_x = 30.0;

        let ram_before = get_current_rss_mb().unwrap_or(0.0);

        // 1. Toggle Fullscreen (F11): hides top menu bar, tab bar, status bar, and bookmark sidebar
        assert_eq!(app.menu_bar_height_px(1.0), state::MENU_BAR_HEIGHT_LOGICAL);
        assert_eq!(app.tab_bar_height_px(1.0), state::TAB_BAR_HEIGHT_LOGICAL);
        assert_eq!(app.status_bar_height_px(1.0), state::STATUS_BAR_HEIGHT_LOGICAL);
        assert!(app.sidebar_width_px(1.0) > 0);

        app.handle_key_input(
            winit::keyboard::Key::Named(winit::keyboard::NamedKey::F11),
            None,
        );
        assert!(app.is_fullscreen);
        assert!(!app.is_presentation);
        assert_eq!(app.menu_bar_height_px(1.0), 0);
        assert_eq!(app.tab_bar_height_px(1.0), 0);
        assert_eq!(app.status_bar_height_px(1.0), 0);
        assert_eq!(app.sidebar_width_px(1.0), 0);

        // F11 again exits fullscreen
        app.handle_key_input(
            winit::keyboard::Key::Named(winit::keyboard::NamedKey::F11),
            None,
        );
        assert!(!app.is_fullscreen);
        assert_eq!(app.menu_bar_height_px(1.0), state::MENU_BAR_HEIGHT_LOGICAL);

        // 2. Enter Presentation Mode (F5): forces FitPage, zoom 1.0, hides all bars, renders full screen
        app.handle_key_input(
            winit::keyboard::Key::Named(winit::keyboard::NamedKey::F5),
            None,
        );
        assert!(app.is_presentation);
        assert!(app.is_fullscreen);
        assert_eq!(app.view.view_mode, ViewMode::FitPage);
        assert!((app.view.zoom_level - 1.0).abs() < 1e-4);
        assert_eq!(app.menu_bar_height_px(1.0), 0);
        assert_eq!(app.status_bar_height_px(1.0), 0);

        app.ensure_current_page_rendered(1920, 1080, 0, 0, 0)?;
        assert!(app.cached_page.is_some());

        // Arrows advance / step back pages in Presentation Mode
        assert_eq!(app.view.current_page_index, 0);
        app.handle_key_input(
            winit::keyboard::Key::Named(winit::keyboard::NamedKey::ArrowRight),
            None,
        );
        assert_eq!(app.view.current_page_index, 1);

        // Esc exits Presentation Mode and restores previous view mode, zoom, scroll, and pan
        app.handle_key_input(
            winit::keyboard::Key::Named(winit::keyboard::NamedKey::Escape),
            None,
        );
        assert!(!app.is_presentation);
        assert!(!app.is_fullscreen);
        assert_eq!(app.view.view_mode, ViewMode::ContinuousScroll);
        assert!((app.view.zoom_level - 1.75).abs() < 1e-4);
        assert!((app.view.scroll_y - 140.0).abs() < 1e-4);
        assert!((app.view.pan_x - 30.0).abs() < 1e-4);

        let ram_after = get_current_rss_mb().unwrap_or(0.0);
        eprintln!(
            "[Feature 9 Fullscreen/Presentation RAM] before: {:.2} MB, after F11/F5/Esc cycle: {:.2} MB",
            ram_before, ram_after
        );

        let _ = std::fs::remove_file(&tmp);
        Ok(())
    }

    #[test]
    fn test_incremental_search_time_sliced_and_esc_cancel() -> Result<()> {
        let engine = PdfEngine::new()?;
        let tmp = std::env::temp_dir().join("test_incremental_search.pdf");
        engine.create_sample_pdf(&tmp, 12)?;

        let mut app = PdfViewerApp::new(&engine, Some(tmp.clone()))?;
        let ram_before = get_current_rss_mb().unwrap_or(0.0);

        // 1. Simulate time-sliced incremental search (3 pages per frame slice)
        let query = "Page";
        let q_chars: Vec<char> = query.chars().flat_map(|c| c.to_lowercase()).collect();
        app.search.query = query.to_string();
        app.search.matches.clear();
        app.search.current_match = 0;
        app.search.incremental = Some(state::IncrementalSearchState {
            query: query.to_string(),
            q_chars: q_chars.clone(),
            case_sensitive: false,
            whole_word: false,
            next_page: 0,
            total_pages: 12,
            origin_page: 0,
            jumped_to_first: false,
        });

        let still_running =
            app.step_incremental_search_with_limit(std::time::Duration::from_secs(1), 3);
        assert!(still_running, "Should still be searching after 3 of 12 pages");
        assert_eq!(
            app.search.incremental.as_ref().map(|s| s.next_page),
            Some(3)
        );
        assert!(
            app.status_notice
                .as_deref()
                .unwrap_or("")
                .contains("Searching 'Page' (Page 3/12"),
            "Status bar must show incremental search progress"
        );
        let matches_after_3_pages = app.search.matches.len();
        assert!(matches_after_3_pages >= 3);

        // 2. Pressing Esc cancels the in-progress search while preserving matches found so far
        app.handle_key_input(
            winit::keyboard::Key::Named(winit::keyboard::NamedKey::Escape),
            None,
        );
        assert!(
            app.search.incremental.is_none(),
            "Esc must cancel active incremental search"
        );
        assert!(
            app.status_notice
                .as_deref()
                .unwrap_or("")
                .contains("Search cancelled at Page 3/12")
        );
        assert_eq!(app.search.matches.len(), matches_after_3_pages);

        // 3. Full search completes across slices and finds all 12 pages without caching per-page text
        app.execute_text_search("Page");
        while app.search.incremental.is_some() {
            app.step_incremental_search(std::time::Duration::from_millis(8));
        }
        assert_eq!(app.search.matches.len(), matches_after_3_pages * 4);
        assert!(
            app.cached_char_boxes.is_none(),
            "Incremental search must never populate or retain per-page character caches"
        );

        let ram_after = get_current_rss_mb().unwrap_or(0.0);
        eprintln!(
            "[Feature 10 Incremental Search RAM] before: {:.2} MB, after 12-page incremental search: {:.2} MB (matches: {})",
            ram_before,
            ram_after,
            app.search.matches.len()
        );

        let _ = std::fs::remove_file(&tmp);
        Ok(())
    }

    /// Cache caps hold while scrolling, zooming and browsing the grid. (v1.2.1: RSS figures were
    /// removed from this test: inside a shared test process they mostly measure other tests.
    /// Real RAM is measured by `ram_realistic_measurement` below, in its own process.)
    #[test]
    fn test_phase4_cache_caps_hold() -> Result<()> {
        let engine = PdfEngine::new()?;
        let path = std::env::temp_dir().join("micropdf_cache_caps.pdf");
        PdfEngine::write_atomic(&path, &build_text_pdf(60)?)?;
        let (vw, vh, sw, th, sb) = (1024u32, 768u32, 0u32, 52u32, 22u32);
        let mut app = PdfViewerApp::new(&engine, Some(path.clone()))?;
        app.ensure_current_page_rendered(vw, vh, sw, th, sb)?;
        app.set_view_mode(ViewMode::ContinuousScroll);
        for step in 0..50u16 {
            app.view.current_page_index = step;
            app.view.scroll_y = 120.0;
            app.ensure_current_page_rendered(vw, vh, sw, th, sb)?;
            assert!(app.continuous_page_cache.len() <= 5);
        }
        app.set_view_mode(ViewMode::FitPage);
        app.set_zoom_around_cursor(4.0, 512.0, 384.0);
        for k in 0..8 {
            app.view.pan_x = k as f32 * 320.0;
            app.view.scroll_y = k as f32 * 280.0;
            app.ensure_current_page_rendered(vw, vh, sw, th, sb)?;
            assert!(app.tile_cache.len() <= state::MAX_TILE_CACHE_ENTRIES);
        }
        app.reset_zoom();
        app.set_view_mode(ViewMode::ThumbnailGrid);
        let mut gs = 0.0f32;
        while gs < 20_000.0 {
            app.grid.scroll_y = gs;
            app.update_visible_thumbnails(vw, vh, sw, th, sb);
            assert!(app.grid.thumbnail_cache.len() <= state::MAX_THUMB_CACHE_ENTRIES);
            gs += 600.0;
        }
        let _ = std::fs::remove_file(&path);
        Ok(())
    }

    #[test]
    fn test_phase1_optimize_menu_step_and_cancel() -> Result<()> {
        let engine = PdfEngine::new()?;
        let dir = std::env::temp_dir().join("micropdf_phase1_opt_menu");
        let _ = std::fs::create_dir_all(&dir);
        let src_path = dir.join("scan_doc.pdf");
        let opt_path = dir.join("scan_doc_optimized.pdf");
        let _ = std::fs::remove_file(&src_path);
        let _ = std::fs::remove_file(&opt_path);

        let scan_bytes = build_scan_pdf(3)?;
        PdfEngine::write_atomic(&src_path, &scan_bytes)?;

        let mut app = PdfViewerApp::new(&engine, Some(src_path.clone()))?;
        app.ui_skin = super::theme::UiSkin::Classic;
        app.ensure_current_page_rendered(1024, 768, 0, 52, 22)?;

        // 1. Open Tools -> Optimize...
        let opt_idx = state::MenuCategory::Tools
            .items()
            .iter()
            .position(|&s| s.starts_with("Optimize..."))
            .expect("Optimize... must exist in Tools menu");
        app.execute_menu_item(state::MenuCategory::Tools, opt_idx);
        assert_eq!(
            app.input_mode,
            state::InputMode::OptimizePrompt {
                preset: crate::optimize::OptimizePreset::Balanced,
                mode: crate::optimize::ColorMode::Color,
                clean_scans: true,
                scan_mode: crate::optimize::ScanOptimizeMode::AutoMrc,
                grain_despeckle: 2,
                strip_font_hinting: true,
                previewing: false,
            }
        );
        let prompt0 = app.format_active_prompt_text().unwrap();
        assert!(prompt0.contains("Balanced(200dpi)"));
        assert!(prompt0.contains("Color"));
        assert!(prompt0.contains("Clean:ON"));

        // 2. Toggle preset ('1' -> Smaller), colour mode ('b' -> B/W), clean scans ('s' -> OFF)
        app.handle_key_input(winit::keyboard::Key::Character("1".into()), Some("1"));
        app.handle_key_input(winit::keyboard::Key::Character("b".into()), Some("b"));
        app.handle_key_input(winit::keyboard::Key::Character("s".into()), Some("s"));
        let prompt_bw = app.format_active_prompt_text().unwrap();
        assert!(prompt_bw.contains("Smaller(150dpi)"));
        assert!(
            prompt_bw.contains("signatures will look jagged"),
            "B/W mode must show 'signatures will look jagged' warning, got: {prompt_bw}"
        );
        assert!(prompt_bw.contains("Clean:OFF"));

        // 3. Toggle Preview current page ('p' -> ON, then 'p' -> OFF)
        app.handle_key_input(winit::keyboard::Key::Character("p".into()), Some("p"));
        assert!(app.format_active_prompt_text().unwrap().contains("[P]Preview:ON"));
        assert!(app.cached_page.is_some());
        app.handle_key_input(winit::keyboard::Key::Character("p".into()), Some("p"));
        assert!(!app.format_active_prompt_text().unwrap().contains("[P]Preview:ON"));

        // 4. Switch back to Balanced + Color + Clean:ON, press Enter -> starts OptimizeJob
        app.handle_key_input(winit::keyboard::Key::Character("2".into()), Some("2"));
        app.handle_key_input(winit::keyboard::Key::Character("c".into()), Some("c"));
        app.handle_key_input(winit::keyboard::Key::Character("s".into()), Some("s"));
        app.handle_key_input(
            winit::keyboard::Key::Named(winit::keyboard::NamedKey::Enter),
            None,
        );
        assert_eq!(app.input_mode, state::InputMode::Normal);
        assert!(app.optimize_job.is_some(), "Enter must start an active OptimizeJob");
        assert!(
            app.status_notice
                .as_deref()
                .unwrap_or("")
                .contains("Optimizing image 0 / 3")
        );

        // Step once (1 of 3 images) and verify progress string "Optimizing image 1 / 3"
        assert!(app.step_optimize_job(), "Should still have 2 images remaining");
        assert!(
            app.status_notice
                .as_deref()
                .unwrap_or("")
                .contains("Optimizing image 1 / 3"),
            "got status: {:?}",
            app.status_notice
        );

        // Press Esc to cancel -> job is dropped and nothing is written
        app.handle_key_input(
            winit::keyboard::Key::Named(winit::keyboard::NamedKey::Escape),
            None,
        );
        assert!(app.optimize_job.is_none(), "Esc must drop the active OptimizeJob");
        assert!(!opt_path.exists(), "Cancelled OptimizeJob must write nothing");

        // 5. Re-open Tools -> Optimize... and run all steps to completion
        app.execute_menu_item(state::MenuCategory::Tools, opt_idx);
        app.handle_key_input(
            winit::keyboard::Key::Named(winit::keyboard::NamedKey::Enter),
            None,
        );
        let mut steps = 0usize;
        while app.optimize_job.is_some() {
            app.step_optimize_job();
            steps += 1;
        }
        assert_eq!(steps, 3, "Must execute exactly 1 step per image");
        assert!(opt_path.exists(), "Finished OptimizeJob must write <name>_optimized.pdf");
        assert_eq!(
            std::fs::read(&src_path)?,
            scan_bytes,
            "Original PDF on disk must never be modified"
        );
        let done_msg = app.status_notice.as_deref().unwrap_or("");
        assert!(
            done_msg.contains("Optimized") && done_msg.contains("->") && done_msg.contains("scan_doc_optimized.pdf"),
            "Completion notice must show before/after sizes and output filename, got: {done_msg}"
        );

        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    /// `n`-page text PDF whose page `i` reads "`label` page `i`". Each content stream carries
    /// about 16 KB of comment padding, so PDFium's read-ahead cannot already hold the bytes of
    /// pages far from the one viewed at open.
    fn build_labeled_padded_pdf(n: u32, label: &str) -> Result<Vec<u8>> {
        use lopdf::dictionary;
        let mut ldoc = lopdf::Document::with_version("1.5");
        let pages_id = ldoc.new_object_id();
        let font_id = ldoc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        });
        let resources_id = ldoc.add_object(dictionary! { "Font" => dictionary! { "F1" => font_id } });
        let padding = format!("% {}\n", "x".repeat(16 * 1024));
        let mut kids = Vec::new();
        for i in 1..=n {
            let content = format!("{padding}BT /F1 14 Tf 72 720 Td ({label} page {i}) Tj ET\n{padding}");
            let content_id = ldoc.add_object(lopdf::Stream::new(dictionary! {}, content.into_bytes()));
            kids.push(
                ldoc.add_object(dictionary! {
                    "Type" => "Page", "Parent" => pages_id,
                    "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                    "Resources" => resources_id, "Contents" => content_id,
                })
                .into(),
            );
        }
        ldoc.objects.insert(
            pages_id,
            lopdf::Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => n as i64 }),
        );
        let catalog_id = ldoc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        ldoc.trailer.set("Root", catalog_id);
        let mut out = Vec::new();
        ldoc.save_to(&mut out)?;
        Ok(out)
    }

    /// Extracted text of page `idx` in the active document, trimmed.
    fn active_page_text(app: &PdfViewerApp, idx: u16) -> Result<String> {
        let doc = app.doc.as_ref().context("no document")?;
        let page = doc.pages().get(idx)?;
        Ok(page.text()?.all().trim().to_string())
    }

    /// Navigates to `idx` and renders it the way a frame does, recording any error in the
    /// status bar. Returns whether the page bitmap was produced.
    fn render_page_like_frame(app: &mut PdfViewerApp, idx: u16) -> bool {
        app.navigate_to_page(idx);
        app.render_page_view_or_notice(1024, 768, 0, 52, 22)
    }

    /// (a) Saving over the open file (atomic temp + rename), then rendering pages never viewed
    /// before the save: they must show the saved content (the app reloads after a save), and a
    /// second document opened on the old file must keep showing the old content.
    #[test]
    fn test_streaming_save_over_open_file_then_render_unviewed_pages() -> Result<()> {
        let engine = PdfEngine::new()?;
        let dir = std::env::temp_dir().join("micropdf_stream_save_over_open");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("doc.pdf");
        std::fs::write(&path, build_labeled_padded_pdf(20, "Alpha")?)?;

        let mut app = PdfViewerApp::new(&engine, Some(path.clone()))?;
        assert!(render_page_like_frame(&mut app, 0));
        // A second handle on the same file, like another tab, with no page ever loaded.
        let other = engine.load_pdf_safe(&path)?;

        // Unsaved edit: blank page after page 1, so the saved file differs from the old one.
        app.insert_blank_page_after_current();
        assert_eq!(app.total_pages(), 21);
        app.save_active_doc_to(path.clone());
        assert!(!app.history.has_unsaved_edits, "save failed: {:?}", app.status_notice);
        assert!(
            !PdfEngine::save_temp_path(&path).exists(),
            "atomic save must not leave its temp file behind"
        );

        // Saved content: page 2 is the blank page, so old page i is now at index i.
        assert_eq!(app.total_pages(), 21);
        for idx in 10..21u16 {
            assert!(
                render_page_like_frame(&mut app, idx),
                "page {} failed after save: {:?}",
                idx + 1,
                app.status_notice
            );
            assert_eq!(active_page_text(&app, idx)?, format!("Alpha page {idx}"));
        }

        // The other handle still reads the replaced file's old bytes: old content, not garbage.
        for idx in 10..20u16 {
            let text = other.pages().get(idx)?.text()?.all();
            assert_eq!(text.trim(), format!("Alpha page {}", idx + 1));
        }

        drop(other);
        drop(app);
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    /// (b) Another process overwrites the open file in place (truncate + write, as
    /// `cp other.pdf open.pdf` does). Unviewed pages must render the old content or fail with
    /// a status-bar error, never show the new file's bytes at the old offsets, and auto-reload
    /// must then pick up the new file. Covers a shorter, a same-size (identical layout, so old
    /// offsets land on valid objects of the new file) and a longer replacement.
    #[test]
    fn test_streaming_open_file_overwritten_in_place() -> Result<()> {
        for new_pages in [7u32, 20, 30] {
            overwrite_in_place_case(new_pages)?;
        }
        Ok(())
    }

    fn overwrite_in_place_case(new_pages: u32) -> Result<()> {
        let engine = PdfEngine::new()?;
        let dir = std::env::temp_dir().join(format!("micropdf_stream_overwrite_{new_pages}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("doc.pdf");
        std::fs::write(&path, build_labeled_padded_pdf(20, "Alpha")?)?;

        let mut app = PdfViewerApp::new(&engine, Some(path.clone()))?;
        assert!(render_page_like_frame(&mut app, 0));

        // In place: same inode, truncated, then rewritten with a different PDF.
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().write(true).truncate(true).open(&path)?;
            f.write_all(&build_labeled_padded_pdf(new_pages, "Bravo")?)?;
            f.sync_all()?;
        }

        let mut failed = 0;
        for idx in 10..20u16 {
            let rendered = render_page_like_frame(&mut app, idx);
            if !rendered {
                failed += 1;
                let notice = app.status_notice.clone().unwrap_or_default();
                assert!(
                    notice.contains(&format!("Cannot render page {}", idx + 1)),
                    "a failed render must say so in the status bar, got: {notice:?}"
                );
            }
            match active_page_text(&app, idx) {
                Ok(text) => assert_eq!(
                    text,
                    format!("Alpha page {}", idx + 1),
                    "[{new_pages}-page replacement] page {} shows bytes of the new file",
                    idx + 1
                ),
                Err(_) => assert!(!rendered, "page {} rendered but its text is unreadable", idx + 1),
            }
        }
        assert!(
            failed > 0,
            "[{new_pages}-page replacement] reads after the overwrite must be refused"
        );

        // Auto-reload picks up the new file.
        app.history.last_file_mtime = Some(std::time::SystemTime::now() - std::time::Duration::from_secs(2));
        app.window_focused = true;
        app.last_mtime_poll = std::time::Instant::now() - std::time::Duration::from_secs(2);
        app.poll_auto_reload_if_due();
        assert_eq!(app.total_pages(), new_pages as u16, "auto-reload must load the new file");
        for idx in [0u16, new_pages as u16 - 1] {
            assert!(render_page_like_frame(&mut app, idx), "{:?}", app.status_notice);
            assert_eq!(active_page_text(&app, idx)?, format!("Bravo page {}", idx + 1));
        }

        drop(app);
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    /// (c) The open file is deleted. Nothing may crash. An open handle keeps a deleted file's
    /// data readable (POSIX unlink; Windows FILE_SHARE_DELETE), so unviewed pages render the
    /// original content; a page that cannot be read reports an error in the status bar.
    #[test]
    fn test_streaming_open_file_deleted() -> Result<()> {
        let engine = PdfEngine::new()?;
        let dir = std::env::temp_dir().join("micropdf_stream_deleted");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("doc.pdf");
        std::fs::write(&path, build_labeled_padded_pdf(20, "Alpha")?)?;

        let mut app = PdfViewerApp::new(&engine, Some(path.clone()))?;
        assert!(render_page_like_frame(&mut app, 0));
        std::fs::remove_file(&path)?;
        assert!(!path.exists());

        for idx in 10..20u16 {
            let rendered = render_page_like_frame(&mut app, idx);
            if rendered {
                assert_eq!(active_page_text(&app, idx)?, format!("Alpha page {}", idx + 1));
            } else {
                let notice = app.status_notice.clone().unwrap_or_default();
                assert!(notice.contains(&format!("Cannot render page {}", idx + 1)), "{notice:?}");
            }
            #[cfg(unix)]
            assert!(rendered, "an unlinked file stays readable through the open handle");
        }

        // Auto-reload must leave the open document alone while the file is missing.
        app.history.last_file_mtime = Some(std::time::SystemTime::now() - std::time::Duration::from_secs(2));
        app.window_focused = true;
        app.last_mtime_poll = std::time::Instant::now() - std::time::Duration::from_secs(2);
        app.poll_auto_reload_if_due();
        assert_eq!(app.total_pages(), 20);

        drop(app);
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    /// Simulates FAT32/exFAT (and Windows without POSIX rename): replacing a file fails while
    /// this process still has it open.
    fn rename_refusing_open_target(from: &Path, to: &Path) -> std::io::Result<()> {
        if crate::engine::open_file_registry::is_open(to) {
            return Err(std::io::Error::other("simulated: the file is in use"));
        }
        std::fs::rename(from, to)
    }

    fn rename_always_failing(_: &Path, _: &Path) -> std::io::Result<()> {
        Err(std::io::Error::other("simulated: access denied"))
    }

    fn pdf_page_count(path: &Path, engine: &PdfEngine) -> Result<u16> {
        Ok(engine.load_pdf_from_bytes_safe(std::fs::read(path)?)?.pages().len())
    }

    /// Rename refused while the file is open: the save closes the app's handles on that file
    /// (the active tab and a clean second tab on the same file), renames, and reopens them.
    #[test]
    fn test_save_over_open_file_when_fs_refuses_replacing_open_files() -> Result<()> {
        let engine = PdfEngine::new()?;
        let dir = std::env::temp_dir().join("micropdf_save_refuse_open");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("doc.pdf");
        std::fs::write(&path, build_labeled_padded_pdf(20, "Alpha")?)?;

        let mut app = PdfViewerApp::new(&engine, Some(path.clone()))?;
        app.open_document_in_new_tab(path.clone())?;
        assert_eq!((app.tabs.len(), app.active_tab), (2, 1));
        assert!(crate::engine::open_file_registry::is_open(&path));
        app.rename_for_save = rename_refusing_open_target;

        assert!(render_page_like_frame(&mut app, 0));
        app.insert_blank_page_after_current();
        app.save_active_doc_to(path.clone());

        assert!(!app.history.has_unsaved_edits, "save failed: {:?}", app.status_notice);
        assert!(app.status_notice.as_deref().unwrap_or("").starts_with("Saved PDF"));
        assert!(!PdfEngine::save_temp_path(&path).exists(), "temp file must be renamed away");
        assert_eq!(pdf_page_count(&path, &engine)?, 21, "the file on disk is the saved version");

        // Active tab reopened from the saved file: unviewed pages render the saved content.
        assert_eq!(app.total_pages(), 21);
        for idx in [10u16, 20] {
            assert!(render_page_like_frame(&mut app, idx), "{:?}", app.status_notice);
            assert_eq!(active_page_text(&app, idx)?, format!("Alpha page {idx}"));
        }
        // The other tab on the same file was reopened too.
        app.switch_to_tab(0);
        assert_eq!(app.total_pages(), 21);
        assert!(render_page_like_frame(&mut app, 15), "{:?}", app.status_notice);

        drop(app);
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    /// Rename keeps failing: the original is untouched, the saved copy stays next to it, the
    /// status bar names it, and the tab keeps working (from the copy) with its edits unsaved.
    /// A later save that can rename then succeeds normally.
    #[test]
    fn test_save_when_replace_keeps_failing_keeps_original_and_copy() -> Result<()> {
        let engine = PdfEngine::new()?;
        let dir = std::env::temp_dir().join("micropdf_save_rename_fails");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("doc.pdf");
        let original = build_labeled_padded_pdf(20, "Alpha")?;
        std::fs::write(&path, &original)?;

        let mut app = PdfViewerApp::new(&engine, Some(path.clone()))?;
        app.rename_for_save = rename_always_failing;
        assert!(render_page_like_frame(&mut app, 0));
        app.insert_blank_page_after_current();
        app.save_active_doc_to(path.clone());

        assert_eq!(std::fs::read(&path)?, original, "original must be byte-for-byte unchanged");
        let temp = std::fs::read_dir(&dir)?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .find(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.contains(".micropdf-save-") && n.ends_with(".pdf"))
            })
            .expect("the saved copy must stay next to the original");
        assert!(temp.exists(), "the saved copy must stay next to the original");
        assert_eq!(pdf_page_count(&temp, &engine)?, 21);
        let notice = app.status_notice.clone().unwrap_or_default();
        assert!(notice.contains("original is unchanged"), "{notice}");
        assert!(notice.contains(&temp.display().to_string()), "must name the copy: {notice}");
        assert!(notice.contains("simulated: access denied"), "{notice}");
        assert!(app.history.has_unsaved_edits, "the edits did not reach the file");
        assert_eq!(app.file_path, path, "the tab still belongs to the original file");

        // The tab keeps the edits and can render pages it never showed.
        assert_eq!(app.total_pages(), 21);
        assert!(render_page_like_frame(&mut app, 18), "{:?}", app.status_notice);
        assert_eq!(active_page_text(&app, 18)?, "Alpha page 18");

        // Next save on a file system that allows the rename.
        app.rename_for_save = |from, to| std::fs::rename(from, to);
        app.save_active_doc_to(path.clone());
        assert!(!app.history.has_unsaved_edits, "{:?}", app.status_notice);
        let remaining_temps: Vec<_> = std::fs::read_dir(&dir)?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.contains(".micropdf-save-") && n.ends_with(".pdf"))
            })
            .collect();
        assert_eq!(
            remaining_temps,
            vec![temp],
            "successful save must rename its own unique temp away without unlinking prior failed copies"
        );
        assert_eq!(pdf_page_count(&path, &engine)?, 21);
        assert!(render_page_like_frame(&mut app, 20), "{:?}", app.status_notice);

        drop(app);
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    /// A second tab on the same file with unsaved edits of its own is never closed to make the
    /// rename work; the save then fails safely and that tab keeps its edits.
    #[test]
    fn test_save_never_drops_another_tabs_unsaved_edits() -> Result<()> {
        let engine = PdfEngine::new()?;
        let dir = std::env::temp_dir().join("micropdf_save_dirty_tab");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("doc.pdf");
        let original = build_labeled_padded_pdf(20, "Alpha")?;
        std::fs::write(&path, &original)?;

        let mut app = PdfViewerApp::new(&engine, Some(path.clone()))?;
        app.insert_blank_page_after_current(); // tab 0: 21 pages, unsaved
        app.open_document_in_new_tab(path.clone())?;
        app.delete_current_page(); // tab 1: 19 pages, unsaved
        assert_eq!(app.total_pages(), 19);
        app.rename_for_save = rename_refusing_open_target;
        app.save_active_doc_to(path.clone());

        assert_eq!(std::fs::read(&path)?, original);
        let has_saved_temp = std::fs::read_dir(&dir)?
            .filter_map(|e| e.ok())
            .any(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                n.contains(".micropdf-save-") && n.ends_with(".pdf")
            });
        assert!(has_saved_temp, "unique saved temp copy must remain on disk after failed rename");
        assert!(app.history.has_unsaved_edits);
        assert_eq!(app.total_pages(), 19);
        app.switch_to_tab(0);
        assert!(app.history.has_unsaved_edits, "the other tab's edits must survive");
        assert_eq!(app.total_pages(), 21);

        drop(app);
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    /// `write_atomic` never falls back to rewriting the target in place.
    #[test]
    fn test_write_atomic_failed_rename_leaves_target_and_no_temp() -> Result<()> {
        let dir = std::env::temp_dir().join("micropdf_write_atomic_fail");
        let _ = std::fs::remove_dir_all(&dir);
        // A non-empty directory cannot be replaced by a file on any platform.
        let target = dir.join("busy.pdf");
        std::fs::create_dir_all(&target)?;
        std::fs::write(target.join("keep.txt"), b"keep")?;
        assert!(PdfEngine::write_atomic(&target, b"%PDF-1.4 new").is_err());
        assert_eq!(std::fs::read(target.join("keep.txt"))?, b"keep");
        assert!(!PdfEngine::save_temp_path(&target).exists(), "temp must be removed");
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    fn lock_port_and_token(lock: &Path) -> (u16, String) {
        let s = std::fs::read_to_string(lock).unwrap();
        let mut parts = s.trim().split('|');
        let port = parts.next().unwrap().parse().unwrap();
        let token = parts.next().unwrap().to_string();
        (port, token)
    }

    fn send_ipc_line(port: u16, line: &str) {
        use std::io::Write;
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(line.as_bytes()).unwrap();
        let _ = s.shutdown(std::net::Shutdown::Both);
    }

    #[test]
    fn test_single_instance_token_is_random() -> Result<()> {
        let engine = PdfEngine::new()?;
        let dir = std::env::temp_dir().join("micropdf_si_token");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let (lock_a, lock_b) = (dir.join("a.lock"), dir.join("b.lock"));
        let mut a = PdfViewerApp::new(&engine, None)?;
        let mut b = PdfViewerApp::new(&engine, None)?;
        a.start_single_instance_listener(Some(lock_a.clone()))?;
        b.start_single_instance_listener(Some(lock_b.clone()))?;
        let (_, ta) = lock_port_and_token(&lock_a);
        let (_, tb) = lock_port_and_token(&lock_b);
        for t in [&ta, &tb] {
            assert_eq!(t.len(), 32, "16 random bytes as hex: {t}");
            assert!(t.chars().all(|c| c.is_ascii_hexdigit()));
        }
        assert_ne!(ta, tb);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&lock_a)?.permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "lock file holds the token: owner-only");
        }
        a.stop_single_instance_listener();
        b.stop_single_instance_listener();
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn test_single_instance_opens_only_existing_pdfs_with_the_token() -> Result<()> {
        let engine = PdfEngine::new()?;
        let dir = std::env::temp_dir().join("micropdf_si_accept");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let lock = dir.join("i.lock");
        let pdf = dir.join("ok.PDF");
        engine.create_sample_pdf(&pdf, 2)?;
        let txt = dir.join("notes.txt");
        std::fs::write(&txt, b"hello")?;
        let fake_pdf_dir = dir.join("folder.pdf");
        std::fs::create_dir_all(&fake_pdf_dir)?;

        let mut app = PdfViewerApp::new(&engine, None)?;
        app.start_single_instance_listener(Some(lock.clone()))?;
        let (port, token) = lock_port_and_token(&lock);
        let send = |line: String| send_ipc_line(port, &line);

        send(format!("wrong{}|{}\n", &token[5..], pdf.display()));
        send(format!("{token}|{}\n", txt.display()));
        send(format!("{token}|{}\n", dir.join("missing.pdf").display()));
        send(format!("{token}|{}\n", fake_pdf_dir.display()));
        send(format!("{token}|\n"));
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(app.poll_single_instance_listener(), 0);
        assert!(app.doc.is_none());

        send(format!("{token}|{}\n", pdf.display()));
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(app.poll_single_instance_listener(), 1, "{:?}", app.status_notice);
        assert_eq!(app.total_pages(), 2);

        app.stop_single_instance_listener();
        drop(app);
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    /// Phase 4: one local client that connects and sends nothing must not make any single poll
    /// take more than a few milliseconds (the old blocking read waited 50 ms per connection),
    /// and it is dropped after one frame.
    #[test]
    fn test_single_instance_silent_client_does_not_stall_a_poll() -> Result<()> {
        let engine = PdfEngine::new()?;
        let dir = std::env::temp_dir().join("micropdf_si_silent");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let lock = dir.join("i.lock");
        let mut app = PdfViewerApp::new(&engine, None)?;
        app.start_single_instance_listener(Some(lock.clone()))?;
        let (port, _) = lock_port_and_token(&lock);

        let silent = std::net::TcpStream::connect(("127.0.0.1", port))?;
        std::thread::sleep(std::time::Duration::from_millis(10)); // surely in the accept queue

        let t0 = std::time::Instant::now();
        assert_eq!(app.poll_single_instance_listener(), 0);
        let first = t0.elapsed();
        assert_eq!(app.pending_ipc.len(), 1, "accepted and waiting, not read with a block");
        assert!(first < std::time::Duration::from_millis(5), "poll took {first:?}");

        std::thread::sleep(state::IPC_FRAME + std::time::Duration::from_millis(2));
        let t1 = std::time::Instant::now();
        assert_eq!(app.poll_single_instance_listener(), 0);
        let second = t1.elapsed();
        assert!(second < std::time::Duration::from_millis(5), "poll took {second:?}");
        assert!(app.pending_ipc.is_empty(), "silent for a frame: dropped");

        drop(silent);
        app.stop_single_instance_listener();
        drop(app);
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    /// Silent, slow and flooding local connections never block a poll, are dropped after one
    /// frame (or when too long), and a normal forward still works afterwards.
    #[test]
    fn test_single_instance_slow_or_silent_clients_never_block() -> Result<()> {
        use std::io::Write;
        let engine = PdfEngine::new()?;
        let dir = std::env::temp_dir().join("micropdf_si_slow");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let lock = dir.join("i.lock");
        let pdf = dir.join("doc.pdf");
        engine.create_sample_pdf(&pdf, 3)?;

        let mut app = PdfViewerApp::new(&engine, None)?;
        app.start_single_instance_listener(Some(lock.clone()))?;
        let (port, token) = lock_port_and_token(&lock);
        let connect = || std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();

        // Silent connections, more than the pending cap.
        let silent: Vec<_> = (0..20).map(|_| connect()).collect();
        // Half a request line, never finished.
        let mut slow = connect();
        slow.write_all(token.as_bytes())?;
        // 1 MB without a newline, written from another thread (it may block on a full socket).
        let flood = std::thread::spawn(move || {
            let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            let _ = s.write_all(&vec![b'x'; 1 << 20]);
        });
        std::thread::sleep(std::time::Duration::from_millis(30));

        let mut slowest = std::time::Duration::ZERO;
        for _ in 0..3 {
            let t0 = std::time::Instant::now();
            assert_eq!(app.poll_single_instance_listener(), 0);
            slowest = slowest.max(t0.elapsed());
            assert!(app.pending_ipc.len() <= state::IPC_MAX_PENDING);
            assert!(app.pending_ipc.iter().all(|c| c.buf.len() <= state::IPC_MAX_LINE_BYTES + 1024));
            std::thread::sleep(state::IPC_FRAME + std::time::Duration::from_millis(5));
        }
        assert!(slowest < std::time::Duration::from_millis(15), "a poll took {slowest:?}");
        assert!(app.pending_ipc.is_empty(), "stalled connections must be dropped after one frame");
        let _ = flood.join();
        drop(silent);
        drop(slow);

        // A normal forward still works.
        assert!(try_forward_to_running_instance(&pdf, Some(&lock)));
        let mut opened = 0;
        for _ in 0..3 {
            opened += app.poll_single_instance_listener();
            if opened > 0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(opened, 1);
        assert_eq!(app.total_pages(), 3);

        app.stop_single_instance_listener();
        drop(app);
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    /// One A4 page with a filled-in text field: the widget's appearance stream is a solid black
    /// box at (100,600)-(400,650) in PDF points, and the page content has a red box at
    /// (100,300)-(400,350). The catalog has an /AcroForm, as real forms do, so PDFium sets up
    /// its form environment for it.
    fn build_filled_form_pdf() -> Result<Vec<u8>> {
        use lopdf::dictionary;
        let mut ldoc = lopdf::Document::with_version("1.5");
        let pages_id = ldoc.new_object_id();
        let page_id = ldoc.new_object_id();
        let ap = ldoc.add_object(lopdf::Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Form",
                "BBox" => vec![0.into(), 0.into(), 300.into(), 50.into()],
            },
            b"0 g 0 0 300 50 re f".to_vec(),
        ));
        let widget = ldoc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx",
            "T" => lopdf::Object::string_literal("name"),
            "V" => lopdf::Object::string_literal("filled"),
            "F" => 4, "P" => page_id,
            "Rect" => vec![100.into(), 600.into(), 400.into(), 650.into()],
            "AP" => dictionary! { "N" => ap },
        });
        let content = ldoc.add_object(lopdf::Stream::new(
            dictionary! {},
            b"1 0 0 rg 100 300 300 50 re f".to_vec(),
        ));
        ldoc.objects.insert(
            page_id,
            lopdf::Object::Dictionary(dictionary! {
                "Type" => "Page", "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Contents" => content, "Annots" => vec![widget.into()],
            }),
        );
        ldoc.objects.insert(
            pages_id,
            lopdf::Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1,
            }),
        );
        let acroform = ldoc.add_object(dictionary! { "Fields" => vec![widget.into()] });
        let catalog = ldoc.add_object(dictionary! {
            "Type" => "Catalog", "Pages" => pages_id, "AcroForm" => acroform,
        });
        ldoc.trailer.set("Root", catalog);
        let mut out = Vec::new();
        ldoc.save_to(&mut out)?;
        Ok(out)
    }

    /// Pixel at PDF point (`x_pt`, `y_pt`) of an A4 page rendered `w` x `h` into `pixels`.
    fn pixel_at_pt(pixels: &[u32], w: u32, h: u32, x_pt: f32, y_pt: f32) -> (u8, u8, u8) {
        let x = ((x_pt / 595.0) * w as f32) as usize;
        let y = (((842.0 - y_pt) / 842.0) * h as f32) as usize;
        let px = pixels[y * w as usize + x];
        ((px >> 16) as u8, (px >> 8) as u8, px as u8)
    }

    fn is_black(c: (u8, u8, u8)) -> bool {
        c.0 < 40 && c.1 < 40 && c.2 < 40
    }

    fn is_red(c: (u8, u8, u8)) -> bool {
        c.0 > 200 && c.1 < 60 && c.2 < 60
    }

    /// A filled-in form field must show in every view: page view, continuous scroll, thumbnail
    /// grid, and zoomed in (400%), where pages are drawn as 512x512 tiles. The open document is
    /// never flattened: its widget stays a live form field.
    #[test]
    fn test_filled_form_field_visible_in_all_views_including_400_percent_tiles() -> Result<()> {
        let engine = PdfEngine::new()?;
        let dir = std::env::temp_dir().join("micropdf_form_views");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("form.pdf");
        std::fs::write(&path, build_filled_form_pdf()?)?;
        let (field, content) = ((250.0, 625.0), (250.0, 325.0));

        let mut app = PdfViewerApp::new(&engine, Some(path.clone()))?;
        let (vw, vh) = (1024, 1080);

        // 1. Page view (fit page).
        app.ensure_current_page_rendered(vw, vh, 0, 52, 22)?;
        let c = app.cached_page.as_ref().unwrap();
        assert!(!c.pixels.is_empty());
        assert!(is_red(pixel_at_pt(&c.pixels, c.bitmap_width, c.bitmap_height, content.0, content.1)));
        assert!(
            is_black(pixel_at_pt(&c.pixels, c.bitmap_width, c.bitmap_height, field.0, field.1)),
            "form field missing in page view"
        );

        // 2. Thumbnail.
        app.ensure_thumbnail_rendered(0)?;
        let t = &app.grid.thumbnail_cache[&0];
        assert!(
            is_black(pixel_at_pt(&t.pixels, t.width, t.height, field.0, field.1)),
            "form field missing in thumbnail"
        );

        // 3. Continuous scroll.
        app.view.view_mode = ViewMode::ContinuousScroll;
        app.ensure_current_page_rendered(vw, vh, 0, 52, 22)?;
        let cc = &app.continuous_page_cache[&0];
        assert!(
            is_black(pixel_at_pt(&cc.pixels, cc.bitmap_width, cc.bitmap_height, field.0, field.1)),
            "form field missing in continuous scroll"
        );

        // 4. 400% in page view: tiles only, with the field scrolled into view.
        app.view.view_mode = ViewMode::FitPage;
        app.invalidate_page_caches();
        app.set_zoom_around_cursor(4.0, 500.0, 500.0);
        app.ensure_current_page_rendered(vw, vh, 0, 52, 22)?;
        let (bw, bh) = {
            let c = app.cached_page.as_ref().unwrap();
            assert!(c.pixels.is_empty(), "400% must render tiles, not a full page");
            (c.bitmap_width, c.bitmap_height)
        };
        let to_virtual = |(x, y): (f32, f32)| {
            ((x / 595.0 * bw as f32) as u32, ((842.0 - y) / 842.0 * bh as f32) as u32)
        };
        let tile_pixel = |app: &PdfViewerApp, (vx, vy): (u32, u32)| {
            let key = state::TileKey {
                page_index: 0,
                virtual_w: bw,
                virtual_h: bh,
                rotation_deg: 0,
                tile_col: (vx / state::TILE_SIZE_PX) as u16,
                tile_row: (vy / state::TILE_SIZE_PX) as u16,
            };
            let tile = app.tile_cache.get(&key).expect("tile under the point must be rendered");
            let (tx, ty) = (vx % state::TILE_SIZE_PX, vy % state::TILE_SIZE_PX);
            let px = tile.pixels[(ty * tile.width + tx) as usize];
            ((px >> 16) as u8, (px >> 8) as u8, px as u8)
        };
        for (point, want_black) in [(field, true), (content, false)] {
            let (vx, vy) = to_virtual(point);
            app.view.pan_x = vx.saturating_sub(300) as f32;
            app.view.scroll_y = vy.saturating_sub(300) as f32;
            app.ensure_current_page_rendered(vw, vh, 0, 52, 22)?;
            let got = tile_pixel(&app, (vx, vy));
            if want_black {
                assert!(is_black(got), "form field missing at 400% zoom (tile pixel {got:?})");
            } else {
                assert!(is_red(got), "page content wrong at 400% zoom (tile pixel {got:?})");
            }
        }

        // 5. The document itself is not flattened: the widget is still a live form field.
        let doc = app.doc.as_ref().unwrap();
        let page = doc.pages().get(0)?;
        assert_eq!(page.annotations().len(), 1);
        assert_eq!(
            page.annotations().iter().next().map(|a| a.annotation_type()),
            Some(PdfPageAnnotationType::Widget)
        );
        drop(page);

        drop(app);
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    /// Windows printing state machine through the app, with a fake printer: one page per
    /// event-loop step, "Printing page N / M" in the status bar, Esc cancels with AbortDoc,
    /// and a second Ctrl/Cmd+P while printing is refused.
    #[test]
    fn test_print_job_steps_one_page_per_frame_and_esc_cancels() -> Result<()> {
        use crate::print::test_support::{FakeSink, PrintLog};
        use winit::keyboard::{Key, NamedKey};
        let engine = PdfEngine::new()?;
        let dir = std::env::temp_dir().join("micropdf_app_print_job");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("doc.pdf");
        std::fs::write(&path, build_labeled_padded_pdf(3, "Alpha")?)?;
        let mut app = PdfViewerApp::new(&engine, Some(path.clone()))?;
        let notice = |app: &PdfViewerApp| app.status_notice.clone().unwrap_or_default();

        // Run 1: cancelled with Esc after the first page.
        let log: PrintLog = Default::default();
        let job = crate::print::PagedPrintJob::new(
            &engine, app.doc.as_ref().unwrap(), &[0, 1, 2], 1, 1, false, &dir, FakeSink::new(&log),
        )?;
        app.start_print_job(job, "doc.pdf".into());
        assert!(notice(&app).starts_with("Printing page 1 / 3"), "{}", notice(&app));
        assert!(app.step_print_job());
        assert!(notice(&app).starts_with("Printing page 2 / 3"), "{}", notice(&app));
        assert_eq!(log.borrow().len(), 2, "one page sent per step");

        app.trigger_print();
        assert!(notice(&app).contains("still running"), "{}", notice(&app));
        assert!(app.print_job.is_some(), "the running job is untouched");

        app.handle_key_input(Key::Named(NamedKey::Escape), None);
        assert!(app.print_job.is_none());
        assert_eq!(notice(&app), "Printing cancelled after 1 of 3 page(s)");
        assert_eq!(*log.borrow(), ["start portrait", "end ink", "abort"]);

        // Run 2: to completion, one step per frame.
        let log: PrintLog = Default::default();
        let job = crate::print::PagedPrintJob::new(
            &engine, app.doc.as_ref().unwrap(), &[0, 1, 2], 2, 2, false, &dir, FakeSink::new(&log),
        )?;
        app.start_print_job(job, "doc.pdf".into());
        let mut frames = 1;
        while app.step_print_job() {
            frames += 1;
            let (sent, total) = app.print_job.as_ref().unwrap().job.progress();
            assert_eq!(notice(&app), format!("Printing page {} / {total} (Esc to cancel)", sent + 1));
        }
        assert_eq!(frames, 6, "3 pages x 2 copies, one per frame");
        assert!(app.print_job.is_none());
        assert_eq!(notice(&app), "Printed 3 page(s) x 2 copy/copies of 'doc.pdf'");
        assert_eq!(log.borrow().last().map(String::as_str), Some("finish"));

        // Run 3: a printer error ends the job with the error in the status bar.
        let log: PrintLog = Default::default();
        let job = crate::print::PagedPrintJob::new(
            &engine, app.doc.as_ref().unwrap(), &[0, 1], 1, 1, false, &dir,
            FakeSink::failing_on_page(&log, 1),
        )?;
        app.start_print_job(job, "doc.pdf".into());
        assert!(!app.step_print_job());
        assert!(app.print_job.is_none());
        assert!(notice(&app).contains("paper jam") && notice(&app).contains("aborted"), "{}", notice(&app));
        assert_eq!(log.borrow().last().map(String::as_str), Some("abort"));

        drop(app);
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    /// The Windows print snapshot is deleted however the job ends: finished, Esc (AbortDoc),
    /// printer error, or the app quitting mid-print (the printer document is aborted too).
    #[test]
    fn test_print_snapshot_deleted_however_the_job_ends() -> Result<()> {
        use crate::print::test_support::{FakeSink, PrintLog};
        use winit::keyboard::{Key, NamedKey};
        let engine = PdfEngine::new()?;
        let dir = std::env::temp_dir().join("micropdf_app_print_snapshot");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("doc.pdf");
        std::fs::write(&path, build_labeled_padded_pdf(3, "Alpha")?)?;
        let snap_dir = dir.join("tmp");
        std::fs::create_dir_all(&snap_dir)?;
        let snapshots = || std::fs::read_dir(&snap_dir).unwrap().count();

        fn start<'e>(
            engine: &'e PdfEngine,
            app: &mut PdfViewerApp<'e>,
            snap_dir: &Path,
            sink: Box<dyn crate::print::PrintSink>,
        ) -> Result<std::path::PathBuf> {
            let job = crate::print::PagedPrintJob::new(
                engine, app.doc.as_ref().unwrap(), &[0, 1, 2], 1, 1, false, snap_dir, sink,
            )?;
            let temp = job.temp_path().to_path_buf();
            app.start_print_job(job, "doc.pdf".into());
            assert!(temp.exists());
            Ok(temp)
        }

        let mut app = PdfViewerApp::new(&engine, Some(path.clone()))?;

        // Finished.
        let log: PrintLog = Default::default();
        let temp = start(&engine, &mut app, &snap_dir, FakeSink::new(&log))?;
        while app.step_print_job() {}
        assert!(!temp.exists(), "finished job");
        // Esc.
        let log: PrintLog = Default::default();
        let temp = start(&engine, &mut app, &snap_dir, FakeSink::new(&log))?;
        app.step_print_job();
        app.handle_key_input(Key::Named(NamedKey::Escape), None);
        assert!(!temp.exists(), "cancelled job");
        // Printer error.
        let log: PrintLog = Default::default();
        let temp = start(&engine, &mut app, &snap_dir, FakeSink::failing_on_page(&log, 2))?;
        while app.step_print_job() {}
        assert!(!temp.exists(), "failed job");
        // App quits mid-print.
        let log: PrintLog = Default::default();
        let temp = start(&engine, &mut app, &snap_dir, FakeSink::new(&log))?;
        app.step_print_job();
        drop(app);
        assert!(!temp.exists(), "app quit mid-print");
        assert_eq!(log.borrow().last().map(String::as_str), Some("abort"));
        assert_eq!(snapshots(), 0);

        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    /// Print temp files older than an hour (left by a run killed mid-print) are removed when
    /// the app starts; recent ones are left alone.
    #[test]
    fn test_stale_print_files_swept_on_start() -> Result<()> {
        let engine = PdfEngine::new()?;
        let tmp = std::env::temp_dir();
        let tag = format!("{}_sweeptest", std::process::id());
        let stale = tmp.join(format!("micropdf_print_{tag}_old.pdf"));
        let fresh = tmp.join(format!("micropdf_print_{tag}_new.pdf"));
        std::fs::write(&stale, b"%PDF-1.4")?;
        std::fs::write(&fresh, b"%PDF-1.4")?;
        std::fs::File::options()
            .write(true)
            .open(&stale)?
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(7200))?;

        let app = PdfViewerApp::new(&engine, None)?;
        assert!(!stale.exists(), "stale print file must be swept on start");
        assert!(fresh.exists(), "a recent print file may belong to a running print");
        drop(app);
        let _ = std::fs::remove_file(&fresh);
        Ok(())
    }

    /// macOS: Enter in the print bar starts `lp` without waiting; each frame polls it; when it
    /// exits the temp file is gone and the result is in the status bar.
    #[cfg(unix)]
    #[test]
    fn test_lp_print_from_prompt_runs_in_background() -> Result<()> {
        use winit::keyboard::{Key, NamedKey};
        let engine = PdfEngine::new()?;
        let dir = std::env::temp_dir().join("micropdf_app_lp");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("doc.pdf");
        std::fs::write(&path, build_labeled_padded_pdf(3, "Alpha")?)?;
        let mut app = PdfViewerApp::new(&engine, Some(path.clone()))?;
        let notice = |app: &PdfViewerApp| app.status_notice.clone().unwrap_or_default();

        for (exit_code, expect) in [
            (0, "Sent 2 page(s) x 2 copy/copies to printer 'Fake' (request id is Fake-42 (1 file(s)))"),
            (1, "Print error: lp failed: lp: The printer or class does not exist."),
        ] {
            app.lp_program = crate::print::test_support::fake_lp(&dir, &dir, exit_code, 0.3).into();
            app.input_mode = state::InputMode::PrintPrompt {
                printers: vec!["Fake".into()],
                selected_printer: 0,
                copies: 2,
                range_input: "1-2".into(),
                fit_to_page: true,
            };
            let t0 = std::time::Instant::now();
            app.handle_key_input(Key::Named(NamedKey::Enter), None);
            assert!(t0.elapsed() < std::time::Duration::from_millis(250), "Enter must not wait for lp");
            assert_eq!(notice(&app), "Sending to printer 'Fake'...");
            let temp = app.lp_job.as_ref().unwrap().job.temp_path().unwrap().to_path_buf();
            assert!(temp.exists());

            app.trigger_print();
            assert!(notice(&app).contains("still running"));

            let mut frames = 0;
            while app.poll_lp_job() {
                frames += 1;
                assert!(frames < 1000, "lp never finished");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(frames > 0, "lp was polled across frames, not waited for");
            assert!(app.lp_job.is_none());
            assert!(!temp.exists(), "temp PDF deleted when lp exited");
            assert_eq!(notice(&app), expect);
        }

        drop(app);
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    /// `n`-page text PDF built with lopdf.
    fn build_text_pdf(n: u32) -> Result<Vec<u8>> {
        use lopdf::dictionary;
        let mut ldoc = lopdf::Document::with_version("1.5");
        let pages_id = ldoc.new_object_id();
        let font_id = ldoc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        });
        let resources_id = ldoc.add_object(dictionary! { "Font" => dictionary! { "F1" => font_id } });
        let mut kids = Vec::new();
        for i in 1..=n {
            let content = format!("BT /F1 14 Tf 72 720 Td (Text page {i}) Tj ET");
            let content_id = ldoc.add_object(lopdf::Stream::new(dictionary! {}, content.into_bytes()));
            kids.push(
                ldoc.add_object(dictionary! {
                    "Type" => "Page", "Parent" => pages_id,
                    "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                    "Resources" => resources_id, "Contents" => content_id,
                })
                .into(),
            );
        }
        ldoc.objects.insert(
            pages_id,
            lopdf::Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => n as i64 }),
        );
        let catalog_id = ldoc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        ldoc.trailer.set("Root", catalog_id);
        let mut out = Vec::new();
        ldoc.save_to(&mut out)?;
        Ok(out)
    }

    /// `n`-page scan PDF: each page a distinct 300-dpi A4 JPEG (about 1.1 MB), like a real
    /// office scanner produces. Built with lopdf so PDFium allocations don't pollute the
    /// measurement that follows.
    fn build_scan_pdf(n: u32) -> Result<Vec<u8>> {
        use lopdf::dictionary;
        let (w, h) = (2480u32, 3508u32);
        let mut ldoc = lopdf::Document::with_version("1.5");
        let pages_id = ldoc.new_object_id();
        let mut kids = Vec::new();
        for p in 0..n {
            let mut img = image::RgbImage::from_pixel(w, h, image::Rgb([245, 243, 238]));
            let mut seed: u32 = 12345 + p;
            for row in (300..h - 300).step_by(60) {
                let mut x = 250;
                while x < w - 250 {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    let word = 40 + (seed % 160);
                    for yy in row..row + 34 {
                        for xx in x..(x + word).min(w - 250) {
                            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                            if seed % 2 == 0 {
                                img.put_pixel(xx, yy, image::Rgb([25 + (seed % 40) as u8, 25, 30]));
                            }
                        }
                    }
                    x += word + 30;
                }
            }
            let mut jpg = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpg, 60).encode_image(&img)?;
            let img_id = ldoc.add_object(
                lopdf::Stream::new(
                    dictionary! {
                        "Type" => "XObject", "Subtype" => "Image",
                        "Width" => w as i64, "Height" => h as i64,
                        "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8, "Filter" => "DCTDecode",
                    },
                    jpg,
                )
                .with_compression(false),
            );
            let content_id = ldoc.add_object(lopdf::Stream::new(
                dictionary! {},
                b"q 595 0 0 842 0 0 cm /Im0 Do Q".to_vec(),
            ));
            kids.push(
                ldoc.add_object(dictionary! {
                    "Type" => "Page", "Parent" => pages_id,
                    "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                    "Resources" => dictionary! { "XObject" => dictionary! { "Im0" => img_id } },
                    "Contents" => content_id,
                })
                .into(),
            );
        }
        ldoc.objects.insert(
            pages_id,
            lopdf::Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => n as i64 }),
        );
        let catalog_id = ldoc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        ldoc.trailer.set("Root", catalog_id);
        let mut out = Vec::new();
        ldoc.save_to(&mut out)?;
        Ok(out)
    }

    /// Raw process RSS while printing a 20-page, 300-dpi scan at 600 dpi:
    /// - Windows path: every page rendered in 256-row strips (the GDI calls are replaced by a
    ///   no-op sink, so this measures MicroPDF + PDFium, not the printer driver);
    /// - macOS path: the in-memory document written to the temporary PDF handed to `lp`.
    /// Run: cargo test --release ram_print -- --ignored --nocapture --test-threads=1
    #[test]
    #[ignore]
    fn ram_print_600dpi_scan_measurement() -> Result<()> {
        let rss = || get_current_rss_mb().unwrap_or(0.0);
        let dir = std::env::temp_dir().join("micropdf_ram_print");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("scan20.pdf");
        std::fs::write(&path, build_scan_pdf(20)?)?;
        let file_mb = std::fs::metadata(&path)?.len() as f64 / 1_048_576.0;

        let engine = PdfEngine::new()?;
        let doc = engine.load_pdf_safe(&path)?;
        let opened = rss();

        let mut strip_buf = Vec::new();
        let mut peak_strips = opened;
        let start = std::time::Instant::now();
        for page_idx in 0..doc.pages().len() {
            // A4 at 600 dpi with ~4 mm margins.
            crate::print::render_page_in_horizontal_strips(
                &engine,
                &doc,
                page_idx,
                600,
                600,
                4800,
                6814,
                true,
                crate::print::PRINT_STRIP_ROWS,
                &mut strip_buf,
                |_, _, _, _, px| {
                    std::hint::black_box(px);
                    peak_strips = peak_strips.max(rss());
                    Ok(())
                },
            )?;
        }
        let strips_secs = start.elapsed().as_secs_f64();
        let after_strips = rss();

        let all: Vec<u16> = (0..doc.pages().len()).collect();
        let before_temp = rss();
        let temp = crate::print::write_pages_to_temp_pdf(&engine, &doc, &all, false, &dir)?;
        let after_temp = rss();
        let temp_mb = std::fs::metadata(temp.path())?.len() as f64 / 1_048_576.0;
        drop(temp);

        eprintln!();
        eprintln!("| Raw RSS, printing a 20-page 300-dpi scan ({file_mb:.1} MB) | Value |");
        eprintln!("|---|---|");
        eprintln!("| After open | {opened:.1} MB |");
        eprintln!("| Windows path: peak while rendering 20 pages at 600 dpi in strips | {peak_strips:.1} MB |");
        eprintln!("| Windows path: after the last page | {after_strips:.1} MB |");
        eprintln!("| Windows path: render time (no printer) | {strips_secs:.1} s |");
        eprintln!("| macOS path: before writing the temp PDF | {before_temp:.1} MB |");
        eprintln!("| macOS path: after writing the temp PDF ({temp_mb:.1} MB) | {after_temp:.1} MB |");

        drop(doc);
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    /// Helper for `ram_realistic_measurement` (runs in a child process).
    #[test]
    #[ignore]
    fn ram_build_scan_fixture() -> Result<()> {
        let scan = std::env::temp_dir().join("micropdf_ram_scan.pdf");
        PdfEngine::write_atomic(&scan, &build_scan_pdf(100)?)
    }

    /// Real RAM measurement: raw, unadjusted process RSS at 1920x1080 (headless, so the window
    /// frame buffer, about 8 MB at 1080p, is not included). Run it on its own:
    ///   cargo test --release ram_realistic -- --ignored --nocapture --test-threads=1
    /// Targets: small text PDF idle <= 25 MB; 100-page 300-dpi scan <= file size + 120 MB in
    /// every scenario. Known in v1.2.1: zoom and grid on the scan exceed the target.
    #[test]
    #[ignore]
    fn ram_realistic_measurement() -> Result<()> {
        let engine = PdfEngine::new()?;
        let (vw, vh, sw, th, sb) = (1920u32, 1080u32, 0u32, 52u32, 22u32);
        let rss = || get_current_rss_mb().unwrap_or(0.0);
        let dir = std::env::temp_dir();

        let small = dir.join("micropdf_ram_small.pdf");
        PdfEngine::write_atomic(&small, &build_text_pdf(15)?)?;
        let before_small = rss();
        let small_idle = {
            let mut app = PdfViewerApp::new(&engine, Some(small.clone()))?;
            app.ensure_current_page_rendered(vw, vh, sw, th, sb)?;
            rss()
        };

        // Build the 116 MB fixture in a child process; building it here would leave about
        // 100 MB of freed-but-resident heap in this process and distort every scan figure.
        let scan = dir.join("micropdf_ram_scan.pdf");
        let status = std::process::Command::new(std::env::current_exe()?)
            .args(["--ignored", "--exact", "viewer::tests::ram_build_scan_fixture", "--test-threads=1"])
            .status()?;
        assert!(status.success() && scan.exists(), "fixture build failed");
        let file_mb = std::fs::metadata(&scan)?.len() as f64 / 1048576.0;
        let before_scan = rss();
        let mut app = PdfViewerApp::new(&engine, Some(scan.clone()))?;
        app.ensure_current_page_rendered(vw, vh, sw, th, sb)?;
        let idle = rss();
        app.set_view_mode(ViewMode::ContinuousScroll);
        let mut scroll = 0.0f64;
        for p in 0..50u16 {
            app.view.current_page_index = p;
            app.view.scroll_y = 120.0;
            app.ensure_current_page_rendered(vw, vh, sw, th, sb)?;
            scroll = scroll.max(rss());
        }
        app.set_view_mode(ViewMode::FitPage);
        app.set_zoom_around_cursor(4.0, 960.0, 540.0);
        let mut zoom = 0.0f64;
        for k in 0..12 {
            app.view.pan_x = k as f32 * 400.0;
            app.view.scroll_y = k as f32 * 350.0;
            app.ensure_current_page_rendered(vw, vh, sw, th, sb)?;
            zoom = zoom.max(rss());
        }
        app.reset_zoom();
        app.set_view_mode(ViewMode::ThumbnailGrid);
        let mut grid = 0.0f64;
        let mut gs = 0.0f32;
        while gs < 30_000.0 {
            app.grid.scroll_y = gs;
            app.update_visible_thumbnails(vw, vh, sw, th, sb);
            grid = grid.max(rss());
            gs += 600.0;
        }
        drop(app);
        let _ = std::fs::remove_file(&small);
        let _ = std::fs::remove_file(&scan);

        eprintln!("\n| Raw RSS, 1920x1080, headless | Value |");
        eprintln!("|---|---|");
        eprintln!("| Small text PDF: process before open | {before_small:.1} MB |");
        eprintln!("| Small text PDF: idle after open | {small_idle:.1} MB |");
        eprintln!("| Scan ({file_mb:.1} MB, 100 pages): process before open | {before_scan:.1} MB |");
        eprintln!("| Scan: idle after open | {idle:.1} MB |");
        eprintln!("| Scan: peak while scrolling 50 pages | {scroll:.1} MB |");
        eprintln!("| Scan: peak at 400% zoom, panning | {zoom:.1} MB |");
        eprintln!("| Scan: peak in thumbnail grid | {grid:.1} MB |");

        let cap = file_mb + 120.0;
        assert!(small_idle <= 25.0, "small text idle {small_idle:.1} MB > 25 MB");
        assert!(idle <= cap, "scan idle {idle:.1} > {cap:.1}");
        assert!(scroll <= cap, "scan scroll {scroll:.1} > {cap:.1}");
        assert!(zoom <= cap, "scan zoom {zoom:.1} > {cap:.1}");
        assert!(grid <= cap, "scan grid {grid:.1} > {cap:.1}");
        Ok(())
    }

    #[test]
    fn test_ui_theme_default_is_light_and_ini_roundtrip() {
        use super::theme::UiThemeMode;
        assert_eq!(UiThemeMode::default(), UiThemeMode::Light);
        assert_eq!(UiThemeMode::Light.toggle(), UiThemeMode::Dark);
        assert_eq!(UiThemeMode::Dark.toggle(), UiThemeMode::Light);
        assert_eq!(UiThemeMode::from_ini_str("light"), UiThemeMode::Light);
        assert_eq!(UiThemeMode::from_ini_str("dark"), UiThemeMode::Dark);
        assert_eq!(UiThemeMode::from_ini_str("unknown"), UiThemeMode::Light);
        assert_eq!(UiThemeMode::Light.to_ini_str(), "light");
        assert_eq!(UiThemeMode::Dark.to_ini_str(), "dark");
        let light = UiThemeMode::Light.theme();
        let dark = UiThemeMode::Dark.theme();
        assert_ne!(light.canvas_bg, dark.canvas_bg);
        assert_ne!(light.topbar_bg, dark.topbar_bg);
    }

    #[test]
    fn test_toolbar_config_defaults_toggle_and_ini_roundtrip() {
        use super::toolbar::{ToolbarConfig, ToolbarItem};
        let mut cfg = ToolbarConfig::default();
        // Sidebar & Grid moved to Bottom Bar by default (still toggleable on top toolbar if desired)
        assert!(!cfg.is_enabled(ToolbarItem::Sidebar));
        assert!(!cfg.is_enabled(ToolbarItem::Grid));
        assert!(cfg.is_enabled(ToolbarItem::Open));
        assert!(cfg.is_enabled(ToolbarItem::SaveAs));
        assert!(cfg.is_enabled(ToolbarItem::Print));
        assert!(cfg.is_enabled(ToolbarItem::Annotations));
        assert!(cfg.is_enabled(ToolbarItem::UiScale));
        assert!(cfg.is_enabled(ToolbarItem::ThemeToggle));

        cfg.toggle(ToolbarItem::Annotations);
        cfg.toggle(ToolbarItem::Print);
        assert!(!cfg.is_enabled(ToolbarItem::Annotations));
        assert!(!cfg.is_enabled(ToolbarItem::Print));

        let serialized = cfg.to_ini_str();
        let parsed = ToolbarConfig::from_ini_str(&serialized);
        assert_eq!(cfg, parsed);

        let none_cfg = ToolbarConfig::from_ini_str("none");
        for item in ToolbarItem::ALL {
            assert!(!none_cfg.is_enabled(item));
        }
        assert_eq!(none_cfg.to_ini_str(), "none");
    }

    #[test]
    fn test_session_config_persists_ui_preferences_and_loads_legacy_ini() {
        use super::state::{PdfViewerApp, SessionConfig};
        use super::theme::UiThemeMode;
        use super::toolbar::{ToolbarConfig, ToolbarItem};

        // Legacy v1.2 ini without ui_theme / show_toolbar / toolbar_items / ui_scale should default cleanly
        let legacy = "recent=foo.pdf\ntab=bar.pdf|2\nactive_tab=0\n";
        let loaded_legacy = PdfViewerApp::parse_session_ini(legacy);
        assert_eq!(loaded_legacy.ui_theme, UiThemeMode::Light);
        assert!(loaded_legacy.show_toolbar);
        assert!((loaded_legacy.ui_scale - 1.0).abs() < 0.001);
        assert_eq!(loaded_legacy.toolbar_config, ToolbarConfig::default());

        // Roundtrip with custom UI preferences including UI scale
        let mut cfg = SessionConfig::default();
        cfg.ui_theme = UiThemeMode::Dark;
        cfg.show_toolbar = false;
        cfg.ui_scale = 1.25;
        cfg.toolbar_config.toggle(ToolbarItem::Open);
        cfg.toolbar_config.toggle(ToolbarItem::EditTools);
        let serialized = PdfViewerApp::serialize_session_ini(&cfg);
        let roundtripped = PdfViewerApp::parse_session_ini(&serialized);
        assert_eq!(roundtripped.ui_theme, UiThemeMode::Dark);
        assert!(!roundtripped.show_toolbar);
        assert!((roundtripped.ui_scale - 1.25).abs() < 0.001);
        assert_eq!(roundtripped.toolbar_config, cfg.toolbar_config);
    }

    #[test]
    fn test_ui_draw_fonts_metrics_truncation_and_cache_cap() {
        use super::ui_draw::*;
        let w = measure_text("MicroPDF Print Preview", 13.0, false);
        assert!(w > 40.0, "expected positive measured text width, got {w}");
        let wb = measure_text("MicroPDF Print Preview", 13.0, true);
        assert!(wb > 40.0, "expected positive bold text width, got {wb}");

        let trunc = truncate_ellipsis("VeryLongDocumentFileNameThatShouldTruncate.pdf", 80.0, 12.0, false);
        assert!(trunc.ends_with('…') || trunc.ends_with("..."), "expected ellipsis truncation, got '{trunc}'");
        assert!(measure_text(&trunc, 12.0, false) <= 82.0);

        // Render text and icons into a scratch buffer and verify glyph cache stays bounded
        let mut buf = vec![0x00FF_FFFFu32; 320 * 120];
        draw_text(&mut buf, 320, 120, 10, 10, "Bright Professional UI 1234567890", 14.0, 0x001E_293B, false);
        draw_text(&mut buf, 320, 120, 10, 34, "Bold Heading — Print & Zoom", 15.0, 0x0025_63EB, true);
        draw_icon(&mut buf, 320, 120, UiIcon::Print, 10, 64, 18, 0x001E_293B);
        draw_icon(&mut buf, 320, 120, UiIcon::Sun, 36, 64, 18, 0x001E_293B);
        draw_icon(&mut buf, 320, 120, UiIcon::Moon, 62, 64, 18, 0x001E_293B);
        assert!(buf.iter().any(|&p| p != 0x00FF_FFFF), "expected pixels to be drawn");

        // Stress-test many sizes to verify the glyph cache cap holds
        for sz in [10.0f32, 12.0, 14.0, 16.0, 18.0, 22.0, 28.0] {
            let _ = measure_text("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789", sz, false);
        }
        assert!(
            glyph_cache_bytes() <= MAX_GLYPH_CACHE_BYTES,
            "glyph cache exceeded {} byte cap: {} bytes",
            MAX_GLYPH_CACHE_BYTES,
            glyph_cache_bytes()
        );
    }

    #[test]
    fn test_phase1_ui_skin_doc_kind_and_help_menu() {
        use super::state::{MenuCategory, PdfViewerApp, SessionConfig};
        use super::theme::{DocKind, UiSkin};
        use std::path::Path;

        // UiSkin defaults, 3-way toggle, labels, and INI round-trip
        assert_eq!(UiSkin::default(), UiSkin::Docubench);
        assert_eq!(UiSkin::Classic.label(), "Classic");
        assert_eq!(UiSkin::Distinct.label(), "Distinct");
        assert_eq!(UiSkin::Docubench.label(), "Docubench");
        assert_eq!(UiSkin::Docubench.toggle(), UiSkin::Distinct);
        assert_eq!(UiSkin::Distinct.toggle(), UiSkin::Classic);
        assert_eq!(UiSkin::Classic.toggle(), UiSkin::Docubench);
        assert_eq!(UiSkin::from_ini_str("docubench"), UiSkin::Docubench);
        assert_eq!(UiSkin::from_ini_str("DOCUBENCH"), UiSkin::Docubench);
        assert_eq!(UiSkin::from_ini_str("distinct"), UiSkin::Distinct);
        assert_eq!(UiSkin::from_ini_str("DISTINCT"), UiSkin::Distinct);
        assert_eq!(UiSkin::from_ini_str("classic"), UiSkin::Classic);
        assert_eq!(UiSkin::from_ini_str("CLASSIC"), UiSkin::Classic);
        assert_eq!(UiSkin::from_ini_str("unknown"), UiSkin::Docubench);
        assert!(UiSkin::Docubench.is_docubench());
        assert!(UiSkin::Docubench.uses_distinct_style());
        assert!(UiSkin::Distinct.uses_distinct_style());
        assert!(!UiSkin::Classic.uses_distinct_style());

        let legacy_ini = "ui_theme=dark\nactive_tab=0\n";
        let parsed_legacy = PdfViewerApp::parse_session_ini(legacy_ini);
        assert_eq!(parsed_legacy.ui_skin, UiSkin::Docubench);

        for skin in UiSkin::ALL {
            let mut cfg = SessionConfig::default();
            cfg.ui_skin = skin;
            let ini = PdfViewerApp::serialize_session_ini(&cfg);
            assert!(ini.contains(&format!("ui_skin={}", skin.to_ini_str())));
            let roundtripped = PdfViewerApp::parse_session_ini(&ini);
            assert_eq!(roundtripped.ui_skin, skin);
        }

        // DocKind detection
        assert_eq!(DocKind::from_path(Path::new("report.pdf")), DocKind::Pdf);
        assert_eq!(DocKind::from_path(Path::new("REPORT.PDF")), DocKind::Pdf);
        assert_eq!(DocKind::from_path(Path::new("")), DocKind::Pdf);
        assert_eq!(DocKind::from_path(Path::new("notes.md")), DocKind::Markdown);
        assert_eq!(DocKind::from_path(Path::new("README.MARKDOWN")), DocKind::Markdown);
        assert_eq!(DocKind::from_path(Path::new("paper.tex")), DocKind::LaTeX);
        assert_eq!(DocKind::from_path(Path::new("novel.EPUB")), DocKind::Epub);
        assert_eq!(DocKind::from_path(Path::new("memo.docx")), DocKind::Word);
        assert_eq!(DocKind::from_path(Path::new("REPORT.DOCX")), DocKind::Word);
        assert_eq!(DocKind::from_path(Path::new("issue01.cbz")), DocKind::Comic);
        assert_eq!(DocKind::from_path(Path::new("MANGA.CBZ")), DocKind::Comic);
        assert!(!DocKind::Pdf.is_reflowable());
        assert!(DocKind::Markdown.is_reflowable());
        assert!(DocKind::LaTeX.is_reflowable());
        assert!(DocKind::Epub.is_reflowable());
        assert!(DocKind::Word.is_reflowable());
        assert!(!DocKind::Comic.is_reflowable());

        // Help menu contains UI Skin entry without breaking existing items
        let help_items = MenuCategory::Help.items();
        assert!(help_items.iter().any(|s| s.contains("User Guide")));
        assert!(help_items.iter().any(|s| s.contains("Keyboard & Mouse Shortcuts")));
        assert!(help_items.iter().any(|s| s.contains("Bookmark Import Format")));
        assert!(help_items.iter().any(|s| s.contains("UI Skin: Classic / Distinct")));
        assert!(help_items.iter().any(|s| s.contains("About MicroPDF")));
    }

    #[test]
    fn test_phase1_multifamily_typography_kerning_custom_os_and_doc_icons() {
        use super::theme::DocKind;
        use super::ui_draw::*;

        let serif_reg = TextStyle::book(24.0, false, false);
        let serif_bold = TextStyle::book(24.0, true, false);
        let serif_ital = TextStyle::book(24.0, false, true);
        let mono = TextStyle::mono(16.0);

        // Positive measurements across BookSerif & CodeMono
        let w_reg = measure_text_styled("Hello Typography", serif_reg);
        let w_bold = measure_text_styled("Hello Typography", serif_bold);
        let w_ital = measure_text_styled("Hello Typography", serif_ital);
        assert!(w_reg > 40.0 && w_bold > 40.0 && w_ital > 40.0);

        // CodeMono is strictly monospaced: 'i' and 'W' have equal advance width
        let w_mono_i = measure_text_styled("iiii", mono);
        let w_mono_w = measure_text_styled("WWWW", mono);
        assert!(
            (w_mono_i - w_mono_w).abs() < 0.05,
            "CodeMono must have uniform advance: iiii={w_mono_i}, WWWW={w_mono_w}"
        );

        // Real kerning pairs in BookSerif: "AV" and "To" tighten advance width vs unkerned sum
        let av_kerned = measure_text_styled("AV", serif_reg);
        let av_sum = measure_text_styled("A", serif_reg) + measure_text_styled("V", serif_reg);
        assert!(
            av_kerned < av_sum - 0.5,
            "Expected negative kerning on BookSerif 'AV': kerned={av_kerned}, sum={av_sum}"
        );

        let to_kerned = measure_text_styled("To", serif_reg);
        let to_sum = measure_text_styled("T", serif_reg) + measure_text_styled("o", serif_reg);
        assert!(
            to_kerned < to_sum - 0.3,
            "Expected negative kerning on BookSerif 'To': kerned={to_kerned}, sum={to_sum}"
        );

        // Render BookSerif (regular/bold/italic), CodeMono, and all 6 DocKind icons
        let mut buf = vec![0x00FF_FFFFu32; 420 * 180];
        draw_text_styled_clipped(&mut buf, 420, 180, 12, 10, 408, "AV Book Serif", serif_reg, 0x000F_172A);
        draw_text_styled_clipped(&mut buf, 420, 180, 12, 42, 408, "Bold Serif", serif_bold, 0x000F_172A);
        draw_text_styled_clipped(&mut buf, 420, 180, 12, 74, 408, "Italic Serif", serif_ital, 0x000F_172A);
        draw_text_styled_clipped(&mut buf, 420, 180, 12, 108, 408, "fn main() {}", mono, 0x001E_293B);

        for (i, (kind, icon)) in [
            (DocKind::Pdf, UiIcon::DocPdf),
            (DocKind::Epub, UiIcon::DocEpub),
            (DocKind::Markdown, UiIcon::DocMarkdown),
            (DocKind::LaTeX, UiIcon::DocLatex),
            (DocKind::Word, UiIcon::DocWord),
            (DocKind::Comic, UiIcon::DocComic),
        ]
        .into_iter()
        .enumerate()
        {
            draw_doc_type_icon(&mut buf, 420, 180, kind, 12 + (i as i32) * 20, 140, 16, false);
            draw_doc_type_icon(&mut buf, 420, 180, kind, 144 + (i as i32) * 20, 140, 16, true);
            draw_icon(&mut buf, 420, 180, icon, 276 + (i as i32) * 20, 140, 16, 0x001E_293B);
        }
        assert!(buf.iter().any(|&p| p != 0x00FF_FFFF), "expected pixels to be drawn");

        // Lazy CustomOs slot: clears cleanly and falls back safely when unloaded
        assert!(set_custom_os_font(None));
        assert_eq!(active_custom_os_font_name(), None);
        let fallback_w = measure_text_styled(
            "Fallback Serif",
            TextStyle {
                family: FontFamily::CustomOs,
                size_px: 18.0,
                bold: false,
                italic: false,
            },
        );
        assert!(fallback_w > 30.0);

        // If any OS font exists in catalog, verify CustomOs can load and unload it cleanly
        if let Some(entry) = crate::fonts::global_system_fonts()
            .iter()
            .find(|e| e.path.is_some())
        {
            assert!(set_custom_os_font(Some(&entry.display_name)));
            assert!(active_custom_os_font_name().is_some());
            let style = TextStyle {
                family: FontFamily::CustomOs,
                size_px: 18.0,
                bold: false,
                italic: false,
            };
            let os_w = measure_text_styled("Custom OS Font", style);
            assert!(os_w > 20.0);
            // Regression: drawing uncached CustomOs glyphs must never self-deadlock on custom_os mutex
            let mut canvas = vec![0x00FF_FFFFu32; 256 * 48];
            let end_x = draw_text_styled_clipped(
                &mut canvas,
                256,
                48,
                4,
                8,
                252,
                "Custom OS Font Render",
                style,
                0x0011_1111,
            );
            assert!(end_x > 24);
            assert!(set_custom_os_font(None));
            assert_eq!(active_custom_os_font_name(), None);
        }

        // Stress-test across families & sizes to ensure bounded 512 KB cache holds
        for fam in [FontFamily::UiSans, FontFamily::BookSerif, FontFamily::CodeMono] {
            for sz in [11.0f32, 14.0, 18.0, 24.0, 32.0] {
                let _ = measure_text_styled(
                    "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789",
                    TextStyle {
                        family: fam,
                        size_px: sz,
                        bold: false,
                        italic: fam == FontFamily::BookSerif,
                    },
                );
            }
        }
        assert!(
            glyph_cache_bytes() <= MAX_GLYPH_CACHE_BYTES,
            "glyph cache exceeded {} byte cap: {} bytes",
            MAX_GLYPH_CACHE_BYTES,
            glyph_cache_bytes()
        );
    }

    #[test]
    fn test_print_preview_state_page_options_and_stepping() {
        use super::print_preview::{PrintPageScope, PrintPreviewState};
        use crate::print::PageParity;

        let mut pp = PrintPreviewState::new(
            vec!["HP_LaserJet".to_string(), "Save_as_PDF".to_string()],
            0,
            10,
            3, // 0-based page 4
        );
        assert_eq!(pp.resolved_pages, vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
        assert_eq!(pp.active_page_index(), Some(0));

        // Current page scope
        pp.page_scope = PrintPageScope::Current;
        pp.recompute_pages(10, 3);
        assert_eq!(pp.resolved_pages, vec![3]);
        assert_eq!(pp.active_page_index(), Some(3));

        // Custom range + Even + Reverse
        pp.page_scope = PrintPageScope::Custom;
        pp.custom_range = "1-6, 9-10".to_string();
        pp.parity = PageParity::Even;
        pp.reverse = true;
        pp.recompute_pages(10, 3);
        assert_eq!(pp.resolved_pages, vec![9, 5, 3, 1]);
        assert_eq!(pp.sheet_pos, 0);
        assert_eq!(pp.active_page_index(), Some(9));
        pp.sheet_pos = 2;
        assert_eq!(pp.active_page_index(), Some(3));

        // Invalid range sets error and clears resolved_pages
        pp.custom_range = "99".to_string();
        pp.recompute_pages(10, 3);
        assert!(pp.resolved_pages.is_empty());
        assert!(pp.range_error.is_some());
    }

    #[test]
    fn test_print_preview_collate_booklet_and_annotation_colors() {
        use super::print_preview::PrintPreviewState;
        use crate::engine::AnnotationColor;

        let mut pp = PrintPreviewState::new(vec!["Simplex_Printer".to_string()], 0, 5, 0);
        assert!(pp.render_opts.collate, "Collate should be checked by default");
        assert!(pp.render_opts.include_annotations, "Print with annotations should be default");
        assert!(!pp.render_opts.booklet);
        assert!(!pp.manual_duplex);

        pp.render_opts.booklet = true;
        pp.recompute_pages(5, 0);
        // 5 pages pad to 8 -> 2 physical sheets -> 4 printed sides (front/back pairs)
        assert_eq!(pp.sheet_count(), 4);
        let sheets = pp.booklet_sheets();
        assert_eq!(sheets.len(), 4);
        assert!(sheets[0].is_front);
        assert_eq!(sheets[0].left, None);
        assert_eq!(sheets[0].right, Some(0));
        assert!(!sheets[1].is_front);
        assert_eq!(sheets[1].left, Some(1));
        assert_eq!(sheets[1].right, None);

        // AnnotationColor cycles through all 7 colors cleanly
        let mut c = AnnotationColor::Yellow;
        for _ in 0..7 {
            assert!(!c.label().is_empty());
            c = c.next();
        }
        assert_eq!(c, AnnotationColor::Yellow);
    }

    #[test]
    fn test_file_menu_no_duplicate_optimize_and_tools_keeps_optimize() {
        use super::state::MenuCategory;
        assert!(
            !MenuCategory::File.items().iter().any(|s| s.contains("Optimize")),
            "File menu should not contain duplicate Optimize item"
        );
        assert!(
            MenuCategory::Tools.items().iter().any(|s| s.contains("Optimize")),
            "Tools menu should keep Optimize item"
        );
        assert!(
            !MenuCategory::Tools.items().iter().any(|s| s.contains("Clear Existing Margins")),
            "Clear Existing Header/Footer should live inside the Header & Footer dialog, not as a separate Tools menu item"
        );
    }

    #[test]
    fn test_header_footer_profile_and_scroll_mode_session_ini_roundtrip() {
        use super::state::{PdfViewerApp, ScrollMode, SessionConfig};
        use crate::engine::{HeaderFooterColor, HeaderFooterProfile};

        let mut p = HeaderFooterProfile::default();
        p.name = "Board Report | Q4".to_string();
        p.header_left = "Confidential".to_string();
        p.header_center = "Annual Review".to_string();
        p.header_right = "2026".to_string();
        p.footer_left = "MicroPDF".to_string();
        p.footer_center = "Page {page} of {total}".to_string();
        p.footer_right = "Draft".to_string();
        p.font_size = 11.0;
        p.margin_pt = 28.0;
        p.color = HeaderFooterColor::Navy;

        let encoded = p.to_ini_str();
        let decoded = HeaderFooterProfile::from_ini_str(&encoded).expect("decode profile");
        assert_eq!(decoded.header_left, p.header_left);
        assert_eq!(decoded.header_center, p.header_center);
        assert_eq!(decoded.footer_center, p.footer_center);
        assert_eq!(decoded.font_size, 11.0);
        assert_eq!(decoded.margin_pt, 28.0);
        assert_eq!(decoded.color, HeaderFooterColor::Navy);

        let mut cfg = SessionConfig::default();
        cfg.scroll_mode = ScrollMode::ContinuousHorizontal;
        cfg.hf_profiles.push(decoded.clone());
        let ini = PdfViewerApp::serialize_session_ini(&cfg);
        let parsed = PdfViewerApp::parse_session_ini(&ini);
        assert_eq!(parsed.scroll_mode, ScrollMode::ContinuousHorizontal);
        assert_eq!(parsed.hf_profiles.len(), 1);
        assert_eq!(parsed.hf_profiles[0].footer_center, "Page {page} of {total}");
    }

    #[test]
    fn test_page_number_config_formatting_and_roman_cover_skip() {
        use crate::engine::{MarginPosition, PageNumberConfig, PageNumberFormat, PdfEngine};

        // Full non-abbreviated "Bottom Left / Center / Right" labels (#2c)
        assert_eq!(MarginPosition::FooterLeft.label(), "Bottom Left");
        assert_eq!(MarginPosition::FooterCenter.label(), "Bottom Center");
        assert_eq!(MarginPosition::FooterRight.label(), "Bottom Right");

        // Multi-page front skip (2 unnumbered cover/picture pages) + 3 Roman pages + Arabic body (#2d)
        let mut cfg = PageNumberConfig::default();
        cfg.skip_pages = 2;
        cfg.roman_end = 3;
        cfg.format = PageNumberFormat::PageNOfTotal;

        assert_eq!(PdfEngine::format_page_number_label(&cfg, 1, 10), None);
        assert_eq!(PdfEngine::format_page_number_label(&cfg, 2, 10), None);
        assert_eq!(
            PdfEngine::format_page_number_label(&cfg, 3, 10),
            Some("Page i".to_string())
        );
        assert_eq!(
            PdfEngine::format_page_number_label(&cfg, 5, 10),
            Some("Page iii".to_string())
        );
        assert_eq!(
            PdfEngine::format_page_number_label(&cfg, 6, 10),
            Some("Page 1 of 5".to_string())
        );
        assert_eq!(
            PdfEngine::format_page_number_label(&cfg, 10, 10),
            Some("Page 5 of 5".to_string())
        );

        // Logical page resolution & display labels match skip_pages + roman_end (#2b)
        assert_eq!(PdfEngine::resolve_logical_page_str_with_skip("i", 2, 3, 10), Some(2));
        assert_eq!(PdfEngine::resolve_logical_page_str_with_skip("iii", 2, 3, 10), Some(4));
        assert_eq!(PdfEngine::resolve_logical_page_str_with_skip("1", 2, 3, 10), Some(5));
        assert_eq!(PdfEngine::resolve_logical_page_str_with_skip("#2", 2, 3, 10), Some(1));
        assert_eq!(PdfEngine::format_logical_page_label_with_skip(0, 2, 3), "—");
        assert_eq!(PdfEngine::format_logical_page_label_with_skip(2, 2, 3), "i");
        assert_eq!(PdfEngine::format_logical_page_label_with_skip(4, 2, 3), "iii");
        assert_eq!(PdfEngine::format_logical_page_label_with_skip(5, 2, 3), "1");

        cfg.skip_pages = 0;
        cfg.roman_end = 0;
        cfg.format = PageNumberFormat::Dashed;
        assert_eq!(
            PdfEngine::format_page_number_label(&cfg, 1, 5),
            Some("- 1 -".to_string())
        );
        cfg.format = PageNumberFormat::NSlashTotal;
        assert_eq!(
            PdfEngine::format_page_number_label(&cfg, 4, 5),
            Some("4 / 5".to_string())
        );
    }

    #[test]
    fn test_header_footer_modal_opens_blank_and_export_help_menus_complete() {
        use super::doc_tools_modal::HeaderFooterModalState;
        use super::overlays::BOOKMARK_SAMPLE_TXT;
        use super::state::MenuCategory;
        use crate::engine::PdfEngine;

        // #1c: Header & Footer modal must always start completely blank (never stale footer text)
        let hf = HeaderFooterModalState::new(0);
        assert!(hf.profile.name.is_empty());
        assert!(hf.profile.header_left.is_empty());
        assert!(hf.profile.header_center.is_empty());
        assert!(hf.profile.header_right.is_empty());
        assert!(hf.profile.footer_left.is_empty());
        assert!(hf.profile.footer_center.is_empty());
        assert!(hf.profile.footer_right.is_empty());
        assert!(!hf.select_all);

        // #9: Dedicated Export menu with .docx, .xlsx, .md, .tex (and removed from File)
        assert!(MenuCategory::ALL.contains(&MenuCategory::Export));
        let exp = MenuCategory::Export.items();
        assert!(exp.iter().any(|s| s.contains(".docx")));
        assert!(exp.iter().any(|s| s.contains(".xlsx")));
        assert!(exp.iter().any(|s| s.contains(".md")));
        assert!(exp.iter().any(|s| s.contains(".tex")));
        assert!(!MenuCategory::File.items().iter().any(|s| s.contains("Markdown")));
        assert!(MenuCategory::File.items().iter().any(|s| s.contains("Close Other Tabs")));
        assert!(MenuCategory::File.items().iter().any(|s| s.contains("Close All Tabs")));

        // #3: Page menu has Insert Blank Page Before and Insert PDF(s) Before / After Page...
        assert!(MenuCategory::Page.items().iter().any(|s| s.contains("Insert Blank Page Before")));
        assert!(MenuCategory::Page.items().iter().any(|s| s.contains("Insert PDF(s)")));

        // #8: Help menu has Bookmark Import Format (.txt) & bundled sample parses cleanly
        assert!(MenuCategory::Help.items().iter().any(|s| s.contains("Bookmark Import Format")));
        let parsed = PdfEngine::parse_bookmarks_txt(BOOKMARK_SAMPLE_TXT, 4, 30);
        assert!(parsed.len() >= 7, "sample bookmark template must parse cleanly");
        assert_eq!(parsed[0].title, "Preface");
        assert_eq!(parsed[0].page_index, 0);
        assert_eq!(parsed[0].level, 0);
        assert!(parsed.iter().any(|b| b.level == 1 && b.title.contains("Overview")));
        assert!(parsed.iter().any(|b| b.page_index == 24 && b.title.contains("Appendix")));
    }

    #[test]
    fn test_reading_filters_have_six_eye_care_modes_with_day_and_night_recommendations() {
        use super::state::ReadingFilter;

        assert_eq!(ReadingFilter::ALL.len(), 6);
        assert!(
            ReadingFilter::PaperEInk.picker_title().contains("Best for day"),
            "PaperEInk must advertise Best for day: {}",
            ReadingFilter::PaperEInk.picker_title()
        );
        assert!(
            ReadingFilter::NightAmber.picker_title().contains("Best for night"),
            "NightAmber must advertise Best for night: {}",
            ReadingFilter::NightAmber.picker_title()
        );

        let mut f = ReadingFilter::Normal;
        for _ in 0..ReadingFilter::ALL.len() {
            assert!(!f.label().is_empty());
            assert!(!f.picker_title().is_empty());
            assert!(!f.picker_hint().is_empty());
            f = f.next();
        }
        assert_eq!(f, ReadingFilter::Normal);
    }

    #[test]
    fn test_scroll_mode_cycling_and_ini_strings() {
        use super::state::ScrollMode;

        let mut sm = ScrollMode::SinglePage;
        let seen = [
            ScrollMode::SinglePage,
            ScrollMode::ContinuousVertical,
            ScrollMode::ContinuousHorizontal,
            ScrollMode::MagazineBook,
        ];
        for expected in seen {
            assert_eq!(sm, expected);
            assert_eq!(ScrollMode::from_ini_str(sm.to_ini_str()), sm);
            sm = sm.next();
        }
        assert_eq!(sm, ScrollMode::SinglePage);
    }

    #[test]
    fn test_tier2_search_case_sensitive_and_whole_word() {
        let text = "Cat catalog CAT cat_dog cat.";
        let lower_hay: Vec<char> = text.chars().flat_map(|c| c.to_lowercase()).collect();
        let exact_hay: Vec<char> = text.chars().collect();
        let q_lower: Vec<char> = "cat".chars().collect();
        let q_cap: Vec<char> = "Cat".chars().collect();

        // Case-insensitive substring: "Cat", "cat" (in catalog), "CAT", "cat" (in cat_dog), "cat"
        let all_sub = PdfEngine::find_text_match_ranges(&lower_hay, &q_lower, false);
        assert_eq!(all_sub.len(), 5, "Expected 5 substring matches, got {all_sub:?}");

        // Case-insensitive whole word: "Cat", "CAT", "cat" (excludes catalog & cat_dog)
        let all_word = PdfEngine::find_text_match_ranges(&lower_hay, &q_lower, true);
        assert_eq!(all_word.len(), 3, "Expected 3 whole-word matches, got {all_word:?}");

        // Case-sensitive exact "Cat" whole word: only first token at 0..3
        let exact_word = PdfEngine::find_text_match_ranges(&exact_hay, &q_cap, true);
        assert_eq!(exact_word, vec![(0, 3)]);
    }

    #[test]
    fn test_tier2_measure_stats_and_units() {
        use super::measure::{compute_measurement_stats, MeasureUnit};

        // 72 pt horizontal segment = 1.00 in = 2.54 cm = 25.40 mm
        let s_in = compute_measurement_stats(10.0, 20.0, 82.0, 20.0, MeasureUnit::In);
        assert!((s_in.length - 1.0).abs() < 1e-4);
        assert!((s_in.dx - 1.0).abs() < 1e-4);
        assert!(s_in.dy.abs() < 1e-4);
        assert!(s_in.angle_deg.abs() < 1e-3);

        let s_mm = compute_measurement_stats(10.0, 20.0, 82.0, 20.0, MeasureUnit::Mm);
        assert!((s_mm.length - 25.4).abs() < 1e-3);

        let s_cm = compute_measurement_stats(10.0, 20.0, 82.0, 20.0, MeasureUnit::Cm);
        assert!((s_cm.length - 2.54).abs() < 1e-3);

        // 3-4-5 right triangle in PDF points: dx=216pt (3in), dy=288pt (4in) -> len=5in, area=12in²
        let tri = compute_measurement_stats(0.0, 0.0, 216.0, 288.0, MeasureUnit::In);
        assert!((tri.length - 5.0).abs() < 1e-3);
        assert!((tri.area - 12.0).abs() < 1e-3);
        assert!((tri.angle_deg - 53.1301).abs() < 0.05);
    }

    #[test]
    fn test_tier2_visual_diff_buffer() {
        use super::compare_mode::compute_visual_diff_buffer;

        // Identical white/black pixels -> 0.0% diff
        let a = vec![0x00FF_FFFF, 0x0010_1010, 0x00FF_FFFF, 0x00FF_FFFF];
        let (diff_same, pct_same) = compute_visual_diff_buffer(&a, &a);
        assert_eq!(diff_same.len(), 4);
        assert!(pct_same < 1e-5);

        // Pixel 0 darker on left -> Red (0x00DC_2626)
        // Pixel 1 darker on right -> Blue (0x0025_63EB)
        // Pixels 2 & 3 identical -> 50% diff
        let left = vec![0x0000_0000, 0x00FF_FFFF, 0x00FF_FFFF, 0x00FF_FFFF];
        let right = vec![0x00FF_FFFF, 0x0000_0000, 0x00FF_FFFF, 0x00FF_FFFF];
        let (diff, pct) = compute_visual_diff_buffer(&left, &right);
        assert_eq!(diff[0], 0x00DC_2626);
        assert_eq!(diff[1], 0x0025_63EB);
        assert!((pct - 50.0).abs() < 1e-3);
    }

    #[test]
    fn test_tier2_reading_continuity_and_lru_positions_ini() {
        use super::state::{LastPositionEntry, ReadingFilter, SessionConfig, MAX_LAST_POSITIONS};
        use std::path::PathBuf;

        let mut cfg = SessionConfig::default();
        cfg.reading_filter = ReadingFilter::NightAmber;
        for i in 0..(MAX_LAST_POSITIONS + 10) {
            cfg.last_positions.push(LastPositionEntry {
                path: PathBuf::from(format!("/tmp/doc_{i}.pdf")),
                page_index: i as u16,
                zoom_level: 1.25,
            });
        }
        let ini = PdfViewerApp::serialize_session_ini(&cfg);
        assert!(ini.contains("reading_filter=NightAmber"));
        assert!(ini.contains("last_pos=0|1.25|/tmp/doc_0.pdf"));

        let parsed = PdfViewerApp::parse_session_ini(&ini);
        assert_eq!(parsed.reading_filter, ReadingFilter::NightAmber);
        assert_eq!(parsed.last_positions.len(), MAX_LAST_POSITIONS);
        assert_eq!(parsed.last_positions[0].path, PathBuf::from("/tmp/doc_0.pdf"));
        assert_eq!(parsed.last_positions[0].page_index, 0);
        assert!((parsed.last_positions[0].zoom_level - 1.25).abs() < 1e-3);
        assert_eq!(parsed.last_positions[5].page_index, 5);
    }

    #[test]
    fn test_tier3_user_guide_chapters_and_export() {
        use super::user_guide::{format_full_user_guide_txt, GuideBlock, USER_GUIDE_CHAPTERS};

        assert_eq!(USER_GUIDE_CHAPTERS.len(), 12, "User Guide must have 12 chapters");
        for (idx, ch) in USER_GUIDE_CHAPTERS.iter().enumerate() {
            assert_eq!(ch.number as usize, idx + 1, "Chapter numbering must be sequential 1..=12");
            assert!(!ch.short_title.trim().is_empty());
            assert!(!ch.title.trim().is_empty());
            assert!(!ch.summary.trim().is_empty());
            let step_count = ch
                .blocks
                .iter()
                .filter(|b| matches!(b, GuideBlock::Step { .. }))
                .count();
            assert!(
                step_count >= 3,
                "Chapter {} ({}) should have at least 3 numbered steps, found {step_count}",
                ch.number,
                ch.title
            );
            let has_tip = ch.blocks.iter().any(|b| matches!(b, GuideBlock::Tip(_)));
            assert!(has_tip, "Chapter {} ({}) should include a beginner Tip callout", ch.number, ch.title);
        }

        let txt = format_full_user_guide_txt();
        assert!(txt.contains(concat!(
            "MicroPDF v",
            env!("CARGO_PKG_VERSION"),
            " — Step-by-Step User Guide"
        )));
        assert!(txt.contains("CHAPTER 1:"));
        assert!(txt.contains("CHAPTER 10:"));
        assert!(txt.contains("CHAPTER 11:"));
        assert!(txt.contains("CHAPTER 12:"));
        assert!(txt.contains("Step 1:"));
        assert!(txt.contains("[TIP]"));
        assert!(txt.contains("Create PDF from Images"));
        assert!(txt.contains("Compare with Another PDF"));
        assert!(txt.contains("Measure Distance & Area"));
        assert!(txt.contains("Strip Personal Metadata & XMP"));
        assert!(txt.contains("Deskew Page(s)"));
        assert!(txt.contains("Auto (Hybrid)"));
        assert!(txt.contains(".docx"));
        assert!(txt.contains(".cbz"));
        assert!(txt.contains("Manga"));
    }

    #[test]
    fn test_milestone1_compare_viewing_modes_dimensions() {
        use super::compare_mode::{compute_compare_render_dimensions, CompareFitMode};
        // Letter page (612 x 792 pt) inside a 600x600 half-pane at 1.0x scale
        let (fw, fh) = compute_compare_render_dimensions(612.0, 792.0, 600, 600, CompareFitMode::FitPage, 1.0, 1.0);
        assert!(fw < 600 && fh <= 564, "FitPage must fit height & width: {fw}x{fh}");

        let (ww, wh) = compute_compare_render_dimensions(612.0, 792.0, 600, 600, CompareFitMode::FitWidth, 1.0, 1.0);
        assert_eq!(ww, 576, "FitWidth must match available pane width (600 - 24)");
        assert!(wh > fh, "FitWidth on portrait Letter should be taller than FitPage: {ww}x{wh}");

        let (aw, ah) = compute_compare_render_dimensions(612.0, 792.0, 600, 600, CompareFitMode::ActualSize, 1.0, 1.0);
        assert_eq!(aw, 816, "ActualSize 100% of 612pt at 96dpi = 816px");
        assert_eq!(ah, 1056, "ActualSize 100% of 792pt at 96dpi = 1056px");

        let (zw, zh) = compute_compare_render_dimensions(612.0, 792.0, 600, 600, CompareFitMode::FitPage, 2.0, 1.0);
        assert!((zw as i32 - (fw * 2) as i32).abs() <= 2 && (zh as i32 - (fh * 2) as i32).abs() <= 2,
            "200% zoom must double FitPage dimensions: {zw}x{zh} vs {fw}x{fh}");
    }

    #[test]
    fn test_milestone1_single_page_pdf_filename_and_range() {
        use super::split_pages_modal::{SplitPagesModalState, SplitPdfScope};
        assert_eq!(
            crate::engine::PdfEngine::format_single_page_pdf_name("Q4 Report", 1, 25),
            "Q4 Report_page_001.pdf"
        );
        assert_eq!(
            crate::engine::PdfEngine::format_single_page_pdf_name("bad/name:here", 12, 1200),
            "bad_name_here_page_0012.pdf"
        );
        assert_eq!(
            crate::engine::PdfEngine::format_single_page_pdf_name("   ", 5, 10),
            "page_page_005.pdf"
        );

        let mut st = SplitPagesModalState::new("demo".to_string());
        assert_eq!(st.resolved_pages(2, 5).unwrap(), vec![0, 1, 2, 3, 4]);
        st.scope = SplitPdfScope::Current;
        assert_eq!(st.resolved_pages(2, 5).unwrap(), vec![2]);
        st.scope = SplitPdfScope::Custom;
        st.custom_range = "1-2, 5".to_string();
        assert_eq!(st.resolved_pages(2, 5).unwrap(), vec![0, 1, 4]);
    }

    #[test]
    fn test_milestone2_stamp_and_signature_rasterization_and_storage() {
        use super::stamp_manager_modal::{
            ensure_asset_subdirs, rasterize_signature_pad_rgba, rasterize_text_stamp_rgba,
            SignatureInkColor, StampBorderStyle,
        };
        let stamp = rasterize_text_stamp_rgba("APPROVED", (22, 138, 68), StampBorderStyle::Double);
        assert!(stamp.width >= 140 && stamp.height >= 64);
        let stamp_rgba = stamp.image.to_rgba8();
        assert_eq!(stamp_rgba.as_raw().len(), (stamp.width * stamp.height * 4) as usize);
        assert!(stamp_rgba.as_raw().chunks_exact(4).any(|px| px[3] > 200 && px[1] == 138));
        assert!(stamp_rgba.as_raw().chunks_exact(4).any(|px| px[3] == 0), "stamp background must stay transparent");

        assert!(rasterize_signature_pad_rgba(&[], SignatureInkColor::Black).is_none());
        let strokes = vec![vec![(0.1, 0.5), (0.4, 0.3), (0.8, 0.6)]];
        let sig = rasterize_signature_pad_rgba(&strokes, SignatureInkColor::Blue).unwrap();
        assert_eq!((sig.width, sig.height), (480, 180));
        let sig_rgba = sig.image.to_rgba8();
        assert!(sig_rgba.as_raw().chunks_exact(4).any(|px| px[3] > 200 && px[2] == 178));

        let tmp = std::env::temp_dir().join("micropdf_m2_assets_test");
        let (sigs, stamps) = ensure_asset_subdirs(&tmp);
        assert!(sigs.is_dir() && stamps.is_dir());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_phase2_hypher_justified_wrapping_and_line_level_spread_pagination() {
        use super::markdown_view::{
            layout_blocks, paginate_book_pages, tokenize_spans, wrap_styled_words_ex,
            BookLayoutOpts, LaidOutBlock,
        };
        use super::ui_draw::FontFamily;
        use crate::markdown::{InlineSpan, MdBlock};
        use std::collections::HashMap;

        let opts = BookLayoutOpts {
            book_mode: true,
            font_family: FontFamily::BookSerif,
            line_mult: 1.56,
            word_spacing_px: 0.0,
            para_mult: 1.0,
            justify: true,
            hyphenate: true,
            hypher_lang: hypher::Lang::English,
        };
        let mut links = Vec::new();
        let text = "Typography extraordinary international characteristics communication representation considerations.";
        let words = tokenize_spans(&[InlineSpan::Text(text.to_string())], 16.0, &mut links, 0, opts);
        let lines = wrap_styled_words_ex(words, 165.0, 24.0, 16.0, opts);
        assert!(lines.len() >= 3, "Expected multi-line wrap, got {}", lines.len());
        assert!(lines[0].first_line_indent > 0.0, "Consecutive paragraph first line indent missing");
        assert!(!lines[0].is_last_in_para && lines.last().unwrap().is_last_in_para);
        let has_hyphen_break = lines[..lines.len() - 1]
            .iter()
            .any(|ln| ln.spans.last().is_some_and(|w| w.text.ends_with('-')));
        assert!(has_hyphen_break, "Expected hypher syllable hyphenation across narrow justified book column");

        // Build two paragraphs where the second long paragraph MUST split at line level across 2 book pages
        let long_sentence = "In the beginning the universe was created and every single carefully typeset line flows cleanly across the open spread without jarring empty gaps. ".repeat(6);
        let ast = vec![
            MdBlock::Paragraph(vec![InlineSpan::Text("Opening short paragraph.".to_string())]),
            MdBlock::Paragraph(vec![InlineSpan::Text(long_sentence)]),
        ];
        let mut code_blocks = Vec::new();
        let mut dims_cache = HashMap::new();
        let embedded = HashMap::new();
        let (blocks, _) = layout_blocks(
            &ast, 280.0, 16.0, 1.0, 0.0, &mut links, &mut code_blocks, &mut dims_cache, &embedded, None, true, None, opts, None,
        );
        let total_p2_lines = match &blocks[1] {
            LaidOutBlock::Paragraph { lines, .. } => lines.len(),
            _ => panic!("expected paragraph"),
        };
        assert!(total_p2_lines >= 8, "Expected >= 8 lines in paragraph 2, got {total_p2_lines}");

        // Choose a small page height (~5 lines tall) so paragraph 2 splits cleanly across multiple pages
        let pages = paginate_book_pages(&blocks, 130.0, true);
        assert!(pages.len() >= 3, "Expected cover + >=2 content pages, got {}", pages.len());
        assert!(pages[0].is_cover);
        let p2_slices: Vec<(usize, usize)> = pages[1..]
            .iter()
            .flat_map(|p| p.slices.iter())
            .filter(|s| s.block_idx == 1)
            .map(|s| (s.line_start, s.line_end))
            .collect();
        assert!(p2_slices.len() >= 2, "Long paragraph must split across >=2 pages at line granularity");
        assert_eq!(p2_slices.first().unwrap().0, 0);
        assert_eq!(p2_slices.last().unwrap().1, total_p2_lines);
        for pair in p2_slices.windows(2) {
            assert_eq!(pair[0].1, pair[1].0, "Line slices across page boundary must be contiguous with zero lost lines");
        }
    }

    #[test]
    fn test_phase2_epub_prefs_and_books_ini_roundtrip() {
        use super::book_ui::{
            parse_books_ini, serialize_books_ini, EpubBookData, EpubBookmark, EpubFontChoice,
            EpubHighlight, EpubReaderPrefs, LineSpacingPreset, MarginPreset,
        };
        use super::state::{PdfViewerApp, SessionConfig};
        use std::path::PathBuf;

        let mut cfg = SessionConfig::default();
        cfg.epub_prefs = EpubReaderPrefs {
            font_choice: EpubFontChoice::OsSerif("Georgia".to_string()),
            font_size_px: 19.5,
            line_spacing: LineSpacingPreset::Relaxed,
            line_spacing_mult: 1.75,
            word_spacing_px: 1.5,
            paragraph_spacing_mult: 1.30,
            margins: MarginPreset::Wide,
            margin_ratio: 0.22,
            margin_top: 0.14,
            margin_bottom: 0.12,
            margin_outer: 0.22,
            margin_inner: 0.15,
            justify: false,
            hyphenate: false,
            two_page_spread: false,
            page_curl_anim: false,
        };
        let ini = PdfViewerApp::serialize_session_ini(&cfg);
        let parsed = PdfViewerApp::parse_session_ini(&ini);
        assert_eq!(parsed.epub_prefs, cfg.epub_prefs);

        // Portable micropdf_books.ini annotations + bookmarks roundtrip
        let mut all_books = std::collections::BTreeMap::new();
        let mut book = EpubBookData::default();
        book.next_id = 2;
        book.highlights.push(EpubHighlight {
            id: 1,
            block_idx: 12,
            start_word: 3,
            end_word: 9,
            quote: "Call me | Ishmael\nChapter 1".to_string(),
            color_idx: 2,
            note: Some("Famous opening | line\nKeep for essay".to_string()),
        });
        book.bookmarks.push(EpubBookmark {
            block_idx: 12,
            page_num: 4,
            label: "Chapter 1: Loomings".to_string(),
        });
        all_books.insert("books/moby_dick.epub".to_string(), book.clone());
        let _ = PathBuf::from("books/moby_dick.epub");
        let saved_books = serialize_books_ini(&all_books);
        let parsed_books = parse_books_ini(&saved_books);
        assert_eq!(parsed_books.get("books/moby_dick.epub"), Some(&book));
    }

    #[test]
    fn test_epub_feedback_margins_chapter_breaks_search_and_curl() {
        use super::book_ui::{EpubReaderPrefs, MarginPreset};
        use super::markdown_view::{
            layout_blocks, paginate_book_pages, search_markdown_doc, BookLayoutOpts,
        };
        use super::state::MenuCategory;
        use super::ui_draw::{draw_apple_books_page_curl, FontFamily};
        use super::user_guide::USER_GUIDE_CHAPTERS;
        use crate::markdown::{InlineSpan, MarkdownDoc, MdBlock};
        use std::collections::HashMap;

        // 1. Top/vertical padding scales cleanly with Narrow / Normal / Wide and 4-side margin controls
        let mut prefs = EpubReaderPrefs::default();
        prefs.set_margin_preset(MarginPreset::Narrow);
        let (top_narrow, bot_narrow) = prefs.vertical_pad_px(800.0, 1.0);
        prefs.set_margin_preset(MarginPreset::Normal);
        let (top_normal, bot_normal) = prefs.vertical_pad_px(800.0, 1.0);
        prefs.set_margin_preset(MarginPreset::Wide);
        let (top_wide, bot_wide) = prefs.vertical_pad_px(800.0, 1.0);
        assert!(top_narrow < top_normal && top_normal < top_wide);
        assert!(bot_narrow < bot_normal && bot_normal < bot_wide);
        assert!(top_normal >= 44.0, "Normal top margin should be generous, got {top_normal}");

        prefs.set_margin_slider_norm(0.0);
        let (top_min, _) = prefs.vertical_pad_px(800.0, 1.0);
        prefs.set_margin_slider_norm(1.0);
        let (top_max, _) = prefs.vertical_pad_px(800.0, 1.0);
        assert!(top_min < top_max);

        // 2. Chapters separated by MdBlock::PageBreak MUST start on separate book pages
        // even when both chapters are tiny and page height is huge.
        let ast = vec![
            MdBlock::Heading { level: 1, spans: vec![InlineSpan::Text("Chapter 1".into())] },
            MdBlock::Paragraph(vec![InlineSpan::Text("Short first chapter.".into())]),
            MdBlock::PageBreak,
            MdBlock::Heading { level: 1, spans: vec![InlineSpan::Text("Chapter 2".into())] },
            MdBlock::Paragraph(vec![InlineSpan::Text("Short second chapter.".into())]),
        ];
        let opts = BookLayoutOpts {
            book_mode: true,
            font_family: FontFamily::BookSerif,
            line_mult: 1.5,
            word_spacing_px: 0.0,
            para_mult: 1.0,
            justify: true,
            hyphenate: false,
            hypher_lang: hypher::Lang::English,
        };
        let mut links = Vec::new();
        let mut code_blocks = Vec::new();
        let mut dims_cache = HashMap::new();
        let embedded = HashMap::new();
        let (blocks, _) = layout_blocks(
            &ast, 400.0, 16.0, 1.0, 0.0, &mut links, &mut code_blocks, &mut dims_cache, &embedded, None, true, None, opts, None,
        );
        let pages = paginate_book_pages(&blocks, 900.0, false);
        assert_eq!(pages.len(), 2, "Two chapters separated by PageBreak must produce 2 separate pages");
        assert!(pages[0].slices.iter().all(|s| s.ast_block_idx < 2));
        assert!(pages[1].slices.iter().all(|s| s.ast_block_idx >= 3));

        // 3. Full-text search across MarkdownDoc (EPUB, Markdown, LaTeX)
        let md_doc = MarkdownDoc {
            title: "Search Book".into(),
            blocks: vec![
                MdBlock::Heading { level: 1, spans: vec![InlineSpan::Text("Quantum Mechanics".into())] },
                MdBlock::Paragraph(vec![InlineSpan::Text("A cat sits in a catalog with another Cat.".into())]),
                MdBlock::Blockquote(vec![MdBlock::Paragraph(vec![InlineSpan::Text("Every quantum state evolves.".into())])]),
            ],
            headings: Vec::new(),
            embedded_images: HashMap::new(),
            book_meta: None,
        };
        assert_eq!(search_markdown_doc(&md_doc, "quantum", false, false).len(), 2);
        assert_eq!(search_markdown_doc(&md_doc, "Quantum", true, false).len(), 1);
        assert_eq!(search_markdown_doc(&md_doc, "cat", false, false).len(), 3);
        assert_eq!(search_markdown_doc(&md_doc, "cat", false, true).len(), 2);
        assert_eq!(search_markdown_doc(&md_doc, "Cat", true, true).len(), 1);

        // 4. Apple Books 3D hand page-curl renderer paints cleanly into CPU softbuffer
        let (w, h) = (320u32, 200u32);
        let mut cur_buf = vec![0x00FB_F8F1u32; (w * h) as usize];
        let prev_buf = vec![0x00E8_E2D5u32; (w * h) as usize];
        let before = cur_buf.clone();
        draw_apple_books_page_curl(
            &mut cur_buf, w, h, &prev_buf, 10, 10, 300, 180, 0.45, 1, 0x00FB_F8F1, 1.0,
        );
        assert_ne!(cur_buf, before, "Forward 3D page curl must render curved peel onto frame buffer");
        draw_apple_books_page_curl(
            &mut cur_buf, w, h, &prev_buf, 10, 10, 300, 180, 0.55, -1, 0x001B_1E24, 1.0,
        );

        // 5. Global wording: Open Documents & Find in the document
        assert!(MenuCategory::File.items().iter().any(|it| it.contains("Open Documents")));
        assert!(MenuCategory::Edit.items().iter().any(|it| it.contains("Find in the document")));
        for ch in USER_GUIDE_CHAPTERS {
            for b in ch.blocks {
                let txt = match b {
                    super::user_guide::GuideBlock::Heading(s)
                    | super::user_guide::GuideBlock::Paragraph(s)
                    | super::user_guide::GuideBlock::Tip(s) => *s,
                    super::user_guide::GuideBlock::Step { text, .. } => *text,
                };
                assert!(!txt.contains("Open PDF"), "Stale 'Open PDF' wording in User Guide: {txt}");
                assert!(!txt.contains("Find Text in PDF"), "Stale 'Find Text in PDF' wording in User Guide: {txt}");
            }
        }
    }

    /// Generates authentic pixel-accurate PNG screenshots of the new Distinct UI Skin
    /// directly from MicroPDF's CPU `softbuffer` renderer into `docs/screenshots/`.
    /// Run via:
    /// `MICROPDF_PDFIUM_DIR=/path/to/pdfium cargo test --release --locked generate_distinct_ui_screenshots -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn generate_distinct_ui_screenshots() {
        use super::state::{InputMode, PdfViewerApp, ReadingFilter};
        use super::theme::{UiSkin, UiThemeMode};
        use crate::engine::PdfEngine;
        use crate::zip_mini::ZipWriter;
        use std::path::PathBuf;
        use std::time::{Duration, Instant};

        fn save_u32_rgb_png(buf: &[u32], w: u32, h: u32, path: &std::path::Path) {
            let mut rgb = Vec::with_capacity((w * h * 3) as usize);
            for &px in buf {
                rgb.push(((px >> 16) & 0xFF) as u8);
                rgb.push(((px >> 8) & 0xFF) as u8);
                rgb.push((px & 0xFF) as u8);
            }
            let img = image::RgbImage::from_raw(w, h, rgb).expect("valid rgb buffer");
            img.save(path).expect("save screenshot png");
        }

        let out_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("docs").join("screenshots");
        std::fs::create_dir_all(&out_dir).expect("create docs/screenshots");

        let tmp = std::env::temp_dir().join("micropdf_showcase_v17");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).expect("create tmp showcase dir");

        // 1. Sample Markdown document
        let md_path = tmp.join("Architecture_Notes.md");
        let md_text = r#"# MicroPDF v1.7 Architecture

MicroPDF renders every menu, tab, sidebar, and document page directly into a CPU frame buffer with **zero GPU overhead** and *zero GUI toolkit bloat*.

## Key Design Principles

- **Portable-First**: All settings live in `micropdf.ini` beside the executable.
- **Bounded Memory**: Inactive tabs hold zero bitmaps; image caches evict cleanly.
- **Multi-Family Typography**: Embedded `BookSerif`, `UiSans`, and `CodeMono` fonts.

## Performance Snapshot

| Subsystem | Strategy | Peak Overhead |
| :--- | :--- | ---: |
| EPUB Layout | Lock-free font metrics + lazy images | 24 MB cap |
| PDF Zoom | 512x512 LRU tile cache | 16 MB cap |
| Page Curl | Single spread snapshot (freed on end) | 0 MB idle |

## Equation Support

Inline math like $E = mc^2$ and display equations render crisply offline:

$$\int_0^\infty e^{-x^2}\,dx = \frac{\sqrt{\pi}}{2}$$

```rust
pub fn render_frame(buffer: &mut [u32], width: u32, height: u32) {
    // Pure CPU antialiased rendering into 0x00RRGGBB
    draw_distinct_workspace(buffer, width, height);
}
```
"#;
        std::fs::write(&md_path, md_text).expect("write md");

        // 2. Sample LaTeX document
        let tex_path = tmp.join("Quantum_Notes.tex");
        let tex_text = r#"\title{Variational Principles in Quantum Mechanics}
\author{Dr. Elena Vance}

\section{Introduction}
In quantum mechanics, the time evolution of a pure state vector $\psi(x, t)$ is governed by the Schrödinger equation. MicroPDF parses sections, inline math, numbered equations, and citations cleanly offline.

\section{Hamiltonian Formulation}
The stationary states satisfy the eigenvalue problem shown in Equation~\eqref{eq:schrodinger}:

\begin{equation}
\label{eq:schrodinger}
\hat{H}\psi = \left(-\frac{\hbar^2}{2m}\nabla^2 + V(x)\right)\psi = E\psi
\end{equation}

\subsection{Expectation Value Bound}
For any normalized trial wavefunction $\phi$, the variational energy satisfies:

\begin{equation}
\label{eq:variational}
E_0 \le \frac{\langle \phi | \hat{H} | \phi \rangle}{\langle \phi | \phi \rangle}
\end{equation}

\section{Summary}
Equation~\eqref{eq:variational} provides a rigorous upper bound on the ground-state energy $E_0$ across atomic and molecular systems.
"#;
        std::fs::write(&tex_path, tex_text).expect("write tex");

        let engine = PdfEngine::new().expect("init pdfium");

        // 3. Sample PDF generated from Markdown via MicroPDF's own PDF exporter
        let pdf_path = tmp.join("Quarterly_Report.pdf");
        let pdf_md = crate::markdown::parse_markdown(
            r#"# Quarterly Engineering Report

**Prepared by:** MicroPDF Core Team  
**Quarter:** Q4 — Portable Release v1.7.0

## Executive Summary

MicroPDF delivers instant startup, crisp typography, and a unified reading and editing workflow across **PDF**, **EPUB**, **Markdown**, and **LaTeX** documents — all in a single portable folder with zero installer footprint.

## Release Highlights

| Feature | Status | Target Platforms |
| :--- | :--- | :--- |
| Distinct Contextual UI Skin | Shipped | Windows, macOS, Linux |
| Apple Books-Style EPUB Reader | Shipped | Windows, macOS, Linux |
| Markdown & LaTeX Split Studio | Shipped | Windows, macOS, Linux |
| Universal Ctrl+F Document Search | Shipped | Windows, macOS, Linux |

## Memory Discipline

By probing image headers during layout and decoding visible figures into a bounded 24 MB cache, even 15 MB illustrated e-books reflow instantaneously when changing UI zoom or typography margins.
"#,
            "Quarterly Engineering Report",
        );
        crate::markdown_pdf::export_markdown_to_pdf(
            engine.pdfium().expect("pdfium"),
            &pdf_md,
            &pdf_path,
            crate::markdown_pdf::MdPdfPageSize::Letter,
        )
        .expect("export sample pdf");

        // 4. Sample EPUB with generated cover PNG, nested TOC, and multi-chapter prose
        let epub_path = tmp.join("The_Voyage_of_the_Horizon.epub");
        let mut cover_img = image::RgbImage::new(240, 340);
        for (x, y, px) in cover_img.enumerate_pixels_mut() {
            let t = y as f32 / 340.0;
            let r = (24.0 + t * 28.0) as u8;
            let g = (48.0 + t * 54.0 + ((x as f32 / 240.0) * 18.0)) as u8;
            let b = (84.0 + t * 62.0) as u8;
            *px = image::Rgb([r, g, b]);
        }
        let mut cover_png = Vec::new();
        cover_img
            .write_to(&mut std::io::Cursor::new(&mut cover_png), image::ImageFormat::Png)
            .expect("encode cover png");

        let mut zw = ZipWriter::new();
        zw.add_stored("mimetype", b"application/epub+zip");
        zw.add_deflated(
            "META-INF/container.xml",
            br#"<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#,
        );
        zw.add_deflated(
            "OEBPS/content.opf",
            br#"<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>The Voyage of the Horizon</dc:title>
    <dc:creator>Clara Sterling</dc:creator>
    <dc:publisher>Meridian Press</dc:publisher>
    <dc:language>en-US</dc:language>
    <dc:description>An illustrated maritime chronicle of celestial navigation, quiet harbors, and the craft of bookmaking.</dc:description>
  </metadata>
  <manifest>
    <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
    <item id="cover" href="images/cover.png" media-type="image/png" properties="cover-image"/>
    <item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/>
    <item id="ch2" href="ch2.xhtml" media-type="application/xhtml+xml"/>
    <item id="ch3" href="ch3.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine>
    <itemref idref="ch1"/>
    <itemref idref="ch2"/>
    <itemref idref="ch3"/>
  </spine>
</package>"#,
        );
        zw.add_deflated("OEBPS/images/cover.png", &cover_png);
        zw.add_deflated(
            "OEBPS/nav.xhtml",
            br#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<body><nav epub:type="toc"><ol>
  <li><a href="ch1.xhtml">Chapter I: Departure at Dawn</a>
    <ol>
      <li><a href="ch1.xhtml#harbor">The Quiet Harbor</a></li>
      <li><a href="ch1.xhtml#compass">Setting the Compass</a></li>
    </ol>
  </li>
  <li><a href="ch2.xhtml">Chapter II: Across the Open Meridian</a></li>
  <li><a href="ch3.xhtml">Chapter III: Lanterns of the Far Coast</a></li>
</ol></nav></body></html>"#,
        );
        zw.add_deflated(
            "OEBPS/ch1.xhtml",
            br#"<html xmlns="http://www.w3.org/1999/xhtml">
<body>
  <h1>Chapter I: Departure at Dawn</h1>
  <p>Before the first silver light touched the breakwater, the harbor lay motionless beneath a pale amber sky. Along the timber wharf, brass lanterns swayed gently in the morning breeze while sailors coiled hemp lines and checked the chronometer for the long crossing ahead.</p>
  <h2 id="harbor">The Quiet Harbor</h2>
  <p>Every voyage begins in stillness. Inside the chartroom, leather-bound logbooks rested beside brass dividers and carefully annotated coastal charts. The navigator traced a delicate arc across the northern strait, noting prevailing currents, shoals, and the familiar rhythm of autumn tides.</p>
  <blockquote>"A well-typeset page, like a calm horizon, invites the eye to travel effortlessly without noticing the craft that holds it steady."</blockquote>
  <p>When the sails finally caught the offshore wind, the hull answered with a steady, reassuring murmur. Gulls wheeled above the stern, and the distant stone lighthouse shrank into a bright pinprick against the waking hills.</p>
  <h2 id="compass">Setting the Compass</h2>
  <p>By midmorning the open sea revealed its full expanse. Crisp whitecaps marched eastward under high cirrus clouds, and the crew settled into the familiar cadence of watches, sextant sightings, and quiet hours spent reading beneath the canvas awning.</p>
  <p>In the afternoon, the barometer held steady at thirty inches. The helmsman kept the bowsprit aligned with the distant swell while the captain recorded latitude, wind bearing, and water temperature in neat italic ink.</p>
  <p>As dusk gathered, the horizon softened from cobalt to slate violet, and the first stars emerged directly ahead of the masthead, promising a clear and unhurried night under sail.</p>
</body></html>"#,
        );
        zw.add_deflated(
            "OEBPS/ch2.xhtml",
            br#"<html xmlns="http://www.w3.org/1999/xhtml">
<body>
  <h1>Chapter II: Across the Open Meridian</h1>
  <p>Three days out from the coast, the ocean became a library of light and motion. Each morning brought a fresh chapter of trade winds, translucent turquoise swells, and long uninterrupted passages of reflection on deck.</p>
  <p>Beneath the skylight of the aft cabin, the navigator compared antique celestial tables with fresh noon observations. The precision of the instruments mirrored the harmony of the stars overhead, turning an empty expanse of water into a readable map.</p>
  <p>Toward evening a warm southerly breeze filled the mainsail, carrying the scent of distant rain and urging the vessel smoothly across the quiet meridian line toward the western islands.</p>
</body></html>"#,
        );
        zw.add_deflated(
            "OEBPS/ch3.xhtml",
            br#"<html xmlns="http://www.w3.org/1999/xhtml">
<body>
  <h1>Chapter III: Lanterns of the Far Coast</h1>
  <p>On the seventh night, a faint amber glow appeared along the western horizon. The lookout called from the crosstrees, and every hand gathered at the rail to watch the harbor beacons emerge through the coastal mist.</p>
  <p>By sunrise the anchor chain rattled softly into clear green water, bringing the crossing to a peaceful close.</p>
</body></html>"#,
        );
        std::fs::write(&epub_path, zw.finish()).expect("write epub");

        let mut app = PdfViewerApp::new(&engine, None).expect("init app");
        app.ui_skin = UiSkin::Distinct;
        app.ui_theme_mode = UiThemeMode::Light;
        app.reading_filter = ReadingFilter::WarmSepia;

        // Open all 4 document types so the tab bar showcases all 4 file-type icons!
        app.open_document_in_new_tab(pdf_path.clone()).expect("open pdf");
        app.open_document_in_new_tab(md_path.clone()).expect("open md");
        app.open_document_in_new_tab(tex_path.clone()).expect("open tex");
        app.open_document_in_new_tab(epub_path.clone()).expect("open epub");

        let (w, h) = (1440u32, 900u32);
        let mut buf = vec![0u32; (w * h) as usize];

        // Screenshot 1: Distinct EPUB Light (2-page open book spread + Book Drawer sidebar)
        app.show_bookmarks = true;
        app.show_aa_popover = false;
        app.epub_prefs.two_page_spread = true;
        app.render_frame_into_buffer(&mut buf, w, h, 1.0);
        // Step past cover onto first 2-page spread (Chapter I)
        app.step_md_magazine_spread(1, w, h.saturating_sub(100), 1.0);
        app.page_turn_anim = None;
        app.render_frame_into_buffer(&mut buf, w, h, 1.0);
        save_u32_rgb_png(&buf, w, h, &out_dir.join("01_epub_distinct_light.png"));

        // Screenshot 2: Distinct EPUB with redesigned Aa Typography & Reading Popover open
        app.show_bookmarks = true;
        app.show_aa_popover = true;
        app.render_frame_into_buffer(&mut buf, w, h, 1.0);
        save_u32_rgb_png(&buf, w, h, &out_dir.join("02_epub_aa_typography_popover.png"));

        // Screenshot 3: Distinct EPUB Dark Mode + Apple Books 3D Page Curl + Universal Search
        app.show_aa_popover = false;
        app.show_bookmarks = false;
        app.ui_theme_mode = UiThemeMode::Dark;
        app.reading_filter = ReadingFilter::DarkInvert;
        app.render_frame_into_buffer(&mut buf, w, h, 1.0);
        app.execute_text_search("harbor");
        app.input_mode = InputMode::SearchText {
            query_input: "harbor".to_string(),
        };
        app.render_frame_into_buffer(&mut buf, w, h, 1.0);
        // Trigger a live 3D page-curl mid-frame (progress ~42%)
        let prev_y = app.view.scroll_y;
        app.step_md_magazine_spread(1, w, h.saturating_sub(100), 1.0);
        if let Some(ref mut anim) = app.page_turn_anim {
            anim.started_at = Instant::now() - Duration::from_millis(180);
            anim.duration_ms = 450;
            anim.from_scroll_y = Some(prev_y);
        }
        app.render_frame_into_buffer(&mut buf, w, h, 1.0);
        save_u32_rgb_png(&buf, w, h, &out_dir.join("03_epub_page_curl_dark.png"));

        // Clear search & anim for subsequent screenshots
        app.page_turn_anim = None;
        app.input_mode = InputMode::Normal;
        app.md_search_matches.clear();
        app.search.query.clear();

        // Screenshot 4: Distinct Markdown Split Studio (Light)
        app.ui_theme_mode = UiThemeMode::Light;
        app.reading_filter = ReadingFilter::Normal;
        app.switch_to_tab(1);
        app.show_bookmarks = true;
        app.md_editor_mode = super::text_editor::MdEditorMode::Split;
        app.ensure_md_editor_initialized();
        app.render_frame_into_buffer(&mut buf, w, h, 1.0);
        save_u32_rgb_png(&buf, w, h, &out_dir.join("04_markdown_studio_split.png"));

        // Screenshot 5: Distinct LaTeX Academic Studio (Dark)
        app.ui_theme_mode = UiThemeMode::Dark;
        app.switch_to_tab(2);
        app.show_bookmarks = true;
        app.md_editor_mode = super::text_editor::MdEditorMode::Split;
        app.ensure_md_editor_initialized();
        app.render_frame_into_buffer(&mut buf, w, h, 1.0);
        save_u32_rgb_png(&buf, w, h, &out_dir.join("05_latex_studio_dark.png"));

        // Screenshot 6: Distinct PDF Studio (Light)
        app.ui_theme_mode = UiThemeMode::Light;
        app.reading_filter = ReadingFilter::Normal;
        app.switch_to_tab(0);
        app.show_bookmarks = false;
        app.render_frame_into_buffer(&mut buf, w, h, 1.0);
        save_u32_rgb_png(&buf, w, h, &out_dir.join("06_pdf_distinct_light.png"));

        let _ = std::fs::remove_dir_all(&tmp);
        println!("Generated 6 screenshots in {}", out_dir.display());
    }

    #[test]
    fn test_ten_ux_tweaks_regressions() {
        use super::book_ui::{
            AaPopoverHit, BookSidebarHit, BookSidebarTab, EpubBookmark, EpubHighlight,
            EpubReaderPrefs,
        };
        use super::markdown_view::{layout_blocks, BookLayoutOpts, LaidOutBlock};
        use super::state::{InputMode, MenuCategory, PdfViewerApp, SessionConfig};
        use super::theme::UiSkin;
        use super::toolbar::ToolbarAction;
        use super::ui_draw::FontFamily;
        use crate::markdown::{BookMetadata, InlineSpan, MarkdownDoc, MdBlock, TocEntry};
        use std::collections::HashMap;
        use std::path::PathBuf;

        // 1. Independent 4-side EPUB margins: changing Top must NOT alter Inner/Spine, Bottom, or Outer
        let mut prefs = EpubReaderPrefs::default();
        let orig_inner = prefs.effective_inner_margin_ratio();
        let orig_outer = prefs.effective_margin_ratio();
        let orig_bottom = prefs.margin_bottom;
        prefs.set_margin_part_norm(0, 1.0); // Max Top margin
        assert!(prefs.margin_top > orig_bottom);
        assert!((prefs.effective_inner_margin_ratio() - orig_inner).abs() < 1e-5, "Top margin must not widen spine gap");
        assert!((prefs.effective_margin_ratio() - orig_outer).abs() < 1e-5, "Top margin must not alter outer side");
        assert!((prefs.margin_bottom - orig_bottom).abs() < 1e-5, "Top margin must not alter bottom");

        // 2. Line, word & paragraph spacing + separate Code & Preview font INI roundtrip
        let mut cfg = SessionConfig::default();
        cfg.md_code_font_px = 16.5;
        cfg.md_preview_font_px = 18.0;
        cfg.md_line_spacing = 1.75;
        cfg.md_word_spacing_px = 2.0;
        cfg.md_para_spacing_mult = 1.60;
        let ini = PdfViewerApp::serialize_session_ini(&cfg);
        let parsed = PdfViewerApp::parse_session_ini(&ini);
        assert!((parsed.md_code_font_px - 16.5).abs() < 0.01);
        assert!((parsed.md_preview_font_px - 18.0).abs() < 0.01);
        assert!((parsed.md_line_spacing - 1.75).abs() < 0.01);
        assert!((parsed.md_word_spacing_px - 2.0).abs() < 0.01);
        assert!((parsed.md_para_spacing_mult - 1.60).abs() < 0.01);

        // Verify paragraph spacing multiplier & word spacing increase layout height cleanly
        let ast = vec![
            MdBlock::Paragraph(vec![InlineSpan::Text("Alpha beta gamma delta.".into())]),
            MdBlock::Paragraph(vec![InlineSpan::Text("Second paragraph after gap.".into())]),
        ];
        let base_opts = BookLayoutOpts {
            book_mode: false,
            font_family: FontFamily::BookSerif,
            line_mult: 1.45,
            word_spacing_px: 0.0,
            para_mult: 1.0,
            justify: false,
            hyphenate: false,
            hypher_lang: hypher::Lang::English,
        };
        let wide_opts = BookLayoutOpts {
            line_mult: 1.85,
            word_spacing_px: 3.0,
            para_mult: 2.0,
            ..base_opts
        };
        let mut l1 = Vec::new();
        let mut cb1 = Vec::new();
        let mut d1 = HashMap::new();
        let emb = HashMap::new();
        let (b_base, h_base) = layout_blocks(&ast, 300.0, 15.0, 1.0, 0.0, &mut l1, &mut cb1, &mut d1, &emb, None, false, None, base_opts, None);
        let (_, h_wide) = layout_blocks(&ast, 300.0, 15.0, 1.0, 0.0, &mut l1, &mut cb1, &mut d1, &emb, None, false, None, wide_opts, None);
        assert!(matches!(b_base[0], LaidOutBlock::Paragraph { .. }));
        assert!(h_wide > h_base + 10.0, "Larger line/para spacing must increase total height");

        // 3. PdfViewerApp-backed checks (runs whenever PDFium shared library is available)
        let Ok(engine) = crate::engine::PdfEngine::new() else {
            return;
        };
        let app_empty = PdfViewerApp::new(&engine, None).expect("init empty app");
        assert!(!app_empty.menu_item_enabled(MenuCategory::Page, 0));
        assert!(!app_empty.menu_item_enabled(MenuCategory::Tools, 0));
        assert!(app_empty.toolbar_action_enabled(ToolbarAction::Open));
        assert!(!app_empty.toolbar_action_enabled(ToolbarAction::Save));
        assert!(!app_empty.toolbar_action_enabled(ToolbarAction::Print));

        // Separate Code vs Preview font sizes on Markdown tab via Aa handler + persistent Find bar
        let mut app = PdfViewerApp::new(&engine, None).expect("init app");
        app.ui_skin = UiSkin::Distinct;
        app.file_path = PathBuf::from("notes.md");
        app.markdown_doc = Some(MarkdownDoc {
            title: "Notes".into(),
            blocks: ast,
            headings: Vec::new(),
            embedded_images: HashMap::new(),
            book_meta: None,
        });
        assert!(app.menu_item_enabled(MenuCategory::File, 5)); // Save Document enabled for MD
        assert!(!app.menu_item_enabled(MenuCategory::Page, 0)); // PDF Page menu disabled
        assert!(app.toolbar_action_enabled(ToolbarAction::MdSave));

        let orig_code = app.md_code_font_px;
        let orig_prev = app.md_preview_font_px;
        app.handle_aa_popover_click(AaPopoverHit::CodeSizePlus);
        assert!(app.md_code_font_px > orig_code);
        assert!((app.md_preview_font_px - orig_prev).abs() < 0.01);
        app.handle_aa_popover_click(AaPopoverHit::SizePlus);
        assert!(app.md_preview_font_px > orig_prev);

        // Persistent Find bar stays open after handle_prompt_submission
        app.input_mode = InputMode::SearchText {
            query_input: "Alpha".to_string(),
        };
        app.handle_prompt_submission();
        assert!(matches!(app.input_mode, InputMode::SearchText { ref query_input } if query_input == "Alpha"));
        assert!(app.search.bar_focused);

        // 4. EPUB sidebar width, scrollbar across tabs, chapter Loc labels & chapter time remaining
        app.file_path = PathBuf::from("novel.epub");
        let many_toc: Vec<TocEntry> = (0..40)
            .map(|i| TocEntry {
                title: format!("Chapter {}", i + 1),
                level: 0,
                block_idx: i % 2,
                children: Vec::new(),
            })
            .collect();
        let mut long_ast = Vec::new();
        for i in 0..4 {
            long_ast.push(MdBlock::Heading {
                level: 1,
                spans: vec![InlineSpan::Text(format!("Chapter {}", i + 1))],
            });
            long_ast.push(MdBlock::Paragraph(vec![InlineSpan::Text("word ".repeat(260))]));
        }
        app.markdown_doc = Some(MarkdownDoc {
            title: "Novel".into(),
            blocks: long_ast,
            headings: Vec::new(),
            embedded_images: HashMap::new(),
            book_meta: Some(BookMetadata {
                title: "Novel".into(),
                author: Some("Author".into()),
                publisher: None,
                language: None,
                description: None,
                genre: None,
                cover_image_key: None,
                toc: many_toc,
            }),
        });
        app.show_bookmarks = true;
        assert!(app.sidebar_width_px(1.0) >= 315);
        assert!(!app.menu_item_enabled(MenuCategory::File, 5)); // Save disabled for read-only EPUB

        // Ensure scrollbar metrics overflow & click scrolls on Contents, Annotations & Bookmarks tabs
        for i in 0..25u64 {
            app.epub_book_data.highlights.push(EpubHighlight {
                id: i + 1,
                block_idx: 0,
                start_word: 0,
                end_word: 2,
                quote: format!("Quote {i}"),
                color_idx: 0,
                note: Some("Note".into()),
            });
            app.epub_book_data.bookmarks.push(EpubBookmark {
                block_idx: 0,
                page_num: (i + 1) as usize,
                label: format!("Bookmark {i}"),
            });
        }
        for tab in [BookSidebarTab::Contents, BookSidebarTab::Annotations, BookSidebarTab::Bookmarks] {
            app.book_sidebar_tab = tab;
            app.outline.bookmark_scroll_y = 0;
            let (_, _, _, tot, vis) = app.epub_sidebar_list_metrics(420, 64, 1.0);
            assert!(tot > vis, "Expected overflow for scrollbar on {tab:?}");
            app.handle_distinct_epub_sidebar_click(BookSidebarHit::ScrollbarTrack(1.0), 420, 64, 1.0);
            assert!(app.outline.bookmark_scroll_y > 0, "Scrollbar click must scroll {tab:?}");
        }

        app.ensure_md_layout(1280, 1.0);
        let time_lbl = app.epub_chapter_time_left_label().expect("Expected chapter time remaining");
        assert!(time_lbl.contains("left"), "Unexpected time-left label: {time_lbl}");
        let full_loc = app.epub_loc_and_time_label(1, 5);
        assert!(full_loc.contains("Loc. 1 of 5 ·"), "Expected combined Loc + time-left, got {full_loc}");
        assert!(app.epub_loc_for_block(0) >= 1);
    }

    #[test]
    fn test_milestone8_6_format_palettes_docx_cbz_and_cache_discipline() {
        use crate::comic::ComicArchive;
        use crate::docx_reader::parse_docx_bytes;
        use crate::markdown::parse_markdown;
        use crate::markdown_docx::export_markdown_to_docx;
        use crate::zip_mini::ZipWriter;
        use std::collections::HashSet;
        use super::theme::{DocKind, UiSkin, UiThemeMode};

        // 1. All 6 DocKinds must map from extensions and expose 6 distinct accents in Light & Dark
        let all_kinds = [
            DocKind::Pdf,
            DocKind::Markdown,
            DocKind::LaTeX,
            DocKind::Epub,
            DocKind::Word,
            DocKind::Comic,
        ];
        assert_eq!(DocKind::from_path(Path::new("doc.pdf")), DocKind::Pdf);
        assert_eq!(DocKind::from_path(Path::new("notes.md")), DocKind::Markdown);
        assert_eq!(DocKind::from_path(Path::new("paper.tex")), DocKind::LaTeX);
        assert_eq!(DocKind::from_path(Path::new("book.epub")), DocKind::Epub);
        assert_eq!(DocKind::from_path(Path::new("spec.docx")), DocKind::Word);
        assert_eq!(DocKind::from_path(Path::new("manga.cbz")), DocKind::Comic);

        for mode in [UiThemeMode::Light, UiThemeMode::Dark] {
            let mut accents = HashSet::new();
            for kind in all_kinds {
                let theme = mode.theme_for(UiSkin::Distinct, kind);
                assert!(
                    accents.insert(theme.accent),
                    "Duplicate Distinct accent color {:#08X} for {kind:?} in {mode:?}",
                    theme.accent
                );
            }
            assert_eq!(accents.len(), 6);
        }

        let tmp = std::env::temp_dir().join(format!(
            "micropdf_m8_6fmt_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&tmp).unwrap();

        // 2. Real Word (.docx) roundtrip -> headings TOC & blocks
        let docx_src_md = parse_markdown(
            "# Executive Summary\n\nIntro **bold** and *italic*.\n\n## Findings\n\n| Metric | Value |\n| --- | --- |\n| Speed | Fast |\n\n- Item A\n- Item B\n",
            "Executive Spec",
        );
        let docx_path = tmp.join("spec.docx");
        export_markdown_to_docx(&docx_src_md, &docx_path).expect("export synthetic docx");
        let docx_raw = std::fs::read(&docx_path).expect("read synthetic docx");
        let parsed_docx = parse_docx_bytes(&docx_raw, "Executive Spec").expect("parse synthetic docx");
        assert!(parsed_docx.headings.len() >= 2, "Expected Word Navigation Pane headings");
        assert!(!parsed_docx.blocks.is_empty(), "Expected Word parsed blocks");

        // 3. Real Comic (.cbz) with PNG + JPEG + WebP + ComicInfo.xml -> decode & RTL/Spread checks
        let encode_img = |r: u8, g: u8, b: u8, fmt: image::ImageFormat| -> Vec<u8> {
            let mut img = image::RgbaImage::new(16, 24);
            for p in img.pixels_mut() {
                *p = image::Rgba([r, g, b, 255]);
            }
            let mut out = Vec::new();
            image::DynamicImage::ImageRgba8(img)
                .write_to(&mut std::io::Cursor::new(&mut out), fmt)
                .expect("encode comic frame");
            out
        };
        let png_b = encode_img(220, 40, 60, image::ImageFormat::Png);
        let jpg_b = encode_img(40, 120, 220, image::ImageFormat::Jpeg);
        let webp_b = encode_img(30, 180, 90, image::ImageFormat::WebP);
        let mut zw = ZipWriter::new();
        zw.add_deflated(
            "ComicInfo.xml",
            br#"<?xml version="1.0" encoding="utf-8"?>
<ComicInfo>
  <Series>Neon Horizon</Series>
  <Title>Chapter 1</Title>
  <Writer>A. Mori</Writer>
  <Manga>YesAndRightToLeft</Manga>
</ComicInfo>"#,
        );
        zw.add_stored("p10.webp", &webp_b);
        zw.add_stored("p2.jpg", &jpg_b);
        zw.add_stored("p1.png", &png_b);
        let cbz_path = tmp.join("neon.cbz");
        std::fs::write(&cbz_path, zw.finish()).unwrap();

        let archive = ComicArchive::open(&cbz_path).expect("open synthetic cbz");
        assert_eq!(archive.pages, vec!["p1.png", "p2.jpg", "p10.webp"]);
        assert!(archive.info.as_ref().is_some_and(|i| i.manga_rtl));
        for idx in 0..3 {
            let bmp = archive.decode_page(idx).expect("decode comic page");
            assert_eq!((bmp.width, bmp.height), (16, 24));
        }
        assert_eq!(
            PdfViewerApp::comic_spread_visual_pages_for(3, 1, true, true),
            (Some(2), Some(1))
        );

        // 4. Full 6-tab PdfViewerApp integration (runs when PDFium shared library is available)
        if let Ok(engine) = crate::engine::PdfEngine::new() {
            let md_path = tmp.join("notes.md");
            let tex_path = tmp.join("paper.tex");
            let epub_path = tmp.join("book.epub");
            let pdf_path = tmp.join("report.pdf");
            let docx_export_pdf = tmp.join("spec_exported.pdf");
            std::fs::write(&md_path, "# Notes\n\nMarkdown body.\n").unwrap();
            std::fs::write(&tex_path, "\\documentclass{article}\n\\begin{document}\n\\section{Intro}\nHello \\LaTeX.\n\\end{document}\n").unwrap();

            let mut ezw = ZipWriter::new();
            ezw.add_stored("mimetype", b"application/epub+zip");
            ezw.add_deflated(
                "META-INF/container.xml",
                br#"<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
            );
            ezw.add_deflated(
                "OEBPS/content.opf",
                br#"<package xmlns="http://www.idpf.org/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Book</dc:title></metadata><manifest><item id="c1" href="c1.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c1"/></spine></package>"#,
            );
            ezw.add_deflated("OEBPS/c1.xhtml", b"<html><body><h1>Ch 1</h1><p>EPUB body.</p></body></html>");
            std::fs::write(&epub_path, ezw.finish()).unwrap();

            crate::markdown_pdf::export_markdown_to_pdf(
                engine.pdfium().expect("pdfium"),
                &docx_src_md,
                &pdf_path,
                crate::markdown_pdf::MdPdfPageSize::A4,
            )
            .expect("create sample pdf");
            crate::markdown_pdf::export_markdown_to_pdf(
                engine.pdfium().expect("pdfium"),
                &parsed_docx,
                &docx_export_pdf,
                crate::markdown_pdf::MdPdfPageSize::A4,
            )
            .expect("export docx to pdf");
            assert!(std::fs::metadata(&docx_export_pdf).unwrap().len() > 200);

            let mut app = PdfViewerApp::new(&engine, Some(pdf_path)).expect("open pdf tab");
            app.ui_skin = UiSkin::Distinct;
            app.open_document_in_new_tab(md_path).expect("open md tab");
            app.open_document_in_new_tab(tex_path).expect("open tex tab");
            app.open_document_in_new_tab(epub_path).expect("open epub tab");
            app.open_document_in_new_tab(docx_path.clone()).expect("open docx tab");
            app.open_document_in_new_tab(cbz_path.clone()).expect("open cbz tab");

            assert_eq!(app.tabs.len(), 6, "All 6 formats should be open in tabs");
            assert_eq!(app.active_doc_kind(), DocKind::Comic);
            assert!(app.comic.prefs.rtl_manga, "ComicInfo.xml must enable RTL Manga on open");
            assert!(app.ensure_comic_page_cached(0).is_some());
            assert!(app.ensure_comic_thumb_cached(0, 120, 160).is_some());
            assert!(!app.comic.page_cache.is_empty());
            assert!(!app.comic.thumb_cache.is_empty());

            // Switching away from .cbz must flush all decoded comic pixel buffers immediately
            app.switch_to_tab(4);
            assert_eq!(app.active_doc_kind(), DocKind::Word);
            assert!(app.comic.page_cache.is_empty(), "Inactive CBZ tab must drop comic_page_cache");
            assert!(app.comic.thumb_cache.is_empty(), "Inactive CBZ tab must drop comic_thumb_cache");
        }

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_format_drawers_and_cbz_curl_polish() {
        use super::state::PdfViewerApp;
        use super::theme::{DocKind, UiSkin};
        use crate::comic::ComicArchive;

        // 1. Comic RTL & LTR spread pairing
        assert_eq!(PdfViewerApp::comic_spread_visual_pages_for(5, 1, true, false), (Some(1), Some(2)));
        assert_eq!(PdfViewerApp::comic_spread_visual_pages_for(5, 1, true, true), (Some(2), Some(1)));

        // 2. Full PdfViewerApp integration (when libpdfium is available)
        let Ok(engine) = crate::engine::PdfEngine::new() else {
            return;
        };
        let tmp = std::env::temp_dir().join(format!("micropdf_polish_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);
        let pdf_path = tmp.join("a.pdf");
        let md_path = tmp.join("b.md");
        let docx_path = tmp.join("c.docx");
        let cbz_path = tmp.join("d.cbz");
        engine.create_sample_pdf(&pdf_path, 3).expect("create sample pdf");
        std::fs::write(&md_path, "# Title\n\nBody.\n").unwrap();

        let md_for_docx = crate::markdown::parse_markdown("# Report\n\nWord body.\n", "Report");
        crate::markdown_docx::export_markdown_to_docx(&md_for_docx, &docx_path).expect("export docx");

        // Build valid 2-page CBZ
        let mut img_a = image::RgbaImage::new(24, 32);
        for p in img_a.pixels_mut() {
            *p = image::Rgba([220, 40, 40, 255]);
        }
        let mut png_a = Vec::new();
        image::DynamicImage::ImageRgba8(img_a)
            .write_to(&mut std::io::Cursor::new(&mut png_a), image::ImageFormat::Png)
            .unwrap();
        let mut zw = crate::zip_mini::ZipWriter::new();
        zw.add_deflated(
            "ComicInfo.xml",
            b"<ComicInfo><Series>CurlTest</Series><Manga>YesAndRightToLeft</Manga></ComicInfo>",
        );
        zw.add_stored("01.png", &png_a);
        zw.add_stored("02.png", &png_a);
        std::fs::write(&cbz_path, zw.finish()).unwrap();
        let _ = ComicArchive::open(&cbz_path).expect("valid cbz");

        let mut app = PdfViewerApp::new(&engine, None).expect("init empty app");
        assert_eq!(app.ui_skin, UiSkin::Docubench, "Docubench skin must be the app default");
        assert_eq!(app.format_rail_width_px(1.0), 0, "Rail hidden when no tabs are open");
        app.ui_skin = UiSkin::Distinct;

        app.open_document_in_new_tab(pdf_path).expect("open pdf");
        app.open_document_in_new_tab(md_path).expect("open md");
        app.open_document_in_new_tab(docx_path).expect("open docx");
        app.open_document_in_new_tab(cbz_path).expect("open cbz");

        let rail = app.format_rail_items();
        assert_eq!(rail[0], (None, 4));
        assert!(rail.contains(&(Some(DocKind::Pdf), 1)));
        assert!(rail.contains(&(Some(DocKind::Word), 1)));
        assert!(rail.contains(&(Some(DocKind::Comic), 1)));
        assert!(rail.contains(&(Some(DocKind::Markdown), 1)));
        assert_eq!(app.format_rail_width_px(1.0), 38);

        // Filter to Word drawer -> only tab 2 shown
        app.set_tab_format_filter(Some(DocKind::Word));
        assert_eq!(app.visible_tab_indices(), vec![2]);
        assert_eq!(app.active_tab, 2);

        // Switch back to All drawer -> all 4 tabs shown
        app.set_tab_format_filter(None);
        assert_eq!(app.visible_tab_indices(), vec![0, 1, 2, 3]);

        // Filter to Comic and verify RTL step triggers spread curl snapshot when cached
        app.ui_skin = UiSkin::Distinct;
        app.set_tab_format_filter(Some(DocKind::Comic));
        assert_eq!(app.active_tab, 3);
        app.comic.prefs.layout_mode = super::state::ComicLayoutMode::SinglePage;
        app.page_turn_anim_ms = 220;
        let _ = app.ensure_comic_page_cached(0);
        app.page_draw_rect = (100, 80, 240, 320);
        app.second_page_draw_rect = None;
        app.comic_step_page(1);
        assert_eq!(app.view.current_page_index, 1);
        let anim = app.page_turn_anim.as_ref().expect("CBZ single-page step must trigger spread curl");
        assert!(anim.prev_spread.is_some());
        assert_eq!(anim.direction, -1, "RTL Manga next-page visual curl sweeps left-to-right (-1)");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_tier3_v18_fixes_comprehensive() {
        use super::markdown_view::MarkdownHit;
        use super::overlays::OverlayHit;
        use super::state::{
            LandingPageMode, MenuCategory, PdfViewerApp, QuranPaneKind, ReadingFilter, SessionConfig,
        };
        use super::theme::{DocKind, UiThemeMode};

        // 1. #8 Config encryption defaults to ON & slot preferences roundtrip in INI
        let def_cfg = SessionConfig::default();
        assert!(def_cfg.encrypt_config, "encrypt_config must default to true");
        assert_eq!(
            def_cfg.quran_pane_slots,
            [QuranPaneKind::Arabic, QuranPaneKind::Translation, QuranPaneKind::Tafsir]
        );

        let Ok(engine) = crate::engine::PdfEngine::new() else {
            return;
        };
        let mut app = PdfViewerApp::new(&engine, None).expect("init empty app");
        assert!(app.encrypt_config, "App encrypt_config must default to true");

        // 2. #5 Clean startup: Classic landing page, Today hidden, NO password modal opened on startup
        assert_eq!(app.landing_page_mode, LandingPageMode::Classic);
        assert!(app.vault.stealth_hidden);
        assert!(!app.showing_today_tab);
        assert!(app.vault.modal.is_none());
        assert!(app.menu_item_enabled(MenuCategory::Help, 4), "Landing Page menu item must always be enabled");

        let tmp = std::env::temp_dir().join(format!("micropdf_v18_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);
        app.custom_session_ini_path = Some(tmp.join("test_session.ini"));

        // 3. #2 Dark/Light UI toggle automatically pairs NightAmber / PaperEInk reading mode
        app.ui_theme_mode = UiThemeMode::Light;
        app.reading_filter = ReadingFilter::Normal;
        app.toggle_ui_theme_mode();
        assert_eq!(app.ui_theme_mode, UiThemeMode::Dark);
        assert_eq!(app.reading_filter, ReadingFilter::NightAmber);
        app.toggle_ui_theme_mode();
        assert_eq!(app.ui_theme_mode, UiThemeMode::Light);
        assert_eq!(app.reading_filter, ReadingFilter::PaperEInk);

        // 4. #3 Classic Welcome buttons work when landing page is shown (Open, Favorites, Recent)
        app.landing_page_mode = LandingPageMode::Classic;
        app.showing_landing_tab = true;
        let rec_pdf = tmp.join("recent.pdf");
        engine.create_sample_pdf(&rec_pdf, 1).expect("sample pdf");
        app.recent_files = vec![rec_pdf.clone()];
        let (_, hits) = app.layout_welcome(1280, 900, 56, 26, 1.0);
        let open_btn = hits.iter().find(|h| h.hit == OverlayHit::WelcomeOpen).expect("WelcomeOpen hit");
        let fav_btn = hits.iter().find(|h| h.hit == OverlayHit::WelcomeFavorites).expect("WelcomeFavorites hit");
        let rec_btn = hits.iter().find(|h| h.hit == OverlayHit::WelcomeRecent(0)).expect("WelcomeRecent hit");
        assert_eq!(
            app.hit_test_welcome(open_btn.x as f64 + 8.0, open_btn.y as f64 + 8.0, 1280, 900, 56, 26, 1.0),
            Some(OverlayHit::WelcomeOpen)
        );
        assert_eq!(
            app.hit_test_welcome(fav_btn.x as f64 + 8.0, fav_btn.y as f64 + 8.0, 1280, 900, 56, 26, 1.0),
            Some(OverlayHit::WelcomeFavorites)
        );
        assert_eq!(
            app.hit_test_welcome(rec_btn.x as f64 + 8.0, rec_btn.y as f64 + 8.0, 1280, 900, 56, 26, 1.0),
            Some(OverlayHit::WelcomeRecent(0))
        );

        // 5. #1 PDF multi-line reading-order selection from middle of line 1 onto line 2
        let md_text = "First line alpha beta gamma delta\n\nSecond line epsilon zeta eta theta";
        let md_parsed = crate::markdown::parse_markdown(md_text, "MultiLine");
        let multi_pdf = tmp.join("multiline.pdf");
        crate::markdown_pdf::export_markdown_to_pdf(
            engine.pdfium().expect("pdfium"),
            &md_parsed,
            &multi_pdf,
            crate::markdown_pdf::MdPdfPageSize::A4,
        )
        .expect("export pdf");
        let loaded = engine.load_pdf_from_bytes_safe(std::fs::read(&multi_pdf).unwrap()).expect("load pdf");
        let (sx, sy, ex, ey) = {
            let pg = loaded.pages().get(0).expect("page 0");
            let txt = pg.text().expect("text");
            let txt_chars = txt.chars();
            let chars: Vec<_> = txt_chars.iter().collect();
            let c1 = &chars[chars.len() / 4];
            let c2 = &chars[chars.len() * 3 / 4];
            let b1 = c1.tight_bounds().unwrap_or_else(|_| c1.loose_bounds().unwrap());
            let b2 = c2.tight_bounds().unwrap_or_else(|_| c2.loose_bounds().unwrap());
            (
                b1.left().value,
                (b1.top().value + b1.bottom().value) * 0.5,
                b2.right().value,
                (b2.top().value + b2.bottom().value) * 0.5,
            )
        };
        let rects = crate::engine::PdfEngine::collect_line_rects_between_points(&loaded, 0, sx, sy, ex, ey)
            .expect("collect line rects");
        assert!(!rects.is_empty());

        // 6. #6 EPUB <dc:subject> genre parsing + Finish Page after last page + Vault Finish Logbook
        let epub_path = tmp.join("book.epub");
        let mut zw = crate::zip_mini::ZipWriter::new();
        zw.add_stored("mimetype", b"application/epub+zip");
        zw.add_deflated(
            "META-INF/container.xml",
            br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
        );
        zw.add_deflated(
            "OEBPS/content.opf",
            br#"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>Test EPUB Book</dc:title>
    <dc:creator>Ada Lovelace</dc:creator>
    <dc:subject>History &amp; Philosophy</dc:subject>
  </metadata>
  <manifest><item id="c1" href="ch1.xhtml" media-type="application/xhtml+xml"/></manifest>
  <spine><itemref idref="c1"/></spine>
</package>"#,
        );
        zw.add_deflated(
            "OEBPS/ch1.xhtml",
            br#"<html xmlns="http://www.w3.org/1999/xhtml"><body><h1>Chapter 1</h1><p>Short readable text.</p></body></html>"#,
        );
        std::fs::write(&epub_path, zw.finish()).unwrap();

        let parsed_epub = crate::epub::parse_epub_bytes(&std::fs::read(&epub_path).unwrap(), "book").expect("parse epub");
        let bmeta = parsed_epub.book_meta.as_ref().expect("book_meta");
        assert_eq!(bmeta.genre.as_deref(), Some("History & Philosophy"));

        app.open_document_in_new_tab(epub_path.clone()).expect("open epub");
        assert_eq!(app.active_doc_kind(), DocKind::Epub);
        let mut buf = vec![0u32; 1280 * 900];
        app.render_frame_into_buffer(&mut buf, 1280, 900, 1.0);
        let cache = app.md_layout.as_ref().expect("md_layout built");
        let last_sy = cache.book_pages.last().map(|p| p.start_y).unwrap();
        app.view.scroll_y = last_sy;
        app.render_frame_into_buffer(&mut buf, 1280, 900, 1.0);
        let star3_rect = app
            .md_active_hits
            .iter()
            .find(|h| h.hit == MarkdownHit::EpubFinishStar(3))
            .expect("EpubFinishStar(3) hitbox")
            .clone();
        let star5_rect = app
            .md_active_hits
            .iter()
            .find(|h| h.hit == MarkdownHit::EpubFinishStar(5))
            .expect("EpubFinishStar(5) hitbox")
            .clone();
        assert_eq!(
            app.hit_test_markdown_view(
                star3_rect.x as f64 + star3_rect.w as f64 * 0.5,
                star3_rect.y as f64 + star3_rect.h as f64 * 0.5,
            ),
            Some(MarkdownHit::EpubFinishStar(3))
        );

        app.handle_markdown_click(MarkdownHit::EpubFinishStar(3));
        assert_eq!(app.epub_finish_rating, 3);
        app.render_frame_into_buffer(&mut buf, 1280, 900, 1.0);
        let star_center_gold = |rect: &super::markdown_view::MdHitRect| {
            let cx = rect.x + rect.w as i32 / 2;
            let cy = rect.y + rect.h as i32 / 2;
            buf[(cy as usize) * 1280 + (cx as usize)] == 0x00F5_9E0B
        };
        assert!(star_center_gold(&star3_rect), "Selected star #3 center must be solid gold");
        assert!(!star_center_gold(&star5_rect), "Unselected star #5 center must be hollow");

        app.vault.unlocked = true;
        app.handle_markdown_click(MarkdownHit::EpubMarkFinished);
        assert_eq!(app.vault.data.finished_epubs.len(), 1);
        let logged = &app.vault.data.finished_epubs[0];
        assert_eq!(logged.title, "Test EPUB Book");
        assert_eq!(logged.author, "Ada Lovelace");
        assert_eq!(logged.genre, "History & Philosophy");
        assert_eq!(logged.rating, 3);
        assert!(!logged.finish_time.is_empty());

        // Clicking a star after marking finished updates the saved logbook rating immediately
        app.handle_markdown_click(MarkdownHit::EpubFinishStar(2));
        assert_eq!(app.vault.data.finished_epubs[0].rating, 2);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_markdown_unsaved_edits_survive_external_change() -> Result<()> {
        let engine = PdfEngine::new()?;
        let dir = std::env::temp_dir().join(format!("micropdf_h1_md_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let md_path = dir.join("draft.md");
        std::fs::write(&md_path, "# Original\nHello")?;

        let mut app = PdfViewerApp::new(&engine, None)?;
        app.open_document_in_new_tab(md_path.clone())?;
        let edited = "# Unsaved User Edit\nImportant notes";
        app.md_source = Some(edited.to_string());
        app.history.has_unsaved_edits = true;
        app.history.last_file_mtime =
            Some(std::time::SystemTime::now() - std::time::Duration::from_secs(5));

        std::fs::write(&md_path, "# External Disk Change\nOverwritten")?;
        let reloaded = app.check_and_auto_reload_active_file();
        assert!(!reloaded, "Auto-reload must not overwrite dirty Markdown edits");
        assert!(app.history.has_unsaved_edits, "has_unsaved_edits must remain true");
        assert_eq!(app.md_source.as_deref(), Some(edited));
        assert!(
            app.status_notice
                .as_deref()
                .is_some_and(|s| s.contains("unsaved edits")),
            "Unexpected notice: {:?}",
            app.status_notice
        );

        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn test_single_instance_accepts_non_pdf_formats_and_rejects_exe() -> Result<()> {
        let engine = PdfEngine::new()?;
        let dir = std::env::temp_dir().join(format!("micropdf_h2_ipc_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let lock_path = dir.join("instance.lock");
        let md_path = dir.join("readme.md");
        let exe_path = dir.join("evil.exe");
        std::fs::write(&md_path, "# Hello IPC Markdown")?;
        std::fs::write(&exe_path, b"MZ")?;

        assert!(is_acceptable_forwarded_document(&md_path));
        assert!(!is_acceptable_forwarded_document(&exe_path));

        let mut app = PdfViewerApp::new(&engine, None)?;
        app.start_single_instance_listener(Some(lock_path.clone()))?;
        assert!(try_forward_to_running_instance(&md_path, Some(&lock_path)));

        let t0 = std::time::Instant::now();
        let mut opened = 0;
        while opened == 0 && t0.elapsed() < std::time::Duration::from_millis(250) {
            opened += app.poll_single_instance_listener();
            if opened == 0 {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
        assert_eq!(opened, 1, "Markdown file must open via single-instance IPC");
        assert_eq!(app.file_path.file_name().and_then(|s| s.to_str()), Some("readme.md"));

        app.stop_single_instance_listener();
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn test_m1_modifier_shortcuts_and_undo_cap_24() -> Result<()> {
        use winit::keyboard::{Key, NamedKey};

        let engine = PdfEngine::new()?;
        let dir = std::env::temp_dir().join(format!("micropdf_part2_m1_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let pdf_path = dir.join("sample.pdf");
        engine.create_sample_pdf(&pdf_path, 3)?;

        let mut app = PdfViewerApp::new(&engine, Some(pdf_path))?;
        assert_eq!(super::state::MAX_UNDO_STATES, 24);
        assert_eq!(app.total_pages(), 3);
        assert!(app.history.undo_stack.is_empty());

        // Bare single keys and unshifted Delete must NOT trigger destructive PDF mutations
        for key_ch in ["d", "k", "r", "i"] {
            app.handle_key_input(Key::Character(key_ch.into()), Some(key_ch));
        }
        app.handle_key_input(Key::Named(NamedKey::Delete), None);
        assert_eq!(app.total_pages(), 3, "Bare keys must not delete PDF pages");
        assert!(
            app.history.undo_stack.is_empty(),
            "Bare keys must not mutate PDF document"
        );

        // Ctrl+R rotates page 90 degrees and records undo state
        app.cmd_or_ctrl_pressed = true;
        app.ctrl_pressed = true;
        app.handle_key_input(Key::Character("r".into()), Some("r"));
        app.cmd_or_ctrl_pressed = false;
        app.ctrl_pressed = false;
        assert_eq!(app.history.undo_stack.len(), 1);
        assert!(app.history.has_unsaved_edits);

        // Shift+Delete deletes the active page and records undo state
        app.shift_pressed = true;
        app.handle_key_input(Key::Named(NamedKey::Delete), None);
        app.shift_pressed = false;
        assert_eq!(app.total_pages(), 2);
        assert_eq!(app.history.undo_stack.len(), 2);

        // Undo ring buffer holds up to MAX_UNDO_STATES (24), more than legacy 8
        for _ in 0..26 {
            app.push_undo_snapshot();
        }
        assert_eq!(app.history.undo_stack.len(), 24);

        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn test_tab_switch_preserves_dirty_flags_and_bookmarks() -> Result<()> {
        let engine = PdfEngine::new()?;
        let dir = std::env::temp_dir().join(format!("micropdf_part2_tabs_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let md_a = dir.join("tab_a.md");
        let md_b = dir.join("tab_b.md");
        std::fs::write(&md_a, "Tab A body.\n\nAlpha.")?;
        std::fs::write(&md_b, "Tab B body.\n\nBeta.")?;

        let mut app = PdfViewerApp::new(&engine, Some(md_a))?;
        app.history.has_unsaved_edits = true;
        app.outline.bookmarks.push(crate::engine::Bookmark {
            serial: "1".to_string(),
            title: "Alpha Mark".to_string(),
            logical_page: "1".to_string(),
            page_index: 0,
            level: 0,
            uri: None,
        });

        app.open_document_in_new_tab(md_b)?;
        assert_eq!(app.active_tab, 1);
        assert!(!app.history.has_unsaved_edits, "New tab must start clean");
        assert!(app.outline.bookmarks.is_empty(), "New tab must have empty bookmarks");
        app.history.has_unsaved_edits = true;
        app.outline.bookmarks.push(crate::engine::Bookmark {
            serial: "1".to_string(),
            title: "Beta Mark".to_string(),
            logical_page: "2".to_string(),
            page_index: 1,
            level: 0,
            uri: None,
        });

        app.switch_to_tab(0);
        assert!(app.history.has_unsaved_edits, "Tab 0 dirty flag must persist");
        assert_eq!(app.outline.bookmarks.len(), 1);
        assert_eq!(app.outline.bookmarks[0].title, "Alpha Mark");

        app.switch_to_tab(1);
        assert!(app.history.has_unsaved_edits, "Tab 1 dirty flag must persist");
        assert_eq!(app.outline.bookmarks.len(), 1);
        assert_eq!(app.outline.bookmarks[0].title, "Beta Mark");

        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn test_background_job_runner_completes_export() -> Result<()> {
        let engine = PdfEngine::new()?;
        let dir = std::env::temp_dir().join(format!("micropdf_part2_bg_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let out_epub = dir.join("bg_export.epub");

        let mut app = PdfViewerApp::new(&engine, None)?;
        let doc = crate::markdown::parse_markdown("# Background Export\n\nHello EPUB.", "Bg Test");
        let dest = out_epub.clone();
        app.spawn_background_job("Exporting EPUB", move || {
            let result = crate::epub_export::export_markdown_doc_to_epub(&doc, &dest);
            super::state::BackgroundJobResult::MarkdownExportDone {
                kind_label: "EPUB",
                save_path: dest,
                default_name: "bg_export.epub".to_string(),
                result,
            }
        });
        assert!(app.has_active_bg_jobs());

        let t0 = std::time::Instant::now();
        let mut completed = false;
        while !completed && t0.elapsed() < std::time::Duration::from_secs(3) {
            completed = app.poll_background_jobs();
            if !completed {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        assert!(completed, "Background export job should complete within 3s");
        assert!(!app.has_active_bg_jobs());
        assert!(out_epub.exists(), "Exported EPUB file must exist on disk");
        assert!(
            app.status_notice
                .as_deref()
                .is_some_and(|s| s.contains("Exported EPUB")),
            "Unexpected status_notice: {:?}",
            app.status_notice
        );

        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn test_claude_review_hardening_fixes() -> Result<()> {
        let engine = PdfEngine::new()?;
        let dir = std::env::temp_dir().join(format!("micropdf_review_fixes_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;

        // N1: format-neutral save_temp_path (.pdf stays .pdf, .md uses .tmp)
        assert!(
            PdfEngine::save_temp_path(&dir.join("notes.md"))
                .to_string_lossy()
                .ends_with(".micropdf-save.tmp")
        );
        assert!(
            PdfEngine::save_temp_path(&dir.join("paper.pdf"))
                .to_string_lossy()
                .ends_with(".micropdf-save.pdf")
        );

        // N2: Toolbar Reload asks confirmation before discarding unsaved Markdown edits
        let md_path = dir.join("reload_guard.md");
        std::fs::write(&md_path, "# Disk Version\nOriginal")?;
        let mut app = PdfViewerApp::new(&engine, None)?;
        app.custom_session_ini_path = Some(dir.join("session.ini"));
        app.open_document_in_new_tab(md_path.clone())?;
        app.md_source = Some("# Unsaved User Edit".to_string());
        app.history.has_unsaved_edits = true;
        app.execute_toolbar_action(super::toolbar::ToolbarAction::MdReload);
        assert!(
            app.unsaved_changes_modal.is_some(),
            "N2: Reload must prompt confirmation when unsaved edits exist"
        );
        assert_eq!(app.md_source.as_deref(), Some("# Unsaved User Edit"));
        // Cancel keeps edits
        app.handle_unsaved_modal_click(super::doc_props_modal::UnsavedChangesHit::Cancel);
        assert!(app.unsaved_changes_modal.is_none());
        assert!(app.history.has_unsaved_edits);
        // Confirming Discard reloads disk content
        app.execute_toolbar_action(super::toolbar::ToolbarAction::MdReload);
        app.handle_unsaved_modal_click(super::doc_props_modal::UnsavedChangesHit::Discard);
        assert!(!app.history.has_unsaved_edits);
        assert_eq!(app.md_source.as_deref(), Some("# Disk Version\nOriginal"));

        // N5: Vault password enforces >= 6 Unicode chars (2 Bangla chars = 6 bytes must be rejected)
        app.vault.modal = Some(super::state::VaultModalState {
            mode: super::state::VaultModalMode::Setup,
            current_pw: String::new(),
            field1: "অআ".to_string(),
            field2: "অআ".to_string(),
            active_field: 0,
            show_chars: false,
            status_msg: None,
        });
        app.handle_vault_modal_click(super::state::VaultModalHit::Submit);
        assert!(
            app.vault.modal
                .as_ref()
                .and_then(|m| m.status_msg.as_deref())
                .is_some_and(|s| s.contains("6 characters")),
            "N5: 2-char Bangla password (6 bytes) must be rejected"
        );

        // Create vault with valid 6-char password & verify N3 revision increments
        app.vault.modal = Some(super::state::VaultModalState {
            mode: super::state::VaultModalMode::Setup,
            current_pw: String::new(),
            field1: "secret1".to_string(),
            field2: "secret1".to_string(),
            active_field: 0,
            show_chars: false,
            status_msg: None,
        });
        app.handle_vault_modal_click(super::state::VaultModalHit::Submit);
        assert!(app.vault.unlocked);
        assert!(app.vault.data.revision >= 1);

        // N4: Wrong password shows feedback by default and preserves pending_finished_epub
        app.lock_vault_now();
        app.vault.pending_finished_epub = Some(crate::vault::FinishedEpub {
            title: "Test Book".to_string(),
            author: String::new(),
            genre: String::new(),
            finish_date: "2026-12-06".to_string(),
            finish_time: "12:00".to_string(),
            pages: 100,
            rating: 5,
        });
        app.vault.stealth_on_wrong_pw = false;
        app.open_vault_password_modal();
        if let Some(ref mut m) = app.vault.modal {
            m.field1 = "wrongpw".to_string();
        }
        app.handle_vault_modal_click(super::state::VaultModalHit::Submit);
        assert!(
            app.vault.modal
                .as_ref()
                .and_then(|m| m.status_msg.as_deref())
                .is_some_and(|s| s.contains("Incorrect password")),
            "N4: Default mode must keep modal open with error"
        );
        assert!(
            app.vault.pending_finished_epub.is_some(),
            "N4: pending_finished_epub must be preserved on wrong password"
        );

        // N4: Opt-in stealth mode closes modal silently while still preserving pending_finished_epub
        app.vault.stealth_on_wrong_pw = true;
        if let Some(ref mut m) = app.vault.modal {
            m.field1 = "wrongpw".to_string();
        }
        app.handle_vault_modal_click(super::state::VaultModalHit::Submit);
        assert!(app.vault.modal.is_none(), "N4: Stealth mode must close modal silently");
        assert!(app.vault.pending_finished_epub.is_some());

        // N10: decrypt_vault rejects excessive Argon2id m_cost (> 131_072 KiB)
        let mut fake = vec![0u8; 96];
        fake[0..8].copy_from_slice(b"MPDFVLT1");
        fake[8] = 1;
        fake[9..13].copy_from_slice(&524_288u32.to_le_bytes());
        fake[13..17].copy_from_slice(&2u32.to_le_bytes());
        fake[17..21].copy_from_slice(&1u32.to_le_bytes());
        assert!(crate::vault::decrypt_vault(&fake, "secret1").is_err());

        // N12: OS local time is valid and DST (+1h) shifts prayer times by 60 minutes
        let (y, m, d, hr, mn, sec) = crate::prayer_times::local_now_civil_hms();
        assert!(y >= 2024 && (1..=12).contains(&m) && (1..=31).contains(&d) && hr < 24 && mn < 60 && sec < 60);
        let mut cfg_std = crate::vault::PrayerConfig::default();
        cfg_std.dst_mode = crate::vault::DstMode::Off;
        let mut cfg_dst = cfg_std.clone();
        cfg_dst.dst_mode = crate::vault::DstMode::On;
        let pt_std = crate::prayer_times::compute_prayer_times(2026, 6, 21, &cfg_std);
        let pt_dst = crate::prayer_times::compute_prayer_times(2026, 6, 21, &cfg_dst);
        assert_eq!(pt_dst.dhuhr, pt_std.dhuhr + 60);
        // R3: DstMode serialization roundtrip + legacy 0/1 compatibility
        assert_eq!(crate::vault::DstMode::from_code("0"), crate::vault::DstMode::Off);
        assert_eq!(crate::vault::DstMode::from_code("1"), crate::vault::DstMode::On);
        assert_eq!(crate::vault::DstMode::from_code("auto"), crate::vault::DstMode::Auto);
        assert_eq!(crate::vault::DstMode::Auto.next(), crate::vault::DstMode::On);
        assert_eq!(crate::vault::DstMode::On.next(), crate::vault::DstMode::Off);
        assert_eq!(crate::vault::DstMode::Off.next(), crate::vault::DstMode::Auto);

        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn test_r1_background_open_placeholder_tabs_and_concurrency() -> Result<()> {
        let Ok(engine) = PdfEngine::new() else {
            return Ok(());
        };
        let dir = std::env::temp_dir().join(format!("micropdf_r1_bg_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;

        let epub_a = dir.join("alpha.epub");
        let epub_b = dir.join("beta.epub");
        let pdf_path = dir.join("report.pdf");
        let docx_path = dir.join("notes.docx");
        let bad_epub = dir.join("corrupt.epub");

        let md_a = crate::markdown::parse_markdown("# Alpha Book\n\nChapter one text.", "Alpha");
        let md_b = crate::markdown::parse_markdown("# Beta Book\n\nChapter two text.", "Beta");
        let md_docx = crate::markdown::parse_markdown("# Notes\n\nWord paragraph.", "Notes");
        crate::epub_export::export_markdown_doc_to_epub(&md_a, &epub_a)?;
        crate::epub_export::export_markdown_doc_to_epub(&md_b, &epub_b)?;
        crate::markdown_docx::export_markdown_to_docx(&md_docx, &docx_path)?;
        engine.create_sample_pdf(&pdf_path, 2)?;
        std::fs::write(&bad_epub, b"not a valid epub archive")?;

        let wait_all_bg = |app: &mut PdfViewerApp<'_>| {
            let t0 = std::time::Instant::now();
            while app.has_active_bg_jobs() && t0.elapsed() < std::time::Duration::from_secs(5) {
                if !app.poll_background_jobs() {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            }
            assert!(!app.has_active_bg_jobs(), "Background jobs must drain within 5s");
        };

        // 1. Multi-job concurrency: opening two EPUBs back-to-back opens both without dropping either.
        let mut app = PdfViewerApp::new(&engine, None)?;
        app.bg_jobs.force_bg_open_in_tests = true;
        assert_eq!(
            app.open_document_with_outcome(epub_a.clone(), true)?,
            super::state::OpenOutcome::LoadingInBackground
        );
        assert_eq!(
            app.open_document_with_outcome(epub_b.clone(), true)?,
            super::state::OpenOutcome::LoadingInBackground
        );
        assert_eq!(app.tabs.len(), 2, "Both placeholder tabs must be reserved immediately");
        assert!(app.bg_jobs.active_loading_job_id.is_some());

        // Render active loading placeholder screen in both Light and Dark themes (no panic).
        let (w, h) = (800u32, 600u32);
        let mut fb = vec![0u32; (w * h) as usize];
        app.ui_theme_mode = super::theme::UiThemeMode::Light;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.ui_theme_mode = super::theme::UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);

        wait_all_bg(&mut app);
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.tabs[0].file_path, epub_a);
        assert_eq!(app.tabs[1].file_path, epub_b);
        assert!(app.tabs[0].loading_job_id.is_none());
        assert!(app.tabs[1].loading_job_id.is_none());
        assert!(app.markdown_doc.is_some(), "Active tab 1 must have parsed EPUB");
        app.switch_to_tab(0);
        assert!(app.markdown_doc.is_some(), "Tab 0 must also have parsed EPUB");

        // 2. Session restore [epub, pdf, docx] preserves exact tab order and active tab.
        let mut app2 = PdfViewerApp::new(&engine, None)?;
        app2.bg_jobs.force_bg_open_in_tests = true;
        app2.pending_restore_tabs = vec![
            super::state::SavedSessionTab {
                path: epub_a.clone(),
                page_index: 0,
                view_mode: super::state::ViewMode::FitWidth,
            },
            super::state::SavedSessionTab {
                path: pdf_path.clone(),
                page_index: 1,
                view_mode: super::state::ViewMode::FitPage,
            },
            super::state::SavedSessionTab {
                path: docx_path.clone(),
                page_index: 0,
                view_mode: super::state::ViewMode::FitWidth,
            },
        ];
        app2.pending_restore_active_tab = 1;
        app2.restore_pending_session();
        assert_eq!(app2.tabs.len(), 3, "Session restore must reserve all 3 tabs immediately");
        assert_eq!(app2.active_tab, 1, "Target active PDF tab must be selected");
        assert_eq!(app2.file_path, pdf_path);
        assert_eq!(app2.view.current_page_index, 1);

        // Simulate unsaved edits on the active PDF before background EPUB/DOCX finish.
        app2.history.has_unsaved_edits = true;
        app2.history.undo_generation = 42;

        wait_all_bg(&mut app2);
        assert_eq!(app2.tabs.len(), 3);
        assert_eq!(app2.tabs[0].file_path, epub_a);
        assert_eq!(app2.tabs[1].file_path, pdf_path);
        assert_eq!(app2.tabs[2].file_path, docx_path);
        assert_eq!(app2.active_tab, 1, "Active PDF tab must remain active");
        assert!(app2.doc.is_some(), "Active PDF doc must NOT be clobbered");
        assert!(app2.history.has_unsaved_edits, "Unsaved edits on active PDF must be preserved");
        assert_eq!(app2.history.undo_generation, 42);
        assert!(app2.tabs[0].markdown_doc.is_some(), "Tab 0 EPUB must be populated in place");
        assert!(app2.tabs[2].markdown_doc.is_some(), "Tab 2 DOCX must be populated in place");

        // 3. Closing a loading placeholder tab before completion discards the result safely.
        let mut app3 = PdfViewerApp::new(&engine, None)?;
        app3.bg_jobs.force_bg_open_in_tests = true;
        app3.load_document(pdf_path.clone())?;
        app3.history.has_unsaved_edits = true;
        assert_eq!(
            app3.open_document_with_outcome(epub_a.clone(), true)?,
            super::state::OpenOutcome::LoadingInBackground
        );
        assert_eq!(app3.tabs.len(), 2);
        app3.close_tab(1);
        assert_eq!(app3.tabs.len(), 1);
        wait_all_bg(&mut app3);
        assert_eq!(app3.tabs.len(), 1, "Closed loading tab result must be discarded");
        assert_eq!(app3.file_path, pdf_path);
        assert!(app3.doc.is_some());
        assert!(app3.history.has_unsaved_edits);

        // 4. Failed background parse removes its placeholder tab and surfaces error notice.
        assert_eq!(
            app3.open_document_with_outcome(bad_epub.clone(), true)?,
            super::state::OpenOutcome::LoadingInBackground
        );
        assert_eq!(app3.tabs.len(), 2);
        wait_all_bg(&mut app3);
        assert_eq!(app3.tabs.len(), 1, "Failed loading placeholder tab must be removed");
        assert!(
            app3.status_notice
                .as_deref()
                .is_some_and(|s| s.contains("Failed to open")),
            "Expected failure notice, got {:?}",
            app3.status_notice
        );

        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn test_m5_non_pdf_viewer_works_without_pdfium() -> Result<()> {
        let engine = PdfEngine::new_without_pdfium("simulated missing pdfium");
        assert!(!engine.has_pdfium());
        assert!(engine.pdfium().is_err());

        let dir = std::env::temp_dir().join(format!("micropdf_m5_nopdfium_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;

        let md_path = dir.join("note.md");
        let tex_path = dir.join("paper.tex");
        let epub_path = dir.join("book.epub");
        let docx_path = dir.join("doc.docx");
        let cbz_path = dir.join("comic.cbz");
        let fake_pdf_path = dir.join("missing_engine.pdf");

        std::fs::write(&md_path, "# Hello\n\nNo PDFium needed.\n")?;
        std::fs::write(&tex_path, "\\section{Intro}\nPure Rust LaTeX.\n")?;
        let parsed_md = crate::markdown::parse_markdown("# Book\n\nChapter 1.", "Book");
        crate::epub_export::export_markdown_doc_to_epub(&parsed_md, &epub_path)?;
        crate::markdown_docx::export_markdown_to_docx(&parsed_md, &docx_path)?;

        let img = image::RgbaImage::from_pixel(16, 16, image::Rgba([40, 120, 220, 255]));
        let mut png_bytes = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut png_bytes), image::ImageFormat::Png)?;
        let mut zw = crate::zip_mini::ZipWriter::new();
        zw.add_stored("01.png", &png_bytes);
        std::fs::write(&cbz_path, zw.finish())?;
        std::fs::write(&fake_pdf_path, b"%PDF-1.4\n%%EOF\n")?;

        let mut app = PdfViewerApp::new(&engine, None)?;
        assert!(
            app.status_notice
                .as_deref()
                .is_some_and(|s| s.contains("PDFium")),
            "Expected degraded-mode notice when PDFium is absent, got {:?}",
            app.status_notice
        );

        app.open_document_in_new_tab(md_path)?;
        app.open_document_in_new_tab(tex_path)?;
        app.open_document_in_new_tab(epub_path)?;
        app.open_document_in_new_tab(docx_path)?;
        app.open_document_in_new_tab(cbz_path)?;
        assert_eq!(app.tabs.len(), 5, "All 5 non-PDF formats must open without PDFium");

        // Render frames in both Light and Dark themes without PDFium.
        let (w, h) = (800u32, 600u32);
        let mut fb = vec![0u32; (w * h) as usize];
        app.ui_theme_mode = super::theme::UiThemeMode::Light;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.ui_theme_mode = super::theme::UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);

        // Attempting to open a PDF fails gracefully with a clear PDFium error.
        let pdf_err = app
            .open_document_in_new_tab(fake_pdf_path)
            .expect_err("Opening a PDF without PDFium must return a clean error");
        assert!(
            pdf_err.to_string().contains("PDFium"),
            "Unexpected error message: {pdf_err}"
        );
        assert_eq!(app.tabs.len(), 5, "Failed PDF open must not add or corrupt existing tabs");

        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn test_unified_title_menu_toolbar_bar() -> Result<()> {
        let engine = PdfEngine::new_without_pdfium("test");
        let mut app = PdfViewerApp::new(&engine, None)?;
        app.ui_skin = super::theme::UiSkin::Distinct;
        let (w, h) = (1280u32, 800u32);
        let mb_h = app.menu_bar_height_px(1.0);
        assert_eq!(mb_h, super::state::MENU_BAR_HEIGHT_LOGICAL);

        // Clickable MicroPDF app logo sits in the left inset and clears the File menu
        let (lx, ly, lsz) = app.app_logo_rect_px(mb_h, 1.0).expect("app logo rect");
        assert!(app.hit_test_app_logo((lx + (lsz / 2) as i32) as f64, (ly + (lsz / 2) as i32) as f64, mb_h, 1.0));
        let (file_x0, _) = app.menu_header_x_range(super::state::MenuCategory::File, 1.0);
        assert!(file_x0 >= app.menu_bar_left_inset_px(1.0));
        assert!(file_x0 > lx + lsz as i32);

        // Toolbar right-side widgets never overlap right-aligned window controls
        let tb_x = app.toolbar_start_x(1.0);
        let (widgets, _) = app.compute_inline_toolbar_layout(tb_x, w, mb_h, 1.0);
        let max_tb_right = w as i32 - app.window_controls_width_px(1.0);
        for wg in &widgets {
            assert!(
                wg.x + wg.w as i32 <= max_tb_right,
                "Toolbar widget {:?} overlapped window controls (right={}, max={})",
                wg.action,
                wg.x + wg.w as i32,
                max_tb_right
            );
        }

        #[cfg(not(target_os = "macos"))]
        {
            assert!(app.uses_custom_titlebar_controls());
            assert_eq!(
                app.hit_test_window_control((w - 10) as f64, 14.0, w, mb_h, 1.0),
                Some(super::state::WindowControlAction::Close)
            );
            assert_eq!(
                app.hit_test_window_control((w - 50) as f64, 14.0, w, mb_h, 1.0),
                Some(super::state::WindowControlAction::MaximizeRestore)
            );
            assert_eq!(
                app.hit_test_window_control((w - 90) as f64, 14.0, w, mb_h, 1.0),
                Some(super::state::WindowControlAction::Minimize)
            );
            assert_eq!(
                app.window_resize_direction_at_edge(1.0, 1.0, w, h, 1.0),
                Some(winit::window::ResizeDirection::NorthWest)
            );
            assert_eq!(
                app.window_resize_direction_at_edge((w - 1) as f64, (h - 1) as f64, w, h, 1.0),
                Some(winit::window::ResizeDirection::SouthEast)
            );
            assert_eq!(app.window_resize_direction_at_edge(400.0, 400.0, w, h, 1.0), None);
        }

        // Render both Light & Dark themes with unified titlebar without panicking
        let mut fb = vec![0u32; (w * h) as usize];
        app.ui_theme_mode = super::theme::UiThemeMode::Light;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.ui_theme_mode = super::theme::UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);

        // Fullscreen hides custom titlebar controls
        app.is_fullscreen = true;
        assert!(!app.uses_custom_titlebar_controls());
        assert_eq!(app.window_controls_width_px(1.0), 0);
        Ok(())
    }

    #[test]
    fn test_docubench_phase1_shell_chrome_and_toggles() -> Result<()> {
        use super::docubench_chrome::{
            AppMenuHit, DocubenchAppCategory, DocubenchRow1Hit, PreferencesHit, UiScalePopoverHit,
        };
        use super::screen::ActiveScreen;
        use super::state::{HomeHit, QuranHit, SessionConfig, StartupView};
        use super::theme::{UiSkin, UiThemeMode};

        let engine = PdfEngine::new()?;
        let mut app = PdfViewerApp::new(&engine, None)?;
        let tmp_dir = std::env::temp_dir().join(format!("micropdf_docubench_p1_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir)?;
        app.custom_session_ini_path = Some(tmp_dir.join("micropdf.ini"));

        // 1. Default skin is Docubench; startup_view round-trips for all 3 modes & all 3 skins
        assert_eq!(app.ui_skin, UiSkin::Docubench);
        assert_eq!(app.startup_view, StartupView::StartHub);
        for sv in StartupView::ALL {
            for skin in UiSkin::ALL {
                let mut cfg = SessionConfig::default();
                cfg.ui_skin = skin;
                cfg.startup_view = sv;
                let ini = PdfViewerApp::serialize_session_ini(&cfg);
                assert!(ini.contains(&format!("ui_skin={}", skin.to_ini_str())));
                assert!(ini.contains(&format!("startup_view={}", sv.to_ini_str())));
                let parsed = PdfViewerApp::parse_session_ini(&ini);
                assert_eq!(parsed.ui_skin, skin);
                assert_eq!(parsed.startup_view, sv);
            }
        }

        // 2. Chrome dimensions across Start Hub (30/0/0/22)
        let (w, h) = (1366u32, 768u32);
        assert_eq!(app.active_screen(), ActiveScreen::ClassicLanding);
        assert_eq!(app.menu_bar_height_px(1.0), 30);
        assert_eq!(app.tab_bar_height_px(1.0), 0);
        assert_eq!(app.format_rail_width_px(1.0), 0);
        assert_eq!(app.status_bar_height_px(1.0), 22);

        // 3. Strict stealth Vault: Today & Quran hidden on Row 1 when locked
        assert!(
            app.hit_test_docubench_row1(60.0, 15.0, w, 30, 1.0)
                != Some(DocubenchRow1Hit::TodayTab)
        );
        assert!(
            app.hit_test_docubench_row1(126.0, 15.0, w, 30, 1.0)
                != Some(DocubenchRow1Hit::QuranTab)
        );

        // Unlock -> Today & Quran both appear; Today dims = 30/0/0/0 (22 when toggled)
        app.vault.unlocked = true;
        app.vault.stealth_hidden = false;
        app.showing_today_tab = true;
        assert_eq!(app.active_screen(), ActiveScreen::Today);
        assert_eq!(app.menu_bar_height_px(1.0), 30);
        assert_eq!(app.tab_bar_height_px(1.0), 0);
        assert_eq!(app.status_bar_height_px(1.0), 0);
        app.show_bottom_bar_in_home_and_quran = true;
        assert_eq!(app.status_bar_height_px(1.0), 22);
        app.show_bottom_bar_in_home_and_quran = false;

        // 4. Today -> Quran via Prayer & Sun toggle pill; Quran removes left sidebar & shows `← Today`
        let lay_today = app.layout_today_page(w, h, 30, 0, 1.0);
        assert!(
            lay_today.hits.iter().any(|hb| hb.hit == HomeHit::OpenQuranTab),
            "Today Prayer & Sun header must include OpenQuranTab pill"
        );
        app.handle_today_click(HomeHit::OpenQuranTab);
        assert_eq!(app.active_screen(), ActiveScreen::QuranLanding);
        assert!(!app.quran.surahs.is_empty(), "Opening Quran must load surahs");
        assert_eq!(app.menu_bar_height_px(1.0), 30);
        assert_eq!(app.tab_bar_height_px(1.0), 0);
        assert_eq!(app.status_bar_height_px(1.0), 0);

        let mut fb = vec![0u32; (w * h) as usize];
        // Verify full-width Quran renders cleanly, left sidebar is gone, and `← Today` sits at top-left
        assert_eq!(
            app.hit_test_quran_landing(30.0, 54.0, w, h, 30, 0, 1.0),
            Some(super::state::UiHit::Quran(QuranHit::BackToToday)),
            "Docubench Quran must reclaim left edge and place BackToToday at top-left"
        );
        app.ui_theme_mode = UiThemeMode::Light;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.ui_theme_mode = UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);

        // Quran -> Today via BackToToday drops surahs
        app.handle_quran_click(QuranHit::BackToToday);
        assert_eq!(app.active_screen(), ActiveScreen::Today);
        assert!(app.quran.surahs.is_empty(), "Leaving Quran must drop surah cache");

        // Lock vault -> hides both Today and Quran and returns to Start Hub
        app.lock_vault_now();
        assert_eq!(app.active_screen(), ActiveScreen::ClassicLanding);
        assert!(!app.showing_today_tab && !app.showing_quran_tab);

        // 5. Document screen dims = 30/32/0/28 at 100% Menubar Height
        let pdf_path = tmp_dir.join("sample.pdf");
        engine.create_sample_pdf(&pdf_path, 2)?;
        app.open_document_in_new_tab(pdf_path)?;
        assert_eq!(app.active_screen(), ActiveScreen::Document);
        assert_eq!(app.menu_bar_height_px(1.0), 30);
        assert_eq!(app.tab_bar_height_px(1.0), 32);
        assert_eq!(app.format_rail_width_px(1.0), 0);
        assert_eq!(app.status_bar_height_px(1.0), 28);

        // 6. Cascading App Menu covers all 9 categories & opens Preferences modal
        app.app_menu_open = true;
        for cat in DocubenchAppCategory::ALL {
            app.app_menu_category = cat;
            app.ui_theme_mode = UiThemeMode::Light;
            app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        }
        app.execute_app_menu_hit(AppMenuHit::OpenPreferences);
        assert!(!app.app_menu_open);
        assert!(app.show_preferences_modal);
        // Verify text-only UI Font Size (100%–200%) does NOT alter overall UI scale or bar heights
        app.execute_preferences_hit(PreferencesHit::ScalePreset(150));
        assert!((app.ui_font_scale - 1.50).abs() < 0.01);
        assert!((app.ui_scale - 1.00).abs() < 0.01);
        assert_eq!(app.menu_bar_height_px(1.0), 30);
        assert_eq!(app.tab_bar_height_px(1.0), 32);
        app.execute_preferences_hit(PreferencesHit::ScaleReset);
        assert!((app.ui_font_scale - 1.00).abs() < 0.01);
        // Verify Menubar Height (100%–200%) scales Row 2 independently
        app.execute_preferences_hit(PreferencesHit::MenubarPreset(150));
        assert_eq!(app.tab_bar_height_px(1.0), 48);
        app.execute_preferences_hit(PreferencesHit::MenubarPreset(200));
        assert_eq!(app.tab_bar_height_px(1.0), 64);
        app.execute_preferences_hit(PreferencesHit::MenubarReset);
        assert_eq!(app.tab_bar_height_px(1.0), 32);
        // Verify Landing Page Alignment (Top vs Center) shifts Start Hub vertically
        let top_lay = app.compute_start_hub_layout(1440, 1000, 30, 22, 1.0);
        app.execute_preferences_hit(PreferencesHit::StartHubVAlign(state::StartHubVAlign::Center));
        let ctr_lay = app.compute_start_hub_layout(1440, 1000, 30, 22, 1.0);
        assert!(ctr_lay.hero.1 > top_lay.hero.1, "Center alignment must shift Start Hub hero down");
        app.execute_preferences_hit(PreferencesHit::StartHubVAlign(state::StartHubVAlign::Top));
        assert!(
            docubench_row2::STROKE_WIDTH_PRESETS
                .iter()
                .any(|&(w, _)| (w - 12.0).abs() < 0.01),
            "Stroke width presets must reach 12 pt"
        );
        app.prefs_skin_dropdown_open = true;
        app.ui_theme_mode = UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.execute_preferences_hit(PreferencesHit::SkinOption(UiSkin::Classic));
        assert_eq!(app.ui_skin, UiSkin::Classic);
        app.execute_preferences_hit(PreferencesHit::Close);
        assert!(!app.show_preferences_modal);

        // 7. UI 100% popover switches skin back to Docubench
        app.show_ui_scale_popover = true;
        app.ui_scale_skin_dropdown_open = true;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.execute_ui_scale_popover_hit(UiScalePopoverHit::SkinOption(UiSkin::Docubench));
        assert_eq!(app.ui_skin, UiSkin::Docubench);
        app.show_ui_scale_popover = false;

        // 7b. Ctrl+K opens Command Palette
        assert!(app.command_palette.is_none());
        app.ctrl_pressed = true;
        app.cmd_or_ctrl_pressed = true;
        app.shift_pressed = false;
        app.alt_pressed = false;
        app.handle_key_input(winit::keyboard::Key::Character("k".into()), None);
        assert!(app.command_palette.is_some(), "Ctrl+K must open Command Palette");
        app.command_palette = None;
        app.ctrl_pressed = false;
        app.cmd_or_ctrl_pressed = false;

        // Render Start Hub & Today in Light/Dark without panicking
        app.showing_landing_tab = true;
        app.ui_theme_mode = UiThemeMode::Light;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.ui_theme_mode = UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);

        app.vault.unlocked = true;
        app.showing_landing_tab = false;
        app.showing_today_tab = true;
        app.ui_theme_mode = UiThemeMode::Light;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.ui_theme_mode = UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);

        // 8. View -> 19 opens Preferences (not Customize Toolbar) in Docubench
        app.showing_today_tab = false;
        app.execute_menu_item(super::state::MenuCategory::View, 19);
        assert!(app.show_preferences_modal);
        assert!(!app.show_customize_toolbar);

        let _ = std::fs::remove_dir_all(&tmp_dir);
        Ok(())
    }

    #[test]
    fn test_docubench_phase2_row2_modes_and_bottom_bar() -> Result<()> {
        use super::bottom_bar::{BottomBarAction, PageFlowChoice};
        use super::docubench_row2::{popover_trigger_action, Row2Action, Row2Popover, Row2PopoverItem};
        use super::state::{PdfWorkspaceMode, ScrollMode, ViewMode};
        use super::text_editor::MdEditorMode;
        use super::theme::{UiSkin, UiThemeMode};
        use crate::engine::{AnnotationColor, PdfEngine};

        let engine = PdfEngine::new()?;
        let mut app = PdfViewerApp::new(&engine, None)?;
        let tmp_dir = std::env::temp_dir().join(format!("micropdf_phase2_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir)?;
        app.custom_session_ini_path = Some(tmp_dir.join("micropdf.ini"));

        let (w, h) = (1366u32, 768u32);
        let mut fb = vec![0u32; (w * h) as usize];
        app.ui_skin = UiSkin::Docubench;

        // 1. Open 2-page PDF
        let pdf_path = tmp_dir.join("phase2.pdf");
        engine.create_sample_pdf(&pdf_path, 2)?;
        app.open_document_in_new_tab(pdf_path)?;
        assert_eq!(app.active_screen(), super::screen::ActiveScreen::Document);

        let assert_no_overlap = |btns: &[super::docubench_row2::Row2Btn], label: &str| {
            let mut sorted: Vec<_> = btns.iter().collect();
            sorted.sort_by_key(|b| b.x);
            for b in &sorted {
                assert!(b.x >= 0 && b.x + b.w as i32 <= w as i32, "{label}: button out of bounds: x={} w={}", b.x, b.w);
            }
            for pair in sorted.windows(2) {
                assert!(
                    pair[0].x + pair[0].w as i32 <= pair[1].x,
                    "{label}: buttons overlap: ({}+{}) > {}",
                    pair[0].x,
                    pair[0].w,
                    pair[1].x
                );
            }
        };

        // 2. All 5 PDF modes keep Save, Undo, Redo, Print, Export pinned with zero overlap
        for mode in PdfWorkspaceMode::ALL {
            app.pdf_mode = mode;
            let lay = app.compute_docubench_row2_layout(w, 30, 32, 1.0);
            assert_no_overlap(&lay.buttons, mode.label());
            for req in [
                Row2Action::PdfSave,
                Row2Action::PdfUndo,
                Row2Action::PdfRedo,
                Row2Action::PdfPrint,
                Row2Action::PdfExportMenu,
            ] {
                assert!(
                    lay.buttons.iter().any(|b| b.action == req),
                    "PDF mode {} missing right utility {:?}",
                    mode.label(),
                    req
                );
            }
        }

        // 3. Popovers: Color, StrokeWidth(2) -> 3.5pt, Shape, HeaderFooterModal, trigger mapping
        app.pdf_mode = PdfWorkspaceMode::Annotate;
        app.execute_docubench_row2_action(Row2Action::ColorMenu, 1.0);
        assert_eq!(app.active_row2_popover, Some(Row2Popover::Color));
        app.execute_row2_popover_item(Row2PopoverItem::Color(AnnotationColor::Red), 1.0);
        assert_eq!(app.annotation_color, AnnotationColor::Red);
        assert!(app.active_row2_popover.is_none());

        app.execute_row2_popover_item(Row2PopoverItem::StrokeWidth(2), 1.0);
        assert!((app.annotation_stroke_width - 3.5).abs() < 0.01);

        app.execute_row2_popover_item(Row2PopoverItem::Shape(MouseMode::CircleShape), 1.0);
        assert_eq!(app.mouse_mode, MouseMode::CircleShape);

        app.execute_row2_popover_item(Row2PopoverItem::HeaderFooterModal, 1.0);
        assert!(app.header_footer_modal.is_some());
        app.header_footer_modal = None;

        assert_eq!(popover_trigger_action(Row2Popover::Shapes), Row2Action::ShapesMenu);

        // 4. Bottom Bar overhaul: no standalone TwoPage, TextView kept, fit_group_box, 5-mode Page Flow
        let bot = app.compute_bottom_bar_layout(w, h, 28, 1.0);
        assert!(!bot.widgets.iter().any(|bw| bw.action == BottomBarAction::TwoPage));
        assert!(bot.widgets.iter().any(|bw| bw.action == BottomBarAction::TextView));
        assert!(bot.fit_group_box.is_some());
        assert_eq!(app.page_flow_choices().len(), 5);

        app.ui_skin = UiSkin::Classic;
        assert_eq!(app.page_flow_choices().len(), 4);
        app.ui_skin = UiSkin::Distinct;
        assert_eq!(app.page_flow_choices().len(), 4);
        app.ui_skin = UiSkin::Docubench;

        app.apply_page_flow_choice(PageFlowChoice::TwoPageSpread);
        assert_eq!(app.effective_layout_mode(), ViewMode::TwoPageSpread);
        let bot_sp = app.compute_bottom_bar_layout(w, h, 28, 1.0);
        let flow_lbl = bot_sp
            .widgets
            .iter()
            .find(|bw| bw.action == BottomBarAction::Continuous)
            .and_then(|bw| bw.label.as_deref());
        assert_eq!(flow_lbl, Some("Spread"));

        app.apply_page_flow_choice(PageFlowChoice::Scroll(ScrollMode::SinglePage));
        assert_eq!(app.effective_layout_mode(), ViewMode::FitPage);

        // Offscreen render PDF Annotate + Color popover & 5-mode Page Flow popover in Light/Dark
        app.pdf_mode = PdfWorkspaceMode::Annotate;
        app.active_row2_popover = Some(Row2Popover::Color);
        app.ui_theme_mode = UiThemeMode::Light;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.ui_theme_mode = UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.active_row2_popover = None;

        app.show_scroll_mode_popover = true;
        app.ui_theme_mode = UiThemeMode::Light;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.ui_theme_mode = UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.show_scroll_mode_popover = false;

        // Start Hub slim 22px bottom bar
        app.showing_landing_tab = true;
        assert_eq!(app.status_bar_height_px(1.0), 22);
        assert_eq!(
            app.hit_test_bottom_bar(40.0, 760.0, w, h, 22, 1.0),
            Some(BottomBarAction::NotificationBoard)
        );
        assert_eq!(app.hit_test_bottom_bar(683.0, 760.0, w, h, 22, 1.0), None);
        app.ui_theme_mode = UiThemeMode::Light;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.ui_theme_mode = UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.showing_landing_tab = false;

        // 5. Markdown & LaTeX Row 2 + duplicate studio bar removal + Preview -> Split auto-switch
        let md_path = tmp_dir.join("note.md");
        std::fs::write(&md_path, "# Title\n\nBody")?;
        app.open_document_in_new_tab(md_path)?;
        let md_lay = app.compute_docubench_row2_layout(w, 30, 32, 1.0);
        assert_no_overlap(&md_lay.buttons, "Markdown");
        assert!(md_lay.buttons.iter().any(|b| b.action == Row2Action::DocExportPrint));

        app.md_editor_mode = MdEditorMode::Preview;
        app.md_editor = None;
        app.execute_docubench_row2_action(Row2Action::MdBold, 1.0);
        assert_eq!(app.md_editor_mode, MdEditorMode::Split);
        assert!(app.md_editor.is_some());
        assert_eq!(app.md_studio_bar_height_px(1.0), 0);
        app.ui_skin = UiSkin::Distinct;
        assert!(app.md_studio_bar_height_px(1.0) > 0);
        app.ui_skin = UiSkin::Docubench;
        app.ui_theme_mode = UiThemeMode::Light;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.ui_theme_mode = UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);

        let tex_path = tmp_dir.join("paper.tex");
        std::fs::write(&tex_path, "\\section{Intro}\n$x^2$")?;
        app.open_document_in_new_tab(tex_path)?;
        let tex_lay = app.compute_docubench_row2_layout(w, 30, 32, 1.0);
        assert_no_overlap(&tex_lay.buttons, "LaTeX");
        assert!(tex_lay.buttons.iter().any(|b| b.action == Row2Action::DocExportPrint));

        let _ = std::fs::remove_dir_all(&tmp_dir);
        Ok(())
    }

    #[test]
    fn test_docubench_phase3_left_rail_and_five_panels() -> Result<()> {
        use super::left_rail::{AnnotFilterChip, LeftSidebarHit, LeftSidebarPanel};
        use super::screen::ActiveScreen;
        use super::state::InputMode;
        use super::theme::{DocKind, UiSkin, UiThemeMode};
        use crate::engine::{AnnotationColor, PdfEngine};

        let engine = PdfEngine::new()?;
        let mut app = PdfViewerApp::new(&engine, None)?;
        let tmp_dir = std::env::temp_dir().join(format!("micropdf_phase3_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir)?;
        app.custom_session_ini_path = Some(tmp_dir.join("micropdf.ini"));

        let (w, h) = (1366u32, 768u32);
        let mut fb = vec![0u32; (w * h) as usize];
        app.ui_skin = UiSkin::Docubench;

        // 1. Rail is 0px on Start Hub, Today, and Quran
        assert_eq!(app.active_screen(), ActiveScreen::ClassicLanding);
        assert_eq!(app.docubench_nav_rail_width_px(1.0), 0);
        assert_eq!(app.sidebar_width_px(1.0), 0);
        app.vault.unlocked = true;
        app.showing_today_tab = true;
        assert_eq!(app.docubench_nav_rail_width_px(1.0), 0);
        app.showing_today_tab = false;
        app.showing_quran_tab = true;
        assert_eq!(app.docubench_nav_rail_width_px(1.0), 0);
        app.showing_quran_tab = false;

        // 2. Per-format rail panel counts
        assert_eq!(LeftSidebarPanel::rail_panels_for_doc_kind(DocKind::Pdf).len(), 5);
        assert_eq!(LeftSidebarPanel::rail_panels_for_doc_kind(DocKind::Epub).len(), 3);
        assert_eq!(LeftSidebarPanel::rail_panels_for_doc_kind(DocKind::Markdown).len(), 1);
        assert_eq!(LeftSidebarPanel::rail_panels_for_doc_kind(DocKind::LaTeX).len(), 1);
        assert_eq!(LeftSidebarPanel::rail_panels_for_doc_kind(DocKind::Word).len(), 1);
        assert_eq!(LeftSidebarPanel::rail_panels_for_doc_kind(DocKind::Comic).len(), 1);

        // 3. Open 3-page PDF, add a sticky note on page 1 (0-based 0)
        let pdf_path = tmp_dir.join("phase3.pdf");
        engine.create_sample_pdf(&pdf_path, 3)?;
        app.open_document_in_new_tab(pdf_path)?;
        assert_eq!(app.active_screen(), ActiveScreen::Document);
        assert_eq!(app.format_rail_width_px(1.0), 0);
        assert_eq!(app.docubench_nav_rail_width_px(1.0), 34);
        app.show_bookmarks = false;
        assert_eq!(app.sidebar_width_px(1.0), 34);

        app.ui_skin = UiSkin::Distinct;
        assert_eq!(app.format_rail_width_px(1.0), 38);
        app.ui_skin = UiSkin::Docubench;

        if let Some(ref mut doc) = app.doc {
            let _ = PdfEngine::add_sticky_note(doc, 0, 100.0, 600.0, "Phase 3 note", AnnotationColor::Yellow);
        }

        // 4. Thumbnails toggle opens (282px), renders lazily, jumps page, and clears cache on collapse
        app.toggle_or_switch_left_rail_panel(LeftSidebarPanel::Thumbnails);
        assert!(app.show_bookmarks);
        assert_eq!(app.sidebar_width_px(1.0), 282);
        app.update_left_sidebar_thumbnails(h, 62, 28, 1.0);
        assert!(!app.grid.thumbnail_cache.is_empty());
        app.execute_left_sidebar_hit(LeftSidebarHit::ThumbPage(2));
        assert_eq!(app.view.current_page_index, 2);
        app.ui_theme_mode = UiThemeMode::Light;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.ui_theme_mode = UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);

        app.toggle_or_switch_left_rail_panel(LeftSidebarPanel::Thumbnails);
        assert!(!app.show_bookmarks);
        assert_eq!(app.sidebar_width_px(1.0), 34);
        assert!(app.grid.thumbnail_cache.is_empty(), "Collapsing Thumbnails must clear thumbnail_cache");

        // 5. Bookmarks panel renders cleanly
        app.toggle_or_switch_left_rail_panel(LeftSidebarPanel::Bookmarks);
        assert!(app.show_bookmarks);
        app.ui_theme_mode = UiThemeMode::Light;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.ui_theme_mode = UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);

        // 6. Layers panel opens via open_pdf_layers_modal in Docubench (vs legacy modal in Classic)
        app.open_pdf_layers_modal();
        assert_eq!(app.effective_left_panel(), LeftSidebarPanel::Layers);
        assert!(app.left_layers_cache.is_some());
        app.ui_theme_mode = UiThemeMode::Light;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.ui_theme_mode = UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);

        // 7. Annotations panel loads annotations, filters, jumps, and drops cache on collapse
        app.toggle_or_switch_left_rail_panel(LeftSidebarPanel::Annotations);
        assert!(app.left_layers_cache.is_none());
        assert!(app.left_annots_cache.is_some());
        app.execute_left_sidebar_hit(LeftSidebarHit::AnnotFilter(AnnotFilterChip::Notes));
        assert_eq!(app.left_annots_cache.as_ref().unwrap().filter, AnnotFilterChip::Notes);
        app.execute_left_sidebar_hit(LeftSidebarHit::AnnotJump(0));
        assert_eq!(app.view.current_page_index, 0);
        app.ui_theme_mode = UiThemeMode::Light;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.ui_theme_mode = UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.toggle_or_switch_left_rail_panel(LeftSidebarPanel::Annotations);
        assert!(app.left_annots_cache.is_none());

        // 8. Ctrl+F opens Left Search Sidebar, suppresses floating overlay, extracts non-empty snippet
        app.open_find_ui();
        assert!(app.show_bookmarks);
        assert_eq!(app.effective_left_panel(), LeftSidebarPanel::Search);
        assert!(matches!(app.input_mode, InputMode::SearchText { .. }));
        assert!(app.search.bar_focused);
        assert!(app.hit_test_active_input_overlay(600.0, 90.0, w, 62, 1.0).is_none());

        app.execute_text_search("Sample");
        while app.search.incremental.is_some() {
            app.step_incremental_search(std::time::Duration::from_millis(50));
        }
        assert!(!app.search.matches.is_empty(), "Sample PDF should match 'Sample'");
        assert!(
            !app.search.matches[0].snippet.is_empty(),
            "SearchMatch.snippet must be populated"
        );
        app.execute_left_sidebar_hit(LeftSidebarHit::SearchCaseToggle);
        assert!(app.search.case_sensitive);
        app.execute_left_sidebar_hit(LeftSidebarHit::SearchWholeWordToggle);
        assert!(app.search.whole_word);
        if app.search.matches.len() > 1 {
            app.execute_left_sidebar_hit(LeftSidebarHit::SearchMatchRow(1));
            assert_eq!(app.search.current_match, 1);
        }
        app.ui_theme_mode = UiThemeMode::Light;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.ui_theme_mode = UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);

        // Classic still keeps PdfLayersModal behavior (not redirecting to Left Rail)
        app.ui_skin = UiSkin::Classic;
        app.input_mode = InputMode::Normal;
        app.open_pdf_layers_modal();
        assert!(app.left_layers_cache.is_none());
        assert_eq!(app.left_sidebar_panel, LeftSidebarPanel::Search);
        app.ui_skin = UiSkin::Docubench;

        // 9. Markdown Outline renders cleanly
        let md_path = tmp_dir.join("outline.md");
        std::fs::write(&md_path, "# One\n\nText\n\n## Two\n\nMore")?;
        app.open_document_in_new_tab(md_path)?;
        app.open_left_sidebar_panel(LeftSidebarPanel::Outline);
        app.ui_theme_mode = UiThemeMode::Light;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.ui_theme_mode = UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);

        let _ = std::fs::remove_dir_all(&tmp_dir);
        Ok(())
    }

    #[test]
    fn test_docubench_phase4_right_inspector_wave_a() -> Result<()> {
        use super::docubench_row2::Row2Action;
        use super::image_tools_modal::ExportImageScope;
        use super::inspector::{ExportEngine, InspectorHit, InspectorPanel};
        use super::ocr_modal::{OcrLangPreset, OcrMdOutput, OcrMode, OcrScope};
        use super::state::{InputMode, MouseMode, PdfViewerApp, PdfWorkspaceMode};
        use super::theme::{UiSkin, UiThemeMode};

        let engine = PdfEngine::new()?;
        let mut app = PdfViewerApp::new(&engine, None)?;
        app.ui_skin = UiSkin::Docubench;
        app.show_bookmarks = false;

        let w = 1366u32;
        let h = 768u32;
        let mut fb = vec![0u32; (w * h) as usize];
        let tmp_dir = std::env::temp_dir().join(format!(
            "micropdf_phase4_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir)?;

        // 1. Default closed state allocates nothing and gives 100% width
        assert!(!app.inspector_panel.is_open());
        assert_eq!(app.inspector_width_px(1.0), 0);
        assert_eq!(app.canvas_right_px(w, 1.0), w);

        let pdf_path = tmp_dir.join("phase4.pdf");
        engine.create_sample_pdf(&pdf_path, 3)?;
        app.open_document_in_new_tab(pdf_path)?;
        assert_eq!(app.inspector_width_px(1.0), 0);

        // 2. Row2 Export opens Export right inspector (280px, canvas_right = 1086)
        app.execute_docubench_row2_action(Row2Action::PdfExportMenu, 1.0);
        assert!(matches!(app.inspector_panel, InspectorPanel::Export(_)));
        assert_eq!(app.inspector_width_px(1.0), 280);
        assert_eq!(app.canvas_right_px(w, 1.0), 1086);

        // Vertical scrollbar stays strictly left of the 280px right inspector
        let sb = app.vertical_scrollbar_geometry(w, h, 62, 28, 1.0);
        let (tx, _, _, _, _, _) = sb.expect("multi-page PDF should have vertical scrollbar");
        assert!(
            tx < 1086,
            "scrollbar track x={tx} must stay left of canvas_right=1086"
        );

        // Hit-test Close button (top-right inside inspector) & Export CTA (bottom footer)
        let close_hit = app.hit_test_docubench_right_inspector(1344.0, 80.0, w, h, 62, 28, 1.0);
        assert_eq!(close_hit, Some(InspectorHit::Close));
        let cta_hit = app.hit_test_docubench_right_inspector(1226.0, 717.0, w, h, 62, 28, 1.0);
        assert_eq!(cta_hit, Some(InspectorHit::ExportRun));

        // Render Export (Excel + Images) in Light & Dark
        app.execute_inspector_hit(InspectorHit::ExcelMode(crate::export::ExcelExportMode::Lattice));
        app.execute_inspector_hit(InspectorHit::ExcelLayout(crate::export::ExcelTableLayout::SeparateSheets));
        app.execute_inspector_hit(InspectorHit::ExcelCommaDecimals);
        app.ui_theme_mode = UiThemeMode::Light;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.ui_theme_mode = UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);

        app.execute_inspector_hit(InspectorHit::ExportEngine(ExportEngine::Images));
        app.execute_inspector_hit(InspectorHit::ImageFormat(crate::engine::ImageExportFormat::Jpeg));
        app.execute_inspector_hit(InspectorHit::ImageDpi(300));
        app.execute_inspector_hit(InspectorHit::ImageScope(ExportImageScope::Custom));
        app.ui_theme_mode = UiThemeMode::Light;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.ui_theme_mode = UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);

        // Toggle closes Export inspector
        app.execute_docubench_row2_action(Row2Action::PdfExportMenu, 1.0);
        assert!(!app.inspector_panel.is_open());
        assert_eq!(app.canvas_right_px(w, 1.0), w);

        // 3. Mutual exclusion: Export -> Optimize -> Ocr -> ObjectEdit
        app.open_export_inspector(ExportEngine::Word);
        assert!(matches!(app.inspector_panel, InspectorPanel::Export(_)));

        app.open_optimize_prompt();
        assert_eq!(app.input_mode, InputMode::Normal);
        assert!(matches!(app.inspector_panel, InspectorPanel::Optimize(_)));
        app.execute_inspector_hit(InspectorHit::OptPreset(0));
        app.execute_inspector_hit(InspectorHit::OptColor(2)); // 1-Bit warning
        app.execute_inspector_hit(InspectorHit::OptScanMode(1));
        app.execute_inspector_hit(InspectorHit::OptCycleGrain);
        app.execute_inspector_hit(InspectorHit::OptToggleFonts);
        app.execute_inspector_hit(InspectorHit::OptToggleClean);
        app.execute_inspector_hit(InspectorHit::OptTogglePreview);
        assert!(matches!(
            &app.inspector_panel,
            InspectorPanel::Optimize(st) if st.previewing
        ));
        app.ui_theme_mode = UiThemeMode::Light;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.ui_theme_mode = UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.execute_inspector_hit(InspectorHit::OptTogglePreview);
        assert!(matches!(
            &app.inspector_panel,
            InspectorPanel::Optimize(st) if !st.previewing
        ));

        app.open_ocr_modal();
        assert!(app.ocr_modal.is_none());
        assert!(matches!(app.inspector_panel, InspectorPanel::Ocr(_)));
        app.execute_inspector_hit(InspectorHit::Ocr(super::ocr_modal::OcrHit::Mode(OcrMode::ExtractMarkdown)));
        app.execute_inspector_hit(InspectorHit::Ocr(super::ocr_modal::OcrHit::Scope(OcrScope::Custom)));
        app.execute_inspector_hit(InspectorHit::Ocr(super::ocr_modal::OcrHit::LangPreset(OcrLangPreset::EngBen)));
        app.execute_inspector_hit(InspectorHit::Ocr(super::ocr_modal::OcrHit::CycleDpi));
        app.execute_inspector_hit(InspectorHit::Ocr(super::ocr_modal::OcrHit::MdOutput(OcrMdOutput::ExportXlsx)));
        app.ui_theme_mode = UiThemeMode::Light;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.ui_theme_mode = UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);

        app.enter_object_edit_mode();
        assert_eq!(app.pdf_mode, PdfWorkspaceMode::Edit);
        assert_eq!(app.mouse_mode, MouseMode::EditObject);
        assert!(matches!(app.inspector_panel, InspectorPanel::ObjectEdit(_)));
        assert!(app.object_editor.is_some());
        app.ui_theme_mode = UiThemeMode::Light;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.ui_theme_mode = UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);

        // Closing ObjectEdit inspector cleanly drops object_editor and exits EditObject mode
        app.close_inspector_panel();
        assert!(!app.inspector_panel.is_open());
        assert!(app.object_editor.is_none());
        assert_eq!(app.mouse_mode, MouseMode::Select);

        // 4. Non-PDF tabs always report 0px inspector width and tab switch drops inspector
        app.open_export_inspector(ExportEngine::Markdown);
        assert_eq!(app.inspector_width_px(1.0), 280);
        let md_path = tmp_dir.join("note.md");
        std::fs::write(&md_path, "# Hello\n\nBody")?;
        app.open_document_in_new_tab(md_path)?;
        assert_eq!(app.inspector_width_px(1.0), 0);
        app.switch_to_tab(0);
        assert!(!app.inspector_panel.is_open());

        // 5. Legacy Distinct skin keeps original modals & closes Docubench inspector on switch
        app.open_export_inspector(ExportEngine::Excel);
        assert!(app.inspector_panel.is_open());
        app.set_ui_skin(UiSkin::Distinct);
        assert!(!app.inspector_panel.is_open());
        assert_eq!(app.inspector_width_px(1.0), 0);

        app.open_optimize_prompt();
        assert!(matches!(app.input_mode, InputMode::OptimizePrompt { .. }));
        app.input_mode = InputMode::Normal;

        app.open_ocr_modal();
        assert!(app.ocr_modal.is_some());
        app.ocr_modal = None;

        app.open_excel_export_modal();
        assert!(app.excel_export_modal.is_some());
        app.excel_export_modal = None;

        app.open_export_images_modal();
        assert!(app.export_images_modal.is_some());
        app.export_images_modal = None;

        let _ = std::fs::remove_dir_all(&tmp_dir);
        Ok(())
    }

    #[test]
    fn test_docubench_phase5_inspector_wave_b_and_start_hub() -> Result<()> {
        use super::docubench_row2::Row2Action;
        use super::inspector::{InspectorHit, InspectorPanel};
        use super::start_hub::StartHubHit;
        use super::state::InputMode;
        use super::theme::{UiSkin, UiThemeMode};

        let engine = PdfEngine::new()?;
        let mut app = PdfViewerApp::new(&engine, None)?;
        app.ui_skin = UiSkin::Docubench;
        app.show_bookmarks = false;

        let w = 1366u32;
        let h = 768u32;
        let mut fb = vec![0u32; (w * h) as usize];
        let tmp_dir = std::env::temp_dir().join(format!(
            "micropdf_phase5_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir)?;

        // 1. Start Hub fits 1366x768 with zero scroll and zero overlapping hit rects
        let r1 = tmp_dir.join("alpha.pdf");
        let r2 = tmp_dir.join("notes.md");
        let r3 = tmp_dir.join("paper.tex");
        let r4 = tmp_dir.join("book.epub");
        engine.create_sample_pdf(&r1, 2)?;
        std::fs::write(&r2, "# Alpha\n")?;
        std::fs::write(&r3, "\\documentclass{article}\n")?;
        std::fs::write(&r4, "stub")?;
        app.recent_files = vec![r1.clone(), r2.clone(), r3.clone(), r4.clone()];
        app.pending_restore_tabs = vec![super::state::SavedSessionTab {
            path: r1.clone(),
            page_index: 0,
            view_mode: super::state::ViewMode::FitPage,
        }];
        app.input_mode = InputMode::RestoreSessionPrompt { tab_count: 1 };

        let lay = app.compute_start_hub_layout(w, h, 30, 22, 1.0);
        assert!(
            lay.content_bottom <= (h - 22) as i32,
            "Start Hub content_bottom={} must fit zero-scroll in {}px",
            lay.content_bottom,
            h - 22
        );
        // Hero action buttons must not overlap text or each other
        let hero_btns: Vec<_> = lay
            .hits
            .iter()
            .filter(|b| {
                matches!(
                    b.hit,
                    StartHubHit::OpenFile
                        | StartHubHit::NewMarkdown
                        | StartHubHit::NewLatex
                        | StartHubHit::Favorites
                        | StartHubHit::RestoreTabs
                        | StartHubHit::DismissRestore
                )
            })
            .collect();
        for (i, a) in hero_btns.iter().enumerate() {
            assert!(a.x >= lay.hero.0 && a.x + a.w as i32 <= lay.hero.0 + lay.hero.2 as i32);
            for b in hero_btns.iter().skip(i + 1) {
                let overlap_x = a.x < b.x + b.w as i32 && b.x < a.x + a.w as i32;
                let overlap_y = a.y < b.y + b.h as i32 && b.y < a.y + a.h as i32;
                assert!(
                    !(overlap_x && overlap_y),
                    "Hero buttons {:?} and {:?} overlap",
                    a.hit,
                    b.hit
                );
            }
        }
        // Render Start Hub in Light & Dark
        app.ui_theme_mode = UiThemeMode::Light;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.ui_theme_mode = UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);

        // Pin/unpin Recent Document star syncs with Favorites
        assert!(!app.favorites.is_starred(&r1));
        app.handle_start_hub_click(StartHubHit::RecentPin(0));
        assert!(app.favorites.is_starred(&r1));
        app.handle_start_hub_click(StartHubHit::RecentPin(0));
        assert!(!app.favorites.is_starred(&r1));

        // Dismiss restore chip clears pending tabs and restores InputMode::Normal
        app.handle_start_hub_click(StartHubHit::DismissRestore);
        assert!(app.pending_restore_tabs.is_empty());
        assert_eq!(app.input_mode, InputMode::Normal);

        // 2. Upfront New Markdown (.md) and New LaTeX (.tex) open directly in Split mode
        let new_md = tmp_dir.join("starter_note.md");
        app.create_and_open_starter_document(new_md.clone(), false)?;
        assert!(new_md.exists());
        assert_eq!(app.md_editor_mode, super::text_editor::MdEditorMode::Split);
        assert_eq!(app.tabs.last().map(|t| &t.file_path), Some(&new_md));

        let new_tex = tmp_dir.join("starter_paper.tex");
        app.create_and_open_starter_document(new_tex.clone(), true)?;
        assert!(new_tex.exists());
        assert_eq!(app.md_editor_mode, super::text_editor::MdEditorMode::Split);
        assert_eq!(app.tabs.last().map(|t| &t.file_path), Some(&new_tex));

        // 3. Wave B Right Inspector panels on an open PDF
        app.open_document_in_new_tab(r1.clone())?;

        // 3a. Watermark: opens inspector, renders live preview Light/Dark, applies to doc
        app.open_watermark_modal();
        assert!(app.watermark_modal.is_none());
        assert!(matches!(app.inspector_panel, InspectorPanel::Watermark(_)));
        app.execute_inspector_hit(InspectorHit::WmOpacityPreset(30));
        app.execute_inspector_hit(InspectorHit::WmAnglePreset(-45));
        app.execute_inspector_hit(InspectorHit::WmPlacement(1)); // Tiled
        app.ui_theme_mode = UiThemeMode::Light;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.ui_theme_mode = UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.execute_inspector_hit(InspectorHit::WmApply);
        assert!(!app.inspector_panel.is_open());
        assert!(app.history.has_unsaved_edits);

        // 3b. Deskew: floating top bar height is 0 in Docubench, step/grid/guideline work, close drops state
        app.open_deskew_bar();
        assert!(matches!(app.inspector_panel, InspectorPanel::Deskew));
        assert!(app.deskew_bar.is_some());
        assert_eq!(app.deskew_bar_height_px(1.0), 0);
        app.execute_inspector_hit(InspectorHit::DeskewStep(10));
        let ang = app.deskew_bar.as_ref().map(|d| d.angle_deg).unwrap_or(0.0);
        assert!((ang - 1.0).abs() < 0.01, "expected +1.0 deg, got {ang}");
        app.execute_inspector_hit(InspectorHit::DeskewToggleGrid);
        app.execute_inspector_hit(InspectorHit::DeskewToggleGuideline);
        app.ui_theme_mode = UiThemeMode::Light;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.ui_theme_mode = UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.close_inspector_panel();
        assert!(app.deskew_bar.is_none());

        // 3c. Stamps: preset arms StampImage, cancel clears, open pad modal opens centered drawing pad
        app.open_stamp_manager_modal();
        assert!(app.stamp_manager_modal.is_none());
        assert!(matches!(app.inspector_panel, InspectorPanel::Stamps(_)));
        app.execute_inspector_hit(InspectorHit::StampPreset(0));
        assert_eq!(app.mouse_mode, MouseMode::StampImage);
        assert!(app.pending_stamp_image.is_some());
        app.ui_theme_mode = UiThemeMode::Light;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.ui_theme_mode = UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.execute_inspector_hit(InspectorHit::StampCancelPlace);
        assert_eq!(app.mouse_mode, MouseMode::Select);
        assert!(app.pending_stamp_image.is_none());
        app.execute_inspector_hit(InspectorHit::StampOpenPadModal);
        assert!(app.stamp_manager_modal.is_some());
        app.stamp_manager_modal = None;

        // 3d. Security: Row 2 Sign & Protect toggles Security inspector, checkboxes & verify work
        app.execute_docubench_row2_action(Row2Action::SignProtectMenu, 1.0);
        assert!(matches!(app.inspector_panel, InspectorPanel::Security(_)));
        app.execute_inspector_hit(InspectorHit::SecTogglePrint);
        app.execute_inspector_hit(InspectorHit::SecToggleCopy);
        app.execute_inspector_hit(InspectorHit::SecToggleModify);
        app.execute_inspector_hit(InspectorHit::SecVerifySigs);
        assert!(matches!(
            &app.inspector_panel,
            InspectorPanel::Security(st) if st.verify_summary.is_some()
        ));
        app.ui_theme_mode = UiThemeMode::Light;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.ui_theme_mode = UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.execute_docubench_row2_action(Row2Action::SignProtectMenu, 1.0);
        assert!(!app.inspector_panel.is_open());

        // 4. Distinct skin preserves legacy modals and non-zero floating deskew bar
        app.set_ui_skin(UiSkin::Distinct);
        app.open_watermark_modal();
        assert!(app.watermark_modal.is_some());
        app.watermark_modal = None;

        app.open_stamp_manager_modal();
        assert!(app.stamp_manager_modal.is_some());
        app.stamp_manager_modal = None;

        app.open_deskew_bar();
        assert!(app.deskew_bar.is_some());
        assert!(app.deskew_bar_height_px(1.0) > 0);
        app.close_deskew_bar();

        let _ = std::fs::remove_dir_all(&tmp_dir);
        Ok(())
    }

    #[test]
    fn test_docubench_phase6_full_suite_e2e() -> Result<()> {
        use super::docubench_chrome::DocubenchRow1Hit;
        use super::inspector::{ExportEngine, InspectorPanel, OptimizeInspectorState, SecurityInspectorState};
        use super::left_rail::LeftSidebarPanel;
        use super::screen::ActiveScreen;
        use super::state::{HomeHit, QuranHit};
        use super::theme::{UiSkin, UiThemeMode};

        let engine = PdfEngine::new()?;
        let mut app = PdfViewerApp::new(&engine, None)?;
        assert_eq!(UiSkin::default(), UiSkin::Docubench);
        assert_eq!(app.ui_skin, UiSkin::Docubench);

        let w = 1366u32;
        let h = 768u32;
        let mut fb = vec![0u32; (w * h) as usize];
        let tmp_dir = std::env::temp_dir().join(format!(
            "micropdf_phase6_e2e_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir)?;

        // 1. Start Hub workspace chrome & Light/Dark render
        assert_eq!(app.active_screen(), ActiveScreen::ClassicLanding);
        assert_eq!(app.menu_bar_height_px(1.0), 30);
        assert_eq!(app.tab_bar_height_px(1.0), 0);
        assert_eq!(app.format_rail_width_px(1.0), 0);
        assert_eq!(app.status_bar_height_px(1.0), 22);
        app.ui_theme_mode = UiThemeMode::Light;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.ui_theme_mode = UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);

        // 2. Vault stealth: Today & Quran hidden while locked, pinned once unlocked + toggles
        assert_ne!(app.hit_test_docubench_row1(60.0, 15.0, w, 30, 1.0), Some(DocubenchRow1Hit::TodayTab));
        assert_ne!(app.hit_test_docubench_row1(126.0, 15.0, w, 30, 1.0), Some(DocubenchRow1Hit::QuranTab));
        app.vault.unlocked = true;
        app.vault.stealth_hidden = false;
        app.showing_today_tab = true;
        assert_eq!(app.active_screen(), ActiveScreen::Today);
        assert_eq!(app.menu_bar_height_px(1.0), 30);
        assert_eq!(app.tab_bar_height_px(1.0), 0);
        assert_eq!(app.status_bar_height_px(1.0), 0);
        app.ui_theme_mode = UiThemeMode::Light;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.ui_theme_mode = UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);

        app.show_bottom_bar_in_home_and_quran = true;
        assert_eq!(app.status_bar_height_px(1.0), 22);
        app.show_bottom_bar_in_home_and_quran = false;

        app.handle_today_click(HomeHit::OpenQuranTab);
        assert_eq!(app.active_screen(), ActiveScreen::QuranLanding);
        assert_eq!(app.menu_bar_height_px(1.0), 30);
        assert_eq!(app.tab_bar_height_px(1.0), 0);
        assert_eq!(app.status_bar_height_px(1.0), 0);
        assert_eq!(
            app.hit_test_quran_landing(30.0, 54.0, w, h, 30, 0, 1.0),
            Some(super::state::UiHit::Quran(QuranHit::BackToToday))
        );
        app.ui_theme_mode = UiThemeMode::Light;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.ui_theme_mode = UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.handle_quran_click(QuranHit::BackToToday);
        assert_eq!(app.active_screen(), ActiveScreen::Today);
        app.showing_today_tab = false;

        // 3. Build all 6 document formats and verify 30/32/34/28 chrome + Light/Dark render
        let pdf_path = tmp_dir.join("e2e.pdf");
        let md_path = tmp_dir.join("e2e.md");
        let tex_path = tmp_dir.join("e2e.tex");
        let epub_path = tmp_dir.join("e2e.epub");
        let docx_path = tmp_dir.join("e2e.docx");
        let cbz_path = tmp_dir.join("e2e.cbz");
        engine.create_sample_pdf(&pdf_path, 3)?;
        let parsed_md = crate::markdown::parse_markdown("# Book\n\nChapter 1.", "Book");
        crate::epub_export::export_markdown_doc_to_epub(&parsed_md, &epub_path)?;
        crate::markdown_docx::export_markdown_to_docx(&parsed_md, &docx_path)?;
        let img = image::RgbaImage::from_pixel(16, 16, image::Rgba([40, 120, 220, 255]));
        let mut png_bytes = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut png_bytes), image::ImageFormat::Png)?;
        let mut zw = crate::zip_mini::ZipWriter::new();
        zw.add_stored("01.png", &png_bytes);
        std::fs::write(&cbz_path, zw.finish())?;

        // Starter .md and .tex creation opens directly in Split mode
        app.create_and_open_starter_document(md_path.clone(), false)?;
        assert_eq!(app.md_editor_mode, super::text_editor::MdEditorMode::Split);
        app.create_and_open_starter_document(tex_path.clone(), true)?;
        assert_eq!(app.md_editor_mode, super::text_editor::MdEditorMode::Split);

        app.open_document_in_new_tab(epub_path)?;
        app.open_document_in_new_tab(docx_path)?;
        app.open_document_in_new_tab(cbz_path)?;
        app.open_document_in_new_tab(pdf_path)?;
        assert_eq!(app.tabs.len(), 6);

        for idx in 0..app.tabs.len() {
            app.switch_to_tab(idx);
            assert_eq!(app.active_screen(), ActiveScreen::Document);
            assert_eq!(app.menu_bar_height_px(1.0), 30, "Row 1 must be 30px on tab {idx}");
            assert_eq!(app.tab_bar_height_px(1.0), 32, "Row 2 must be 32px on tab {idx}");
            assert_eq!(app.left_rail_width_px(1.0), 34, "Left Rail must be 34px on tab {idx}");
            assert_eq!(app.status_bar_height_px(1.0), 28, "Bottom Bar must be 28px on tab {idx}");
            app.ui_theme_mode = UiThemeMode::Light;
            app.render_frame_into_buffer(&mut fb, w, h, 1.0);
            app.ui_theme_mode = UiThemeMode::Dark;
            app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        }

        // 4. PDF tab: Left Rail (5 panels + Ctrl+F) and strict mutual exclusion across all 8 Right Inspector panels
        let pdf_idx = app.tabs.len() - 1;
        app.switch_to_tab(pdf_idx);
        for panel in [
            LeftSidebarPanel::Thumbnails,
            LeftSidebarPanel::Bookmarks,
            LeftSidebarPanel::Layers,
            LeftSidebarPanel::Annotations,
        ] {
            app.open_left_sidebar_panel(panel);
            assert_eq!(app.effective_left_panel(), panel);
        }
        app.open_find_ui();
        assert_eq!(app.effective_left_panel(), LeftSidebarPanel::Search);

        // Mutual exclusion across all 8 InspectorPanel variants
        app.open_export_inspector(ExportEngine::Excel);
        assert!(matches!(app.inspector_panel, InspectorPanel::Export(_)));
        app.open_ocr_modal();
        assert!(matches!(app.inspector_panel, InspectorPanel::Ocr(_)));
        app.open_inspector_panel(InspectorPanel::Optimize(OptimizeInspectorState::default()));
        assert!(matches!(app.inspector_panel, InspectorPanel::Optimize(_)));
        app.enter_object_edit_mode();
        assert!(matches!(app.inspector_panel, InspectorPanel::ObjectEdit(_)));
        assert!(app.object_editor.is_some());
        app.open_watermark_modal();
        assert!(matches!(app.inspector_panel, InspectorPanel::Watermark(_)));
        assert!(app.object_editor.is_none());
        app.open_deskew_bar();
        assert!(matches!(app.inspector_panel, InspectorPanel::Deskew));
        assert!(app.deskew_bar.is_some());
        app.open_stamp_manager_modal();
        assert!(matches!(app.inspector_panel, InspectorPanel::Stamps(_)));
        assert!(app.deskew_bar.is_none());
        app.open_inspector_panel(InspectorPanel::Security(SecurityInspectorState::default()));
        assert!(matches!(app.inspector_panel, InspectorPanel::Security(_)));

        // Close drops to zero idle RAM (None)
        app.close_inspector_panel();
        assert!(matches!(app.inspector_panel, InspectorPanel::None));
        assert_eq!(app.inspector_width_px(1.0), 0);

        // Tab switch drops any open inspector
        app.open_export_inspector(ExportEngine::Word);
        assert_eq!(app.inspector_width_px(1.0), 280);
        app.switch_to_tab(0);
        assert!(matches!(app.inspector_panel, InspectorPanel::None));

        // 5. 3-way UiSkin switching & INI token roundtrip
        for (skin, token) in [
            (UiSkin::Docubench, "docubench"),
            (UiSkin::Distinct, "distinct"),
            (UiSkin::Classic, "classic"),
        ] {
            assert_eq!(skin.to_ini_str(), token);
            assert_eq!(UiSkin::from_ini_str(token), skin);
            app.set_ui_skin(skin);
            assert_eq!(app.ui_skin, skin);
            assert!(matches!(app.inspector_panel, InspectorPanel::None));
            app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        }
        app.set_ui_skin(UiSkin::Docubench);

        // 6. Audit checks: Command Palette starter docs, Row2 Layers/Bookmark active state, Help->Skin cleanup
        app.open_command_palette();
        let pal_labels: Vec<String> = app
            .command_palette
            .as_ref()
            .map(|p| p.all_entries.iter().map(|e| e.label.clone()).collect())
            .unwrap_or_default();
        assert!(pal_labels.iter().any(|l| l == "New Markdown (.md)..."));
        assert!(pal_labels.iter().any(|l| l == "New LaTeX (.tex)..."));
        app.command_palette = None;

        app.switch_to_tab(pdf_idx);
        app.pdf_mode = super::state::PdfWorkspaceMode::Read;
        app.open_left_sidebar_panel(LeftSidebarPanel::Bookmarks);
        let lay_read = app.compute_docubench_row2_layout(w, 30, 32, 1.0);
        assert!(lay_read.buttons.iter().any(|b| {
            b.action == super::docubench_row2::Row2Action::Bookmark && b.active
        }));

        app.pdf_mode = super::state::PdfWorkspaceMode::Tools;
        app.open_left_sidebar_panel(LeftSidebarPanel::Layers);
        let lay_tools = app.compute_docubench_row2_layout(w, 30, 32, 1.0);
        assert!(lay_tools.buttons.iter().any(|b| {
            b.action == super::docubench_row2::Row2Action::Layers && b.active
        }));

        app.open_export_inspector(ExportEngine::Excel);
        assert!(app.inspector_panel.is_open());
        app.execute_menu_item(MenuCategory::Help, 3);
        assert_eq!(app.ui_skin, UiSkin::Distinct);
        assert!(!app.inspector_panel.is_open());
        app.set_ui_skin(UiSkin::Docubench);

        let _ = std::fs::remove_dir_all(&tmp_dir);
        Ok(())
    }

    #[test]
    fn test_docubench_user_feedback_refinements() -> Result<()> {
        use super::docubench_chrome::{DocubenchRow1Hit, PreferencesHit};
        use super::docubench_row2::Row2Action;
        use super::inspector::InspectorPanel;
        use super::left_rail::{LeftSidebarHit, LeftSidebarPanel};
        use super::print_preview::{PrintDropdown, PrintPreviewHit, PrintPreviewState};
        use super::state::{
            InputMode, PdfWorkspaceMode, SessionConfig, StartHubHeroSize,
        };
        use super::theme::UiSkin;
        use crate::print::PrintPaperSize;

        let engine = PdfEngine::new()?;
        let mut app = PdfViewerApp::new(&engine, None)?;
        app.ui_skin = UiSkin::Docubench;
        let w = 1366u32;
        let h = 768u32;

        // 1. Start Hub: default Tall (2.5x), 60/40 hero split, Preferences toggle & INI roundtrip
        assert_eq!(app.start_hub_hero_size, StartHubHeroSize::Tall);
        let hub_tall = app.compute_start_hub_layout(w, h, 30, 26, 1.0);
        assert_eq!(hub_tall.hero.3, 215);
        let left_ratio = (hub_tall.hero_split_x - hub_tall.hero.0) as f32 / hub_tall.hero.2 as f32;
        assert!((left_ratio - 0.60).abs() < 0.02, "hero split should be ~60/40, got {left_ratio}");

        app.execute_preferences_hit(PreferencesHit::StartHubHero(StartHubHeroSize::Standard));
        assert_eq!(app.start_hub_hero_size, StartHubHeroSize::Standard);
        assert_eq!(app.compute_start_hub_layout(w, h, 30, 26, 1.0).hero.3, 130);
        app.execute_preferences_hit(PreferencesHit::StartHubHero(StartHubHeroSize::Compact));
        assert_eq!(app.start_hub_hero_size, StartHubHeroSize::Compact);
        assert_eq!(app.compute_start_hub_layout(w, h, 30, 26, 1.0).hero.3, 86);
        app.execute_preferences_hit(PreferencesHit::StartHubHero(StartHubHeroSize::Tall));

        let mut cfg = SessionConfig::default();
        cfg.start_hub_hero_size = StartHubHeroSize::Standard;
        let ini = PdfViewerApp::serialize_session_ini(&cfg);
        let parsed = PdfViewerApp::parse_session_ini(&ini);
        assert_eq!(parsed.start_hub_hero_size, StartHubHeroSize::Standard);

        // 2. Row 1: no separate Quran tab (even when unlocked) & no Command Palette pill
        app.vault.unlocked = true;
        app.vault.stealth_hidden = false;
        for x in (0..w).step_by(8) {
            let hit = app.hit_test_docubench_row1(x as f64, 15.0, w, 30, 1.0);
            assert_ne!(hit, Some(DocubenchRow1Hit::QuranTab), "Separate Quran tab must be removed from Row 1");
            assert_ne!(hit, Some(DocubenchRow1Hit::CommandPalette), "Search & Tools pill must be hidden from Row 1");
        }

        // Open a sample PDF tab for Row 2, Search, Print Preview, and Header/Footer tests
        let tmp_dir = std::env::temp_dir().join(format!(
            "micropdf_refinements_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir)?;
        let pdf_path = tmp_dir.join("sample.pdf");
        engine.create_sample_pdf(&pdf_path, 2)?;
        app.open_document_in_new_tab(pdf_path)?;
        app.showing_today_tab = false;
        app.showing_quran_tab = false;

        // 3. Search close: closing Search sidebar resets InputMode::Normal & suppresses top-right popup
        app.open_find_ui();
        assert!(app.show_bookmarks);
        assert_eq!(app.effective_left_panel(), LeftSidebarPanel::Search);
        assert!(matches!(app.input_mode, InputMode::SearchText { .. }));
        assert!(
            app.hit_test_active_input_overlay(w as f64 - 40.0, 70.0, w, h, 1.0).is_none(),
            "Docubench must never hit-test legacy floating search popup"
        );
        app.execute_left_sidebar_hit(LeftSidebarHit::ClosePanel);
        assert!(!app.show_bookmarks);
        assert!(
            matches!(app.input_mode, InputMode::Normal),
            "Closing Search sidebar must exit InputMode::SearchText"
        );
        assert!(!app.search.bar_focused);

        // 4. Row 2: center-aligned ribbon commands + second-click toggles side panels & inspectors closed
        app.pdf_mode = PdfWorkspaceMode::Read;
        let r2 = app.compute_docubench_row2_layout(w, 30, 32, 1.0);
        let search_btn = r2.buttons.iter().find(|b| b.action == Row2Action::Search).expect("Row 2 Search");
        assert!(
            search_btn.x > 250,
            "Row 2 center commands should be centered, not flush left (got x={})",
            search_btn.x
        );
        app.execute_docubench_row2_action(Row2Action::Search, 1.0);
        assert!(app.show_bookmarks && app.effective_left_panel() == LeftSidebarPanel::Search);
        app.execute_docubench_row2_action(Row2Action::Search, 1.0);
        assert!(!app.show_bookmarks, "Second click on Row 2 Search must close Search panel");
        assert!(matches!(app.input_mode, InputMode::Normal));

        app.pdf_mode = PdfWorkspaceMode::Tools;
        app.execute_docubench_row2_action(Row2Action::Layers, 1.0);
        assert!(app.show_bookmarks && app.effective_left_panel() == LeftSidebarPanel::Layers);
        app.execute_docubench_row2_action(Row2Action::Layers, 1.0);
        assert!(!app.show_bookmarks, "Second click on Row 2 Layers must close Layers panel");

        app.execute_docubench_row2_action(Row2Action::Optimize, 1.0);
        assert!(matches!(app.inspector_panel, InspectorPanel::Optimize(_)));
        app.execute_docubench_row2_action(Row2Action::Optimize, 1.0);
        assert!(!app.inspector_panel.is_open(), "Second click on Row 2 Optimize must close inspector");

        app.execute_docubench_row2_action(Row2Action::Ocr, 1.0);
        assert!(matches!(app.inspector_panel, InspectorPanel::Ocr(_)));
        app.execute_docubench_row2_action(Row2Action::Ocr, 1.0);
        assert!(!app.inspector_panel.is_open(), "Second click on Row 2 OCR must close inspector");

        app.execute_docubench_row2_action(Row2Action::Watermark, 1.0);
        assert!(matches!(app.inspector_panel, InspectorPanel::Watermark(_)));
        app.execute_docubench_row2_action(Row2Action::Watermark, 1.0);
        assert!(!app.inspector_panel.is_open(), "Second click on Row 2 Watermark must close inspector");

        // 5. EPUB Typography (Aa) Row 2 toggle open & closed
        assert!(!app.show_aa_popover);
        app.execute_docubench_row2_action(Row2Action::EpubAa, 1.0);
        assert!(app.show_aa_popover, "First click on Row 2 Typography must open Aa popover");
        app.execute_docubench_row2_action(Row2Action::EpubAa, 1.0);
        assert!(!app.show_aa_popover, "Second click on Row 2 Typography must close Aa popover");

        // 6. Print Preview Printer & Paper Size dropdowns
        app.print_preview = Some(PrintPreviewState::new(
            vec!["HP LaserJet".to_string(), "Canon Inkjet".to_string()],
            0,
            app.total_pages(),
            0,
        ));
        app.handle_print_preview_click(PrintPreviewHit::PrinterDropdownToggle);
        assert_eq!(
            app.print_preview.as_ref().and_then(|p| p.open_dropdown),
            Some(PrintDropdown::Printer)
        );
        app.handle_print_preview_click(PrintPreviewHit::PrinterOption(1));
        assert_eq!(app.print_preview.as_ref().map(|p| p.selected_printer), Some(1));
        assert_eq!(app.print_preview.as_ref().and_then(|p| p.open_dropdown), None);

        app.handle_print_preview_click(PrintPreviewHit::PaperDropdownToggle);
        assert_eq!(
            app.print_preview.as_ref().and_then(|p| p.open_dropdown),
            Some(PrintDropdown::PaperSize)
        );
        // Pressing Escape closes the open dropdown first without closing Print Preview
        app.handle_print_preview_key(winit::keyboard::Key::Named(winit::keyboard::NamedKey::Escape), None);
        assert!(app.print_preview.is_some());
        assert_eq!(app.print_preview.as_ref().and_then(|p| p.open_dropdown), None);

        app.handle_print_preview_click(PrintPreviewHit::PaperDropdownToggle);
        app.handle_print_preview_click(PrintPreviewHit::PaperOption(1));
        assert_eq!(app.print_preview.as_ref().map(|p| p.paper), Some(PrintPaperSize::Letter));
        assert_eq!(app.print_preview.as_ref().and_then(|p| p.open_dropdown), None);

        // Render Print Preview with dropdown open to ensure no panic/OOB
        let mut fb = vec![0u32; (w * h) as usize];
        app.handle_print_preview_click(PrintPreviewHit::PaperDropdownToggle);
        app.draw_print_preview_modal(&mut fb, w, h, 1.0);
        app.close_print_preview();

        let _ = std::fs::remove_dir_all(&tmp_dir);
        Ok(())
    }

    #[test]
    fn test_data_scrape_inspector_e2e() -> Result<()> {
        use super::docubench_row2::Row2Action;
        use super::inspector::{InspectorHit, InspectorPanel};
        use super::scrape_inspector::{ScrapeCaptureTarget, ScrapeHit, ScrapeScreen};
        use super::state::PdfWorkspaceMode;
        use super::theme::{UiSkin, UiThemeMode};
        use crate::scrape::ScrapeTableLayout;

        let engine = PdfEngine::new()?;
        let mut app = PdfViewerApp::new(&engine, None)?;
        app.ui_skin = UiSkin::Docubench;

        let tmp_dir = std::env::temp_dir().join(format!(
            "micropdf_scrape_e2e_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir)?;
        let pdf_path = tmp_dir.join("invoice.pdf");
        engine.create_sample_pdf(&pdf_path, 2)?;
        app.open_document_in_new_tab(pdf_path)?;
        app.showing_today_tab = false;
        app.showing_quran_tab = false;
        app.pdf_mode = PdfWorkspaceMode::Tools;

        // 1. Open Data Scrape inspector via Row 2 button & verify toggle closed on second click
        app.execute_docubench_row2_action(Row2Action::DataScrape, 1.0);
        assert!(matches!(app.inspector_panel, InspectorPanel::Scrape(_)));
        app.execute_docubench_row2_action(Row2Action::DataScrape, 1.0);
        assert!(!app.inspector_panel.is_open());

        // Re-open and point recipes_dir to isolated temp folder
        app.execute_docubench_row2_action(Row2Action::DataScrape, 1.0);
        if let InspectorPanel::Scrape(ref mut st) = app.inspector_panel {
            st.recipes_dir = tmp_dir.join("recipes");
            st.book.name = "Invoice Recipes".to_string();
        }

        // 2. Create a new recipe -> enters RecipeEditor with Attr 1 Name capture active
        app.execute_inspector_hit(InspectorHit::Scrape(ScrapeHit::NewRecipe));
        if let InspectorPanel::Scrape(ref st) = app.inspector_panel {
            assert!(matches!(st.screen, ScrapeScreen::RecipeEditor { recipe_idx: 0 }));
            assert_eq!(
                st.capture_target,
                ScrapeCaptureTarget::AttrName { attr_idx: 0, append_part: false }
            );
        } else {
            panic!("expected Scrape inspector");
        }

        // 3. Simulate live PDF capture (Attr 1 Name -> auto-advances to Attr 1 Value -> auto-advances to Attr 2 Name)
        app.selected_text = "Sample".to_string();
        app.selected_text_page = Some(0);
        assert!(app.capture_scrape_selection(0, Some([40.0, 700.0, 140.0, 730.0])));
        if let InspectorPanel::Scrape(ref st) = app.inspector_panel {
            assert_eq!(
                st.capture_target,
                ScrapeCaptureTarget::AttrValue { attr_idx: 0, append_part: false }
            );
        }
        // Add a second part to Attr 1 Name ("Sample-2026")
        app.execute_inspector_hit(InspectorHit::Scrape(ScrapeHit::AddAttrNamePart(0)));
        app.selected_text = "2026".to_string();
        assert!(app.capture_scrape_selection(0, Some([150.0, 700.0, 210.0, 730.0])));
        if let InspectorPanel::Scrape(ref st) = app.inspector_panel {
            assert_eq!(
                st.book.recipes[0].attributes[0].name_field.sample_display(),
                "Sample-2026"
            );
        }
        // Capture Attr 1 Value
        app.selected_text = "Page 1".to_string();
        assert!(app.capture_scrape_selection(0, Some([40.0, 660.0, 160.0, 690.0])));

        // 4. Render frame in Light and Dark themes (exercises inspector + live canvas highlights)
        let w = 1366u32;
        let h = 768u32;
        let mut fb = vec![0u32; (w * h) as usize];
        app.ui_theme_mode = UiThemeMode::Light;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);
        app.ui_theme_mode = UiThemeMode::Dark;
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);

        // 5. Save Recipe Book, Run on current PDF, toggle Vertical layout, and export .xlsx
        app.execute_inspector_hit(InspectorHit::Scrape(ScrapeHit::SaveBook));
        app.execute_inspector_hit(InspectorHit::Scrape(ScrapeHit::RunCurrentPdf));
        if let InspectorPanel::Scrape(ref st) = app.inspector_panel {
            assert_eq!(st.screen, ScrapeScreen::RunPreview);
            assert!(st.last_run.is_some());
        }
        app.execute_inspector_hit(InspectorHit::Scrape(ScrapeHit::PreviewLayout(ScrapeTableLayout::Vertical)));
        app.render_frame_into_buffer(&mut fb, w, h, 1.0);

        let xlsx_path = tmp_dir.join("scraped_out.xlsx");
        app.export_scrape_xlsx_to_path(&xlsx_path);
        let xlsx_bytes = std::fs::read(&xlsx_path)?;
        assert!(xlsx_bytes.starts_with(b"PK\x03\x04"), "Exported .xlsx must be a valid ZIP archive");

        // Close inspector drops to 0 idle RAM
        app.close_inspector_panel();
        assert!(!app.inspector_panel.is_open());

        let _ = std::fs::remove_dir_all(&tmp_dir);
        Ok(())
    }

    #[test]
    fn test_monotonic_undo_generation_after_save_undo_new_edit() {
        let mut hist = super::state::TabHistoryState::default();
        assert_eq!(hist.undo_generation, 0);
        // Edit 1
        hist.bump_generation();
        assert_eq!(hist.undo_generation, 1);
        // Save at generation 1
        let saved_gen = hist.undo_generation;
        // Undo back to generation 0
        hist.undo_generation = 0;
        assert_ne!(hist.undo_generation, saved_gen);
        // New edit after Undo: must NOT collide with saved_gen (1), must advance to 2!
        hist.bump_generation();
        assert_eq!(hist.undo_generation, 2);
        assert_ne!(
            hist.undo_generation, saved_gen,
            "Edit -> Save -> Undo -> New Edit must not collide with saved generation"
        );
    }

    #[test]
    fn test_phase2_combined_undo_redo_64mb_budget() {
        use std::collections::VecDeque;
        let mk_snap = |size: usize, generation: u64| state::UndoSnapshot {
            pdf_bytes: Some(vec![0u8; size]),
            delta: None,
            bookmarks: Vec::new(),
            bw_pages: std::collections::HashSet::new(),
            roman_end: 0,
            skip_pages: 0,
            redacted: false,
            generation,
        };
        let mut undo = VecDeque::new();
        let mut redo = VecDeque::new();
        // Push 3 x 25 MB onto undo (75 MB > 64 MB) and 2 x 25 MB onto redo (50 MB)
        undo.push_back(mk_snap(25 * 1024 * 1024, 1));
        undo.push_back(mk_snap(25 * 1024 * 1024, 2));
        undo.push_back(mk_snap(25 * 1024 * 1024, 3));
        redo.push_back(mk_snap(25 * 1024 * 1024, 4));
        redo.push_back(mk_snap(25 * 1024 * 1024, 5));

        PdfViewerApp::trim_combined_undo_budget(&mut undo, &mut redo);
        let total: usize = undo.iter().map(state::UndoSnapshot::byte_len).sum::<usize>()
            + redo.iter().map(state::UndoSnapshot::byte_len).sum::<usize>();
        assert!(
            total <= state::UNDO_BYTES_BUDGET,
            "Combined undo+redo bytes ({total}) must not exceed UNDO_BYTES_BUDGET ({})",
            state::UNDO_BYTES_BUDGET
        );
        assert!(!undo.is_empty(), "Primary stack must always retain at least 1 snapshot");
    }

    #[test]
    fn test_phase2_background_pdf_save_and_in_flight_edit() -> Result<()> {
        let Ok(engine) = PdfEngine::new() else {
            return Ok(());
        };
        let tmp_dir = std::env::temp_dir().join(format!("micropdf_bg_save_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir)?;
        let pdf_path = tmp_dir.join("bg_save_test.pdf");
        let pdf_bytes = {
            let mut doc = engine.pdfium()?.create_new_pdf()?;
            let _ = doc.pages_mut().create_page_at_end(PdfPagePaperSize::a4())?;
            doc.save_to_bytes()?
        };
        std::fs::write(&pdf_path, &pdf_bytes)?;

        let mut app = PdfViewerApp::new(&engine, Some(pdf_path.clone()))?;
        app.recovery_dir = tmp_dir.join("recovery");
        app.history.bump_generation();
        app.history.has_unsaved_edits = true;

        // 1. Background save completes cleanly and clears has_unsaved_edits
        let raw = app.doc.as_ref().unwrap().save_to_bytes()?;
        app.spawn_pdf_save_in_background(raw, pdf_path.clone(), 0, false, false);
        assert!(app.status_notice.as_deref().unwrap_or("").contains("Saving"));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !app.poll_background_jobs() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(!app.history.has_unsaved_edits, "Background save must clear dirty flag when no in-flight edits occur");

        // 2. Edit made WHILE background save is in flight must preserve has_unsaved_edits = true
        app.history.bump_generation();
        app.history.has_unsaved_edits = true;
        let raw2 = app.doc.as_ref().unwrap().save_to_bytes()?;
        app.spawn_pdf_save_in_background(raw2, pdf_path.clone(), 0, false, false);
        // Simulate a new edit before the worker finishes
        app.history.bump_generation();
        app.history.has_unsaved_edits = true;
        let deadline2 = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !app.poll_background_jobs() && std::time::Instant::now() < deadline2 {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(
            app.history.has_unsaved_edits,
            "An edit made while background save is in flight must stay marked unsaved"
        );
        assert_eq!(app.undo_redo_total_bytes(), 0);

        let _ = std::fs::remove_dir_all(&tmp_dir);
        Ok(())
    }

    #[test]
    fn test_phase2_crash_recovery_autosave_and_restore() -> Result<()> {
        let Ok(engine) = PdfEngine::new() else {
            return Ok(());
        };
        let tmp_dir = std::env::temp_dir().join(format!("micropdf_rec_e2e_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir)?;
        let rec_dir = tmp_dir.join("micropdf_recovery");

        let md_path = tmp_dir.join("draft.md");
        std::fs::write(&md_path, "# Original\n")?;

        // 1. Open Markdown tab, edit it without saving, and trigger crash-recovery autosave
        let mut app = PdfViewerApp::new(&engine, None)?;
        app.recovery_dir = rec_dir.clone();
        app.load_document(md_path.clone())?;
        app.md_source = Some("# Recovered Unsaved Draft\nImportant line".to_string());
        app.md_editor = Some(text_editor::TextEditorState::from_text(
            "# Recovered Unsaved Draft\nImportant line",
        ));
        app.history.has_unsaved_edits = true;
        app.run_crash_recovery_autosave();
        drop(app); // Simulate crash (no clean CloseRequested!)

        // 2. Fresh startup detects the recovery snapshot and restores it as a dirty tab
        let mut app2 = PdfViewerApp::new(&engine, None)?;
        app2.recovery_dir = rec_dir.clone();
        app2.scan_pending_recovery();
        assert_eq!(app2.pending_recovery.len(), 1);
        let restored = app2.restore_pending_recovery();
        assert_eq!(restored, 1);
        assert!(app2.history.has_unsaved_edits);
        assert!(
            app2.md_source
                .as_deref()
                .unwrap_or("")
                .contains("Recovered Unsaved Draft")
        );
        assert!(
            crate::recovery::list_recovery_entries(&rec_dir).is_empty(),
            "Recovery folder should be cleaned after restore"
        );

        let _ = std::fs::remove_dir_all(&tmp_dir);
        Ok(())
    }

    #[test]
    fn test_phase3_incremental_save_e2e_and_redaction_safety() -> Result<()> {
        let Ok(engine) = PdfEngine::new() else {
            return Ok(());
        };
        let tmp_dir = std::env::temp_dir().join(format!("micropdf_inc_e2e_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir)?;
        let pdf_path = tmp_dir.join("inc_doc.pdf");
        let orig_bytes = {
            let mut doc = engine.pdfium()?.create_new_pdf()?;
            let _ = doc.pages_mut().create_page_at_end(PdfPagePaperSize::a4())?;
            doc.save_to_bytes()?
        };
        std::fs::write(&pdf_path, &orig_bytes)?;

        let mut app = PdfViewerApp::new(&engine, Some(pdf_path.clone()))?;
        app.recovery_dir = tmp_dir.join("recovery");
        assert!(!app.save_incremental);
        app.execute_inspector_hit(super::inspector::InspectorHit::SecToggleIncremental);
        assert!(app.save_incremental);

        // Add a bookmark and save incrementally
        app.outline.bookmarks.push(crate::engine::Bookmark {
            title: "Chapter 1".to_string(),
            page_index: 0,
            level: 0,
            logical_page: "1".to_string(),
            serial: String::new(),
            uri: None,
        });
        assert!(app.save_active_doc_to(pdf_path.clone()));
        let after_inc = std::fs::read(&pdf_path)?;
        assert!(
            after_inc.starts_with(&orig_bytes),
            "Incremental save on disk must preserve original bytes verbatim"
        );
        assert!(app.status_notice.as_deref().unwrap_or("").contains("incrementally"));

        // When redacted == true, save MUST do a full deep-clean rewrite (NOT incremental)
        app.history.redacted = true;
        assert!(app.save_active_doc_to(pdf_path.clone()));
        let after_redact = std::fs::read(&pdf_path)?;
        assert!(
            !after_redact.starts_with(&after_inc),
            "Redacted save must perform a full deep-clean rewrite, not an incremental append"
        );

        let _ = std::fs::remove_dir_all(&tmp_dir);
        Ok(())
    }

    #[test]
    fn test_v199_review_fixes_e2e() -> Result<()> {
        let engine = PdfEngine::new()?;
        let tmp_dir = std::env::temp_dir().join(format!("micropdf_v199_e2e_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir)?;

        // Helper: create a 1-page PDF with given text
        let make_pdf = |path: &Path, text: &str| -> Result<()> {
            let mut doc = engine.pdfium()?.create_new_pdf()?;
            let font = doc.fonts_mut().helvetica();
            let mut page = doc.pages_mut().create_page_at_end(PdfPagePaperSize::a4())?;
            let mut t = PdfPageTextObject::new(&doc, text, font, PdfPoints::new(14.0))?;
            t.translate(PdfPoints::new(50.0), PdfPoints::new(720.0))?;
            page.objects_mut().add_text_object(t)?;
            doc.save_to_file(path)?;
            Ok(())
        };

        let pdf_a = tmp_dir.join("doc_a.pdf");
        let pdf_b = tmp_dir.join("doc_b.pdf");
        make_pdf(&pdf_a, "Document Alpha Content")?;
        make_pdf(&pdf_b, "SECRET BETA PAYLOAD")?;
        let orig_b_bytes = std::fs::read(&pdf_b)?;

        // 1. Fix #4: Incremental Save As over another PDF must build on doc_a, NOT leak doc_b!
        let mut app = PdfViewerApp::new(&engine, Some(pdf_a.clone()))?;
        app.save_incremental = true;
        assert!(app.save_active_doc_to(pdf_b.clone()));
        let saved_b_bytes = std::fs::read(&pdf_b)?;
        assert!(
            !saved_b_bytes.starts_with(&orig_b_bytes),
            "Incremental Save As over another PDF must NOT retain the overwritten file's bytes"
        );
        let reloaded_b = engine.load_pdf_safe(&pdf_b)?;
        let text_b = reloaded_b.pages().get(0)?.text()?.all();
        assert!(text_b.contains("Document Alpha Content"));
        assert!(!text_b.contains("SECRET BETA PAYLOAD"));
        drop(reloaded_b);

        // 2. Fix #4: metadata_scrubbed must bypass incremental save (force full rewrite)
        let before_scrub = std::fs::read(&pdf_b)?;
        app.history.metadata_scrubbed = true;
        assert!(app.save_active_doc_to(pdf_b.clone()));
        let after_scrub = std::fs::read(&pdf_b)?;
        assert!(
            !after_scrub.starts_with(&before_scrub),
            "Saving after Scrub Metadata must do a full rewrite, not an incremental append"
        );
        assert!(!app.history.metadata_scrubbed, "metadata_scrubbed clears after full rewrite");

        // 3. Fix #1 & #6: Background save tracks pending_save_jobs AND locked-drive rename
        //    preserves mid-save edits without closing app.doc!
        static FAIL_ONCE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
        FAIL_ONCE.store(true, std::sync::atomic::Ordering::SeqCst);
        fn rename_fail_once(src: &Path, dst: &Path) -> std::io::Result<()> {
            if FAIL_ONCE.swap(false, std::sync::atomic::Ordering::SeqCst) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "simulated locked drive",
                ));
            }
            std::fs::rename(src, dst)
        }
        app.rename_for_save = rename_fail_once;
        let raw_bytes = app.doc.as_ref().unwrap().save_to_bytes()?;
        app.spawn_pdf_save_in_background(raw_bytes, pdf_b.clone(), 0, false, false);
        assert_eq!(app.pending_save_jobs, 1, "pending_save_jobs must track in-flight background save");

        // Make a new in-memory edit WHILE the background save is in flight
        app.push_undo_snapshot();
        if let Some(doc) = app.doc.as_mut() {
            let _ = doc.pages_mut().create_page_at_end(PdfPagePaperSize::a4())?;
        }
        assert_eq!(app.doc.as_ref().unwrap().pages().len(), 2);

        // Poll until background save completes
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while app.pending_save_jobs > 0 && std::time::Instant::now() < deadline {
            app.poll_background_jobs();
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        assert_eq!(app.pending_save_jobs, 0, "pending_save_jobs must return to 0 after completion");
        assert!(
            app.doc.is_some(),
            "Active document must NOT close on locked-drive retry during mid-save edit"
        );
        assert_eq!(
            app.doc.as_ref().unwrap().pages().len(),
            2,
            "Mid-save edit (page 2) must be preserved in memory after locked-drive retry"
        );
        assert!(app.history.has_unsaved_edits, "Mid-save edit must keep has_unsaved_edits == true");

        let _ = std::fs::remove_dir_all(&tmp_dir);
        Ok(())
    }

    #[test]
    fn test_delta_undo_page_snapshot_rotate_move_insert_delete_and_ram_budget() -> Result<()> {
        let engine = PdfEngine::new()?;
        let tmp_dir = std::env::temp_dir().join(format!("micropdf_delta_undo_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir)?;
        let pdf_path = tmp_dir.join("ten_pages.pdf");

        // Build a 10-page PDF where every page has a unique noisy raster image so total PDF
        // size is ~10x a single page (proving single-page delta undo uses ~1/10th the RAM).
        {
            let mut doc = engine.pdfium()?.create_new_pdf()?;
            let font = doc.fonts_mut().helvetica();
            for p_idx in 0u16..10 {
                let mut page = doc.pages_mut().create_page_at_end(PdfPagePaperSize::a4())?;
                let mut img = image::RgbaImage::new(160, 160);
                let mut state: u32 = 0x1234_5678u32.wrapping_add((p_idx as u32) * 9973);
                for px in img.pixels_mut() {
                    state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                    *px = image::Rgba([(state >> 24) as u8, (state >> 16) as u8, (state >> 8) as u8, 255]);
                }
                let mut img_obj = PdfPageImageObject::new_with_width(
                    &doc,
                    &image::DynamicImage::ImageRgba8(img),
                    PdfPoints::new(200.0),
                )?;
                img_obj.translate(PdfPoints::new(50.0), PdfPoints::new(400.0))?;
                page.objects_mut().add_image_object(img_obj)?;

                let mut txt = PdfPageTextObject::new(
                    &doc,
                    format!("PageMarker_{p_idx}"),
                    font,
                    PdfPoints::new(14.0),
                )?;
                txt.translate(PdfPoints::new(50.0), PdfPoints::new(720.0))?;
                page.objects_mut().add_text_object(txt)?;
            }
            doc.save_to_file(&pdf_path)?;
        }
        let total_pdf_bytes = std::fs::metadata(&pdf_path)?.len() as usize;

        let mut app = PdfViewerApp::new(&engine, Some(pdf_path.clone()))?;
        assert_eq!(app.doc.as_ref().unwrap().pages().len(), 10);

        // 1. O(1) PageRotate: 0 bytes of undo RAM!
        app.rotate_page_clockwise(0);
        assert_eq!(app.undo_redo_total_bytes(), 0, "PageRotate delta must cost 0 bytes");
        assert_eq!(
            app.doc.as_ref().unwrap().pages().get(0)?.rotation()?,
            PdfPageRenderRotation::Degrees90
        );
        app.perform_undo();
        assert_eq!(
            app.doc.as_ref().unwrap().pages().get(0)?.rotation()?,
            PdfPageRenderRotation::None
        );
        app.perform_redo();
        assert_eq!(
            app.doc.as_ref().unwrap().pages().get(0)?.rotation()?,
            PdfPageRenderRotation::Degrees90
        );

        // 2. O(1) PageMove: 0 bytes of undo RAM!
        // Page 0 currently has Degrees90 rotation; after moving 0 -> 2, page 2 has Degrees90 and page 0 has None!
        app.push_page_move_undo(0, 2);
        {
            let doc = app.doc.as_mut().unwrap();
            engine.move_page_in_doc(doc, 0, 2)?;
        }
        assert_eq!(app.undo_redo_total_bytes(), 0, "PageMove delta must cost 0 bytes");
        assert_eq!(
            app.doc.as_ref().unwrap().pages().get(2)?.rotation()?,
            PdfPageRenderRotation::Degrees90,
            "Moved page 0 (Degrees90) must now be at index 2"
        );
        assert_eq!(
            app.doc.as_ref().unwrap().pages().get(0)?.rotation()?,
            PdfPageRenderRotation::None
        );
        app.perform_undo();
        assert_eq!(
            app.doc.as_ref().unwrap().pages().get(0)?.rotation()?,
            PdfPageRenderRotation::Degrees90,
            "Undo PageMove must restore Degrees90 page back to index 0"
        );
        assert_eq!(
            app.doc.as_ref().unwrap().pages().get(2)?.rotation()?,
            PdfPageRenderRotation::None
        );

        // 3. Normal-sized files use full-document undo to preserve bookmarks/links/forms;
        // verify undo/redo works cleanly and single-page delta export stays < 30% of full size.
        let single_page_bytes = app
            .export_single_page_bytes(0)
            .expect("single-page export must succeed");
        assert!(
            !single_page_bytes.is_empty() && single_page_bytes.len() * 3 < total_pdf_bytes,
            "Single-page snapshot ({} B) must be much smaller than 10-page PDF ({total_pdf_bytes} B)",
            single_page_bytes.len()
        );
        app.push_page_undo_snapshot(0);
        {
            let doc = app.doc.as_mut().unwrap();
            PdfEngine::add_sticky_note(
                doc,
                0,
                100.0,
                600.0,
                "Delta undo note",
                crate::engine::AnnotationColor::Yellow,
            )?;
        }
        assert_eq!(app.doc.as_ref().unwrap().pages().get(0)?.annotations().len(), 1);
        app.perform_undo();
        assert_eq!(app.doc.as_ref().unwrap().pages().get(0)?.annotations().len(), 0);
        app.perform_redo();
        assert_eq!(app.doc.as_ref().unwrap().pages().get(0)?.annotations().len(), 1);

        // 4. PageInserted & PageDeleted deltas
        app.insert_blank_pages_at(1, 1, false);
        assert_eq!(app.doc.as_ref().unwrap().pages().len(), 11);
        app.perform_undo();
        assert_eq!(app.doc.as_ref().unwrap().pages().len(), 10);
        app.perform_redo();
        assert_eq!(app.doc.as_ref().unwrap().pages().len(), 11);

        app.view.current_page_index = 1;
        app.delete_current_page();
        assert_eq!(app.doc.as_ref().unwrap().pages().len(), 10);
        app.perform_undo();
        assert_eq!(app.doc.as_ref().unwrap().pages().len(), 11);

        // 5. Direct-to-temp streaming save
        let out_path = tmp_dir.join("streamed_out.pdf");
        let tmp_file = PdfEngine::save_doc_to_temp_next_to(app.doc.as_ref().unwrap(), &out_path)?;
        std::fs::rename(&tmp_file, &out_path)?;
        let reloaded = engine.load_pdf_safe(&out_path)?;
        assert_eq!(reloaded.pages().len(), 11);

        let _ = std::fs::remove_dir_all(&tmp_dir);
        Ok(())
    }

    #[test]
    fn test_review3_undo_preserves_bookmarks_links_and_forms() -> Result<()> {
        let engine = PdfEngine::new()?;
        let tmp_dir = std::env::temp_dir().join(format!(
            "micropdf_review3_undo_integrity_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir)?;
        let pdf_path = tmp_dir.join("with_bm_link_form.pdf");
        engine.create_sample_pdf(&pdf_path, 2)?;
        let raw = std::fs::read(&pdf_path)?;

        // Add bookmark, internal link (page 1 -> page 2), and an AcroForm text field on page 1
        let bms = vec![crate::engine::Bookmark {
            serial: "1".to_string(),
            title: "Page Two Bookmark".to_string(),
            logical_page: "2".to_string(),
            page_index: 1,
            level: 0,
            uri: None,
        }];
        let with_bm = PdfEngine::embed_metadata_in_pdf_bytes(&raw, 0, &bms, false)?;
        let mut ldoc = lopdf::Document::load_mem(&with_bm)?;
        let pages = ldoc.get_pages();
        let p1_id = *pages.get(&1).unwrap();
        let p2_id = *pages.get(&2).unwrap();

        let mut link = lopdf::Dictionary::new();
        link.set("Type", lopdf::Object::Name(b"Annot".to_vec()));
        link.set("Subtype", lopdf::Object::Name(b"Link".to_vec()));
        link.set(
            "Rect",
            lopdf::Object::Array(vec![
                lopdf::Object::Integer(50),
                lopdf::Object::Integer(700),
                lopdf::Object::Integer(200),
                lopdf::Object::Integer(720),
            ]),
        );
        link.set(
            "Dest",
            lopdf::Object::Array(vec![
                lopdf::Object::Reference(p2_id),
                lopdf::Object::Name(b"Fit".to_vec()),
            ]),
        );
        let link_id = ldoc.add_object(lopdf::Object::Dictionary(link));

        let mut field = lopdf::Dictionary::new();
        field.set("Type", lopdf::Object::Name(b"Annot".to_vec()));
        field.set("Subtype", lopdf::Object::Name(b"Widget".to_vec()));
        field.set("FT", lopdf::Object::Name(b"Tx".to_vec()));
        field.set("T", lopdf::Object::string_literal("FullName"));
        field.set("V", lopdf::Object::string_literal("Azam"));
        field.set(
            "Rect",
            lopdf::Object::Array(vec![
                lopdf::Object::Integer(50),
                lopdf::Object::Integer(650),
                lopdf::Object::Integer(250),
                lopdf::Object::Integer(670),
            ]),
        );
        field.set("P", lopdf::Object::Reference(p1_id));
        let field_id = ldoc.add_object(lopdf::Object::Dictionary(field));
        ldoc.get_dictionary_mut(p1_id)?.set(
            "Annots",
            lopdf::Object::Array(vec![
                lopdf::Object::Reference(link_id),
                lopdf::Object::Reference(field_id),
            ]),
        );
        let mut acro = lopdf::Dictionary::new();
        acro.set("Fields", lopdf::Object::Array(vec![lopdf::Object::Reference(field_id)]));
        let acro_id = ldoc.add_object(lopdf::Object::Dictionary(acro));
        ldoc.catalog_mut()?.set("AcroForm", lopdf::Object::Reference(acro_id));

        let mut prepared = Vec::new();
        ldoc.save_to(&mut prepared)?;
        std::fs::write(&pdf_path, &prepared)?;

        // Open, edit page 0, undo, and save
        let mut app = PdfViewerApp::new(&engine, Some(pdf_path.clone()))?;
        app.push_page_undo_snapshot(0);
        {
            let doc = app.doc.as_mut().unwrap();
            PdfEngine::add_sticky_note(
                doc,
                0,
                100.0,
                500.0,
                "Temporary note",
                crate::engine::AnnotationColor::Yellow,
            )?;
        }
        app.perform_undo();
        assert!(app.save_active_doc_to(pdf_path.clone()));

        // Reload and verify bookmarks, internal link, and AcroForm field all survived intact!
        let reloaded = engine.load_pdf_safe(&pdf_path)?;
        assert_eq!(reloaded.pages().len(), 2);
        assert!(
            reloaded.bookmarks().iter().next().is_some(),
            "Bookmark must survive edit -> undo -> save"
        );
        assert!(
            reloaded.form().is_some(),
            "AcroForm must survive edit -> undo -> save"
        );
        let p0 = reloaded.pages().get(0)?;
        assert!(
            p0.links().len() >= 1,
            "Internal link on page 0 must survive edit -> undo -> save"
        );

        let _ = std::fs::remove_dir_all(&tmp_dir);
        Ok(())
    }

    #[test]
    fn test_review4_deep_bookmarks_nested_scripts_and_locked_errors() -> Result<()> {
        let engine = PdfEngine::new()?;
        let tmp_dir = std::env::temp_dir().join(format!(
            "micropdf_review4_all10_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir)?;
        let pdf_path = tmp_dir.join("deep_bm.pdf");
        engine.create_sample_pdf(&pdf_path, 2)?;
        let raw = std::fs::read(&pdf_path)?;

        // 1. Write a real 4-level bookmark hierarchy + title-only heading + URI bookmark,
        // reload via PDFium, and verify levels 0, 1, 2, 3 + heading + URI all round-trip intact!
        let bms = vec![
            crate::engine::Bookmark {
                serial: String::new(),
                title: "Part I".to_string(),
                logical_page: String::new(),
                page_index: usize::MAX,
                level: 0,
                uri: None,
            },
            crate::engine::Bookmark {
                serial: String::new(),
                title: "Chapter 1".to_string(),
                logical_page: "1".to_string(),
                page_index: 0,
                level: 1,
                uri: None,
            },
            crate::engine::Bookmark {
                serial: String::new(),
                title: "Section 1A".to_string(),
                logical_page: "1".to_string(),
                page_index: 0,
                level: 2,
                uri: None,
            },
            crate::engine::Bookmark {
                serial: String::new(),
                title: "Deep Leaf".to_string(),
                logical_page: "2".to_string(),
                page_index: 1,
                level: 3,
                uri: None,
            },
            crate::engine::Bookmark {
                serial: String::new(),
                title: "Docs Link".to_string(),
                logical_page: "URL".to_string(),
                page_index: usize::MAX,
                level: 0,
                uri: Some("https://example.org".to_string()),
            },
        ];
        let with_deep_bm = PdfEngine::embed_metadata_in_pdf_bytes_with_password(
            &raw, 0, 0, false, &bms, true, false, None,
        )?;
        std::fs::write(&pdf_path, &with_deep_bm)?;
        let loaded = engine.load_pdf_safe(&pdf_path)?;
        let (reloaded_bms, truncated) =
            PdfEngine::load_bookmarks_with_skip_and_truncated(&loaded, &pdf_path, 0, 0);
        assert!(!truncated);
        assert_eq!(reloaded_bms.len(), 5, "All 5 bookmarks (including title-only & URI) must load");
        assert_eq!(reloaded_bms[0].level, 0);
        assert_eq!(reloaded_bms[0].page_index, usize::MAX, "Title-only heading must keep no page link");
        assert_eq!(reloaded_bms[1].level, 1);
        assert_eq!(reloaded_bms[2].level, 2);
        assert_eq!(reloaded_bms[3].level, 3, "4th level (depth 3) must not be flattened");
        assert_eq!(reloaded_bms[4].uri.as_deref(), Some("https://example.org"));

        // 2. Nested JavaScript inside a link annotation on a password-protected PDF must be
        // detected AND stripped when password is provided!
        let mut ldoc = lopdf::Document::load_mem(&raw)?;
        let p1_id = *ldoc.get_pages().get(&1).unwrap();
        let mut js_act = lopdf::Dictionary::new();
        js_act.set("S", lopdf::Object::Name(b"JavaScript".to_vec()));
        js_act.set("JS", lopdf::Object::string_literal("app.alert('nested')"));
        let mut link = lopdf::Dictionary::new();
        link.set("Type", lopdf::Object::Name(b"Annot".to_vec()));
        link.set("Subtype", lopdf::Object::Name(b"Link".to_vec()));
        link.set("A", lopdf::Object::Dictionary(js_act));
        let link_id = ldoc.add_object(lopdf::Object::Dictionary(link));
        ldoc.get_dictionary_mut(p1_id)?
            .set("Annots", lopdf::Object::Array(vec![lopdf::Object::Reference(link_id)]));
        let mut nested_js_raw = Vec::new();
        ldoc.save_to(&mut nested_js_raw)?;
        let enc_opts = crate::pdf_security::PdfEncryptionOptions {
            user_password: "reader-pw".to_string(),
            owner_password: "owner-pw".to_string(),
            allow_print: true,
            allow_copy: false,
            allow_modify: true,
        };
        let locked_js = crate::pdf_security::encrypt_pdf_bytes_aes256(&nested_js_raw, &enc_opts)?;
        let (_, js_count) = PdfEngine::inspect_pdf_embedded_files_and_scripts_with_password(
            &locked_js,
            Some("reader-pw"),
        );
        assert!(js_count > 0, "Nested JS inside locked PDF link annotation must be detected");
        let cleaned = PdfEngine::strip_pdf_embedded_files_and_scripts(&locked_js, Some("reader-pw"))?;
        assert_eq!(
            PdfEngine::inspect_pdf_embedded_files_and_scripts_with_password(&cleaned, Some("reader-pw")),
            (0, 0),
            "Nested JS inside locked PDF must be completely stripped"
        );

        // 3. Re-encrypting an already locked PDF must return a clear "Remove the password first" error
        let re_enc_err = crate::pdf_security::encrypt_pdf_bytes_aes256(&locked_js, &enc_opts)
            .expect_err("Re-encrypting a locked PDF must fail clearly");
        assert!(
            re_enc_err.to_string().contains("Remove the password first"),
            "Expected clear password-removal hint, got: {re_enc_err}"
        );

        let _ = std::fs::remove_dir_all(&tmp_dir);
        Ok(())
    }

    #[test]
    fn test_review5_disk_undo_eviction_and_rotated_search() -> Result<()> {
        let engine = PdfEngine::new()?;
        let tmp_dir = std::env::temp_dir().join(format!(
            "micropdf_review5_tests_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir)?;

        // 1. DiskSnapshot eviction must drop the evicted DiskSnapshot AND all older deltas
        // before it (`drain(..=pos)`), so an earlier PageRotate can never replay on a later base.
        let mut stack: std::collections::VecDeque<super::state::UndoSnapshot> =
            std::collections::VecDeque::new();
        let make_delta_snap = |delta: super::state::UndoDelta, gen_id: u64| super::state::UndoSnapshot {
            pdf_bytes: None,
            delta: Some(delta),
            bookmarks: Vec::new(),
            bw_pages: std::collections::HashSet::new(),
            roman_end: 0,
            skip_pages: 0,
            redacted: false,
            generation: gen_id,
        };
        stack.push_back(make_delta_snap(
            super::state::UndoDelta::PageRotate {
                page_idx: 2,
                old_rot: pdfium_render::prelude::PdfPageRenderRotation::None,
                new_rot: pdfium_render::prelude::PdfPageRenderRotation::Degrees90,
            },
            0,
        ));
        for i in 1..=4u64 {
            let p = tmp_dir.join(format!("fake_disk_{i}.pdf"));
            std::fs::write(&p, b"%PDF-1.4")?;
            stack.push_back(make_delta_snap(
                super::state::UndoDelta::DiskSnapshot(std::sync::Arc::new(
                    super::state::DiskUndoFile { path: p },
                )),
                i,
            ));
        }
        PdfViewerApp::trim_snapshot_stack(&mut stack);
        assert_eq!(
            stack.len(),
            3,
            "Evicting oldest DiskSnapshot must also drop older PageRotate delta before it"
        );
        assert_eq!(stack.front().unwrap().generation, 2);

        // 2. Rotated-page search: rotating an A4 page 90 degrees must still find text near top
        let pdf_path = tmp_dir.join("rotated_search.pdf");
        engine.create_sample_pdf(&pdf_path, 1)?;
        let mut doc = engine.load_pdf_safe(&pdf_path)?;
        doc.pages_mut()
            .get(0)?
            .set_rotation(pdfium_render::prelude::PdfPageRenderRotation::Degrees90);
        let q: Vec<char> = "page 1".chars().collect();
        let matches = PdfEngine::search_text_on_single_page_opts(&doc, 0, &q, false, false);
        assert!(
            !matches.is_empty(),
            "Search must find text on a 90-degree rotated page"
        );

        let _ = std::fs::remove_dir_all(&tmp_dir);
        Ok(())
    }

    #[test]
    fn test_review6_split_word_search_and_bookmark_txt_roundtrip() -> Result<()> {
        let engine = PdfEngine::new()?;
        let tmp_dir = std::env::temp_dir().join("micropdf_review6_test");
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir)?;

        // 1. Split-Tj word search: "(Inv) Tj (oi) Tj (ce) Tj" must match "Invoice" on both
        //    normal and 90-degree rotated pages.
        use lopdf::dictionary;
        let mut ldoc = lopdf::Document::with_version("1.4");
        let pages_id = ldoc.new_object_id();
        let font_id = ldoc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => "Helvetica",
        });
        let resources_id = ldoc.add_object(dictionary! {
            "Font" => dictionary! { "F1" => font_id },
        });
        let content_bytes = b"BT /F1 18 Tf 72 720 Td (Inv) Tj (oi) Tj (ce) Tj ET".to_vec();
        let content_id = ldoc.add_object(lopdf::Stream::new(dictionary! {}, content_bytes));
        let page_id = ldoc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => resources_id,
            "Contents" => content_id,
        });
        ldoc.objects.insert(
            pages_id,
            lopdf::Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Kids" => vec![page_id.into()],
                "Count" => 1,
            }),
        );
        let catalog_id = ldoc.add_object(dictionary! {
            "Type" => "Catalog",
            "Pages" => pages_id,
        });
        ldoc.trailer.set("Root", catalog_id);
        let mut pdf_bytes = Vec::new();
        ldoc.save_to(&mut pdf_bytes)?;

        let mut doc = engine.load_pdf_from_bytes_safe(pdf_bytes)?;
        let q: Vec<char> = "invoice".chars().collect();
        let matches_normal = PdfEngine::search_text_on_single_page_opts(&doc, 0, &q, false, false);
        assert!(
            !matches_normal.is_empty(),
            "Search must find split-Tj word 'Invoice' on normal page"
        );
        doc.pages_mut()
            .get(0)?
            .set_rotation(pdfium_render::prelude::PdfPageRenderRotation::Degrees90);
        let matches_rot = PdfEngine::search_text_on_single_page_opts(&doc, 0, &q, false, false);
        assert!(
            !matches_rot.is_empty(),
            "Search must find split-Tj word 'Invoice' on 90-degree rotated page"
        );

        // 2. Bookmark .txt export/import round-trip for normal page, title-only heading, and URI
        let original = vec![
            crate::engine::Bookmark {
                serial: "1".to_string(),
                title: "Part I (Section Heading)".to_string(),
                logical_page: String::new(),
                page_index: usize::MAX,
                level: 0,
                uri: None,
            },
            crate::engine::Bookmark {
                serial: "1.1".to_string(),
                title: "Chapter One".to_string(),
                logical_page: "3".to_string(),
                page_index: 2,
                level: 1,
                uri: None,
            },
            crate::engine::Bookmark {
                serial: "2".to_string(),
                title: "Reference Website".to_string(),
                logical_page: "URL".to_string(),
                page_index: usize::MAX,
                level: 0,
                uri: Some("https://example.org/docs".to_string()),
            },
        ];
        let txt = PdfEngine::format_bookmarks_as_txt(&original);
        assert!(txt.contains("https://example.org/docs"));
        let parsed = PdfEngine::parse_bookmarks_txt_with_skip(&txt, 0, 0, 10);
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].page_index, usize::MAX);
        assert_eq!(parsed[0].uri, None);
        assert_eq!(parsed[1].page_index, 2);
        assert_eq!(parsed[1].uri, None);
        assert_eq!(parsed[2].page_index, usize::MAX);
        assert_eq!(parsed[2].uri.as_deref(), Some("https://example.org/docs"));

        let _ = std::fs::remove_dir_all(&tmp_dir);
        Ok(())
    }

    #[test]
    fn test_default_pdf_opens_in_fit_width() -> Result<()> {
        assert_eq!(state::TabViewportState::default().view_mode, ViewMode::FitWidth);
        let engine = PdfEngine::new()?;
        let tmp = std::env::temp_dir().join("micropdf_fitwidth_default.pdf");
        engine.create_sample_pdf(&tmp, 2)?;
        let app = PdfViewerApp::new(&engine, Some(tmp.clone()))?;
        assert_eq!(app.view.view_mode, ViewMode::FitWidth);
        assert_eq!(app.view.last_page_view_mode, ViewMode::FitWidth);
        drop(app);
        let _ = std::fs::remove_file(&tmp);
        Ok(())
    }

    #[test]
    fn test_screen_capture_png_encode_and_pixel_grab() -> Result<()> {
        let engine = PdfEngine::new()?;
        let mut app = PdfViewerApp::new(&engine, None)?;
        let buf_w = 120u32;
        let buf_h = 80u32;
        let mut buf = vec![0x0011_2233u32; (buf_w * buf_h) as usize];
        // Paint a distinct 20x10 patch at (30, 20)
        for y in 20..30 {
            for x in 30..50 {
                buf[(y * buf_w + x) as usize] = 0x00AA_BBCC;
            }
        }
        app.toggle_screen_capture_mode();
        assert_eq!(app.mouse_mode, MouseMode::ScreenCapture);
        if let Some(st) = app.screen_capture.as_mut() {
            st.rect = Some((30, 20, 20, 10));
            st.pending_grab = true;
        }
        app.grab_screen_capture_from_buffer(&buf, buf_w, buf_h);
        let st = app.screen_capture.as_ref().expect("capture state");
        assert_eq!(st.width, 20);
        assert_eq!(st.height, 10);
        assert_eq!(st.pixels.len(), 200);
        assert!(st.pixels.iter().all(|&p| p == 0x00AA_BBCC));

        let png = screen_capture::encode_xrgb_to_png_bytes(st.width, st.height, &st.pixels)?;
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        let decoded = image::load_from_memory(&png)?.to_rgb8();
        assert_eq!(decoded.dimensions(), (20, 10));
        assert_eq!(decoded.get_pixel(0, 0).0, [0xAA, 0xBB, 0xCC]);

        app.cancel_screen_capture();
        assert!(app.screen_capture.is_none());
        assert_eq!(app.mouse_mode, MouseMode::Select);
        Ok(())
    }

    #[test]
    fn test_markdown_direct_print_preview_and_ephemeral_cleanup() -> Result<()> {
        let engine = PdfEngine::new()?;
        let tmp = std::env::temp_dir().join("micropdf_md_print_test.md");
        let mut md_src = String::from("# Quarterly Report\n\n");
        for i in 1..=35 {
            md_src.push_str(&format!(
                "Paragraph {i}: Direct printing from Markdown uses MicroPDF's built-in paginator.\n\n"
            ));
        }
        std::fs::write(&tmp, &md_src)?;

        let mut app = PdfViewerApp::new(&engine, Some(tmp.clone()))?;
        assert!(app.doc.is_none());
        assert!(app.markdown_doc.is_some());
        assert!(!app.md_paginated_view);
        assert!(app.print_temp_doc.is_none());

        app.trigger_print();
        assert!(app.print_preview.is_some(), "Markdown Ctrl+P should open Print Preview directly");
        assert!(app.print_temp_doc.is_some(), "Ephemeral PDF should be built on demand");
        assert!(app.active_print_total_pages() >= 1);

        app.close_print_preview();
        assert!(app.print_preview.is_none());
        assert!(app.print_temp_doc.is_none(), "Ephemeral PDF must be freed on close (0 idle RAM)");

        drop(app);
        let _ = std::fs::remove_file(&tmp);
        Ok(())
    }
}





