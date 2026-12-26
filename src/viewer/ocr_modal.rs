//! Built-In Portable Tesseract OCR Modal & Non-Blocking Page-Streaming Worker.
//!
//! Two user-facing OCR workflows powered by portable Tesseract + MicroPDF's table engine:
//! 1. **Make PDF Searchable** (`Tesseract` -> `lopdf` invisible Unicode `3 Tr` text layer)
//! 2. **Extract Tables & Document** (`Tesseract` -> merged-header table & layout engine ->
//!    Markdown `.md`, Word `.docx`, Excel `.xlsx`, or Clipboard)
//!
//! Zero idle RAM when closed (`ocr_modal: Option<OcrModalState>`, `ocr_job: Option<OcrJobState>`).

use super::deskew::parse_deskew_page_range;
use super::render::{blend_rect_rgba, fill_rect_clipped};
use super::state::*;
use super::ui_draw::*;
use crate::engine::PdfEngine;
use crate::ocr::{
    discover_ocr_sidecars, ensure_ocr_dirs, inject_ocr_text_layer, inject_ocr_text_layer_bytes,
    make_ocr_temp_dir, run_tesseract_on_png, OcrCancelFlag, OcrPageWords, OcrSidecarInfo, OcrWord,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::Instant;
use winit::keyboard::{Key, NamedKey};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum OcrMode {
    SearchablePdf,
    ExtractMarkdown,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum OcrScope {
    Current,
    All,
    Custom,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum OcrPdfOutput {
    SaveAsNew,
    UpdateCurrent,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum OcrMdOutput {
    OpenInTab,
    SaveMd,
    ExportDocx,
    ExportXlsx,
    CopyClipboard,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum OcrLangPreset {
    Eng,
    Ben,
    EngBen,
}

impl OcrLangPreset {
    fn code(self) -> &'static str {
        match self {
            OcrLangPreset::Eng => "eng",
            OcrLangPreset::Ben => "ben",
            OcrLangPreset::EngBen => "eng+ben",
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum OcrFieldFocus {
    None,
    CustomRange,
    Language,
}

/// Cropped rectangular region in PDF page points `(left, bottom, right, top)`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) struct OcrSnipRegion {
    pub(super) page_index: u16,
    pub(super) rect_pt: (f32, f32, f32, f32),
}

#[derive(Clone, Debug)]
pub(super) struct OcrModalState {
    pub(super) mode: OcrMode,
    pub(super) scope: OcrScope,
    pub(super) custom_range: String,
    pub(super) snip_region: Option<OcrSnipRegion>,
    pub(super) dpi: u32,
    pub(super) lang_input: String,
    pub(super) pdf_output: OcrPdfOutput,
    pub(super) md_output: OcrMdOutput,
    pub(super) focus: OcrFieldFocus,
    pub(super) show_setup_guide: bool,
    pub(super) sidecars: OcrSidecarInfo,
}

impl OcrModalState {
    pub(super) fn new() -> Self {
        let sidecars = discover_ocr_sidecars();
        // Default to "eng" when English is available so pure-English numerals/headers
        // are never confused by secondary scripts; users can click `ben` or `eng+ben`
        // in one click for Bangla or bilingual documents.
        let default_lang = if sidecars.tesseract_langs.iter().any(|l| l == "eng") {
            "eng".to_string()
        } else if let Some(first) = sidecars.tesseract_langs.first() {
            first.clone()
        } else {
            "eng".to_string()
        };
        Self {
            mode: OcrMode::SearchablePdf,
            scope: OcrScope::Current,
            custom_range: String::new(),
            snip_region: None,
            dpi: 300,
            lang_input: default_lang,
            pdf_output: OcrPdfOutput::SaveAsNew,
            md_output: OcrMdOutput::OpenInTab,
            focus: OcrFieldFocus::None,
            show_setup_guide: false,
            sidecars,
        }
    }

    pub(super) fn resolved_pages(
        &self,
        current_page: u16,
        total_pages: u16,
    ) -> Result<Vec<u16>, String> {
        if total_pages == 0 {
            return Err("No pages".to_string());
        }
        if let Some(snip) = self.snip_region {
            return Ok(vec![snip.page_index.min(total_pages - 1)]);
        }
        match self.scope {
            OcrScope::Current => Ok(vec![current_page.min(total_pages - 1)]),
            OcrScope::All => Ok((0..total_pages).collect()),
            OcrScope::Custom => parse_deskew_page_range(&self.custom_range, total_pages)
                .ok_or_else(|| format!("Enter range 1-{total_pages} (e.g. 1-3, 5)")),
        }
    }

    pub(super) fn selected_engine_ready(&self) -> bool {
        self.sidecars.tesseract_ready()
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum OcrHit {
    Close,
    Mode(OcrMode),
    RefreshSidecars,
    OpenOcrFolder,
    ToggleSetupGuide,
    Scope(OcrScope),
    StartSnip,
    ClearSnip,
    CustomRangeBox,
    LanguageBox,
    LangPreset(OcrLangPreset),
    CycleDpi,
    PdfOutput(OcrPdfOutput),
    MdOutput(OcrMdOutput),
    RunNow,
    CancelJob,
    InsideModal,
}

enum OcrWorkerCmd {
    RecognizeTesseract {
        page_index: u16,
        page_w_pt: f32,
        page_h_pt: f32,
        img_w_px: u32,
        img_h_px: u32,
        crop_x0_px: u32,
        crop_y0_px: u32,
        png_path: PathBuf,
    },
    Stop,
}

enum OcrWorkerReply {
    TesseractDone {
        page_index: u16,
        page_w_pt: f32,
        page_h_pt: f32,
        img_w_px: u32,
        img_h_px: u32,
        result: Result<Vec<OcrWord>, String>,
    },
}

/// Active streaming OCR job state (allocated only while OCR is running).
pub(super) struct OcrJobState {
    pub(super) mode: OcrMode,
    pub(super) pages: Vec<u16>,
    pub(super) snip_region: Option<OcrSnipRegion>,
    pub(super) next_idx: usize,
    pub(super) in_flight: bool,
    pub(super) dpi: u32,
    pub(super) started_at: Instant,
    pub(super) temp_dir: PathBuf,
    pub(super) cancel: OcrCancelFlag,
    pub(super) source_pdf: PathBuf,
    pub(super) target_output_path: Option<PathBuf>,
    pub(super) pdf_output: OcrPdfOutput,
    pub(super) md_output: OcrMdOutput,
    pub(super) collected_words: Vec<OcrPageWords>,
    pub(super) status_line: String,
    cmd_tx: Sender<OcrWorkerCmd>,
    reply_rx: Receiver<OcrWorkerReply>,
}

impl OcrJobState {
    pub(super) fn request_cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        let _ = self.cmd_tx.send(OcrWorkerCmd::Stop);
    }
}

impl Drop for OcrJobState {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        let _ = self.cmd_tx.send(OcrWorkerCmd::Stop);
        let _ = std::fs::remove_dir_all(&self.temp_dir);
    }
}

impl<'a> PdfViewerApp<'a> {
    pub(super) fn open_ocr_modal(&mut self) {
        if self.doc.is_none() {
            self.status_notice = Some("Open a PDF first to run OCR".to_string());
            self.request_redraw();
            return;
        }
        if self.ui_skin.is_docubench() {
            self.ocr_modal = None;
            self.open_inspector_panel(super::inspector::InspectorPanel::Ocr(OcrModalState::new()));
            return;
        }
        self.close_all_popovers();
        self.ocr_modal = Some(OcrModalState::new());
        self.request_redraw();
    }

    pub(super) fn start_ocr_snip_mode(&mut self) {
        if self.doc.is_none() {
            self.status_notice = Some("Open a PDF first to use Snip & OCR Region".to_string());
            self.request_redraw();
            return;
        }
        self.close_all_popovers();
        self.ocr_modal = None;
        if matches!(self.inspector_panel, super::inspector::InspectorPanel::Ocr(_)) {
            self.close_inspector_panel();
        }
        if !self.view.view_mode.is_page_view() {
            self.view.view_mode = ViewMode::FitPage;
        }
        self.mouse_mode = MouseMode::OcrSnip;
        self.status_notice = Some(
            "Snip & OCR: Drag a rectangle over any table or text block (Esc to cancel)".to_string(),
        );
        self.request_redraw();
    }

    pub(super) fn open_ocr_modal_for_snip(
        &mut self,
        page_index: u16,
        rect_pt: (f32, f32, f32, f32),
    ) {
        self.close_all_popovers();
        let mut st = OcrModalState::new();
        st.snip_region = Some(OcrSnipRegion {
            page_index,
            rect_pt,
        });
        st.mode = OcrMode::ExtractMarkdown;
        if self.ui_skin.is_docubench() {
            self.ocr_modal = None;
            self.open_inspector_panel(super::inspector::InspectorPanel::Ocr(st));
            return;
        }
        self.ocr_modal = Some(st);
        self.request_redraw();
    }

    fn ocr_modal_layout(
        &self,
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) -> Option<(i32, i32, u32, u32, Vec<(i32, i32, u32, u32, OcrHit)>)> {
        let st = self.ocr_modal.as_ref()?;
        let s = sf as f32;
        let mw = ((580.0 * s).round() as u32)
            .min(buf_w.saturating_sub(28))
            .max(380);
        let base_h = if self.ocr_job.is_some() {
            240.0
        } else if st.show_setup_guide {
            490.0
        } else {
            468.0
        };
        let mh = ((base_h * s).round() as u32)
            .min(buf_h.saturating_sub(28))
            .max(220);
        let mx = ((buf_w.saturating_sub(mw)) / 2) as i32;
        let my = ((buf_h.saturating_sub(mh)) / 2) as i32;

        let pad = (16.0 * s).round() as i32;
        let hdr_h = (44.0 * s).round() as u32;
        let footer_h = (52.0 * s).round() as u32;
        let btn_h = (28.0 * s).round() as u32;
        let gap = (6.0 * s).round().max(4.0) as i32;
        let iw = mw.saturating_sub((pad * 2) as u32);
        let mut hits = Vec::with_capacity(24);

        // Header close button
        let close_sz = (24.0 * s).round() as u32;
        hits.push((
            mx + mw as i32 - pad - close_sz as i32,
            my + ((hdr_h.saturating_sub(close_sz)) / 2) as i32,
            close_sz,
            close_sz,
            if self.ocr_job.is_some() {
                OcrHit::CancelJob
            } else {
                OcrHit::Close
            },
        ));

        // Running job layout: only Cancel button in footer
        if self.ocr_job.is_some() {
            let fy =
                my + mh as i32 - footer_h as i32 + ((footer_h.saturating_sub(btn_h)) / 2) as i32;
            let cancel_w = (128.0 * s).round() as u32;
            hits.push((
                mx + mw as i32 - pad - cancel_w as i32,
                fy,
                cancel_w,
                btn_h,
                OcrHit::CancelJob,
            ));
            return Some((mx, my, mw, mh, hits));
        }

        // Mode cards row
        let card_y = my + hdr_h as i32 + (14.0 * s).round() as i32;
        let card_h = (64.0 * s).round() as u32;
        let card_w = (iw.saturating_sub(gap as u32)) / 2;
        hits.push((
            mx + pad,
            card_y,
            card_w,
            card_h,
            OcrHit::Mode(OcrMode::SearchablePdf),
        ));
        hits.push((
            mx + pad + card_w as i32 + gap,
            card_y,
            card_w,
            card_h,
            OcrHit::Mode(OcrMode::ExtractMarkdown),
        ));

        // Status strip buttons
        let strip_y = card_y + card_h as i32 + (10.0 * s).round() as i32;
        let strip_h = (32.0 * s).round() as u32;
        let strip_btn_h = (22.0 * s).round() as u32;
        let strip_btn_y = strip_y + ((strip_h.saturating_sub(strip_btn_h)) / 2) as i32;
        let open_w = (106.0 * s).round() as u32;
        let guide_w = (88.0 * s).round() as u32;
        let ref_w = (62.0 * s).round() as u32;
        let open_x = mx + mw as i32 - pad - (6.0 * s).round() as i32 - open_w as i32;
        let guide_x = open_x - guide_w as i32 - (6.0 * s).round() as i32;
        let ref_x = guide_x - ref_w as i32 - (6.0 * s).round() as i32;
        hits.push((ref_x, strip_btn_y, ref_w, strip_btn_h, OcrHit::RefreshSidecars));
        hits.push((guide_x, strip_btn_y, guide_w, strip_btn_h, OcrHit::ToggleSetupGuide));
        hits.push((open_x, strip_btn_y, open_w, strip_btn_h, OcrHit::OpenOcrFolder));

        if !st.show_setup_guide {
            let scope_y = strip_y + strip_h as i32 + (26.0 * s).round() as i32;
            let range_y = scope_y + btn_h as i32 + (8.0 * s).round() as i32;
            if st.snip_region.is_some() {
                let clear_w = (96.0 * s).round() as u32;
                let resnip_w = (92.0 * s).round() as u32;
                let clear_x = mx + mw as i32 - pad - clear_w as i32;
                let resnip_x = clear_x - resnip_w as i32 - gap;
                hits.push((resnip_x, scope_y, resnip_w, btn_h, OcrHit::StartSnip));
                hits.push((clear_x, scope_y, clear_w, btn_h, OcrHit::ClearSnip));
            } else {
                // Pages scope row: Current | All | Custom | Snip Region
                let sc_w = (iw.saturating_sub((gap * 3) as u32)) / 4;
                for (i, sc) in [OcrScope::Current, OcrScope::All, OcrScope::Custom]
                    .iter()
                    .enumerate()
                {
                    hits.push((
                        mx + pad + (i as i32) * (sc_w as i32 + gap),
                        scope_y,
                        sc_w,
                        btn_h,
                        OcrHit::Scope(*sc),
                    ));
                }
                hits.push((
                    mx + pad + 3 * (sc_w as i32 + gap),
                    scope_y,
                    sc_w,
                    btn_h,
                    OcrHit::StartSnip,
                ));

                // Custom range input box
                hits.push((mx + pad, range_y, iw, btn_h, OcrHit::CustomRangeBox));
            }

            // Shared Tesseract Language + Quick Presets (eng, ben, eng+ben) + Render DPI row
            let opt1_y = range_y + btn_h as i32 + (26.0 * s).round() as i32;
            let dpi_w = (88.0 * s).round() as u32;
            let p_eng_w = (42.0 * s).round() as u32;
            let p_ben_w = (42.0 * s).round() as u32;
            let p_eb_w = (68.0 * s).round() as u32;
            let right_total = dpi_w + p_eng_w + p_ben_w + p_eb_w + (gap as u32) * 4;
            let lang_w = iw.saturating_sub(right_total).max(80);
            let mut rx = mx + pad;
            hits.push((rx, opt1_y, lang_w, btn_h, OcrHit::LanguageBox));
            rx += lang_w as i32 + gap;
            hits.push((
                rx,
                opt1_y,
                p_eng_w,
                btn_h,
                OcrHit::LangPreset(OcrLangPreset::Eng),
            ));
            rx += p_eng_w as i32 + gap;
            hits.push((
                rx,
                opt1_y,
                p_ben_w,
                btn_h,
                OcrHit::LangPreset(OcrLangPreset::Ben),
            ));
            rx += p_ben_w as i32 + gap;
            hits.push((
                rx,
                opt1_y,
                p_eb_w,
                btn_h,
                OcrHit::LangPreset(OcrLangPreset::EngBen),
            ));
            rx += p_eb_w as i32 + gap;
            hits.push((rx, opt1_y, dpi_w, btn_h, OcrHit::CycleDpi));

            // Mode-specific Output row
            let out_y = opt1_y + btn_h as i32 + (26.0 * s).round() as i32;
            match st.mode {
                OcrMode::SearchablePdf => {
                    let ow = (iw.saturating_sub(gap as u32)) / 2;
                    hits.push((
                        mx + pad,
                        out_y,
                        ow,
                        btn_h,
                        OcrHit::PdfOutput(OcrPdfOutput::SaveAsNew),
                    ));
                    hits.push((
                        mx + pad + ow as i32 + gap,
                        out_y,
                        ow,
                        btn_h,
                        OcrHit::PdfOutput(OcrPdfOutput::UpdateCurrent),
                    ));
                }
                OcrMode::ExtractMarkdown => {
                    let ow = (iw.saturating_sub((gap * 4) as u32)) / 5;
                    for (i, dest) in [
                        OcrMdOutput::OpenInTab,
                        OcrMdOutput::SaveMd,
                        OcrMdOutput::ExportDocx,
                        OcrMdOutput::ExportXlsx,
                        OcrMdOutput::CopyClipboard,
                    ]
                    .iter()
                    .enumerate()
                    {
                        hits.push((
                            mx + pad + (i as i32) * (ow as i32 + gap),
                            out_y,
                            ow,
                            btn_h,
                            OcrHit::MdOutput(*dest),
                        ));
                    }
                }
            }
        }

        // Footer buttons
        let fy = my + mh as i32 - footer_h as i32 + ((footer_h.saturating_sub(btn_h)) / 2) as i32;
        let run_w = (144.0 * s).round() as u32;
        let cancel_w = (82.0 * s).round() as u32;
        let run_x = mx + mw as i32 - pad - run_w as i32;
        let cancel_x = run_x - cancel_w as i32 - gap;
        hits.push((cancel_x, fy, cancel_w, btn_h, OcrHit::Close));
        hits.push((run_x, fy, run_w, btn_h, OcrHit::RunNow));

        Some((mx, my, mw, mh, hits))
    }

    #[inline(never)]
    pub(super) fn draw_ocr_modal(&self, buffer: &mut [u32], buf_w: u32, buf_h: u32, sf: f64) {
        let Some(st) = self.ocr_modal.as_ref() else {
            return;
        };
        let Some((mx, my, mw, mh, hits)) = self.ocr_modal_layout(buf_w, buf_h, sf) else {
            return;
        };
        let theme = self.ui_theme();
        let s = sf as f32;
        let pad = (16.0 * s).round() as i32;
        let hdr_h = (44.0 * s).round() as u32;
        let footer_h = (52.0 * s).round() as u32;
        let btn_h = (28.0 * s).round() as u32;
        let rad = (10.0 * s).max(6.0);
        let btn_rad = (6.0 * s).max(4.0);
        let title_sz = (14.5 * s).clamp(12.0, 28.0);
        let body_sz = (11.5 * s).clamp(10.0, 22.0);
        let sub_sz = (10.2 * s).clamp(9.0, 19.0);
        let iw = mw.saturating_sub((pad * 2) as u32);

        blend_rect_rgba(buffer, buf_w, buf_h, 0, 0, buf_w, buf_h, theme.modal_scrim);
        draw_soft_shadow(
            buffer,
            buf_w,
            buf_h,
            mx,
            my,
            mw,
            mh,
            rad,
            18,
            6,
            theme.shadow_rgb,
            theme.shadow_max_alpha,
        );
        fill_rounded_rect(buffer, buf_w, buf_h, mx, my, mw, mh, rad, theme.surface_bg);
        stroke_rounded_rect(
            buffer,
            buf_w,
            buf_h,
            mx,
            my,
            mw,
            mh,
            rad,
            theme.border_subtle,
        );

        let header_title = if self.ocr_job.is_some() {
            "OCR — Running Recognition..."
        } else {
            "OCR — Optical Character Recognition"
        };
        draw_text_vcenter(
            buffer,
            buf_w,
            buf_h,
            mx + pad,
            my,
            hdr_h,
            mx + mw as i32 - 48,
            header_title,
            title_sz,
            theme.text_primary,
            true,
        );
        fill_rect_clipped(
            buffer,
            buf_w,
            buf_h,
            mx,
            my + hdr_h as i32,
            mw,
            1,
            theme.divider,
        );

        // Running job progress view
        if let Some(job) = self.ocr_job.as_ref() {
            let total = job.pages.len().max(1);
            let done = job.next_idx.min(total);
            let elapsed = job.started_at.elapsed().as_secs();
            let engine_lbl = match job.mode {
                OcrMode::SearchablePdf => "Engine: Built-in Tesseract (Invisible Unicode Text Layer)",
                OcrMode::ExtractMarkdown => {
                    "Engine: Built-in Tesseract + Table Engine (MD / Word / Excel)"
                }
            };
            let y1 = my + hdr_h as i32 + (22.0 * s).round() as i32;
            draw_text(
                buffer,
                buf_w,
                buf_h,
                mx + pad,
                y1,
                engine_lbl,
                body_sz,
                theme.text_primary,
                true,
            );
            let y2 = y1 + (24.0 * s).round() as i32;
            let status_txt = format!("{}  ({elapsed}s elapsed)", job.status_line);
            draw_text(
                buffer,
                buf_w,
                buf_h,
                mx + pad,
                y2,
                &status_txt,
                sub_sz,
                theme.text_secondary,
                false,
            );

            // Progress bar
            let bar_y = y2 + (26.0 * s).round() as i32;
            let bar_h = (12.0 * s).round().max(8.0) as u32;
            fill_rounded_rect(
                buffer,
                buf_w,
                buf_h,
                mx + pad,
                bar_y,
                iw,
                bar_h,
                (bar_h as f32) * 0.5,
                theme.surface_elevated,
            );
            let frac = (done as f32) / (total as f32);
            let fill_w = ((iw as f32) * frac.clamp(0.05, 1.0)).round() as u32;
            fill_rounded_rect(
                buffer,
                buf_w,
                buf_h,
                mx + pad,
                bar_y,
                fill_w.min(iw),
                bar_h,
                (bar_h as f32) * 0.5,
                theme.accent,
            );

            let footer_y = my + mh as i32 - footer_h as i32;
            fill_rect_clipped(buffer, buf_w, buf_h, mx, footer_y, mw, 1, theme.divider);
            let pct = (frac * 100.0).round() as u32;
            let pct_lbl = format!("Completed {done} / {total} page(s) ({pct}%)");
            draw_text_vcenter(
                buffer,
                buf_w,
                buf_h,
                mx + pad,
                footer_y,
                footer_h,
                mx + mw as i32 - (160.0 * s).round() as i32,
                &pct_lbl,
                sub_sz,
                theme.text_muted,
                false,
            );

            for &(bx, by, bw, bh, hit) in &hits {
                let hov = self.hovered_widget == Some(UiHit::Ocr(hit));
                if hit == OcrHit::CancelJob && by < my + hdr_h as i32 {
                    if hov {
                        fill_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, btn_rad, theme.hover_bg);
                    }
                    let tw = measure_text("x", body_sz, true).round() as i32;
                    draw_text_vcenter(
                        buffer,
                        buf_w,
                        buf_h,
                        bx + (bw as i32 - tw) / 2,
                        by,
                        bh,
                        bx + bw as i32,
                        "x",
                        body_sz,
                        theme.text_secondary,
                        true,
                    );
                } else if hit == OcrHit::CancelJob {
                    let bg = if hov {
                        theme.danger
                    } else {
                        theme.surface_elevated
                    };
                    let fg = if hov {
                        theme.text_on_accent
                    } else {
                        theme.danger
                    };
                    fill_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, btn_rad, bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, btn_rad, theme.danger);
                    let lbl = "Cancel OCR";
                    let tw = measure_text(lbl, body_sz, true);
                    draw_text_vcenter(
                        buffer,
                        buf_w,
                        buf_h,
                        bx + ((bw as f32 - tw) * 0.5).round() as i32,
                        by,
                        bh,
                        bx + bw as i32,
                        lbl,
                        body_sz,
                        fg,
                        true,
                    );
                }
            }
            return;
        }

        // Status strip background
        let card_y = my + hdr_h as i32 + (14.0 * s).round() as i32;
        let card_h = (64.0 * s).round() as u32;
        let strip_y = card_y + card_h as i32 + (10.0 * s).round() as i32;
        let strip_h = (32.0 * s).round() as u32;
        let ready = st.selected_engine_ready();
        fill_rounded_rect(
            buffer,
            buf_w,
            buf_h,
            mx + pad,
            strip_y,
            iw,
            strip_h,
            btn_rad,
            theme.surface_elevated,
        );
        stroke_rounded_rect(
            buffer,
            buf_w,
            buf_h,
            mx + pad,
            strip_y,
            iw,
            strip_h,
            btn_rad,
            if ready {
                theme.border_subtle
            } else {
                theme.danger
            },
        );
        let status_summary = if st.sidecars.tesseract_ready() {
            let ver = st
                .sidecars
                .tesseract_version
                .as_deref()
                .unwrap_or("Tesseract");
            let langs = if st.sidecars.tesseract_langs.is_empty() {
                "default".to_string()
            } else {
                st.sidecars.tesseract_langs.join(", ")
            };
            format!("Ready: {ver} ({langs})")
        } else {
            "Missing: place portable tesseract in ocr/ folder (or install on PATH)".to_string()
        };
        let status_max_x = mx + mw as i32 - pad - (280.0 * s).round() as i32;
        draw_text_vcenter(
            buffer,
            buf_w,
            buf_h,
            mx + pad + (10.0 * s).round() as i32,
            strip_y,
            strip_h,
            status_max_x,
            &status_summary,
            sub_sz,
            if ready {
                theme.text_primary
            } else {
                theme.danger
            },
            !ready,
        );

        // Setup guide OR options body
        if st.show_setup_guide {
            let gy = strip_y + strip_h as i32 + (16.0 * s).round() as i32;
            let lh = (19.0 * s).round() as i32;
            let tessdata_path = st.sidecars.ocr_dir.join("tessdata").display().to_string();
            let lines = [
                ("Built-In Portable Tesseract OCR (Zero OS Installs)", true),
                (
                    "1. Official Windows & macOS MicroPDF releases bundle Tesseract + English",
                    false,
                ),
                (
                    "   (eng) & Bangla (ben) out of the box inside the ocr/ folder.",
                    false,
                ),
                (
                    "2. Adding More Languages (Arabic, Hindi, French, German, CJK, etc.):",
                    true,
                ),
                (
                    "   • Click 'Open ocr/ Folder' above to open the portable tessdata folder:",
                    false,
                ),
                (&tessdata_path, false),
                (
                    "   • Download any *.traineddata file from tesseract-ocr/tessdata_fast",
                    false,
                ),
                (
                    "     into ocr/tessdata/ and click 'Refresh' above.",
                    false,
                ),
                (
                    "3. Language Tips:",
                    true,
                ),
                (
                    "   • Use 'eng' for English tables/numbers, 'ben' for Bangla, or 'eng+ben' mixed.",
                    false,
                ),
            ];
            for (i, (line, bold)) in lines.iter().enumerate() {
                let col = if *bold {
                    theme.text_primary
                } else {
                    theme.text_secondary
                };
                draw_text(
                    buffer,
                    buf_w,
                    buf_h,
                    mx + pad,
                    gy + (i as i32) * lh,
                    line,
                    sub_sz,
                    col,
                    *bold,
                );
            }
        } else {
            let scope_y = strip_y + strip_h as i32 + (26.0 * s).round() as i32;
            let scope_hdr = if st.snip_region.is_some() {
                "Target Region (Snipped Area):"
            } else {
                "Pages to Recognize:"
            };
            draw_text(
                buffer,
                buf_w,
                buf_h,
                mx + pad,
                scope_y - (16.0 * s).round() as i32,
                scope_hdr,
                sub_sz,
                theme.text_secondary,
                true,
            );
            let range_y = scope_y + btn_h as i32 + (8.0 * s).round() as i32;
            if let Some(snip) = st.snip_region {
                let (l, b, r, t) = snip.rect_pt;
                let w_pt = (r - l).abs().round() as u32;
                let h_pt = (t - b).abs().round() as u32;
                let info_w = iw.saturating_sub((204.0 * s).round() as u32);
                fill_rounded_rect(
                    buffer,
                    buf_w,
                    buf_h,
                    mx + pad,
                    scope_y,
                    info_w,
                    btn_h,
                    btn_rad,
                    theme.accent_soft_bg,
                );
                stroke_rounded_rect(
                    buffer,
                    buf_w,
                    buf_h,
                    mx + pad,
                    scope_y,
                    info_w,
                    btn_h,
                    btn_rad,
                    theme.accent,
                );
                let snip_lbl = format!(
                    "Snipped Region — Page {} ({w_pt}×{h_pt} pt)",
                    snip.page_index + 1
                );
                draw_text_vcenter(
                    buffer,
                    buf_w,
                    buf_h,
                    mx + pad + (10.0 * s).round() as i32,
                    scope_y,
                    btn_h,
                    mx + pad + info_w as i32 - 6,
                    &snip_lbl,
                    sub_sz,
                    theme.accent_soft_fg,
                    true,
                );
                draw_text_vcenter(
                    buffer,
                    buf_w,
                    buf_h,
                    mx + pad,
                    range_y,
                    btn_h,
                    mx + mw as i32 - pad,
                    "Only the cropped area will be recognized (ideal for single tables or paragraphs).",
                    sub_sz,
                    theme.text_muted,
                    false,
                );
            }
            let opt1_y = range_y + btn_h as i32 + (26.0 * s).round() as i32;
            let out_y = opt1_y + btn_h as i32 + (26.0 * s).round() as i32;

            draw_text(
                buffer,
                buf_w,
                buf_h,
                mx + pad,
                opt1_y - (16.0 * s).round() as i32,
                "OCR Language(s) (type or click preset) & Render DPI:",
                sub_sz,
                theme.text_secondary,
                true,
            );
            let out_lbl = match st.mode {
                OcrMode::SearchablePdf => "Searchable PDF Output:",
                OcrMode::ExtractMarkdown => "Structured Document & Table Output:",
            };
            draw_text(
                buffer,
                buf_w,
                buf_h,
                mx + pad,
                out_y - (16.0 * s).round() as i32,
                out_lbl,
                sub_sz,
                theme.text_secondary,
                true,
            );
        }

        // Footer divider & page count status
        let footer_y = my + mh as i32 - footer_h as i32;
        fill_rect_clipped(buffer, buf_w, buf_h, mx, footer_y, mw, 1, theme.divider);
        let resolved = st.resolved_pages(self.view.current_page_index, self.total_pages());
        let footer_txt = match &resolved {
            Ok(pages) => format!("{} page(s) queued", pages.len()),
            Err(e) => e.clone(),
        };
        draw_text_vcenter(
            buffer,
            buf_w,
            buf_h,
            mx + pad,
            footer_y,
            footer_h,
            mx + mw as i32 - (250.0 * s).round() as i32,
            &footer_txt,
            sub_sz,
            if resolved.is_ok() {
                theme.text_secondary
            } else {
                theme.danger
            },
            false,
        );

        // Interactive widgets
        for &(bx, by, bw, bh, hit) in &hits {
            let hov = self.hovered_widget == Some(UiHit::Ocr(hit));
            match hit {
                OcrHit::Close if by < my + hdr_h as i32 => {
                    if hov {
                        fill_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, btn_rad, theme.hover_bg);
                    }
                    let tw = measure_text("x", body_sz, true).round() as i32;
                    draw_text_vcenter(
                        buffer,
                        buf_w,
                        buf_h,
                        bx + (bw as i32 - tw) / 2,
                        by,
                        bh,
                        bx + bw as i32,
                        "x",
                        body_sz,
                        theme.text_secondary,
                        true,
                    );
                }
                OcrHit::Close => {
                    let bg = if hov {
                        theme.hover_bg
                    } else {
                        theme.surface_elevated
                    };
                    fill_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, btn_rad, bg);
                    stroke_rounded_rect(
                        buffer,
                        buf_w,
                        buf_h,
                        bx,
                        by,
                        bw,
                        bh,
                        btn_rad,
                        theme.border_subtle,
                    );
                    let tw = measure_text("Cancel", body_sz, false);
                    draw_text_vcenter(
                        buffer,
                        buf_w,
                        buf_h,
                        bx + ((bw as f32 - tw) * 0.5).round() as i32,
                        by,
                        bh,
                        bx + bw as i32,
                        "Cancel",
                        body_sz,
                        theme.text_primary,
                        false,
                    );
                }
                OcrHit::Mode(m) => {
                    let active = st.mode == m;
                    let bg = if active {
                        theme.accent_soft_bg
                    } else if hov {
                        theme.hover_bg
                    } else {
                        theme.surface_elevated
                    };
                    let bdr = if active {
                        theme.accent
                    } else {
                        theme.border_subtle
                    };
                    fill_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, btn_rad, bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, btn_rad, bdr);
                    let (t1, t2, t3) = match m {
                        OcrMode::SearchablePdf => (
                            "Make PDF Searchable",
                            "Invisible text layer (Ctrl+F & copy)",
                            "Built-in Tesseract (lossless PDF)",
                        ),
                        OcrMode::ExtractMarkdown => (
                            "Extract Tables & Document",
                            "Merged tables & text -> MD / Word / Excel",
                            "Tesseract + MicroPDF Table Engine",
                        ),
                    };
                    let tx = bx + (10.0 * s).round() as i32;
                    draw_text(
                        buffer,
                        buf_w,
                        buf_h,
                        tx,
                        by + (8.0 * s).round() as i32,
                        t1,
                        body_sz,
                        if active {
                            theme.accent
                        } else {
                            theme.text_primary
                        },
                        true,
                    );
                    draw_text(
                        buffer,
                        buf_w,
                        buf_h,
                        tx,
                        by + (26.0 * s).round() as i32,
                        t2,
                        sub_sz,
                        theme.text_secondary,
                        false,
                    );
                    draw_text(
                        buffer,
                        buf_w,
                        buf_h,
                        tx,
                        by + (42.0 * s).round() as i32,
                        t3,
                        sub_sz,
                        theme.text_muted,
                        false,
                    );
                }
                OcrHit::RefreshSidecars | OcrHit::ToggleSetupGuide | OcrHit::OpenOcrFolder => {
                    let active = hit == OcrHit::ToggleSetupGuide && st.show_setup_guide;
                    let bg = if active {
                        theme.accent
                    } else if hov {
                        theme.hover_bg
                    } else {
                        theme.surface_bg
                    };
                    let fg = if active {
                        theme.text_on_accent
                    } else {
                        theme.text_primary
                    };
                    fill_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, 4.0, bg);
                    stroke_rounded_rect(
                        buffer,
                        buf_w,
                        buf_h,
                        bx,
                        by,
                        bw,
                        bh,
                        4.0,
                        theme.border_subtle,
                    );
                    let lbl = match hit {
                        OcrHit::RefreshSidecars => "Refresh",
                        OcrHit::ToggleSetupGuide => {
                            if st.show_setup_guide {
                                "Hide Guide"
                            } else {
                                "Languages"
                            }
                        }
                        OcrHit::OpenOcrFolder => "Open ocr/ Folder",
                        _ => "",
                    };
                    let tw = measure_text(lbl, sub_sz, active);
                    draw_text_vcenter(
                        buffer,
                        buf_w,
                        buf_h,
                        bx + ((bw as f32 - tw) * 0.5).round() as i32,
                        by,
                        bh,
                        bx + bw as i32,
                        lbl,
                        sub_sz,
                        fg,
                        active,
                    );
                }
                OcrHit::Scope(sc) => {
                    let active = st.scope == sc;
                    let bg = if active {
                        theme.accent
                    } else if hov {
                        theme.hover_bg
                    } else {
                        theme.surface_elevated
                    };
                    let fg = if active {
                        theme.text_on_accent
                    } else {
                        theme.text_primary
                    };
                    let bdr = if active {
                        theme.accent
                    } else {
                        theme.border_subtle
                    };
                    fill_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, btn_rad, bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, btn_rad, bdr);
                    let lbl = match sc {
                        OcrScope::Current => "Current Page",
                        OcrScope::All => "All Pages",
                        OcrScope::Custom => "Custom Range",
                    };
                    let tw = measure_text(lbl, body_sz, active);
                    draw_text_vcenter(
                        buffer,
                        buf_w,
                        buf_h,
                        bx + ((bw as f32 - tw) * 0.5).round() as i32,
                        by,
                        bh,
                        bx + bw as i32,
                        lbl,
                        body_sz,
                        fg,
                        active,
                    );
                }
                OcrHit::CustomRangeBox => {
                    let focused = st.focus == OcrFieldFocus::CustomRange;
                    let bdr = if focused {
                        theme.accent
                    } else {
                        theme.border_subtle
                    };
                    fill_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, btn_rad, theme.input_bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, btn_rad, bdr);
                    let disp = if st.custom_range.is_empty() {
                        format!(
                            "Custom range (e.g. 1-3, 5) — page {} of {}",
                            self.view.current_page_index + 1,
                            self.total_pages().max(1)
                        )
                    } else if focused {
                        format!("{}|", st.custom_range)
                    } else {
                        st.custom_range.clone()
                    };
                    let col = if st.custom_range.is_empty() {
                        theme.text_muted
                    } else {
                        theme.text_primary
                    };
                    draw_text_vcenter(
                        buffer,
                        buf_w,
                        buf_h,
                        bx + (10.0 * s).round() as i32,
                        by,
                        bh,
                        bx + bw as i32 - 8,
                        &disp,
                        body_sz,
                        col,
                        false,
                    );
                }
                OcrHit::LanguageBox => {
                    let focused = st.focus == OcrFieldFocus::Language;
                    let bdr = if focused {
                        theme.accent
                    } else {
                        theme.border_subtle
                    };
                    fill_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, btn_rad, theme.input_bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, btn_rad, bdr);
                    let disp = if focused {
                        format!("{}|", st.lang_input)
                    } else {
                        st.lang_input.clone()
                    };
                    draw_text_vcenter(
                        buffer,
                        buf_w,
                        buf_h,
                        bx + (10.0 * s).round() as i32,
                        by,
                        bh,
                        bx + bw as i32 - 8,
                        &disp,
                        body_sz,
                        theme.text_primary,
                        false,
                    );
                }
                OcrHit::LangPreset(preset) => {
                    let code = preset.code();
                    let active = st.lang_input.trim() == code;
                    let bg = if active {
                        theme.accent_soft_bg
                    } else if hov {
                        theme.hover_bg
                    } else {
                        theme.surface_elevated
                    };
                    let bdr = if active {
                        theme.accent
                    } else {
                        theme.border_subtle
                    };
                    let fg = if active {
                        theme.accent
                    } else {
                        theme.text_secondary
                    };
                    fill_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, btn_rad, bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, btn_rad, bdr);
                    let tw = measure_text(code, sub_sz, active);
                    draw_text_vcenter(
                        buffer,
                        buf_w,
                        buf_h,
                        bx + ((bw as f32 - tw) * 0.5).round() as i32,
                        by,
                        bh,
                        bx + bw as i32,
                        code,
                        sub_sz,
                        fg,
                        active,
                    );
                }
                OcrHit::CycleDpi => {
                    let bg = if hov {
                        theme.hover_bg
                    } else {
                        theme.surface_elevated
                    };
                    fill_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, btn_rad, bg);
                    stroke_rounded_rect(
                        buffer,
                        buf_w,
                        buf_h,
                        bx,
                        by,
                        bw,
                        bh,
                        btn_rad,
                        theme.border_subtle,
                    );
                    let lbl = format!("DPI: {}", st.dpi);
                    let tw = measure_text(&lbl, sub_sz, false);
                    draw_text_vcenter(
                        buffer,
                        buf_w,
                        buf_h,
                        bx + ((bw as f32 - tw) * 0.5).round() as i32,
                        by,
                        bh,
                        bx + bw as i32,
                        &lbl,
                        sub_sz,
                        theme.text_primary,
                        false,
                    );
                }
                OcrHit::PdfOutput(po) => {
                    let active = st.pdf_output == po;
                    let bg = if active {
                        theme.accent
                    } else if hov {
                        theme.hover_bg
                    } else {
                        theme.surface_elevated
                    };
                    let fg = if active {
                        theme.text_on_accent
                    } else {
                        theme.text_primary
                    };
                    let bdr = if active {
                        theme.accent
                    } else {
                        theme.border_subtle
                    };
                    fill_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, btn_rad, bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, btn_rad, bdr);
                    let lbl = match po {
                        OcrPdfOutput::SaveAsNew => "Save as New PDF...",
                        OcrPdfOutput::UpdateCurrent => "Update Current PDF",
                    };
                    let tw = measure_text(lbl, body_sz, active);
                    draw_text_vcenter(
                        buffer,
                        buf_w,
                        buf_h,
                        bx + ((bw as f32 - tw) * 0.5).round() as i32,
                        by,
                        bh,
                        bx + bw as i32,
                        lbl,
                        body_sz,
                        fg,
                        active,
                    );
                }
                OcrHit::MdOutput(dest) => {
                    let active = st.md_output == dest;
                    let bg = if active {
                        theme.accent
                    } else if hov {
                        theme.hover_bg
                    } else {
                        theme.surface_elevated
                    };
                    let fg = if active {
                        theme.text_on_accent
                    } else {
                        theme.text_primary
                    };
                    let bdr = if active {
                        theme.accent
                    } else {
                        theme.border_subtle
                    };
                    fill_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, btn_rad, bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, btn_rad, bdr);
                    let lbl = match dest {
                        OcrMdOutput::OpenInTab => "Open .md",
                        OcrMdOutput::SaveMd => "Save .md",
                        OcrMdOutput::ExportDocx => "Save .docx",
                        OcrMdOutput::ExportXlsx => "Save .xlsx",
                        OcrMdOutput::CopyClipboard => "Copy Text",
                    };
                    let tw = measure_text(lbl, sub_sz, active);
                    draw_text_vcenter(
                        buffer,
                        buf_w,
                        buf_h,
                        bx + ((bw as f32 - tw) * 0.5).round() as i32,
                        by,
                        bh,
                        bx + bw as i32,
                        lbl,
                        sub_sz,
                        fg,
                        active,
                    );
                }
                OcrHit::RunNow => {
                    let can_run = ready && resolved.is_ok();
                    let bg = if !can_run {
                        theme.surface_elevated
                    } else if hov {
                        theme.accent_hover
                    } else {
                        theme.accent
                    };
                    let fg = if can_run {
                        theme.text_on_accent
                    } else {
                        theme.text_muted
                    };
                    fill_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, btn_rad, bg);
                    let lbl = "Run OCR";
                    let tw = measure_text(lbl, body_sz, true);
                    draw_text_vcenter(
                        buffer,
                        buf_w,
                        buf_h,
                        bx + ((bw as f32 - tw) * 0.5).round() as i32,
                        by,
                        bh,
                        bx + bw as i32,
                        lbl,
                        body_sz,
                        fg,
                        true,
                    );
                }
                OcrHit::StartSnip | OcrHit::ClearSnip => {
                    let bg = if hov {
                        theme.hover_bg
                    } else {
                        theme.surface_elevated
                    };
                    let bdr = if hit == OcrHit::StartSnip {
                        theme.accent
                    } else {
                        theme.border_subtle
                    };
                    fill_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, btn_rad, bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, bh, btn_rad, bdr);
                    let lbl = if hit == OcrHit::StartSnip {
                        if st.snip_region.is_some() {
                            "Re-Snip"
                        } else {
                            "Snip Region"
                        }
                    } else {
                        "Full Page"
                    };
                    let fg = if hit == OcrHit::StartSnip {
                        theme.accent
                    } else {
                        theme.text_primary
                    };
                    let tw = measure_text(lbl, sub_sz, hit == OcrHit::StartSnip);
                    draw_text_vcenter(
                        buffer,
                        buf_w,
                        buf_h,
                        bx + ((bw as f32 - tw) * 0.5).round() as i32,
                        by,
                        bh,
                        bx + bw as i32,
                        lbl,
                        sub_sz,
                        fg,
                        hit == OcrHit::StartSnip,
                    );
                }
                OcrHit::CancelJob | OcrHit::InsideModal => {}
            }
        }
    }

    pub(super) fn hit_test_ocr_modal(
        &self,
        px: f64,
        py: f64,
        buf_w: u32,
        buf_h: u32,
        sf: f64,
    ) -> Option<OcrHit> {
        let (mx, my, mw, mh, hits) = self.ocr_modal_layout(buf_w, buf_h, sf)?;
        let x = px.round() as i32;
        let y = py.round() as i32;
        if x < mx || y < my || x >= mx + mw as i32 || y >= my + mh as i32 {
            return None;
        }
        for (bx, by, bw, bh, hit) in hits {
            if x >= bx && y >= by && x < bx + bw as i32 && y < by + bh as i32 {
                return Some(hit);
            }
        }
        Some(OcrHit::InsideModal)
    }

    pub(super) fn handle_ocr_click(&mut self, hit: OcrHit) {
        match hit {
            OcrHit::Close => {
                if self.ocr_job.is_none() {
                    self.ocr_modal = None;
                }
            }
            OcrHit::CancelJob => {
                if let Some(job) = self.ocr_job.take() {
                    job.request_cancel();
                    drop(job);
                    self.status_notice = Some("OCR cancelled".to_string());
                }
                self.ocr_modal = None;
            }
            OcrHit::Mode(m) => {
                if let Some(ref mut st) = self.ocr_modal {
                    st.mode = m;
                    st.focus = OcrFieldFocus::None;
                }
            }
            OcrHit::RefreshSidecars => {
                if let Some(ref mut st) = self.ocr_modal {
                    st.sidecars = discover_ocr_sidecars();
                }
            }
            OcrHit::ToggleSetupGuide => {
                if let Some(ref mut st) = self.ocr_modal {
                    st.show_setup_guide = !st.show_setup_guide;
                    st.focus = OcrFieldFocus::None;
                }
            }
            OcrHit::OpenOcrFolder => match ensure_ocr_dirs() {
                Ok(dir) => {
                    let path_str = dir.to_string_lossy().to_string();
                    if let Err(e) = crate::ocr::open_local_folder(&dir) {
                        self.status_notice =
                            Some(format!("ocr/ folder created at {path_str} ({e})"));
                    } else {
                        self.status_notice = Some(format!("Opened OCR folder: {path_str}"));
                    }
                }
                Err(e) => {
                    self.status_notice = Some(format!("Could not create ocr/ folder: {e}"));
                }
            },
            OcrHit::Scope(sc) => {
                if let Some(ref mut st) = self.ocr_modal {
                    st.scope = sc;
                    st.focus = if sc == OcrScope::Custom {
                        OcrFieldFocus::CustomRange
                    } else {
                        OcrFieldFocus::None
                    };
                }
            }
            OcrHit::StartSnip => {
                self.start_ocr_snip_mode();
                return;
            }
            OcrHit::ClearSnip => {
                if let Some(ref mut st) = self.ocr_modal {
                    st.snip_region = None;
                }
            }
            OcrHit::CustomRangeBox => {
                if let Some(ref mut st) = self.ocr_modal {
                    st.scope = OcrScope::Custom;
                    st.focus = OcrFieldFocus::CustomRange;
                }
            }
            OcrHit::LanguageBox => {
                if let Some(ref mut st) = self.ocr_modal {
                    st.focus = OcrFieldFocus::Language;
                }
            }
            OcrHit::LangPreset(preset) => {
                if let Some(ref mut st) = self.ocr_modal {
                    st.lang_input = preset.code().to_string();
                    st.focus = OcrFieldFocus::None;
                }
            }
            OcrHit::CycleDpi => {
                if let Some(ref mut st) = self.ocr_modal {
                    st.dpi = match st.dpi {
                        200 => 300,
                        300 => 400,
                        _ => 200,
                    };
                }
            }
            OcrHit::PdfOutput(po) => {
                if let Some(ref mut st) = self.ocr_modal {
                    st.pdf_output = po;
                }
            }
            OcrHit::MdOutput(dest) => {
                if let Some(ref mut st) = self.ocr_modal {
                    st.md_output = dest;
                }
            }
            OcrHit::RunNow => {
                self.start_ocr_job();
            }
            OcrHit::InsideModal => {
                if let Some(ref mut st) = self.ocr_modal {
                    st.focus = OcrFieldFocus::None;
                }
            }
        }
        self.request_redraw();
    }

    pub(super) fn handle_ocr_key(&mut self, key: &Key, text: Option<&str>) {
        if self.ocr_job.is_some() {
            if matches!(key, Key::Named(NamedKey::Escape)) {
                self.handle_ocr_click(OcrHit::CancelJob);
            }
            return;
        }
        match key {
            Key::Named(NamedKey::Escape) => {
                self.ocr_modal = None;
                self.request_redraw();
            }
            Key::Named(NamedKey::Enter) => {
                self.start_ocr_job();
                self.request_redraw();
            }
            Key::Named(NamedKey::Backspace) => {
                if let Some(ref mut st) = self.ocr_modal {
                    match st.focus {
                        OcrFieldFocus::CustomRange => {
                            st.custom_range.pop();
                        }
                        OcrFieldFocus::Language => {
                            st.lang_input.pop();
                        }
                        OcrFieldFocus::None => {}
                    }
                }
                self.request_redraw();
            }
            _ => {
                if let (Some(t), Some(st)) = (text, self.ocr_modal.as_mut()) {
                    for ch in t.chars() {
                        if ch.is_control() {
                            continue;
                        }
                        match st.focus {
                            OcrFieldFocus::CustomRange => {
                                if ch.is_ascii_digit() || matches!(ch, ',' | '-' | ' ') {
                                    if st.custom_range.len() < 48 {
                                        st.custom_range.push(ch);
                                    }
                                }
                            }
                            OcrFieldFocus::Language => {
                                if ch.is_ascii_alphanumeric() || matches!(ch, '+' | '_' | '-') {
                                    if st.lang_input.len() < 48 {
                                        st.lang_input.push(ch);
                                    }
                                }
                            }
                            OcrFieldFocus::None => {}
                        }
                    }
                    self.request_redraw();
                }
            }
        }
    }

    fn start_ocr_job(&mut self) {
        let Some(st) = self.ocr_modal.clone() else {
            return;
        };
        self.start_ocr_job_from_state(st);
    }

    pub(super) fn start_ocr_job_from_state(&mut self, st: OcrModalState) {
        if !st.selected_engine_ready() {
            self.status_notice =
                Some("Tesseract OCR binary not found in ocr/ folder".to_string());
            return;
        }
        let Ok(pages) = st.resolved_pages(self.view.current_page_index, self.total_pages()) else {
            self.status_notice = Some("Enter a valid page range first".to_string());
            return;
        };
        if pages.is_empty() || self.doc.is_none() {
            return;
        }

        let stem = self
            .file_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("document")
            .to_string();

        // Pick output file path upfront if needed so the user doesn't wait and then get prompted.
        let target_output_path = match st.mode {
            OcrMode::SearchablePdf => match st.pdf_output {
                OcrPdfOutput::SaveAsNew => {
                    let Some(p) = rfd::FileDialog::new()
                        .add_filter("PDF Document", &["pdf"])
                        .set_file_name(format!("{stem}_searchable.pdf"))
                        .save_file()
                    else {
                        return;
                    };
                    Some(p)
                }
                OcrPdfOutput::UpdateCurrent => Some(self.file_path.clone()),
            },
            OcrMode::ExtractMarkdown => match st.md_output {
                OcrMdOutput::SaveMd => {
                    let Some(p) = rfd::FileDialog::new()
                        .add_filter("Markdown", &["md"])
                        .set_file_name(format!("{stem}_ocr.md"))
                        .save_file()
                    else {
                        return;
                    };
                    Some(p)
                }
                OcrMdOutput::ExportDocx => {
                    let Some(p) = rfd::FileDialog::new()
                        .add_filter("Word Document", &["docx"])
                        .set_file_name(format!("{stem}_ocr.docx"))
                        .save_file()
                    else {
                        return;
                    };
                    Some(p)
                }
                OcrMdOutput::ExportXlsx => {
                    let Some(p) = rfd::FileDialog::new()
                        .add_filter("Excel Workbook", &["xlsx"])
                        .set_file_name(format!("{stem}_ocr.xlsx"))
                        .save_file()
                    else {
                        return;
                    };
                    Some(p)
                }
                OcrMdOutput::OpenInTab | OcrMdOutput::CopyClipboard => None,
            },
        };

        let temp_dir = match make_ocr_temp_dir() {
            Ok(d) => d,
            Err(e) => {
                self.status_notice = Some(format!("OCR failed to create temp folder: {e}"));
                return;
            }
        };

        let cancel = Arc::new(AtomicBool::new(false));
        let (cmd_tx, cmd_rx) = mpsc::channel::<OcrWorkerCmd>();
        let (reply_tx, reply_rx) = mpsc::channel::<OcrWorkerReply>();

        let worker_cancel = cancel.clone();
        let worker_dpi = st.dpi;
        let tesseract_bin = st.sidecars.tesseract_bin.clone();
        let tessdata_dir = st.sidecars.tessdata_dir.clone();
        let lang = st.lang_input.clone();

        std::thread::spawn(move || {
            while let Ok(cmd) = cmd_rx.recv() {
                if worker_cancel.load(Ordering::Relaxed) {
                    break;
                }
                match cmd {
                    OcrWorkerCmd::Stop => break,
                    OcrWorkerCmd::RecognizeTesseract {
                        page_index,
                        page_w_pt,
                        page_h_pt,
                        img_w_px,
                        img_h_px,
                        crop_x0_px,
                        crop_y0_px,
                        png_path,
                    } => {
                        let res = if let Some(ref bin) = tesseract_bin {
                            run_tesseract_on_png(
                                bin,
                                tessdata_dir.as_deref(),
                                &png_path,
                                &lang,
                                worker_dpi,
                                &worker_cancel,
                            )
                            .map(|mut words| {
                                if crop_x0_px > 0 || crop_y0_px > 0 {
                                    for w in &mut words {
                                        w.left += crop_x0_px as i32;
                                        w.top += crop_y0_px as i32;
                                    }
                                }
                                words
                            })
                            .map_err(|e| e.to_string())
                        } else {
                            Err("Tesseract binary not found".to_string())
                        };
                        let _ = std::fs::remove_file(&png_path);
                        let _ = reply_tx.send(OcrWorkerReply::TesseractDone {
                            page_index,
                            page_w_pt,
                            page_h_pt,
                            img_w_px,
                            img_h_px,
                            result: res,
                        });
                    }
                }
            }
        });

        self.ocr_job = Some(OcrJobState {
            mode: st.mode,
            pages,
            snip_region: st.snip_region,
            next_idx: 0,
            in_flight: false,
            dpi: worker_dpi,
            started_at: Instant::now(),
            temp_dir,
            cancel,
            source_pdf: self.file_path.clone(),
            target_output_path,
            pdf_output: st.pdf_output,
            md_output: st.md_output,
            collected_words: Vec::new(),
            status_line: if st.snip_region.is_some() {
                "Preparing snipped region...".to_string()
            } else {
                "Preparing page 1...".to_string()
            },
            cmd_tx,
            reply_rx,
        });
    }

    /// Polls the active OCR worker and streams one rendered page at a time.
    /// Returns `true` while an OCR job is still running.
    pub(super) fn step_ocr_job(&mut self) -> bool {
        let Some(job) = self.ocr_job.as_mut() else {
            return false;
        };

        // 1. Check if the background worker finished the current page.
        if job.in_flight {
            match job.reply_rx.try_recv() {
                Ok(OcrWorkerReply::TesseractDone {
                    page_index,
                    page_w_pt,
                    page_h_pt,
                    img_w_px,
                    img_h_px,
                    result,
                }) => {
                    job.in_flight = false;
                    match result {
                        Ok(words) => {
                            job.collected_words.push(OcrPageWords {
                                page_index,
                                page_w_pt,
                                page_h_pt,
                                img_w_px,
                                img_h_px,
                                words,
                            });
                            job.next_idx += 1;
                        }
                        Err(e) => {
                            self.ocr_job = None;
                            self.ocr_modal = None;
                            self.status_notice = Some(format!("OCR failed: {e}"));
                            self.request_redraw();
                            return false;
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {
                    // Still recognizing; refresh elapsed timer smoothly.
                    self.request_redraw();
                    return true;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.ocr_job = None;
                    self.ocr_modal = None;
                    self.status_notice = Some("OCR worker stopped unexpectedly".to_string());
                    self.request_redraw();
                    return false;
                }
            }
        }

        // 2. If all pages are complete, finalize output!
        if job.next_idx >= job.pages.len() {
            let finished = self.ocr_job.take().unwrap();
            self.finalize_ocr_job(finished);
            self.ocr_modal = None;
            self.request_redraw();
            return false;
        }

        // 3. Render the next page (or snipped crop) on the main thread (PDFium is !Send) and dispatch it.
        let page_index = job.pages[job.next_idx];
        let total = job.pages.len();
        let dpi = job.dpi;
        let snip_region = job.snip_region;
        let png_path = job.temp_dir.join(format!("ocr_p{}.png", page_index + 1));
        let cmd_tx = job.cmd_tx.clone();

        let render_res = self
            .doc
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("PDF closed"))
            .and_then(|doc| {
                if let Some(snip) = snip_region {
                    PdfEngine::render_page_region_to_png_for_ocr(
                        doc,
                        snip.page_index,
                        snip.rect_pt,
                        dpi,
                        &png_path,
                    )
                } else {
                    PdfEngine::render_page_to_png_for_ocr(doc, page_index, dpi, &png_path)
                        .map(|(pw, ph, w, h, blank)| (pw, ph, w, h, 0, 0, blank))
                }
            });

        match render_res {
            Ok((pw, ph, img_w, img_h, crop_x0, crop_y0, is_blank)) => {
                if let Some(job) = self.ocr_job.as_mut() {
                    if is_blank {
                        let _ = std::fs::remove_file(&png_path);
                        job.collected_words.push(OcrPageWords {
                            page_index,
                            page_w_pt: pw,
                            page_h_pt: ph,
                            img_w_px: img_w,
                            img_h_px: img_h,
                            words: Vec::new(),
                        });
                        job.next_idx += 1;
                        job.status_line = format!(
                            "Skipped blank page {} ({}/{})",
                            page_index + 1,
                            job.next_idx,
                            total
                        );
                    } else {
                        job.status_line = if snip_region.is_some() {
                            format!("Recognizing snipped region on page {}...", page_index + 1)
                        } else {
                            format!(
                                "Recognizing page {} ({}/{})...",
                                page_index + 1,
                                job.next_idx + 1,
                                total
                            )
                        };
                        job.in_flight = true;
                        let _ = cmd_tx.send(OcrWorkerCmd::RecognizeTesseract {
                            page_index,
                            page_w_pt: pw,
                            page_h_pt: ph,
                            img_w_px: img_w,
                            img_h_px: img_h,
                            crop_x0_px: crop_x0,
                            crop_y0_px: crop_y0,
                            png_path,
                        });
                    }
                }
                self.request_redraw();
                true
            }
            Err(e) => {
                self.ocr_job = None;
                self.ocr_modal = None;
                self.status_notice = Some(format!("OCR page render failed: {e}"));
                self.request_redraw();
                false
            }
        }
    }

    fn finalize_ocr_job(&mut self, job: OcrJobState) {
        let elapsed = job.started_at.elapsed().as_secs();
        match job.mode {
            OcrMode::SearchablePdf => {
                let Some(out_path) = job.target_output_path.clone() else {
                    return;
                };
                let normalized_bytes = if self.file_path == job.source_pdf {
                    self.doc.as_ref().and_then(|d| d.save_to_bytes().ok())
                } else {
                    self.engine
                        .load_pdf_safe(&job.source_pdf)
                        .ok()
                        .and_then(|d| d.save_to_bytes().ok())
                };
                let inject_res = match normalized_bytes {
                    Some(bytes) => {
                        inject_ocr_text_layer_bytes(&bytes, &out_path, &job.collected_words)
                    }
                    None => {
                        inject_ocr_text_layer(&job.source_pdf, &out_path, &job.collected_words)
                    }
                };
                match inject_res {
                    Ok(word_count) => {
                        if job.pdf_output == OcrPdfOutput::UpdateCurrent
                            && out_path == self.file_path
                        {
                            let _ = self.load_document(out_path.clone());
                        } else {
                            let _ = self.open_document_in_new_tab(out_path.clone());
                        }
                        self.status_notice = Some(format!(
                            "OCR complete: {word_count} searchable word(s) added in {elapsed}s"
                        ));
                    }
                    Err(e) => {
                        self.status_notice =
                            Some(format!("Failed to save searchable PDF: {e}"));
                    }
                }
            }
            OcrMode::ExtractMarkdown => {
                let total_words: usize = job.collected_words.iter().map(|p| p.words.len()).sum();
                let page_blocks =
                    crate::export::ocr_pages_to_export_blocks(&job.collected_words);
                if total_words == 0 || page_blocks.iter().all(Vec::is_empty) {
                    self.status_notice = Some(
                        "OCR finished: no readable text found on the selected page(s)"
                            .to_string(),
                    );
                    return;
                }
                let stem = job
                    .source_pdf
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("ocr_output");
                let page_count = job
                    .collected_words
                    .iter()
                    .filter(|p| !p.words.is_empty())
                    .count();

                match job.md_output {
                    OcrMdOutput::OpenInTab => {
                        let md = crate::export::render_blocks_to_markdown(&page_blocks);
                        let tab_name = format!("{stem}_ocr.md");
                        let virtual_path = job.source_pdf.with_file_name(&tab_name);
                        let parsed = crate::markdown::parse_markdown(&md, &tab_name);
                        self.attach_parsed_markdown_document(
                            virtual_path,
                            true,
                            Some(md),
                            parsed,
                            None,
                        );
                        self.history.has_unsaved_edits = true;
                        if let Some(slot) = self.tabs.get_mut(self.active_tab) {
                            slot.history.has_unsaved_edits = true;
                        }
                        self.update_title_bar();
                        self.status_notice = Some(format!(
                            "OCR extracted {page_count} page(s) ({total_words} words) to Markdown tab in {elapsed}s"
                        ));
                    }
                    OcrMdOutput::SaveMd => {
                        if let Some(ref out_path) = job.target_output_path {
                            let md = crate::export::render_blocks_to_markdown(&page_blocks);
                            match std::fs::write(out_path, md.as_bytes()) {
                                Ok(()) => {
                                    self.status_notice = Some(format!(
                                        "Saved OCR Markdown to '{}' ({elapsed}s)",
                                        out_path.display()
                                    ));
                                }
                                Err(e) => {
                                    self.status_notice =
                                        Some(format!("Failed to save Markdown: {e}"));
                                }
                            }
                        }
                    }
                    OcrMdOutput::ExportDocx => {
                        if let Some(ref out_path) = job.target_output_path {
                            let docx =
                                crate::export::render_blocks_to_docx(stem, &page_blocks);
                            match std::fs::write(out_path, docx) {
                                Ok(()) => {
                                    self.status_notice = Some(format!(
                                        "Saved OCR Word (.docx) with merged tables to '{}' ({elapsed}s)",
                                        out_path.display()
                                    ));
                                }
                                Err(e) => {
                                    self.status_notice =
                                        Some(format!("Failed to save .docx: {e}"));
                                }
                            }
                        }
                    }
                    OcrMdOutput::ExportXlsx => {
                        if let Some(ref out_path) = job.target_output_path {
                            let xlsx = crate::export::render_blocks_to_xlsx(&page_blocks);
                            match std::fs::write(out_path, xlsx) {
                                Ok(()) => {
                                    self.status_notice = Some(format!(
                                        "Saved OCR Excel (.xlsx) with merged tables to '{}' ({elapsed}s)",
                                        out_path.display()
                                    ));
                                }
                                Err(e) => {
                                    self.status_notice =
                                        Some(format!("Failed to save .xlsx: {e}"));
                                }
                            }
                        }
                    }
                    OcrMdOutput::CopyClipboard => {
                        let md = crate::export::render_blocks_to_markdown(&page_blocks);
                        let chars = md.chars().count();
                        match Self::copy_text_to_os_clipboard(&md) {
                            Ok(()) => {
                                self.status_notice = Some(format!(
                                    "Copied {chars} OCR character(s) to clipboard ({elapsed}s)"
                                ));
                            }
                            Err(e) => {
                                self.status_notice =
                                    Some(format!("Failed to copy to clipboard: {e}"));
                            }
                        }
                    }
                }
            }
        }
    }
}
