//! Docubench `280px` Right Contextual Inspector (PDF only) — Wave A (`Phase 4`):
//! - `Export` (6 engines: Word `.docx`, Excel `.xlsx`, Markdown `.md`, LaTeX `.tex`, Images `PNG/JPG`, EPUB `.epub`)
//! - `Ocr` (Portable Tesseract: Searchable PDF vs Extract Tables/Doc, Snip, Lang presets, DPI, live progress)
//! - `Optimize` (Smart MRC / Color / Scan Mode / Grain / Strip Fonts / Clean Scans / Live Preview / Batch CTA)
//! - `ObjectEdit` (Text replace + font/size/8 colors, Copy/Dup/Paste/Bring Front, Align L/C/R/T/M/B, Insert Image)
//!
//! Zero idle RAM: `inspector_panel` is `InspectorPanel::None` when closed and drops previous panel
//! state immediately on mutual-exclusion switch, tab switch, close, or skin switch.

use super::image_tools_modal::{ExportImageScope, ExportImagesModalState};
use super::object_editor::{
    closest_object_text_color_idx, object_text_color_rgb, object_text_font_label,
    object_text_font_pdf_name, OBJECT_TEXT_COLORS,
};
use super::ocr_modal::{
    OcrFieldFocus, OcrHit, OcrLangPreset, OcrMdOutput, OcrMode, OcrModalState, OcrPdfOutput,
    OcrScope,
};
use super::render::fill_rect_clipped;
use super::screen::ActiveScreen;
use super::state::{InputMode, MouseMode, PdfViewerApp, PdfWorkspaceMode, PendingDialog};
use super::theme::{DocKind, UiTheme};
use super::ui_draw::*;
use crate::engine::ImageExportFormat;
use crate::ocr::{discover_ocr_sidecars, ensure_ocr_dirs};
use crate::optimize::{ColorMode, OptimizeOptions, OptimizePreset, ScanOptimizeMode};
use crate::page_edit::{inspect_text_object, replace_text_object_styled, AlignKind, PageObjKind};
use winit::keyboard::{Key, NamedKey};

pub(super) const DOCUBENCH_INSPECTOR_WIDTH_LOGICAL: u32 = 280;
const INSPECTOR_HEADER_H_LOGICAL: f32 = 36.0;
const INSPECTOR_FOOTER_H_LOGICAL: f32 = 46.0;
const INSPECTOR_PAD_LOGICAL: f32 = 10.0;
const MIN_CANVAS_WIDTH_PX: u32 = 240;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum ExportEngine {
    Word,
    Excel,
    Markdown,
    LaTeX,
    Images,
    Epub,
}

impl ExportEngine {
    pub(super) const ALL: [Self; 6] = [
        Self::Word,
        Self::Excel,
        Self::Markdown,
        Self::LaTeX,
        Self::Images,
        Self::Epub,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Word => "Word",
            Self::Excel => "Excel",
            Self::Markdown => "Markdown",
            Self::LaTeX => "LaTeX",
            Self::Images => "Images",
            Self::Epub => "EPUB",
        }
    }

    fn ext(self) -> &'static str {
        match self {
            Self::Word => ".docx",
            Self::Excel => ".xlsx",
            Self::Markdown => ".md",
            Self::LaTeX => ".tex",
            Self::Images => "PNG/JPG",
            Self::Epub => ".epub",
        }
    }

    fn cta_label(self) -> &'static str {
        match self {
            Self::Word => "Export Word (.docx)...",
            Self::Excel => "Export Excel (.xlsx)...",
            Self::Markdown => "Export Markdown (.md)...",
            Self::LaTeX => "Export LaTeX (.tex)...",
            Self::Images => "Export Images...",
            Self::Epub => "Export EPUB (.epub)...",
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct ExportInspectorState {
    pub(super) engine: ExportEngine,
    pub(super) excel_opts: crate::export::ExcelExportOptions,
    pub(super) images: ExportImagesModalState,
}

#[derive(Clone, Debug)]
pub(super) struct OptimizeInspectorState {
    pub(super) preset: OptimizePreset,
    pub(super) mode: ColorMode,
    pub(super) scan_mode: ScanOptimizeMode,
    pub(super) grain_despeckle: u8,
    pub(super) strip_font_hinting: bool,
    pub(super) clean_scans: bool,
    pub(super) previewing: bool,
}

impl Default for OptimizeInspectorState {
    fn default() -> Self {
        Self {
            preset: OptimizePreset::Balanced,
            mode: ColorMode::Color,
            scan_mode: ScanOptimizeMode::AutoMrc,
            grain_despeckle: 2,
            strip_font_hinting: true,
            clean_scans: true,
            previewing: false,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct ObjectEditInspectorState {
    pub(super) synced_key: Option<(u16, usize)>,
    pub(super) text_input: String,
    pub(super) font_idx: usize,
    pub(super) font_size_pt: f32,
    pub(super) color_idx: usize,
    pub(super) editing_text: bool,
}

impl Default for ObjectEditInspectorState {
    fn default() -> Self {
        Self {
            synced_key: None,
            text_input: String::new(),
            font_idx: 0,
            font_size_pt: 12.0,
            color_idx: 0,
            editing_text: false,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(super) enum InspectorPanel {
    #[default]
    None,
    Export(ExportInspectorState),
    Ocr(OcrModalState),
    Optimize(OptimizeInspectorState),
    ObjectEdit(ObjectEditInspectorState),
}

impl InspectorPanel {
    pub(super) fn is_open(&self) -> bool {
        !matches!(self, Self::None)
    }

    pub(super) fn title(&self) -> &'static str {
        match self {
            Self::None => "",
            Self::Export(_) => "Export Suite (6 Engines)",
            Self::Ocr(_) => "Offline OCR (Tesseract)",
            Self::Optimize(_) => "Smart MRC Optimize",
            Self::ObjectEdit(_) => "Edit Text & Objects",
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum InspectorHit {
    Close,
    Inside,
    // Export
    ExportEngine(ExportEngine),
    ExcelMode(crate::export::ExcelExportMode),
    ExcelLayout(crate::export::ExcelTableLayout),
    ExcelCommaDecimals,
    ImageFormat(ImageExportFormat),
    ImageDpi(u32),
    ImageScope(ExportImageScope),
    ImageCustomRangeBox,
    ExportRun,
    // OCR (reuses OcrHit directly)
    Ocr(OcrHit),
    // Optimize
    OptPreset(u8),
    OptColor(u8),
    OptScanMode(u8),
    OptCycleGrain,
    OptToggleFonts,
    OptToggleClean,
    OptTogglePreview,
    OptBatchFolder,
    OptRun,
    OptCancelJob,
    // ObjectEdit
    ObjTextBox,
    ObjFont(usize),
    ObjSizeDown,
    ObjSizeUp,
    ObjColor(usize),
    ObjCopy,
    ObjDuplicate,
    ObjPaste,
    ObjBringFront,
    ObjAlign(AlignKind),
    ObjInsertImage,
    ObjReplaceText,
    ObjDelete,
    ObjDone,
}

#[derive(Copy, Clone)]
struct InspBox {
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    hit: InspectorHit,
    in_body: bool,
}

impl InspBox {
    fn contains(self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.w as i32 && py >= self.y && py < self.y + self.h as i32
    }
}

struct InspectorFrame {
    panel_x: i32,
    panel_y: i32,
    panel_w: u32,
    panel_h: u32,
    hdr_h: u32,
    body_top: i32,
    body_bot: i32,
    footer_y: i32,
    footer_h: u32,
    content_h: u32,
    hits: Vec<InspBox>,
}

fn wrap_lines(text: &str, max_w: f32, font_sz: f32, bold: bool, max_lines: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let usable = max_w.max(30.0);
    for raw_para in text.split('\n') {
        let words: Vec<&str> = raw_para.split_whitespace().collect();
        if words.is_empty() {
            lines.push(String::new());
            if lines.len() >= max_lines {
                return lines;
            }
            continue;
        }
        let mut cur = String::new();
        for w in words {
            let candidate = if cur.is_empty() {
                w.to_string()
            } else {
                format!("{cur} {w}")
            };
            if !cur.is_empty() && measure_text(&candidate, font_sz, bold) > usable {
                lines.push(cur);
                if lines.len() >= max_lines {
                    return lines;
                }
                cur = w.to_string();
            } else {
                cur = candidate;
            }
        }
        if !cur.is_empty() {
            lines.push(cur);
            if lines.len() >= max_lines {
                return lines;
            }
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn draw_seg_button(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    label: &str,
    font_sz: f32,
    active: bool,
    hovered: bool,
    theme: UiTheme,
    rad: f32,
    clip_top: i32,
    clip_bot: i32,
) {
    if y + h as i32 <= clip_top || y >= clip_bot || w == 0 || h == 0 {
        return;
    }
    let bg = if active {
        theme.accent
    } else if hovered {
        theme.hover_bg
    } else {
        theme.surface_bg
    };
    let border = if active {
        theme.accent
    } else {
        theme.border_subtle
    };
    let fg = if active { 0x00FF_FFFF } else { theme.text_primary };
    fill_rounded_rect(buffer, buf_w, buf_h, x, y, w, h, rad, bg);
    stroke_rounded_rect(buffer, buf_w, buf_h, x, y, w, h, rad, border);
    let tw = measure_text(label, font_sz, active);
    let tx = x + ((w as f32 - tw) * 0.5).max(4.0).round() as i32;
    draw_text_vcenter(
        buffer,
        buf_w,
        buf_h,
        tx,
        y,
        h,
        x + w as i32 - 3,
        label,
        font_sz,
        fg,
        active,
    );
}

fn draw_outline_button(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    label: &str,
    font_sz: f32,
    active: bool,
    hovered: bool,
    danger: bool,
    dimmed: bool,
    theme: UiTheme,
    rad: f32,
    clip_top: i32,
    clip_bot: i32,
) {
    if y + h as i32 <= clip_top || y >= clip_bot || w == 0 || h == 0 {
        return;
    }
    let bg = if active {
        theme.accent_soft_bg
    } else if danger && hovered && !dimmed {
        theme.danger_soft_bg
    } else if hovered && !dimmed {
        theme.hover_bg
    } else {
        theme.surface_bg
    };
    let border = if active {
        theme.accent
    } else if danger && !dimmed {
        theme.danger
    } else {
        theme.border_subtle
    };
    let fg = if dimmed {
        theme.text_muted
    } else if danger {
        theme.danger
    } else if active {
        theme.accent
    } else {
        theme.text_primary
    };
    fill_rounded_rect(buffer, buf_w, buf_h, x, y, w, h, rad, bg);
    stroke_rounded_rect(buffer, buf_w, buf_h, x, y, w, h, rad, border);
    let tw = measure_text(label, font_sz, active || danger);
    let tx = x + ((w as f32 - tw) * 0.5).max(4.0).round() as i32;
    draw_text_vcenter(
        buffer,
        buf_w,
        buf_h,
        tx,
        y,
        h,
        x + w as i32 - 3,
        label,
        font_sz,
        fg,
        active || danger,
    );
}

fn draw_checkbox_row(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    label: &str,
    checked: bool,
    hovered: bool,
    font_sz: f32,
    theme: UiTheme,
    s: f32,
    clip_top: i32,
    clip_bot: i32,
) {
    if y + h as i32 <= clip_top || y >= clip_bot {
        return;
    }
    if hovered {
        fill_rounded_rect(buffer, buf_w, buf_h, x - 3, y, w + 6, h, 4.0 * s, theme.hover_bg);
    }
    let box_sz = (14.0 * s).round().max(12.0) as u32;
    let bx = x;
    let by = y + ((h.saturating_sub(box_sz)) / 2) as i32;
    fill_rounded_rect(
        buffer,
        buf_w,
        buf_h,
        bx,
        by,
        box_sz,
        box_sz,
        3.0 * s,
        if checked { theme.accent } else { theme.surface_bg },
    );
    stroke_rounded_rect(
        buffer,
        buf_w,
        buf_h,
        bx,
        by,
        box_sz,
        box_sz,
        3.0 * s,
        if checked { theme.accent } else { theme.border_subtle },
    );
    if checked {
        draw_icon(buffer, buf_w, buf_h, UiIcon::Check, bx + 1, by + 1, box_sz.saturating_sub(2), 0x00FF_FFFF);
    }
    draw_text_vcenter(
        buffer,
        buf_w,
        buf_h,
        bx + box_sz as i32 + (7.0 * s).round() as i32,
        y,
        h,
        x + w as i32,
        label,
        font_sz,
        theme.text_primary,
        false,
    );
}

impl<'a> PdfViewerApp<'a> {
    /// Width of the docked right contextual inspector in physical pixels (`0` when closed,
    /// in Classic/Distinct skins, fullscreen/presentation, or non-PDF screens).
    pub(super) fn inspector_width_px(&self, scale_factor: f64) -> u32 {
        if !self.ui_skin.is_docubench()
            || self.is_fullscreen
            || self.is_presentation
            || self.active_screen() != ActiveScreen::Document
            || self.active_doc_kind() != DocKind::Pdf
            || self.doc.is_none()
            || !self.inspector_panel.is_open()
        {
            return 0;
        }
        ((DOCUBENCH_INSPECTOR_WIDTH_LOGICAL as f64) * scale_factor).round() as u32
    }

    /// Right pixel edge of the PDF canvas viewport (excludes the docked right inspector
    /// while preserving at least `MIN_CANVAS_WIDTH_PX` for the canvas).
    pub(super) fn canvas_right_px(&self, buf_w: u32, scale_factor: f64) -> u32 {
        let insp_w = self.inspector_width_px(scale_factor);
        if insp_w == 0 || buf_w <= MIN_CANVAS_WIDTH_PX {
            buf_w
        } else {
            buf_w.saturating_sub(insp_w.min(buf_w.saturating_sub(MIN_CANVAS_WIDTH_PX)))
        }
    }

    pub(super) fn is_inspector_text_focused(&self) -> bool {
        match &self.inspector_panel {
            InspectorPanel::Export(st) => {
                st.engine == ExportEngine::Images && st.images.editing_range
            }
            InspectorPanel::Ocr(st) => st.focus != OcrFieldFocus::None,
            InspectorPanel::ObjectEdit(st) => st.editing_text,
            InspectorPanel::Optimize(_) | InspectorPanel::None => false,
        }
    }

    pub(super) fn blur_inspector_text_focus(&mut self) {
        match &mut self.inspector_panel {
            InspectorPanel::Export(st) => st.images.editing_range = false,
            InspectorPanel::Ocr(st) => st.focus = OcrFieldFocus::None,
            InspectorPanel::ObjectEdit(st) => st.editing_text = false,
            InspectorPanel::Optimize(_) | InspectorPanel::None => {}
        }
    }

    /// Closes the right inspector and immediately drops all panel state (0 B idle RAM).
    pub(super) fn close_inspector_panel(&mut self) {
        let was_open = self.inspector_panel.is_open();
        let was_object_edit = matches!(self.inspector_panel, InspectorPanel::ObjectEdit(_));
        let was_previewing = matches!(
            &self.inspector_panel,
            InspectorPanel::Optimize(st) if st.previewing
        );
        self.inspector_panel = InspectorPanel::None;
        self.inspector_scroll_y = 0.0;
        if was_object_edit {
            self.object_editor = None;
            self.pending_insert_image_path = None;
            if matches!(self.mouse_mode, MouseMode::EditObject | MouseMode::InsertImage) {
                self.mouse_mode = MouseMode::Select;
            }
        }
        if was_open || was_previewing {
            self.invalidate_page_caches();
            self.update_title_bar();
            self.request_redraw();
        }
    }

    /// Opens `panel` with strict mutual exclusion, dropping the previous panel immediately.
    pub(super) fn open_inspector_panel(&mut self, panel: InspectorPanel) {
        let incoming_is_obj = matches!(panel, InspectorPanel::ObjectEdit(_));
        let outgoing_was_obj = matches!(self.inspector_panel, InspectorPanel::ObjectEdit(_));
        self.close_all_popovers();
        self.inspector_panel = panel;
        self.inspector_scroll_y = 0.0;
        if outgoing_was_obj && !incoming_is_obj {
            self.object_editor = None;
            self.pending_insert_image_path = None;
            if matches!(self.mouse_mode, MouseMode::EditObject | MouseMode::InsertImage) {
                self.mouse_mode = MouseMode::Select;
            }
        }
        self.invalidate_page_caches();
        self.update_title_bar();
        self.request_redraw();
    }

    pub(super) fn open_export_inspector(&mut self, engine: ExportEngine) {
        if self.doc.is_none() {
            self.status_notice = Some("Open a PDF first to export".to_string());
            self.request_redraw();
            return;
        }
        let state = ExportInspectorState {
            engine,
            excel_opts: self.excel_export_opts,
            images: ExportImagesModalState::new(),
        };
        self.open_inspector_panel(InspectorPanel::Export(state));
    }

    pub(super) fn toggle_export_inspector(&mut self) {
        if matches!(self.inspector_panel, InspectorPanel::Export(_)) {
            self.close_inspector_panel();
        } else {
            self.open_export_inspector(ExportEngine::Excel);
        }
    }

    /// Keeps `ObjectEdit` inspector fields synchronized with the selected PDF page object.
    pub(super) fn sync_object_edit_inspector_selection(&mut self) {
        let target = self.object_editor.as_ref().and_then(|oe| {
            let entry = oe.entries.get(oe.selected?)?;
            if entry.kind == PageObjKind::Text {
                Some((
                    oe.page_idx,
                    entry.index,
                    entry.text_content.clone().unwrap_or_default(),
                ))
            } else {
                None
            }
        });
        let doc_ref = self.doc.as_ref();
        if let InspectorPanel::ObjectEdit(ref mut st) = self.inspector_panel {
            match target {
                Some((page_idx, obj_idx, fallback_text)) => {
                    if st.synced_key != Some((page_idx, obj_idx)) {
                        let (txt, sz, col_idx) = doc_ref
                            .and_then(|doc| inspect_text_object(doc, page_idx, obj_idx).ok())
                            .map(|info| {
                                let t = if info.text.is_empty() {
                                    fallback_text.clone()
                                } else {
                                    info.text
                                };
                                (
                                    t,
                                    info.font_size_pt.round().clamp(6.0, 144.0),
                                    closest_object_text_color_idx(info.color_rgb),
                                )
                            })
                            .unwrap_or((fallback_text, 12.0, 0));
                        st.synced_key = Some((page_idx, obj_idx));
                        st.text_input = txt;
                        st.font_idx = 0;
                        st.font_size_pt = sz;
                        st.color_idx = col_idx;
                        st.editing_text = false;
                    }
                }
                None => {
                    st.synced_key = None;
                    st.editing_text = false;
                }
            }
        }
    }

    /// Computes geometry + hit boxes for the active inspector panel.
    fn compute_inspector_frame(
        &self,
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) -> Option<InspectorFrame> {
        let insp_w = self.inspector_width_px(sf);
        if insp_w == 0 {
            return None;
        }
        let s = sf as f32;
        let panel_x = self.canvas_right_px(buf_w, sf) as i32;
        let panel_w = buf_w.saturating_sub(panel_x as u32);
        let panel_y = top_bars_h as i32;
        let panel_h = buf_h.saturating_sub(top_bars_h + status_bar_h);
        if panel_w < 80 || panel_h < 60 {
            return None;
        }
        let hdr_h = (INSPECTOR_HEADER_H_LOGICAL * s).round().max(28.0) as u32;
        let footer_h = (INSPECTOR_FOOTER_H_LOGICAL * s).round().max(38.0) as u32;
        let body_top = panel_y + hdr_h as i32;
        let footer_y = panel_y + panel_h as i32 - footer_h as i32;
        let body_bot = footer_y.max(body_top);
        let pad = (INSPECTOR_PAD_LOGICAL * s).round() as i32;
        let ix = panel_x + pad;
        let iw = panel_w.saturating_sub((pad * 2) as u32);
        let gap = (6.0 * s).round() as i32;
        let btn_h = (28.0 * s).round().max(22.0) as u32;
        let sm_h = (24.0 * s).round().max(20.0) as u32;
        let lbl_h = (16.0 * s).round().max(13.0) as i32;
        let mut hits = Vec::with_capacity(32);

        // Header close button
        let close_sz = (22.0 * s).round().max(18.0) as u32;
        hits.push(InspBox {
            x: panel_x + panel_w as i32 - pad - close_sz as i32,
            y: panel_y + ((hdr_h.saturating_sub(close_sz)) / 2) as i32,
            w: close_sz,
            h: close_sz,
            hit: InspectorHit::Close,
            in_body: false,
        });

        let scroll = self.inspector_scroll_y.max(0.0).round() as i32;
        let mut y = body_top + pad - scroll;
        let fy_btn = footer_y + ((footer_h.saturating_sub(btn_h)) / 2) as i32;

        match &self.inspector_panel {
            InspectorPanel::None => return None,
            InspectorPanel::Export(st) => {
                // 2x3 engine grid
                let card_w = (iw.saturating_sub(gap as u32)) / 2;
                let card_h = (42.0 * s).round().max(34.0) as u32;
                for (i, eng) in ExportEngine::ALL.iter().enumerate() {
                    let col = (i % 2) as i32;
                    let row = (i / 2) as i32;
                    let cx = ix + col * (card_w as i32 + gap);
                    let cy = y + row * (card_h as i32 + gap);
                    hits.push(InspBox {
                        x: cx,
                        y: cy,
                        w: if col == 1 { iw.saturating_sub(card_w + gap as u32) } else { card_w },
                        h: card_h,
                        hit: InspectorHit::ExportEngine(*eng),
                        in_body: true,
                    });
                }
                y += 3 * (card_h as i32 + gap) + (10.0 * s).round() as i32;

                match st.engine {
                    ExportEngine::Excel => {
                        y += lbl_h + (3.0 * s).round() as i32;
                        let mw = (iw.saturating_sub((gap * 2) as u32)) / 3;
                        for (i, mode) in [
                            crate::export::ExcelExportMode::AutoHybrid,
                            crate::export::ExcelExportMode::Lattice,
                            crate::export::ExcelExportMode::Stream,
                        ]
                        .iter()
                        .enumerate()
                        {
                            hits.push(InspBox {
                                x: ix + (i as i32) * (mw as i32 + gap),
                                y,
                                w: if i == 2 { iw.saturating_sub((mw + gap as u32) * 2) } else { mw },
                                h: btn_h,
                                hit: InspectorHit::ExcelMode(*mode),
                                in_body: true,
                            });
                        }
                        y += btn_h as i32 + (8.0 * s).round() as i32;
                        // Helper text box height
                        y += (48.0 * s).round() as i32 + (10.0 * s).round() as i32;
                        // Layout label + 2 pills
                        y += lbl_h + (3.0 * s).round() as i32;
                        let lw = (iw.saturating_sub(gap as u32)) / 2;
                        hits.push(InspBox {
                            x: ix,
                            y,
                            w: lw,
                            h: btn_h,
                            hit: InspectorHit::ExcelLayout(crate::export::ExcelTableLayout::StackOnOneSheet),
                            in_body: true,
                        });
                        hits.push(InspBox {
                            x: ix + lw as i32 + gap,
                            y,
                            w: iw.saturating_sub(lw + gap as u32),
                            h: btn_h,
                            hit: InspectorHit::ExcelLayout(crate::export::ExcelTableLayout::SeparateSheets),
                            in_body: true,
                        });
                        y += btn_h as i32 + (10.0 * s).round() as i32;
                        let chk_h = (28.0 * s).round() as u32;
                        hits.push(InspBox {
                            x: ix,
                            y,
                            w: iw,
                            h: chk_h,
                            hit: InspectorHit::ExcelCommaDecimals,
                            in_body: true,
                        });
                        y += chk_h as i32;
                    }
                    ExportEngine::Images => {
                        y += lbl_h + (3.0 * s).round() as i32;
                        let fw = (iw.saturating_sub(gap as u32)) / 2;
                        hits.push(InspBox {
                            x: ix,
                            y,
                            w: fw,
                            h: btn_h,
                            hit: InspectorHit::ImageFormat(ImageExportFormat::Png),
                            in_body: true,
                        });
                        hits.push(InspBox {
                            x: ix + fw as i32 + gap,
                            y,
                            w: iw.saturating_sub(fw + gap as u32),
                            h: btn_h,
                            hit: InspectorHit::ImageFormat(ImageExportFormat::Jpeg),
                            in_body: true,
                        });
                        y += btn_h as i32 + (10.0 * s).round() as i32;

                        y += lbl_h + (3.0 * s).round() as i32;
                        let dw = (iw.saturating_sub((gap * 2) as u32)) / 3;
                        for (i, dpi) in [150u32, 200u32, 300u32].iter().enumerate() {
                            hits.push(InspBox {
                                x: ix + (i as i32) * (dw as i32 + gap),
                                y,
                                w: if i == 2 { iw.saturating_sub((dw + gap as u32) * 2) } else { dw },
                                h: btn_h,
                                hit: InspectorHit::ImageDpi(*dpi),
                                in_body: true,
                            });
                        }
                        y += btn_h as i32 + (10.0 * s).round() as i32;

                        y += lbl_h + (3.0 * s).round() as i32;
                        let sw = (iw.saturating_sub((gap * 2) as u32)) / 3;
                        for (i, sc) in [
                            ExportImageScope::Current,
                            ExportImageScope::All,
                            ExportImageScope::Custom,
                        ]
                        .iter()
                        .enumerate()
                        {
                            hits.push(InspBox {
                                x: ix + (i as i32) * (sw as i32 + gap),
                                y,
                                w: if i == 2 { iw.saturating_sub((sw + gap as u32) * 2) } else { sw },
                                h: btn_h,
                                hit: InspectorHit::ImageScope(*sc),
                                in_body: true,
                            });
                        }
                        y += btn_h as i32 + (8.0 * s).round() as i32;

                        if st.images.scope == ExportImageScope::Custom {
                            hits.push(InspBox {
                                x: ix,
                                y,
                                w: iw,
                                h: btn_h,
                                hit: InspectorHit::ImageCustomRangeBox,
                                in_body: true,
                            });
                            y += btn_h as i32 + (18.0 * s).round() as i32;
                        }
                    }
                    _ => {
                        y += (58.0 * s).round() as i32;
                    }
                }

                hits.push(InspBox {
                    x: ix,
                    y: fy_btn,
                    w: iw,
                    h: btn_h,
                    hit: InspectorHit::ExportRun,
                    in_body: false,
                });
            }
            InspectorPanel::Ocr(st) => {
                // Status banner + Refresh/Setup/Folder
                let ban_h = (32.0 * s).round() as u32;
                let mini_w = (48.0 * s).round() as u32;
                hits.push(InspBox {
                    x: ix + iw as i32 - mini_w as i32 - (4.0 * s).round() as i32,
                    y: y + ((ban_h.saturating_sub(sm_h)) / 2) as i32,
                    w: mini_w,
                    h: sm_h,
                    hit: InspectorHit::Ocr(OcrHit::OpenOcrFolder),
                    in_body: true,
                });
                y += ban_h as i32 + (6.0 * s).round() as i32;
                let util_w = (iw.saturating_sub(gap as u32)) / 2;
                hits.push(InspBox {
                    x: ix,
                    y,
                    w: util_w,
                    h: sm_h,
                    hit: InspectorHit::Ocr(OcrHit::RefreshSidecars),
                    in_body: true,
                });
                hits.push(InspBox {
                    x: ix + util_w as i32 + gap,
                    y,
                    w: iw.saturating_sub(util_w + gap as u32),
                    h: sm_h,
                    hit: InspectorHit::Ocr(OcrHit::ToggleSetupGuide),
                    in_body: true,
                });
                y += sm_h as i32 + (8.0 * s).round() as i32;

                if st.show_setup_guide {
                    y += (78.0 * s).round() as i32 + (8.0 * s).round() as i32;
                }

                // Workflow mode
                y += lbl_h + (3.0 * s).round() as i32;
                let mw = (iw.saturating_sub(gap as u32)) / 2;
                hits.push(InspBox {
                    x: ix,
                    y,
                    w: mw,
                    h: btn_h,
                    hit: InspectorHit::Ocr(OcrHit::Mode(OcrMode::SearchablePdf)),
                    in_body: true,
                });
                hits.push(InspBox {
                    x: ix + mw as i32 + gap,
                    y,
                    w: iw.saturating_sub(mw + gap as u32),
                    h: btn_h,
                    hit: InspectorHit::Ocr(OcrHit::Mode(OcrMode::ExtractMarkdown)),
                    in_body: true,
                });
                y += btn_h as i32 + (10.0 * s).round() as i32;

                // Scope 2x2: Current / All / Range / Snip Region
                y += lbl_h + (3.0 * s).round() as i32;
                let scw = (iw.saturating_sub(gap as u32)) / 2;
                let sc_items = [
                    OcrHit::Scope(OcrScope::Current),
                    OcrHit::Scope(OcrScope::All),
                    OcrHit::Scope(OcrScope::Custom),
                    OcrHit::StartSnip,
                ];
                for (i, oh) in sc_items.iter().enumerate() {
                    let col = (i % 2) as i32;
                    let row = (i / 2) as i32;
                    hits.push(InspBox {
                        x: ix + col * (scw as i32 + gap),
                        y: y + row * (btn_h as i32 + gap),
                        w: if col == 1 { iw.saturating_sub(scw + gap as u32) } else { scw },
                        h: btn_h,
                        hit: InspectorHit::Ocr(*oh),
                        in_body: true,
                    });
                }
                y += 2 * (btn_h as i32 + gap) + (4.0 * s).round() as i32;

                if st.snip_region.is_some() {
                    let clr_w = (50.0 * s).round() as u32;
                    hits.push(InspBox {
                        x: ix + iw as i32 - clr_w as i32 - (4.0 * s).round() as i32,
                        y: y + 2,
                        w: clr_w,
                        h: sm_h,
                        hit: InspectorHit::Ocr(OcrHit::ClearSnip),
                        in_body: true,
                    });
                    y += (28.0 * s).round() as i32 + (6.0 * s).round() as i32;
                } else if st.scope == OcrScope::Custom {
                    hits.push(InspBox {
                        x: ix,
                        y,
                        w: iw,
                        h: btn_h,
                        hit: InspectorHit::Ocr(OcrHit::CustomRangeBox),
                        in_body: true,
                    });
                    y += btn_h as i32 + (8.0 * s).round() as i32;
                }

                // Languages presets + editable box
                y += lbl_h + (3.0 * s).round() as i32;
                let lw = (iw.saturating_sub((gap * 2) as u32)) / 3;
                for (i, pr) in [OcrLangPreset::Eng, OcrLangPreset::Ben, OcrLangPreset::EngBen]
                    .iter()
                    .enumerate()
                {
                    hits.push(InspBox {
                        x: ix + (i as i32) * (lw as i32 + gap),
                        y,
                        w: if i == 2 { iw.saturating_sub((lw + gap as u32) * 2) } else { lw },
                        h: sm_h,
                        hit: InspectorHit::Ocr(OcrHit::LangPreset(*pr)),
                        in_body: true,
                    });
                }
                y += sm_h as i32 + (5.0 * s).round() as i32;
                hits.push(InspBox {
                    x: ix,
                    y,
                    w: iw,
                    h: btn_h,
                    hit: InspectorHit::Ocr(OcrHit::LanguageBox),
                    in_body: true,
                });
                y += btn_h as i32 + (8.0 * s).round() as i32;

                // DPI row
                hits.push(InspBox {
                    x: ix,
                    y,
                    w: iw,
                    h: sm_h,
                    hit: InspectorHit::Ocr(OcrHit::CycleDpi),
                    in_body: true,
                });
                y += sm_h as i32 + (10.0 * s).round() as i32;

                // Output target
                y += lbl_h + (3.0 * s).round() as i32;
                if st.mode == OcrMode::SearchablePdf {
                    let ow = (iw.saturating_sub(gap as u32)) / 2;
                    hits.push(InspBox {
                        x: ix,
                        y,
                        w: ow,
                        h: btn_h,
                        hit: InspectorHit::Ocr(OcrHit::PdfOutput(OcrPdfOutput::SaveAsNew)),
                        in_body: true,
                    });
                    hits.push(InspBox {
                        x: ix + ow as i32 + gap,
                        y,
                        w: iw.saturating_sub(ow + gap as u32),
                        h: btn_h,
                        hit: InspectorHit::Ocr(OcrHit::PdfOutput(OcrPdfOutput::UpdateCurrent)),
                        in_body: true,
                    });
                    y += btn_h as i32 + (8.0 * s).round() as i32;
                } else {
                    let ow = (iw.saturating_sub(gap as u32)) / 2;
                    let outs = [
                        OcrMdOutput::OpenInTab,
                        OcrMdOutput::SaveMd,
                        OcrMdOutput::ExportDocx,
                        OcrMdOutput::ExportXlsx,
                        OcrMdOutput::CopyClipboard,
                    ];
                    for (i, out) in outs.iter().enumerate() {
                        let col = (i % 2) as i32;
                        let row = (i / 2) as i32;
                        let w = if i == 4 {
                            iw
                        } else if col == 1 {
                            iw.saturating_sub(ow + gap as u32)
                        } else {
                            ow
                        };
                        hits.push(InspBox {
                            x: if i == 4 { ix } else { ix + col * (ow as i32 + gap) },
                            y: y + row * (sm_h as i32 + gap),
                            w,
                            h: sm_h,
                            hit: InspectorHit::Ocr(OcrHit::MdOutput(*out)),
                            in_body: true,
                        });
                    }
                    y += 3 * (sm_h as i32 + gap) + (4.0 * s).round() as i32;
                }

                if self.ocr_job.is_some() {
                    y += (44.0 * s).round() as i32;
                }

                hits.push(InspBox {
                    x: ix,
                    y: fy_btn,
                    w: iw,
                    h: btn_h,
                    hit: if self.ocr_job.is_some() {
                        InspectorHit::Ocr(OcrHit::CancelJob)
                    } else {
                        InspectorHit::Ocr(OcrHit::RunNow)
                    },
                    in_body: false,
                });
            }
            InspectorPanel::Optimize(st) => {
                // Quality Preset (150 / 200 / 300)
                y += lbl_h + (3.0 * s).round() as i32;
                let pw = (iw.saturating_sub((gap * 2) as u32)) / 3;
                for i in 0..3u8 {
                    hits.push(InspBox {
                        x: ix + (i as i32) * (pw as i32 + gap),
                        y,
                        w: if i == 2 { iw.saturating_sub((pw + gap as u32) * 2) } else { pw },
                        h: btn_h,
                        hit: InspectorHit::OptPreset(i),
                        in_body: true,
                    });
                }
                y += btn_h as i32 + (10.0 * s).round() as i32;

                // Color mode
                y += lbl_h + (3.0 * s).round() as i32;
                for i in 0..3u8 {
                    hits.push(InspBox {
                        x: ix + (i as i32) * (pw as i32 + gap),
                        y,
                        w: if i == 2 { iw.saturating_sub((pw + gap as u32) * 2) } else { pw },
                        h: btn_h,
                        hit: InspectorHit::OptColor(i),
                        in_body: true,
                    });
                }
                y += btn_h as i32 + (6.0 * s).round() as i32;
                if st.mode == ColorMode::BlackWhite {
                    y += (32.0 * s).round() as i32 + (6.0 * s).round() as i32;
                }

                // Scan mode
                y += lbl_h + (3.0 * s).round() as i32;
                for i in 0..3u8 {
                    hits.push(InspBox {
                        x: ix + (i as i32) * (pw as i32 + gap),
                        y,
                        w: if i == 2 { iw.saturating_sub((pw + gap as u32) * 2) } else { pw },
                        h: btn_h,
                        hit: InspectorHit::OptScanMode(i),
                        in_body: true,
                    });
                }
                y += btn_h as i32 + (10.0 * s).round() as i32;

                // Grain despeckle cycle button
                hits.push(InspBox {
                    x: ix,
                    y,
                    w: iw,
                    h: sm_h,
                    hit: InspectorHit::OptCycleGrain,
                    in_body: true,
                });
                y += sm_h as i32 + (8.0 * s).round() as i32;

                let chk_h = (25.0 * s).round() as u32;
                hits.push(InspBox {
                    x: ix,
                    y,
                    w: iw,
                    h: chk_h,
                    hit: InspectorHit::OptToggleFonts,
                    in_body: true,
                });
                y += chk_h as i32 + 2;
                hits.push(InspBox {
                    x: ix,
                    y,
                    w: iw,
                    h: chk_h,
                    hit: InspectorHit::OptToggleClean,
                    in_body: true,
                });
                y += chk_h as i32 + (10.0 * s).round() as i32;

                hits.push(InspBox {
                    x: ix,
                    y,
                    w: iw,
                    h: btn_h,
                    hit: InspectorHit::OptBatchFolder,
                    in_body: true,
                });
                y += btn_h as i32 + (8.0 * s).round() as i32;

                if self.optimize_job.is_some() {
                    y += (44.0 * s).round() as i32;
                }

                // Footer: Preview | Optimize (or Cancel)
                let half_w = (iw.saturating_sub(gap as u32)) / 2;
                hits.push(InspBox {
                    x: ix,
                    y: fy_btn,
                    w: half_w,
                    h: btn_h,
                    hit: InspectorHit::OptTogglePreview,
                    in_body: false,
                });
                hits.push(InspBox {
                    x: ix + half_w as i32 + gap,
                    y: fy_btn,
                    w: iw.saturating_sub(half_w + gap as u32),
                    h: btn_h,
                    hit: if self.optimize_job.is_some() {
                        InspectorHit::OptCancelJob
                    } else {
                        InspectorHit::OptRun
                    },
                    in_body: false,
                });
            }
            InspectorPanel::ObjectEdit(_st) => {
                // Status summary card
                y += (38.0 * s).round() as i32 + (10.0 * s).round() as i32;

                // Selected Block Text box
                y += lbl_h + (3.0 * s).round() as i32;
                let tb_h = (60.0 * s).round() as u32;
                hits.push(InspBox {
                    x: ix,
                    y,
                    w: iw,
                    h: tb_h,
                    hit: InspectorHit::ObjTextBox,
                    in_body: true,
                });
                y += tb_h as i32 + (10.0 * s).round() as i32;

                // Font Family (3 pills)
                y += lbl_h + (3.0 * s).round() as i32;
                let fw = (iw.saturating_sub((gap * 2) as u32)) / 3;
                for i in 0..3 {
                    hits.push(InspBox {
                        x: ix + (i as i32) * (fw as i32 + gap),
                        y,
                        w: if i == 2 { iw.saturating_sub((fw + gap as u32) * 2) } else { fw },
                        h: sm_h,
                        hit: InspectorHit::ObjFont(i),
                        in_body: true,
                    });
                }
                y += sm_h as i32 + (9.0 * s).round() as i32;

                // Size row (- | 12 pt | +)
                let step_sz = (24.0 * s).round() as u32;
                let val_w = (44.0 * s).round() as u32;
                let plus_x = ix + iw as i32 - step_sz as i32;
                let minus_x = plus_x - val_w as i32 - step_sz as i32;
                hits.push(InspBox {
                    x: minus_x,
                    y,
                    w: step_sz,
                    h: sm_h,
                    hit: InspectorHit::ObjSizeDown,
                    in_body: true,
                });
                hits.push(InspBox {
                    x: plus_x,
                    y,
                    w: step_sz,
                    h: sm_h,
                    hit: InspectorHit::ObjSizeUp,
                    in_body: true,
                });
                y += sm_h as i32 + (9.0 * s).round() as i32;

                // 8 Color swatches
                y += lbl_h + (3.0 * s).round() as i32;
                let sw_gap = (3.0 * s).round() as i32;
                let sw_w = (iw.saturating_sub((sw_gap * 7) as u32)) / 8;
                let sw_h = (20.0 * s).round() as u32;
                for i in 0..OBJECT_TEXT_COLORS.len() {
                    hits.push(InspBox {
                        x: ix + (i as i32) * (sw_w as i32 + sw_gap),
                        y,
                        w: sw_w,
                        h: sw_h,
                        hit: InspectorHit::ObjColor(i),
                        in_body: true,
                    });
                }
                y += sw_h as i32 + (14.0 * s).round() as i32;

                // Object Actions & Z-Order (2x2)
                y += lbl_h + (3.0 * s).round() as i32;
                let aw = (iw.saturating_sub(gap as u32)) / 2;
                let acts = [
                    InspectorHit::ObjCopy,
                    InspectorHit::ObjDuplicate,
                    InspectorHit::ObjPaste,
                    InspectorHit::ObjBringFront,
                ];
                for (i, hit) in acts.iter().enumerate() {
                    let col = (i % 2) as i32;
                    let row = (i / 2) as i32;
                    hits.push(InspBox {
                        x: ix + col * (aw as i32 + gap),
                        y: y + row * (sm_h as i32 + gap),
                        w: if col == 1 { iw.saturating_sub(aw + gap as u32) } else { aw },
                        h: sm_h,
                        hit: *hit,
                        in_body: true,
                    });
                }
                y += 2 * (sm_h as i32 + gap) + (2.0 * s).round() as i32;

                hits.push(InspBox {
                    x: ix,
                    y,
                    w: iw,
                    h: sm_h,
                    hit: InspectorHit::ObjInsertImage,
                    in_body: true,
                });
                y += sm_h as i32 + (10.0 * s).round() as i32;

                // Multi-Select Align (6 buttons: L C R T M B)
                y += lbl_h + (3.0 * s).round() as i32;
                let agap = (3.0 * s).round() as i32;
                let al_w = (iw.saturating_sub((agap * 5) as u32)) / 6;
                let aligns = [
                    AlignKind::Left,
                    AlignKind::CenterH,
                    AlignKind::Right,
                    AlignKind::Top,
                    AlignKind::MiddleV,
                    AlignKind::Bottom,
                ];
                for (i, ak) in aligns.iter().enumerate() {
                    hits.push(InspBox {
                        x: ix + (i as i32) * (al_w as i32 + agap),
                        y,
                        w: if i == 5 { iw.saturating_sub((al_w + agap as u32) * 5) } else { al_w },
                        h: sm_h,
                        hit: InspectorHit::ObjAlign(*ak),
                        in_body: true,
                    });
                }
                y += sm_h as i32 + (6.0 * s).round() as i32;

                // Footer: Replace (or Done) | Delete
                let text_sel = self.object_editor.as_ref().is_some_and(|oe| {
                    oe.selected
                        .and_then(|pos| oe.entries.get(pos))
                        .is_some_and(|e| e.kind == PageObjKind::Text)
                });
                let half_w = (iw.saturating_sub(gap as u32)) / 2;
                hits.push(InspBox {
                    x: ix,
                    y: fy_btn,
                    w: half_w,
                    h: btn_h,
                    hit: if text_sel {
                        InspectorHit::ObjReplaceText
                    } else {
                        InspectorHit::ObjDone
                    },
                    in_body: false,
                });
                hits.push(InspBox {
                    x: ix + half_w as i32 + gap,
                    y: fy_btn,
                    w: iw.saturating_sub(half_w + gap as u32),
                    h: btn_h,
                    hit: InspectorHit::ObjDelete,
                    in_body: false,
                });
            }
        }

        let content_h = (y + scroll - (body_top + pad)).max(0) as u32 + (pad as u32);
        Some(InspectorFrame {
            panel_x,
            panel_y,
            panel_w,
            panel_h,
            hdr_h,
            body_top,
            body_bot,
            footer_y,
            footer_h,
            content_h,
            hits,
        })
    }

    pub(super) fn draw_docubench_right_inspector(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) {
        let Some(f) = self.compute_inspector_frame(buf_w, buf_h, top_bars_h, status_bar_h, sf)
        else {
            return;
        };
        let theme = self.ui_theme();
        let s = sf as f32;
        let pad = (INSPECTOR_PAD_LOGICAL * s).round() as i32;
        let ix = f.panel_x + pad;
        let iw = f.panel_w.saturating_sub((pad * 2) as u32);
        let gap = (6.0 * s).round() as i32;
        let rad = (5.0 * s).clamp(4.0, 8.0);
        let title_sz = (11.5 * s).clamp(10.0, 20.0);
        let sec_sz = (10.2 * s).clamp(9.0, 18.0);
        let body_sz = (10.0 * s).clamp(8.5, 17.0);
        let hint_sz = (9.2 * s).clamp(8.0, 16.0);
        let btn_h = (28.0 * s).round().max(22.0) as u32;
        let sm_h = (24.0 * s).round().max(20.0) as u32;
        let lbl_h = (16.0 * s).round().max(13.0) as i32;
        let scroll = self.inspector_scroll_y.max(0.0).round() as i32;
        let ct = f.body_top;
        let cb = f.body_bot;

        let is_hov = |h: InspectorHit| -> bool {
            self.hovered_widget == Some(super::state::UiHit::Inspector(h))
        };

        // Panel background + left hairline border
        fill_rect_clipped(buffer, buf_w, buf_h, f.panel_x, f.panel_y, f.panel_w, f.panel_h, theme.sidebar_bg);
        fill_rect_clipped(buffer, buf_w, buf_h, f.panel_x, f.panel_y, 1, f.panel_h, theme.border_subtle);

        // Scrollable body contents
        let mut y = f.body_top + pad - scroll;
        match &self.inspector_panel {
            InspectorPanel::None => {}
            InspectorPanel::Export(st) => {
                let card_w = (iw.saturating_sub(gap as u32)) / 2;
                let card_h = (42.0 * s).round().max(34.0) as u32;
                for (i, eng) in ExportEngine::ALL.iter().enumerate() {
                    let col = (i % 2) as i32;
                    let row = (i / 2) as i32;
                    let cx = ix + col * (card_w as i32 + gap);
                    let cy = y + row * (card_h as i32 + gap);
                    let cw = if col == 1 { iw.saturating_sub(card_w + gap as u32) } else { card_w };
                    if cy + card_h as i32 > ct && cy < cb {
                        let active = st.engine == *eng;
                        let hov = is_hov(InspectorHit::ExportEngine(*eng));
                        let bg = if active {
                            theme.accent_soft_bg
                        } else if hov {
                            theme.hover_bg
                        } else {
                            theme.surface_bg
                        };
                        let border = if active { theme.accent } else { theme.border_subtle };
                        fill_rounded_rect(buffer, buf_w, buf_h, cx, cy, cw, card_h, rad, bg);
                        stroke_rounded_rect(buffer, buf_w, buf_h, cx, cy, cw, card_h, rad, border);
                        draw_text_clipped(
                            buffer, buf_w, buf_h, cx + (8.0 * s).round() as i32,
                            cy + (7.0 * s).round() as i32, cx + cw as i32 - 4,
                            eng.label(), sec_sz, if active { theme.accent } else { theme.text_primary }, true,
                        );
                        draw_text_clipped(
                            buffer, buf_w, buf_h, cx + (8.0 * s).round() as i32,
                            cy + (23.0 * s).round() as i32, cx + cw as i32 - 4,
                            eng.ext(), hint_sz, theme.text_muted, false,
                        );
                    }
                }
                y += 3 * (card_h as i32 + gap) + (3.0 * s).round() as i32;
                if y >= ct && y < cb {
                    fill_rect_clipped(buffer, buf_w, buf_h, ix, y, iw, 1, theme.divider);
                }
                y += (7.0 * s).round() as i32;

                match st.engine {
                    ExportEngine::Excel => {
                        if y + lbl_h > ct && y < cb {
                            draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, "Table Detection Engine", sec_sz, theme.text_primary, true);
                        }
                        y += lbl_h + (3.0 * s).round() as i32;
                        let mw = (iw.saturating_sub((gap * 2) as u32)) / 3;
                        for (i, (mode, lbl)) in [
                            (crate::export::ExcelExportMode::AutoHybrid, "Auto"),
                            (crate::export::ExcelExportMode::Lattice, "Lattice"),
                            (crate::export::ExcelExportMode::Stream, "Stream"),
                        ]
                        .iter()
                        .enumerate()
                        {
                            let w = if i == 2 { iw.saturating_sub((mw + gap as u32) * 2) } else { mw };
                            draw_seg_button(
                                buffer, buf_w, buf_h, ix + (i as i32) * (mw as i32 + gap), y, w, btn_h,
                                lbl, body_sz, st.excel_opts.mode == *mode,
                                is_hov(InspectorHit::ExcelMode(*mode)), theme, rad, ct, cb,
                            );
                        }
                        y += btn_h as i32 + (8.0 * s).round() as i32;
                        let box_h = (48.0 * s).round() as u32;
                        if y + box_h as i32 > ct && y < cb {
                            fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, box_h, rad, theme.surface_bg);
                            stroke_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, box_h, rad, theme.border_subtle);
                            let helper = match st.excel_opts.mode {
                                crate::export::ExcelExportMode::AutoHybrid => {
                                    "Auto: detects ruled vector tables first, then falls back to whitespace columns."
                                }
                                crate::export::ExcelExportMode::Lattice => {
                                    "Lattice: detects explicit ruling lines and bordered grid cells."
                                }
                                crate::export::ExcelExportMode::Stream => {
                                    "Stream: infers columns from whitespace alignment on borderless tables."
                                }
                            };
                            let lines = wrap_lines(helper, iw as f32 - 14.0 * s, hint_sz, false, 3);
                            for (li, ln) in lines.iter().enumerate() {
                                draw_text_clipped(
                                    buffer, buf_w, buf_h, ix + (7.0 * s).round() as i32,
                                    y + (7.0 * s).round() as i32 + (li as i32) * (13.0 * s).round() as i32,
                                    ix + iw as i32 - 6, ln, hint_sz, theme.text_secondary, false,
                                );
                            }
                        }
                        y += box_h as i32 + (10.0 * s).round() as i32;
                        if y + lbl_h > ct && y < cb {
                            draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, "Multi-Table Worksheet Layout", sec_sz, theme.text_primary, true);
                        }
                        y += lbl_h + (3.0 * s).round() as i32;
                        let lw = (iw.saturating_sub(gap as u32)) / 2;
                        draw_seg_button(
                            buffer, buf_w, buf_h, ix, y, lw, btn_h, "One Sheet", body_sz,
                            st.excel_opts.layout == crate::export::ExcelTableLayout::StackOnOneSheet,
                            is_hov(InspectorHit::ExcelLayout(crate::export::ExcelTableLayout::StackOnOneSheet)),
                            theme, rad, ct, cb,
                        );
                        draw_seg_button(
                            buffer, buf_w, buf_h, ix + lw as i32 + gap, y, iw.saturating_sub(lw + gap as u32), btn_h,
                            "Sheet / Table", body_sz,
                            st.excel_opts.layout == crate::export::ExcelTableLayout::SeparateSheets,
                            is_hov(InspectorHit::ExcelLayout(crate::export::ExcelTableLayout::SeparateSheets)),
                            theme, rad, ct, cb,
                        );
                        y += btn_h as i32 + (10.0 * s).round() as i32;
                        let chk_h = (28.0 * s).round() as u32;
                        draw_checkbox_row(
                            buffer, buf_w, buf_h, ix, y, iw, chk_h,
                            "Normalize comma-decimal", st.excel_opts.normalize_comma_decimals,
                            is_hov(InspectorHit::ExcelCommaDecimals), body_sz, theme, s, ct, cb,
                        );
                    }
                    ExportEngine::Images => {
                        if y + lbl_h > ct && y < cb {
                            draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, "Format", sec_sz, theme.text_primary, true);
                        }
                        y += lbl_h + (3.0 * s).round() as i32;
                        let fw = (iw.saturating_sub(gap as u32)) / 2;
                        draw_seg_button(
                            buffer, buf_w, buf_h, ix, y, fw, btn_h, "PNG", body_sz,
                            st.images.format == ImageExportFormat::Png,
                            is_hov(InspectorHit::ImageFormat(ImageExportFormat::Png)), theme, rad, ct, cb,
                        );
                        draw_seg_button(
                            buffer, buf_w, buf_h, ix + fw as i32 + gap, y, iw.saturating_sub(fw + gap as u32), btn_h,
                            "JPG", body_sz,
                            st.images.format == ImageExportFormat::Jpeg,
                            is_hov(InspectorHit::ImageFormat(ImageExportFormat::Jpeg)), theme, rad, ct, cb,
                        );
                        y += btn_h as i32 + (10.0 * s).round() as i32;

                        if y + lbl_h > ct && y < cb {
                            draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, "DPI Resolution", sec_sz, theme.text_primary, true);
                        }
                        y += lbl_h + (3.0 * s).round() as i32;
                        let dw = (iw.saturating_sub((gap * 2) as u32)) / 3;
                        for (i, dpi) in [150u32, 200u32, 300u32].iter().enumerate() {
                            let w = if i == 2 { iw.saturating_sub((dw + gap as u32) * 2) } else { dw };
                            let lbl = format!("{dpi}");
                            draw_seg_button(
                                buffer, buf_w, buf_h, ix + (i as i32) * (dw as i32 + gap), y, w, btn_h,
                                &lbl, body_sz, st.images.dpi == *dpi,
                                is_hov(InspectorHit::ImageDpi(*dpi)), theme, rad, ct, cb,
                            );
                        }
                        y += btn_h as i32 + (10.0 * s).round() as i32;

                        if y + lbl_h > ct && y < cb {
                            draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, "Page Scope", sec_sz, theme.text_primary, true);
                        }
                        y += lbl_h + (3.0 * s).round() as i32;
                        let sw = (iw.saturating_sub((gap * 2) as u32)) / 3;
                        for (i, (sc, lbl)) in [
                            (ExportImageScope::Current, "Current"),
                            (ExportImageScope::All, "All"),
                            (ExportImageScope::Custom, "Range"),
                        ]
                        .iter()
                        .enumerate()
                        {
                            let w = if i == 2 { iw.saturating_sub((sw + gap as u32) * 2) } else { sw };
                            draw_seg_button(
                                buffer, buf_w, buf_h, ix + (i as i32) * (sw as i32 + gap), y, w, btn_h,
                                lbl, body_sz, st.images.scope == *sc,
                                is_hov(InspectorHit::ImageScope(*sc)), theme, rad, ct, cb,
                            );
                        }
                        y += btn_h as i32 + (8.0 * s).round() as i32;

                        if st.images.scope == ExportImageScope::Custom && y + btn_h as i32 > ct && y < cb {
                            let border = if st.images.editing_range { theme.accent } else { theme.border_subtle };
                            fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, btn_h, rad, theme.surface_bg);
                            stroke_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, btn_h, rad, border);
                            let disp = if st.images.custom_range.is_empty() && !st.images.editing_range {
                                "e.g. 1-3, 5".to_string()
                            } else if st.images.editing_range {
                                format!("{}|", st.images.custom_range)
                            } else {
                                st.images.custom_range.clone()
                            };
                            let fg = if st.images.custom_range.is_empty() && !st.images.editing_range {
                                theme.text_muted
                            } else {
                                theme.text_primary
                            };
                            draw_text_vcenter(buffer, buf_w, buf_h, ix + 8, y, btn_h, ix + iw as i32 - 6, &disp, body_sz, fg, false);
                            let err = st.images.resolved_pages(self.view.current_page_index, self.total_pages()).err();
                            if let Some(msg) = err {
                                draw_text_clipped(buffer, buf_w, buf_h, ix, y + btn_h as i32 + 3, ix + iw as i32, &msg, hint_sz, theme.danger, false);
                            }
                        }
                    }
                    _ => {
                        let box_h = (52.0 * s).round() as u32;
                        if y + box_h as i32 > ct && y < cb {
                            fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, box_h, rad, theme.surface_bg);
                            stroke_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, box_h, rad, theme.border_subtle);
                            let msg = "Offline pure-Rust conversion preserving structure and vector layout.";
                            let lines = wrap_lines(msg, iw as f32 - 14.0 * s, hint_sz, false, 3);
                            for (li, ln) in lines.iter().enumerate() {
                                draw_text_clipped(
                                    buffer, buf_w, buf_h, ix + (7.0 * s).round() as i32,
                                    y + (8.0 * s).round() as i32 + (li as i32) * (13.0 * s).round() as i32,
                                    ix + iw as i32 - 6, ln, hint_sz, theme.text_secondary, false,
                                );
                            }
                        }
                    }
                }
            }
            InspectorPanel::Ocr(st) => {
                let ready = st.selected_engine_ready();
                let ban_h = (32.0 * s).round() as u32;
                let mini_w = (48.0 * s).round() as u32;
                if y + ban_h as i32 > ct && y < cb {
                    let bg = if ready {
                        if self.ui_theme_mode == super::theme::UiThemeMode::Dark { 0x0013_2A1F } else { 0x00DC_FCE7 }
                    } else if self.ui_theme_mode == super::theme::UiThemeMode::Dark {
                        0x0033_220F
                    } else {
                        0x00FE_F3C7
                    };
                    let fg = if ready {
                        if self.ui_theme_mode == super::theme::UiThemeMode::Dark { 0x004A_DE80 } else { 0x0016_6534 }
                    } else if self.ui_theme_mode == super::theme::UiThemeMode::Dark {
                        0x00FB_BF24
                    } else {
                        0x0092_400E
                    };
                    fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, ban_h, rad, bg);
                    let status_txt = if ready { "● Tesseract Ready" } else { "● Tesseract Missing" };
                    draw_text_vcenter(buffer, buf_w, buf_h, ix + 8, y, ban_h, ix + iw as i32 - mini_w as i32 - 8, status_txt, hint_sz, fg, true);
                    draw_outline_button(
                        buffer, buf_w, buf_h,
                        ix + iw as i32 - mini_w as i32 - (4.0 * s).round() as i32,
                        y + ((ban_h.saturating_sub(sm_h)) / 2) as i32,
                        mini_w, sm_h, "Folder", hint_sz, false,
                        is_hov(InspectorHit::Ocr(OcrHit::OpenOcrFolder)), false, false, theme, 4.0 * s, ct, cb,
                    );
                }
                y += ban_h as i32 + (6.0 * s).round() as i32;
                let util_w = (iw.saturating_sub(gap as u32)) / 2;
                draw_outline_button(
                    buffer, buf_w, buf_h, ix, y, util_w, sm_h, "Refresh", hint_sz, false,
                    is_hov(InspectorHit::Ocr(OcrHit::RefreshSidecars)), false, false, theme, rad, ct, cb,
                );
                draw_outline_button(
                    buffer, buf_w, buf_h, ix + util_w as i32 + gap, y, iw.saturating_sub(util_w + gap as u32), sm_h,
                    if st.show_setup_guide { "Hide Setup" } else { "Setup Guide" }, hint_sz, st.show_setup_guide,
                    is_hov(InspectorHit::Ocr(OcrHit::ToggleSetupGuide)), false, false, theme, rad, ct, cb,
                );
                y += sm_h as i32 + (8.0 * s).round() as i32;

                if st.show_setup_guide {
                    let gh = (78.0 * s).round() as u32;
                    if y + gh as i32 > ct && y < cb {
                        fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, gh, rad, theme.surface_bg);
                        stroke_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, gh, rad, theme.border_subtle);
                        let lines = [
                            "Place portable tesseract inside:",
                            "ocr/tesseract/ (with tessdata/)",
                            "Add eng.traineddata / ben.traineddata",
                            "then click Refresh above.",
                        ];
                        for (i, ln) in lines.iter().enumerate() {
                            draw_text_clipped(
                                buffer, buf_w, buf_h, ix + 8,
                                y + (8.0 * s).round() as i32 + (i as i32) * (16.0 * s).round() as i32,
                                ix + iw as i32 - 6, ln, hint_sz, theme.text_secondary, false,
                            );
                        }
                    }
                    y += gh as i32 + (8.0 * s).round() as i32;
                }

                if y + lbl_h > ct && y < cb {
                    draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, "Workflow Mode", sec_sz, theme.text_primary, true);
                }
                y += lbl_h + (3.0 * s).round() as i32;
                let mw = (iw.saturating_sub(gap as u32)) / 2;
                draw_seg_button(
                    buffer, buf_w, buf_h, ix, y, mw, btn_h, "Searchable PDF", hint_sz,
                    st.mode == OcrMode::SearchablePdf,
                    is_hov(InspectorHit::Ocr(OcrHit::Mode(OcrMode::SearchablePdf))), theme, rad, ct, cb,
                );
                draw_seg_button(
                    buffer, buf_w, buf_h, ix + mw as i32 + gap, y, iw.saturating_sub(mw + gap as u32), btn_h,
                    "Extract Tables", hint_sz,
                    st.mode == OcrMode::ExtractMarkdown,
                    is_hov(InspectorHit::Ocr(OcrHit::Mode(OcrMode::ExtractMarkdown))), theme, rad, ct, cb,
                );
                y += btn_h as i32 + (10.0 * s).round() as i32;

                if y + lbl_h > ct && y < cb {
                    draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, "Page Scope", sec_sz, theme.text_primary, true);
                }
                y += lbl_h + (3.0 * s).round() as i32;
                let scw = (iw.saturating_sub(gap as u32)) / 2;
                let sc_defs = [
                    (OcrHit::Scope(OcrScope::Current), "Current", st.snip_region.is_none() && st.scope == OcrScope::Current),
                    (OcrHit::Scope(OcrScope::All), "All", st.snip_region.is_none() && st.scope == OcrScope::All),
                    (OcrHit::Scope(OcrScope::Custom), "Range", st.snip_region.is_none() && st.scope == OcrScope::Custom),
                    (OcrHit::StartSnip, "Snip Region", st.snip_region.is_some()),
                ];
                for (i, (oh, lbl, active)) in sc_defs.iter().enumerate() {
                    let col = (i % 2) as i32;
                    let row = (i / 2) as i32;
                    let w = if col == 1 { iw.saturating_sub(scw + gap as u32) } else { scw };
                    draw_outline_button(
                        buffer, buf_w, buf_h, ix + col * (scw as i32 + gap), y + row * (btn_h as i32 + gap),
                        w, btn_h, lbl, body_sz, *active, is_hov(InspectorHit::Ocr(*oh)), false, false, theme, rad, ct, cb,
                    );
                }
                y += 2 * (btn_h as i32 + gap) + (4.0 * s).round() as i32;

                if let Some(snip) = st.snip_region {
                    let sh = (28.0 * s).round() as u32;
                    let clr_w = (50.0 * s).round() as u32;
                    if y + sh as i32 > ct && y < cb {
                        fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, sh, rad, theme.accent_soft_bg);
                        let txt = format!("Snip on Page {}", snip.page_index + 1);
                        draw_text_vcenter(buffer, buf_w, buf_h, ix + 8, y, sh, ix + iw as i32 - clr_w as i32 - 6, &txt, hint_sz, theme.accent, true);
                        draw_outline_button(
                            buffer, buf_w, buf_h, ix + iw as i32 - clr_w as i32 - (4.0 * s).round() as i32,
                            y + 2, clr_w, sm_h, "Clear", hint_sz, false,
                            is_hov(InspectorHit::Ocr(OcrHit::ClearSnip)), false, false, theme, 4.0 * s, ct, cb,
                        );
                    }
                    y += sh as i32 + (6.0 * s).round() as i32;
                } else if st.scope == OcrScope::Custom {
                    if y + btn_h as i32 > ct && y < cb {
                        let focused = st.focus == OcrFieldFocus::CustomRange;
                        fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, btn_h, rad, theme.surface_bg);
                        stroke_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, btn_h, rad, if focused { theme.accent } else { theme.border_subtle });
                        let disp = if st.custom_range.is_empty() && !focused {
                            "e.g. 1-3, 5".to_string()
                        } else if focused {
                            format!("{}|", st.custom_range)
                        } else {
                            st.custom_range.clone()
                        };
                        let fg = if st.custom_range.is_empty() && !focused { theme.text_muted } else { theme.text_primary };
                        draw_text_vcenter(buffer, buf_w, buf_h, ix + 8, y, btn_h, ix + iw as i32 - 6, &disp, body_sz, fg, false);
                    }
                    y += btn_h as i32 + (8.0 * s).round() as i32;
                }

                if y + lbl_h > ct && y < cb {
                    draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, "Languages", sec_sz, theme.text_primary, true);
                }
                y += lbl_h + (3.0 * s).round() as i32;
                let lw = (iw.saturating_sub((gap * 2) as u32)) / 3;
                for (i, (pr, lbl, code)) in [
                    (OcrLangPreset::Eng, "eng", "eng"),
                    (OcrLangPreset::Ben, "ben", "ben"),
                    (OcrLangPreset::EngBen, "eng+ben", "eng+ben"),
                ]
                .iter()
                .enumerate()
                {
                    let w = if i == 2 { iw.saturating_sub((lw + gap as u32) * 2) } else { lw };
                    draw_seg_button(
                        buffer, buf_w, buf_h, ix + (i as i32) * (lw as i32 + gap), y, w, sm_h,
                        lbl, hint_sz, st.lang_input == *code,
                        is_hov(InspectorHit::Ocr(OcrHit::LangPreset(*pr))), theme, rad, ct, cb,
                    );
                }
                y += sm_h as i32 + (5.0 * s).round() as i32;
                if y + btn_h as i32 > ct && y < cb {
                    let focused = st.focus == OcrFieldFocus::Language;
                    fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, btn_h, rad, theme.surface_bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, btn_h, rad, if focused { theme.accent } else { theme.border_subtle });
                    let disp = if focused { format!("{}|", st.lang_input) } else { st.lang_input.clone() };
                    draw_text_vcenter(buffer, buf_w, buf_h, ix + 8, y, btn_h, ix + iw as i32 - 6, &disp, body_sz, theme.text_primary, false);
                }
                y += btn_h as i32 + (8.0 * s).round() as i32;

                let dpi_lbl = format!("Resolution: {} DPI  (click to cycle)", st.dpi);
                draw_outline_button(
                    buffer, buf_w, buf_h, ix, y, iw, sm_h, &dpi_lbl, hint_sz, false,
                    is_hov(InspectorHit::Ocr(OcrHit::CycleDpi)), false, false, theme, rad, ct, cb,
                );
                y += sm_h as i32 + (10.0 * s).round() as i32;

                let out_lbl = if st.mode == OcrMode::SearchablePdf { "PDF Output" } else { "Extract Output" };
                if y + lbl_h > ct && y < cb {
                    draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, out_lbl, sec_sz, theme.text_primary, true);
                }
                y += lbl_h + (3.0 * s).round() as i32;
                if st.mode == OcrMode::SearchablePdf {
                    let ow = (iw.saturating_sub(gap as u32)) / 2;
                    draw_seg_button(
                        buffer, buf_w, buf_h, ix, y, ow, btn_h, "Save New", hint_sz,
                        st.pdf_output == OcrPdfOutput::SaveAsNew,
                        is_hov(InspectorHit::Ocr(OcrHit::PdfOutput(OcrPdfOutput::SaveAsNew))), theme, rad, ct, cb,
                    );
                    draw_seg_button(
                        buffer, buf_w, buf_h, ix + ow as i32 + gap, y, iw.saturating_sub(ow + gap as u32), btn_h,
                        "Update Current", hint_sz,
                        st.pdf_output == OcrPdfOutput::UpdateCurrent,
                        is_hov(InspectorHit::Ocr(OcrHit::PdfOutput(OcrPdfOutput::UpdateCurrent))), theme, rad, ct, cb,
                    );
                    y += btn_h as i32 + (8.0 * s).round() as i32;
                } else {
                    let ow = (iw.saturating_sub(gap as u32)) / 2;
                    let outs = [
                        (OcrMdOutput::OpenInTab, "Open in Tab"),
                        (OcrMdOutput::SaveMd, "Save .md"),
                        (OcrMdOutput::ExportDocx, "Export .docx"),
                        (OcrMdOutput::ExportXlsx, "Export .xlsx"),
                        (OcrMdOutput::CopyClipboard, "Copy Clipboard"),
                    ];
                    for (i, (out, lbl)) in outs.iter().enumerate() {
                        let col = (i % 2) as i32;
                        let row = (i / 2) as i32;
                        let w = if i == 4 { iw } else if col == 1 { iw.saturating_sub(ow + gap as u32) } else { ow };
                        let ox = if i == 4 { ix } else { ix + col * (ow as i32 + gap) };
                        draw_seg_button(
                            buffer, buf_w, buf_h, ox, y + row * (sm_h as i32 + gap), w, sm_h,
                            lbl, hint_sz, st.md_output == *out,
                            is_hov(InspectorHit::Ocr(OcrHit::MdOutput(*out))), theme, rad, ct, cb,
                        );
                    }
                    y += 3 * (sm_h as i32 + gap) + (4.0 * s).round() as i32;
                }

                if let Some(ref job) = self.ocr_job {
                    if y + (40.0 * s).round() as i32 > ct && y < cb {
                        let total = job.pages.len().max(1);
                        let done = job.next_idx.min(total);
                        let frac = done as f32 / total as f32;
                        let txt = format!("{}  ({done}/{total}, {}s)", job.status_line, job.started_at.elapsed().as_secs());
                        draw_text_clipped(buffer, buf_w, buf_h, ix, y + 4, ix + iw as i32, &txt, hint_sz, theme.text_secondary, false);
                        let bar_y = y + (22.0 * s).round() as i32;
                        let bar_h = (7.0 * s).round().max(5.0) as u32;
                        fill_rounded_rect(buffer, buf_w, buf_h, ix, bar_y, iw, bar_h, 3.0 * s, theme.border_subtle);
                        let fw = ((iw as f32) * frac).round().max(if done > 0 { 4.0 } else { 0.0 }) as u32;
                        if fw > 0 {
                            fill_rounded_rect(buffer, buf_w, buf_h, ix, bar_y, fw.min(iw), bar_h, 3.0 * s, theme.accent);
                        }
                    }
                }
            }
            InspectorPanel::Optimize(st) => {
                let pw = (iw.saturating_sub((gap * 2) as u32)) / 3;
                if y + lbl_h > ct && y < cb {
                    draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, "Quality Preset", sec_sz, theme.text_primary, true);
                }
                y += lbl_h + (3.0 * s).round() as i32;
                for (i, (pr, lbl)) in [
                    (OptimizePreset::Smaller, "150 dpi"),
                    (OptimizePreset::Balanced, "200 dpi"),
                    (OptimizePreset::Print, "300 dpi"),
                ]
                .iter()
                .enumerate()
                {
                    let w = if i == 2 { iw.saturating_sub((pw + gap as u32) * 2) } else { pw };
                    draw_seg_button(
                        buffer, buf_w, buf_h, ix + (i as i32) * (pw as i32 + gap), y, w, btn_h,
                        lbl, body_sz, st.preset == *pr, is_hov(InspectorHit::OptPreset(i as u8)), theme, rad, ct, cb,
                    );
                }
                y += btn_h as i32 + (10.0 * s).round() as i32;

                if y + lbl_h > ct && y < cb {
                    draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, "Color Mode", sec_sz, theme.text_primary, true);
                }
                y += lbl_h + (3.0 * s).round() as i32;
                for (i, (cm, lbl)) in [
                    (ColorMode::Color, "Color"),
                    (ColorMode::Gray, "Gray"),
                    (ColorMode::BlackWhite, "1-Bit"),
                ]
                .iter()
                .enumerate()
                {
                    let w = if i == 2 { iw.saturating_sub((pw + gap as u32) * 2) } else { pw };
                    draw_seg_button(
                        buffer, buf_w, buf_h, ix + (i as i32) * (pw as i32 + gap), y, w, btn_h,
                        lbl, body_sz, st.mode == *cm, is_hov(InspectorHit::OptColor(i as u8)), theme, rad, ct, cb,
                    );
                }
                y += btn_h as i32 + (6.0 * s).round() as i32;

                if st.mode == ColorMode::BlackWhite {
                    let wh = (32.0 * s).round() as u32;
                    if y + wh as i32 > ct && y < cb {
                        let bg = if self.ui_theme_mode == super::theme::UiThemeMode::Dark { 0x0033_220F } else { 0x00FE_F3C7 };
                        let fg = if self.ui_theme_mode == super::theme::UiThemeMode::Dark { 0x00FB_BF24 } else { 0x0092_400E };
                        fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, wh, 4.0 * s, bg);
                        let lines = wrap_lines("1-Bit B/W can make signatures look jagged.", iw as f32 - 12.0 * s, hint_sz, false, 2);
                        for (li, ln) in lines.iter().enumerate() {
                            draw_text_clipped(buffer, buf_w, buf_h, ix + 6, y + 4 + (li as i32) * (12.0 * s).round() as i32, ix + iw as i32 - 4, ln, hint_sz, fg, false);
                        }
                    }
                    y += wh as i32 + (6.0 * s).round() as i32;
                }

                if y + lbl_h > ct && y < cb {
                    draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, "Scan Mode", sec_sz, theme.text_primary, true);
                }
                y += lbl_h + (3.0 * s).round() as i32;
                for (i, (sm, lbl)) in [
                    (ScanOptimizeMode::AutoMrc, "Smart MRC"),
                    (ScanOptimizeMode::BlackWhiteOnly, "B&W"),
                    (ScanOptimizeMode::Off, "Photo"),
                ]
                .iter()
                .enumerate()
                {
                    let w = if i == 2 { iw.saturating_sub((pw + gap as u32) * 2) } else { pw };
                    draw_seg_button(
                        buffer, buf_w, buf_h, ix + (i as i32) * (pw as i32 + gap), y, w, btn_h,
                        lbl, hint_sz, st.scan_mode == *sm, is_hov(InspectorHit::OptScanMode(i as u8)), theme, rad, ct, cb,
                    );
                }
                y += btn_h as i32 + (10.0 * s).round() as i32;

                let grain_lbl = match st.grain_despeckle {
                    0 => "Background Grain: Off",
                    1 => "Background Grain: Light",
                    2 => "Background Grain: Medium",
                    _ => "Background Grain: Strong",
                };
                draw_outline_button(
                    buffer, buf_w, buf_h, ix, y, iw, sm_h, grain_lbl, hint_sz, false,
                    is_hov(InspectorHit::OptCycleGrain), false, false, theme, rad, ct, cb,
                );
                y += sm_h as i32 + (8.0 * s).round() as i32;

                let chk_h = (25.0 * s).round() as u32;
                draw_checkbox_row(
                    buffer, buf_w, buf_h, ix, y, iw, chk_h,
                    "Strip Unused Font Hinting", st.strip_font_hinting,
                    is_hov(InspectorHit::OptToggleFonts), body_sz, theme, s, ct, cb,
                );
                y += chk_h as i32 + 2;
                draw_checkbox_row(
                    buffer, buf_w, buf_h, ix, y, iw, chk_h,
                    "Clean Scan Borders", st.clean_scans,
                    is_hov(InspectorHit::OptToggleClean), body_sz, theme, s, ct, cb,
                );
                y += chk_h as i32 + (10.0 * s).round() as i32;

                draw_outline_button(
                    buffer, buf_w, buf_h, ix, y, iw, btn_h, "Batch Optimize Folder...", body_sz, false,
                    is_hov(InspectorHit::OptBatchFolder), false, false, theme, rad, ct, cb,
                );
                y += btn_h as i32 + (8.0 * s).round() as i32;

                if let Some(ref active) = self.optimize_job {
                    if y + (40.0 * s).round() as i32 > ct && y < cb {
                        let proc = active.job.processed();
                        let tot = active.job.total().max(1);
                        let frac = proc as f32 / tot as f32;
                        let msg = format!("Optimizing image {proc} / {tot}...");
                        draw_text_clipped(buffer, buf_w, buf_h, ix, y + 4, ix + iw as i32, &msg, hint_sz, theme.text_secondary, false);
                        let bar_y = y + (22.0 * s).round() as i32;
                        let bar_h = (7.0 * s).round().max(5.0) as u32;
                        fill_rounded_rect(buffer, buf_w, buf_h, ix, bar_y, iw, bar_h, 3.0 * s, theme.border_subtle);
                        let fw = ((iw as f32) * frac).round().max(if proc > 0 { 4.0 } else { 0.0 }) as u32;
                        if fw > 0 {
                            fill_rounded_rect(buffer, buf_w, buf_h, ix, bar_y, fw.min(iw), bar_h, 3.0 * s, theme.accent);
                        }
                    }
                }
            }
            InspectorPanel::ObjectEdit(st) => {
                let (obj_count, sel_entry, extra_count) = match self.object_editor.as_ref() {
                    Some(oe) => (
                        oe.entries.len(),
                        oe.selected.and_then(|p| oe.entries.get(p)),
                        oe.selected_extra.len(),
                    ),
                    None => (0, None, 0),
                };
                let is_text = sel_entry.is_some_and(|e| e.kind == PageObjKind::Text);
                let has_sel = sel_entry.is_some();

                let card_h = (38.0 * s).round() as u32;
                if y + card_h as i32 > ct && y < cb {
                    fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, card_h, rad, theme.surface_bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, card_h, rad, theme.border_subtle);
                    let line1 = format!("Page {}  ·  {obj_count} object(s)", self.view.current_page_index + 1);
                    let line2 = if extra_count > 0 {
                        format!("{} objects selected (Shift+Click)", extra_count + usize::from(has_sel))
                    } else if let Some(e) = sel_entry {
                        format!("Selected: {}", e.kind.short_label())
                    } else {
                        "Click any object on the page".to_string()
                    };
                    draw_text_clipped(buffer, buf_w, buf_h, ix + 8, y + 5, ix + iw as i32 - 6, &line1, hint_sz, theme.text_primary, true);
                    draw_text_clipped(buffer, buf_w, buf_h, ix + 8, y + 20, ix + iw as i32 - 6, &line2, hint_sz, theme.text_muted, false);
                }
                y += card_h as i32 + (10.0 * s).round() as i32;

                if y + lbl_h > ct && y < cb {
                    draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, "Selected Block Text", sec_sz, if is_text { theme.text_primary } else { theme.text_muted }, true);
                }
                y += lbl_h + (3.0 * s).round() as i32;
                let tb_h = (60.0 * s).round() as u32;
                if y + tb_h as i32 > ct && y < cb {
                    let border = if st.editing_text { theme.accent } else { theme.border_subtle };
                    fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, tb_h, rad, theme.surface_bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, tb_h, rad, border);
                    let disp = if !is_text {
                        "Select a text block to edit".to_string()
                    } else if st.editing_text {
                        format!("{}|", st.text_input)
                    } else if st.text_input.is_empty() {
                        "Click to edit text...".to_string()
                    } else {
                        st.text_input.clone()
                    };
                    let fg = if !is_text || (st.text_input.is_empty() && !st.editing_text) {
                        theme.text_muted
                    } else {
                        theme.text_primary
                    };
                    let lines = wrap_lines(&disp, iw as f32 - 14.0 * s, hint_sz, false, 3);
                    for (li, ln) in lines.iter().enumerate() {
                        draw_text_clipped(
                            buffer, buf_w, buf_h, ix + 7,
                            y + 7 + (li as i32) * (15.0 * s).round() as i32,
                            ix + iw as i32 - 6, ln, hint_sz, fg, false,
                        );
                    }
                }
                y += tb_h as i32 + (10.0 * s).round() as i32;

                if y + lbl_h > ct && y < cb {
                    draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, "Font Family", sec_sz, if is_text { theme.text_primary } else { theme.text_muted }, true);
                }
                y += lbl_h + (3.0 * s).round() as i32;
                let fw = (iw.saturating_sub((gap * 2) as u32)) / 3;
                for (i, lbl) in ["Helvetica", "Times", "Courier"].iter().enumerate() {
                    let w = if i == 2 { iw.saturating_sub((fw + gap as u32) * 2) } else { fw };
                    draw_seg_button(
                        buffer, buf_w, buf_h, ix + (i as i32) * (fw as i32 + gap), y, w, sm_h,
                        lbl, hint_sz, is_text && st.font_idx == i,
                        is_hov(InspectorHit::ObjFont(i)), theme, rad, ct, cb,
                    );
                }
                y += sm_h as i32 + (9.0 * s).round() as i32;

                // Size stepper row
                let step_sz = (24.0 * s).round() as u32;
                let val_w = (44.0 * s).round() as u32;
                let plus_x = ix + iw as i32 - step_sz as i32;
                let minus_x = plus_x - val_w as i32 - step_sz as i32;
                if y + sm_h as i32 > ct && y < cb {
                    draw_text_vcenter(buffer, buf_w, buf_h, ix, y, sm_h, minus_x - 4, "Size (pt)", sec_sz, if is_text { theme.text_primary } else { theme.text_muted }, true);
                    draw_outline_button(buffer, buf_w, buf_h, minus_x, y, step_sz, sm_h, "-", body_sz, false, is_hov(InspectorHit::ObjSizeDown), false, !is_text, theme, 4.0 * s, ct, cb);
                    let sz_lbl = format!("{:.0}", st.font_size_pt);
                    let tw = measure_text(&sz_lbl, body_sz, false);
                    draw_text_vcenter(buffer, buf_w, buf_h, minus_x + step_sz as i32 + ((val_w as f32 - tw) * 0.5).max(0.0).round() as i32, y, sm_h, plus_x, &sz_lbl, body_sz, theme.text_primary, false);
                    draw_outline_button(buffer, buf_w, buf_h, plus_x, y, step_sz, sm_h, "+", body_sz, false, is_hov(InspectorHit::ObjSizeUp), false, !is_text, theme, 4.0 * s, ct, cb);
                }
                y += sm_h as i32 + (9.0 * s).round() as i32;

                if y + lbl_h > ct && y < cb {
                    draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, "Text Color (8)", sec_sz, if is_text { theme.text_primary } else { theme.text_muted }, true);
                }
                y += lbl_h + (3.0 * s).round() as i32;
                let sw_gap = (3.0 * s).round() as i32;
                let sw_w = (iw.saturating_sub((sw_gap * 7) as u32)) / 8;
                let sw_h = (20.0 * s).round() as u32;
                if y + sw_h as i32 > ct && y < cb {
                    for (i, (_, (r, g, b))) in OBJECT_TEXT_COLORS.iter().enumerate() {
                        let col_rgb = ((*r as u32) << 16) | ((*g as u32) << 8) | (*b as u32);
                        let sx = ix + (i as i32) * (sw_w as i32 + sw_gap);
                        fill_rounded_rect(buffer, buf_w, buf_h, sx, y, sw_w, sw_h, 3.0 * s, col_rgb);
                        let bcol = if is_text && st.color_idx == i { theme.accent } else { theme.border_subtle };
                        stroke_rounded_rect(buffer, buf_w, buf_h, sx, y, sw_w, sw_h, 3.0 * s, bcol);
                    }
                }
                y += sw_h as i32 + (7.0 * s).round() as i32;
                if y >= ct && y < cb {
                    fill_rect_clipped(buffer, buf_w, buf_h, ix, y, iw, 1, theme.divider);
                }
                y += (7.0 * s).round() as i32;

                if y + lbl_h > ct && y < cb {
                    draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, "Object Actions & Z-Order", sec_sz, theme.text_primary, true);
                }
                y += lbl_h + (3.0 * s).round() as i32;
                let aw = (iw.saturating_sub(gap as u32)) / 2;
                let acts = [
                    (InspectorHit::ObjCopy, "Copy", !has_sel),
                    (InspectorHit::ObjDuplicate, "Duplicate", !has_sel),
                    (InspectorHit::ObjPaste, "Paste", self.object_clipboard.is_none()),
                    (InspectorHit::ObjBringFront, "Bring Front", !has_sel),
                ];
                for (i, (hit, lbl, dim)) in acts.iter().enumerate() {
                    let col = (i % 2) as i32;
                    let row = (i / 2) as i32;
                    let w = if col == 1 { iw.saturating_sub(aw + gap as u32) } else { aw };
                    draw_outline_button(
                        buffer, buf_w, buf_h, ix + col * (aw as i32 + gap), y + row * (sm_h as i32 + gap),
                        w, sm_h, lbl, hint_sz, false, is_hov(*hit), false, *dim, theme, rad, ct, cb,
                    );
                }
                y += 2 * (sm_h as i32 + gap) + (2.0 * s).round() as i32;
                draw_outline_button(
                    buffer, buf_w, buf_h, ix, y, iw, sm_h, "Insert Image...", hint_sz, false,
                    is_hov(InspectorHit::ObjInsertImage), false, false, theme, rad, ct, cb,
                );
                y += sm_h as i32 + (10.0 * s).round() as i32;

                let can_align = usize::from(has_sel) + extra_count >= 2;
                if y + lbl_h > ct && y < cb {
                    draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, "Multi-Select Align", sec_sz, if can_align { theme.text_primary } else { theme.text_muted }, true);
                }
                y += lbl_h + (3.0 * s).round() as i32;
                let agap = (3.0 * s).round() as i32;
                let al_w = (iw.saturating_sub((agap * 5) as u32)) / 6;
                let aligns = [
                    (AlignKind::Left, "L"),
                    (AlignKind::CenterH, "C"),
                    (AlignKind::Right, "R"),
                    (AlignKind::Top, "T"),
                    (AlignKind::MiddleV, "M"),
                    (AlignKind::Bottom, "B"),
                ];
                for (i, (ak, lbl)) in aligns.iter().enumerate() {
                    let w = if i == 5 { iw.saturating_sub((al_w + agap as u32) * 5) } else { al_w };
                    draw_outline_button(
                        buffer, buf_w, buf_h, ix + (i as i32) * (al_w as i32 + agap), y, w, sm_h,
                        lbl, hint_sz, false, is_hov(InspectorHit::ObjAlign(*ak)), false, !can_align,
                        theme, 4.0 * s, ct, cb,
                    );
                }
            }
        }

        // Fixed header (paints cleanly over any scrolled body overflow)
        fill_rect_clipped(buffer, buf_w, buf_h, f.panel_x + 1, f.panel_y, f.panel_w.saturating_sub(1), f.hdr_h, theme.surface_bg);
        fill_rect_clipped(buffer, buf_w, buf_h, f.panel_x, f.panel_y + f.hdr_h as i32 - 1, f.panel_w, 1, theme.divider);
        draw_text_vcenter(
            buffer,
            buf_w,
            buf_h,
            ix,
            f.panel_y,
            f.hdr_h,
            f.panel_x + f.panel_w as i32 - (34.0 * s).round() as i32,
            self.inspector_panel.title(),
            title_sz,
            theme.text_primary,
            true,
        );
        if let Some(cb_box) = f.hits.iter().find(|b| b.hit == InspectorHit::Close) {
            if is_hov(InspectorHit::Close) {
                fill_rounded_rect(buffer, buf_w, buf_h, cb_box.x, cb_box.y, cb_box.w, cb_box.h, 4.0 * s, theme.hover_bg);
            }
            draw_icon(buffer, buf_w, buf_h, UiIcon::Close, cb_box.x + 4, cb_box.y + 4, cb_box.w.saturating_sub(8), theme.text_secondary);
        }

        // Fixed footer with primary CTA(s)
        fill_rect_clipped(buffer, buf_w, buf_h, f.panel_x + 1, f.footer_y, f.panel_w.saturating_sub(1), f.footer_h, theme.surface_bg);
        fill_rect_clipped(buffer, buf_w, buf_h, f.panel_x, f.footer_y, f.panel_w, 1, theme.divider);
        let fy_btn = f.footer_y + ((f.footer_h.saturating_sub(btn_h)) / 2) as i32;
        match &self.inspector_panel {
            InspectorPanel::None => {}
            InspectorPanel::Export(st) => {
                draw_seg_button(
                    buffer, buf_w, buf_h, ix, fy_btn, iw, btn_h, st.engine.cta_label(), body_sz,
                    true, is_hov(InspectorHit::ExportRun), theme, rad, f.footer_y, f.footer_y + f.footer_h as i32,
                );
            }
            InspectorPanel::Ocr(st) => {
                let running = self.ocr_job.is_some();
                if running {
                    draw_outline_button(
                        buffer, buf_w, buf_h, ix, fy_btn, iw, btn_h, "Cancel OCR", body_sz,
                        false, is_hov(InspectorHit::Ocr(OcrHit::CancelJob)), true, false,
                        theme, rad, f.footer_y, f.footer_y + f.footer_h as i32,
                    );
                } else {
                    let lbl = format!("Run OCR ({} DPI)", st.dpi);
                    let ready = st.selected_engine_ready();
                    if ready {
                        draw_seg_button(
                            buffer, buf_w, buf_h, ix, fy_btn, iw, btn_h, &lbl, body_sz,
                            true, is_hov(InspectorHit::Ocr(OcrHit::RunNow)), theme, rad,
                            f.footer_y, f.footer_y + f.footer_h as i32,
                        );
                    } else {
                        draw_outline_button(
                            buffer, buf_w, buf_h, ix, fy_btn, iw, btn_h, &lbl, body_sz,
                            false, false, false, true, theme, rad,
                            f.footer_y, f.footer_y + f.footer_h as i32,
                        );
                    }
                }
            }
            InspectorPanel::Optimize(st) => {
                let half_w = (iw.saturating_sub(gap as u32)) / 2;
                let prev_lbl = if st.previewing { "Preview ON" } else { "Preview Page" };
                draw_outline_button(
                    buffer, buf_w, buf_h, ix, fy_btn, half_w, btn_h, prev_lbl, hint_sz,
                    st.previewing, is_hov(InspectorHit::OptTogglePreview), false, false,
                    theme, rad, f.footer_y, f.footer_y + f.footer_h as i32,
                );
                let rw = iw.saturating_sub(half_w + gap as u32);
                if self.optimize_job.is_some() {
                    draw_outline_button(
                        buffer, buf_w, buf_h, ix + half_w as i32 + gap, fy_btn, rw, btn_h,
                        "Cancel", body_sz, false, is_hov(InspectorHit::OptCancelJob), true, false,
                        theme, rad, f.footer_y, f.footer_y + f.footer_h as i32,
                    );
                } else {
                    draw_seg_button(
                        buffer, buf_w, buf_h, ix + half_w as i32 + gap, fy_btn, rw, btn_h,
                        "Optimize", body_sz, true, is_hov(InspectorHit::OptRun), theme, rad,
                        f.footer_y, f.footer_y + f.footer_h as i32,
                    );
                }
            }
            InspectorPanel::ObjectEdit(_) => {
                let (has_sel, text_sel) = self.object_editor.as_ref().map_or((false, false), |oe| {
                    let e = oe.selected.and_then(|p| oe.entries.get(p));
                    (e.is_some(), e.is_some_and(|x| x.kind == PageObjKind::Text))
                });
                let half_w = (iw.saturating_sub(gap as u32)) / 2;
                let rw = iw.saturating_sub(half_w + gap as u32);
                if text_sel {
                    draw_seg_button(
                        buffer, buf_w, buf_h, ix, fy_btn, half_w, btn_h, "Replace", body_sz,
                        true, is_hov(InspectorHit::ObjReplaceText), theme, rad,
                        f.footer_y, f.footer_y + f.footer_h as i32,
                    );
                } else {
                    draw_outline_button(
                        buffer, buf_w, buf_h, ix, fy_btn, half_w, btn_h, "Done (Esc)", hint_sz,
                        false, is_hov(InspectorHit::ObjDone), false, false, theme, rad,
                        f.footer_y, f.footer_y + f.footer_h as i32,
                    );
                }
                draw_outline_button(
                    buffer, buf_w, buf_h, ix + half_w as i32 + gap, fy_btn, rw, btn_h, "Delete", body_sz,
                    false, is_hov(InspectorHit::ObjDelete), true, !has_sel, theme, rad,
                    f.footer_y, f.footer_y + f.footer_h as i32,
                );
            }
        }
    }

    pub(super) fn hit_test_docubench_right_inspector(
        &self,
        mx: f64,
        my: f64,
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) -> Option<InspectorHit> {
        let f = self.compute_inspector_frame(buf_w, buf_h, top_bars_h, status_bar_h, sf)?;
        let ix = mx.round() as i32;
        let iy = my.round() as i32;
        if ix < f.panel_x
            || ix >= f.panel_x + f.panel_w as i32
            || iy < f.panel_y
            || iy >= f.panel_y + f.panel_h as i32
        {
            return None;
        }
        for b in f.hits.iter().rev() {
            if b.in_body && (iy < f.body_top || iy >= f.body_bot) {
                continue;
            }
            if b.contains(ix, iy) {
                return Some(b.hit);
            }
        }
        Some(InspectorHit::Inside)
    }

    pub(super) fn scroll_docubench_right_inspector(
        &mut self,
        dy: f64,
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) -> bool {
        let Some(f) = self.compute_inspector_frame(buf_w, buf_h, top_bars_h, status_bar_h, sf)
        else {
            return false;
        };
        let body_h = (f.body_bot - f.body_top).max(1) as f32;
        let max_s = (f.content_h as f32 - body_h).max(0.0);
        if max_s <= 0.5 {
            self.inspector_scroll_y = 0.0;
            return true;
        }
        self.inspector_scroll_y = (self.inspector_scroll_y - dy as f32).clamp(0.0, max_s);
        self.request_redraw();
        true
    }

    pub(super) fn execute_inspector_hit(&mut self, hit: InspectorHit) {
        match hit {
            InspectorHit::Close => self.close_inspector_panel(),
            InspectorHit::Inside => {
                self.blur_inspector_text_focus();
                self.request_redraw();
            }
            // === Export ===
            InspectorHit::ExportEngine(eng) => {
                if let InspectorPanel::Export(ref mut st) = self.inspector_panel {
                    st.engine = eng;
                    st.images.editing_range = false;
                }
                self.inspector_scroll_y = 0.0;
                self.request_redraw();
            }
            InspectorHit::ExcelMode(mode) => {
                if let InspectorPanel::Export(ref mut st) = self.inspector_panel {
                    st.excel_opts.mode = mode;
                    self.excel_export_opts = st.excel_opts;
                }
                self.request_redraw();
            }
            InspectorHit::ExcelLayout(lay) => {
                if let InspectorPanel::Export(ref mut st) = self.inspector_panel {
                    st.excel_opts.layout = lay;
                    self.excel_export_opts = st.excel_opts;
                }
                self.request_redraw();
            }
            InspectorHit::ExcelCommaDecimals => {
                if let InspectorPanel::Export(ref mut st) = self.inspector_panel {
                    st.excel_opts.normalize_comma_decimals = !st.excel_opts.normalize_comma_decimals;
                    self.excel_export_opts = st.excel_opts;
                }
                self.request_redraw();
            }
            InspectorHit::ImageFormat(fmt) => {
                if let InspectorPanel::Export(ref mut st) = self.inspector_panel {
                    st.images.format = fmt;
                    st.images.editing_range = false;
                }
                self.request_redraw();
            }
            InspectorHit::ImageDpi(dpi) => {
                if let InspectorPanel::Export(ref mut st) = self.inspector_panel {
                    st.images.dpi = dpi;
                    st.images.editing_range = false;
                }
                self.request_redraw();
            }
            InspectorHit::ImageScope(sc) => {
                if let InspectorPanel::Export(ref mut st) = self.inspector_panel {
                    st.images.scope = sc;
                    st.images.editing_range = sc == ExportImageScope::Custom;
                }
                self.request_redraw();
            }
            InspectorHit::ImageCustomRangeBox => {
                if let InspectorPanel::Export(ref mut st) = self.inspector_panel {
                    st.images.scope = ExportImageScope::Custom;
                    st.images.editing_range = true;
                }
                self.request_redraw();
            }
            InspectorHit::ExportRun => {
                let InspectorPanel::Export(ref st) = self.inspector_panel else {
                    return;
                };
                let eng = st.engine;
                match eng {
                    ExportEngine::Word => self.pending_dialog = Some(PendingDialog::ExportDocx),
                    ExportEngine::Markdown => self.pending_dialog = Some(PendingDialog::ExportMarkdown),
                    ExportEngine::LaTeX => self.pending_dialog = Some(PendingDialog::ExportLatex),
                    ExportEngine::Epub => self.pending_dialog = Some(PendingDialog::ExportEpub),
                    ExportEngine::Excel => {
                        if let InspectorPanel::Export(ref st) = self.inspector_panel {
                            self.excel_export_opts = st.excel_opts;
                        }
                        self.pending_dialog = Some(PendingDialog::ExportXlsx);
                    }
                    ExportEngine::Images => {
                        let valid = match &self.inspector_panel {
                            InspectorPanel::Export(st) => st
                                .images
                                .resolved_pages(self.view.current_page_index, self.total_pages())
                                .is_ok(),
                            _ => false,
                        };
                        if valid {
                            self.pending_dialog = Some(PendingDialog::ExportPagesAsImagesDir);
                        } else {
                            self.status_notice = Some("Enter a valid page range for image export".to_string());
                        }
                    }
                }
                self.request_redraw();
            }
            // === OCR ===
            InspectorHit::Ocr(oh) => self.execute_ocr_inspector_hit(oh),
            // === Optimize ===
            InspectorHit::OptPreset(p) => self.update_optimize_inspector(|st| {
                st.preset = match p {
                    0 => OptimizePreset::Smaller,
                    2 => OptimizePreset::Print,
                    _ => OptimizePreset::Balanced,
                };
            }),
            InspectorHit::OptColor(c) => self.update_optimize_inspector(|st| {
                st.mode = match c {
                    1 => ColorMode::Gray,
                    2 => ColorMode::BlackWhite,
                    _ => ColorMode::Color,
                };
            }),
            InspectorHit::OptScanMode(m) => self.update_optimize_inspector(|st| {
                st.scan_mode = match m {
                    1 => ScanOptimizeMode::BlackWhiteOnly,
                    2 => ScanOptimizeMode::Off,
                    _ => ScanOptimizeMode::AutoMrc,
                };
            }),
            InspectorHit::OptCycleGrain => self.update_optimize_inspector(|st| {
                st.grain_despeckle = (st.grain_despeckle + 1) % 4;
            }),
            InspectorHit::OptToggleFonts => self.update_optimize_inspector(|st| {
                st.strip_font_hinting = !st.strip_font_hinting;
            }),
            InspectorHit::OptToggleClean => self.update_optimize_inspector(|st| {
                st.clean_scans = !st.clean_scans;
            }),
            InspectorHit::OptTogglePreview => {
                let mut preview_args = None;
                let mut turn_off = false;
                if let InspectorPanel::Optimize(ref mut st) = self.inspector_panel {
                    st.previewing = !st.previewing;
                    if st.previewing {
                        preview_args = Some((
                            st.preset,
                            st.mode,
                            st.clean_scans,
                            st.scan_mode,
                            st.grain_despeckle,
                            st.strip_font_hinting,
                        ));
                    } else {
                        turn_off = true;
                    }
                }
                if let Some((pr, md, cs, sm, gd, sfh)) = preview_args {
                    self.render_optimize_preview_current_page(pr, md, cs, sm, gd, sfh);
                } else if turn_off {
                    self.invalidate_page_caches();
                }
                self.request_redraw();
            }
            InspectorHit::OptBatchFolder => self.open_batch_optimize_modal(),
            InspectorHit::OptRun => {
                let opts_and_prev = match &mut self.inspector_panel {
                    InspectorPanel::Optimize(st) => {
                        let was_prev = st.previewing;
                        st.previewing = false;
                        let mut opts = OptimizeOptions::preset(st.preset);
                        opts.mode = st.mode;
                        opts.clean_scans = st.clean_scans;
                        opts.scan_mode = st.scan_mode;
                        opts.grain_despeckle = st.grain_despeckle;
                        opts.strip_font_hinting = st.strip_font_hinting;
                        Some((opts, was_prev))
                    }
                    _ => None,
                };
                if let Some((opts, was_prev)) = opts_and_prev {
                    if was_prev {
                        self.invalidate_page_caches();
                    }
                    self.start_optimize_job(opts);
                }
            }
            InspectorHit::OptCancelJob => self.cancel_optimize_job(),
            // === ObjectEdit ===
            InspectorHit::ObjTextBox => {
                let has_text = self.object_editor.as_ref().is_some_and(|oe| {
                    oe.selected
                        .and_then(|p| oe.entries.get(p))
                        .is_some_and(|e| e.kind == PageObjKind::Text)
                });
                if has_text {
                    if let InspectorPanel::ObjectEdit(ref mut st) = self.inspector_panel {
                        st.editing_text = true;
                    }
                }
                self.request_redraw();
            }
            InspectorHit::ObjFont(idx) => {
                if let InspectorPanel::ObjectEdit(ref mut st) = self.inspector_panel {
                    st.font_idx = idx % 3;
                }
                self.request_redraw();
            }
            InspectorHit::ObjSizeDown => {
                if let InspectorPanel::ObjectEdit(ref mut st) = self.inspector_panel {
                    st.font_size_pt = (st.font_size_pt - 1.0).max(6.0);
                }
                self.request_redraw();
            }
            InspectorHit::ObjSizeUp => {
                if let InspectorPanel::ObjectEdit(ref mut st) = self.inspector_panel {
                    st.font_size_pt = (st.font_size_pt + 1.0).min(144.0);
                }
                self.request_redraw();
            }
            InspectorHit::ObjColor(idx) => {
                if let InspectorPanel::ObjectEdit(ref mut st) = self.inspector_panel {
                    st.color_idx = idx % OBJECT_TEXT_COLORS.len();
                }
                self.request_redraw();
            }
            InspectorHit::ObjCopy => {
                let _ = self.object_editor_copy_selected();
            }
            InspectorHit::ObjDuplicate => {
                let _ = self.object_editor_duplicate_selected();
                self.sync_object_edit_inspector_selection();
            }
            InspectorHit::ObjPaste => {
                let _ = self.object_editor_paste();
                self.sync_object_edit_inspector_selection();
            }
            InspectorHit::ObjBringFront => {
                let _ = self.object_editor_bring_to_front();
                self.sync_object_edit_inspector_selection();
            }
            InspectorHit::ObjAlign(ak) => {
                let _ = self.object_editor_align_selected(ak);
            }
            InspectorHit::ObjInsertImage => self.start_insert_image_mode(),
            InspectorHit::ObjReplaceText => self.apply_object_edit_inspector_text(),
            InspectorHit::ObjDelete => {
                let _ = self.object_editor_delete_selected();
                self.sync_object_edit_inspector_selection();
            }
            InspectorHit::ObjDone => self.close_inspector_panel(),
        }
    }

    fn update_optimize_inspector<F: FnOnce(&mut OptimizeInspectorState)>(&mut self, f: F) {
        let mut preview_args = None;
        if let InspectorPanel::Optimize(ref mut st) = self.inspector_panel {
            f(st);
            if st.previewing {
                preview_args = Some((
                    st.preset,
                    st.mode,
                    st.clean_scans,
                    st.scan_mode,
                    st.grain_despeckle,
                    st.strip_font_hinting,
                ));
            }
        }
        if let Some((pr, md, cs, sm, gd, sfh)) = preview_args {
            self.render_optimize_preview_current_page(pr, md, cs, sm, gd, sfh);
        }
        self.request_redraw();
    }

    fn execute_ocr_inspector_hit(&mut self, hit: OcrHit) {
        match hit {
            OcrHit::Close => {
                if self.ocr_job.is_none() {
                    self.close_inspector_panel();
                }
            }
            OcrHit::CancelJob => {
                if let Some(job) = self.ocr_job.take() {
                    job.request_cancel();
                    drop(job);
                    self.status_notice = Some("OCR cancelled".to_string());
                }
                self.request_redraw();
            }
            OcrHit::Mode(m) => {
                if let InspectorPanel::Ocr(ref mut st) = self.inspector_panel {
                    st.mode = m;
                    st.focus = OcrFieldFocus::None;
                }
                self.request_redraw();
            }
            OcrHit::RefreshSidecars => {
                if let InspectorPanel::Ocr(ref mut st) = self.inspector_panel {
                    st.sidecars = discover_ocr_sidecars();
                }
                self.request_redraw();
            }
            OcrHit::ToggleSetupGuide => {
                if let InspectorPanel::Ocr(ref mut st) = self.inspector_panel {
                    st.show_setup_guide = !st.show_setup_guide;
                    st.focus = OcrFieldFocus::None;
                }
                self.request_redraw();
            }
            OcrHit::OpenOcrFolder => match ensure_ocr_dirs() {
                Ok(dir) => {
                    let path_str = dir.to_string_lossy().to_string();
                    if let Err(e) = crate::ocr::open_local_folder(&dir) {
                        self.status_notice = Some(format!("ocr/ folder created at {path_str} ({e})"));
                    } else {
                        self.status_notice = Some(format!("Opened OCR folder: {path_str}"));
                    }
                    self.request_redraw();
                }
                Err(e) => {
                    self.status_notice = Some(format!("Could not create ocr/ folder: {e}"));
                    self.request_redraw();
                }
            },
            OcrHit::Scope(sc) => {
                if let InspectorPanel::Ocr(ref mut st) = self.inspector_panel {
                    st.scope = sc;
                    st.snip_region = None;
                    st.focus = if sc == OcrScope::Custom {
                        OcrFieldFocus::CustomRange
                    } else {
                        OcrFieldFocus::None
                    };
                }
                self.request_redraw();
            }
            OcrHit::StartSnip => self.start_ocr_snip_mode(),
            OcrHit::ClearSnip => {
                if let InspectorPanel::Ocr(ref mut st) = self.inspector_panel {
                    st.snip_region = None;
                }
                self.request_redraw();
            }
            OcrHit::CustomRangeBox => {
                if let InspectorPanel::Ocr(ref mut st) = self.inspector_panel {
                    st.scope = OcrScope::Custom;
                    st.snip_region = None;
                    st.focus = OcrFieldFocus::CustomRange;
                }
                self.request_redraw();
            }
            OcrHit::LanguageBox => {
                if let InspectorPanel::Ocr(ref mut st) = self.inspector_panel {
                    st.focus = OcrFieldFocus::Language;
                }
                self.request_redraw();
            }
            OcrHit::LangPreset(preset) => {
                let code = match preset {
                    OcrLangPreset::Eng => "eng",
                    OcrLangPreset::Ben => "ben",
                    OcrLangPreset::EngBen => "eng+ben",
                };
                if let InspectorPanel::Ocr(ref mut st) = self.inspector_panel {
                    st.lang_input = code.to_string();
                    st.focus = OcrFieldFocus::None;
                }
                self.request_redraw();
            }
            OcrHit::CycleDpi => {
                if let InspectorPanel::Ocr(ref mut st) = self.inspector_panel {
                    st.dpi = match st.dpi {
                        200 => 300,
                        300 => 400,
                        _ => 200,
                    };
                }
                self.request_redraw();
            }
            OcrHit::PdfOutput(po) => {
                if let InspectorPanel::Ocr(ref mut st) = self.inspector_panel {
                    st.pdf_output = po;
                }
                self.request_redraw();
            }
            OcrHit::MdOutput(dest) => {
                if let InspectorPanel::Ocr(ref mut st) = self.inspector_panel {
                    st.md_output = dest;
                }
                self.request_redraw();
            }
            OcrHit::RunNow => {
                let cloned = match &self.inspector_panel {
                    InspectorPanel::Ocr(st) => Some(st.clone()),
                    _ => None,
                };
                if let Some(st) = cloned {
                    self.start_ocr_job_from_state(st);
                }
                self.request_redraw();
            }
            OcrHit::InsideModal => {
                if let InspectorPanel::Ocr(ref mut st) = self.inspector_panel {
                    st.focus = OcrFieldFocus::None;
                }
                self.request_redraw();
            }
        }
    }

    fn apply_object_edit_inspector_text(&mut self) {
        let Some((page_idx, obj_idx, text, font_idx, font_size_pt, color_idx)) = (match &self.inspector_panel {
            InspectorPanel::ObjectEdit(st) => st.synced_key.map(|(p, o)| {
                (p, o, st.text_input.trim().to_string(), st.font_idx, st.font_size_pt, st.color_idx)
            }),
            _ => None,
        }) else {
            return;
        };
        if text.is_empty() {
            self.status_notice = Some("Text cannot be empty".to_string());
            self.request_redraw();
            return;
        }
        let font_name = object_text_font_pdf_name(font_idx);
        let color_rgb = object_text_color_rgb(color_idx);
        self.push_undo_snapshot();
        let res = self.doc.as_mut().map(|doc| {
            replace_text_object_styled(
                doc,
                page_idx,
                obj_idx,
                &text,
                font_name,
                Some(font_size_pt),
                Some(color_rgb),
            )
        });
        match res {
            Some(Ok(new_idx)) => {
                self.invalidate_page_caches();
                self.grid.thumbnail_cache.remove(&page_idx);
                self.refresh_object_editor_index();
                if let Some(ed) = self.object_editor.as_mut() {
                    ed.selected = ed.entries.iter().position(|e| e.index == new_idx);
                    ed.selected_extra.clear();
                }
                if let InspectorPanel::ObjectEdit(ref mut st) = self.inspector_panel {
                    st.synced_key = Some((page_idx, new_idx));
                    st.editing_text = false;
                }
                self.status_notice = Some(format!(
                    "Updated text object on Page {} ({} {:.0}pt; Cmd/Ctrl+Z to undo)",
                    page_idx + 1,
                    object_text_font_label(font_idx),
                    font_size_pt
                ));
            }
            Some(Err(e)) => {
                let _ = self.history.undo_stack.pop_back();
                self.status_notice = Some(format!("Edit text object error: {e}"));
            }
            None => {
                let _ = self.history.undo_stack.pop_back();
            }
        }
        self.update_title_bar();
        self.request_redraw();
    }

    /// Captures keyboard input ONLY when an inline text field inside the right inspector is focused.
    pub(super) fn handle_inspector_key(&mut self, key: &Key, text: Option<&str>) -> bool {
        if !self.is_inspector_text_focused() {
            return false;
        }
        match &self.inspector_panel {
            InspectorPanel::Export(_) => {
                match key {
                    Key::Named(NamedKey::Escape) => {
                        self.blur_inspector_text_focus();
                    }
                    Key::Named(NamedKey::Enter) => {
                        self.execute_inspector_hit(InspectorHit::ExportRun);
                    }
                    Key::Named(NamedKey::Backspace) => {
                        if let InspectorPanel::Export(ref mut st) = self.inspector_panel {
                            st.images.custom_range.pop();
                        }
                    }
                    Key::Named(NamedKey::Delete) => {
                        if let InspectorPanel::Export(ref mut st) = self.inspector_panel {
                            st.images.custom_range.clear();
                        }
                    }
                    Key::Character(c) if self.cmd_or_ctrl_pressed && c.eq_ignore_ascii_case("v") => {
                        if let Ok(clip) = Self::read_text_from_os_clipboard() {
                            if let InspectorPanel::Export(ref mut st) = self.inspector_panel {
                                for ch in clip.chars() {
                                    if ch.is_ascii_digit() || matches!(ch, '-' | ',' | ' ') {
                                        st.images.custom_range.push(ch);
                                    }
                                }
                            }
                        }
                    }
                    _ if !self.cmd_or_ctrl_pressed && !self.alt_pressed => {
                        if let (Some(t), InspectorPanel::Export(st)) = (text, &mut self.inspector_panel) {
                            for ch in t.chars() {
                                if ch.is_ascii_digit() || matches!(ch, '-' | ',' | ' ') {
                                    st.images.custom_range.push(ch);
                                }
                            }
                        }
                    }
                    _ => {}
                }
                self.request_redraw();
                true
            }
            InspectorPanel::Ocr(_) => {
                match key {
                    Key::Named(NamedKey::Escape) => {
                        self.blur_inspector_text_focus();
                    }
                    Key::Named(NamedKey::Enter) => {
                        self.execute_ocr_inspector_hit(OcrHit::RunNow);
                    }
                    Key::Named(NamedKey::Backspace) => {
                        if let InspectorPanel::Ocr(ref mut st) = self.inspector_panel {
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
                    }
                    _ if !self.cmd_or_ctrl_pressed && !self.alt_pressed => {
                        if let (Some(t), InspectorPanel::Ocr(st)) = (text, &mut self.inspector_panel) {
                            for ch in t.chars() {
                                if ch.is_control() {
                                    continue;
                                }
                                match st.focus {
                                    OcrFieldFocus::CustomRange => {
                                        if (ch.is_ascii_digit() || matches!(ch, ',' | '-' | ' '))
                                            && st.custom_range.len() < 48
                                        {
                                            st.custom_range.push(ch);
                                        }
                                    }
                                    OcrFieldFocus::Language => {
                                        if (ch.is_ascii_alphanumeric() || matches!(ch, '+' | '_' | '-'))
                                            && st.lang_input.len() < 48
                                        {
                                            st.lang_input.push(ch);
                                        }
                                    }
                                    OcrFieldFocus::None => {}
                                }
                            }
                        }
                    }
                    _ => {}
                }
                self.request_redraw();
                true
            }
            InspectorPanel::ObjectEdit(_) => {
                match key {
                    Key::Named(NamedKey::Escape) => {
                        self.blur_inspector_text_focus();
                    }
                    Key::Named(NamedKey::Enter) => {
                        self.apply_object_edit_inspector_text();
                    }
                    Key::Named(NamedKey::Backspace) => {
                        if let InspectorPanel::ObjectEdit(ref mut st) = self.inspector_panel {
                            st.text_input.pop();
                        }
                    }
                    Key::Character(c) if self.cmd_or_ctrl_pressed && c.eq_ignore_ascii_case("v") => {
                        if let Ok(clip) = Self::read_text_from_os_clipboard() {
                            if let InspectorPanel::ObjectEdit(ref mut st) = self.inspector_panel {
                                for ch in clip.chars() {
                                    if !ch.is_control() && st.text_input.chars().count() < 512 {
                                        st.text_input.push(ch);
                                    }
                                }
                            }
                        }
                    }
                    _ if !self.cmd_or_ctrl_pressed && !self.alt_pressed => {
                        if let (Some(t), InspectorPanel::ObjectEdit(st)) =
                            (text, &mut self.inspector_panel)
                        {
                            for ch in t.chars() {
                                if !ch.is_control() && st.text_input.chars().count() < 512 {
                                    st.text_input.push(ch);
                                }
                            }
                        }
                    }
                    _ => {}
                }
                self.request_redraw();
                true
            }
            InspectorPanel::Optimize(_) | InspectorPanel::None => false,
        }
    }

    /// Helper used by `docubench_row2.rs` to highlight active inspector triggers.
    pub(super) fn enter_edit_objects_from_row2(&mut self) {
        if self.doc.is_some() {
            if self.ui_skin.is_docubench() {
                self.pdf_mode = PdfWorkspaceMode::Edit;
            }
            self.enter_object_edit_mode();
            self.request_redraw();
        }
    }

    /// Clears `InputMode::OptimizePrompt` if somehow active when entering Docubench.
    pub(super) fn ensure_no_legacy_optimize_in_docubench(&mut self) {
        if self.ui_skin.is_docubench() && matches!(self.input_mode, InputMode::OptimizePrompt { .. }) {
            self.input_mode = InputMode::Normal;
        }
    }
}
