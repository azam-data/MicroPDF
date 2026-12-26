//! Docubench `280px` Right Contextual Inspector (PDF only) — Wave A (`Phase 4`):
//! - `Export` (6 engines: Word `.docx`, Excel `.xlsx`, Markdown `.md`, LaTeX `.tex`, Images `PNG/JPG`, EPUB `.epub`)
//! - `Ocr` (Portable Tesseract: Searchable PDF vs Extract Tables/Doc, Snip, Lang presets, DPI, live progress)
//! - `Optimize` (Smart MRC / Color / Scan Mode / Grain / Strip Fonts / Clean Scans / Live Preview / Batch CTA)
//! - `ObjectEdit` (Text replace + font/size/8 colors, Copy/Dup/Paste/Bring Front, Align L/C/R/T/M/B, Insert Image)
//!
//! Zero idle RAM: `inspector_panel` is `InspectorPanel::None` when closed and drops previous panel
//! state immediately on mutual-exclusion switch, tab switch, close, or skin switch.

use super::deskew::{parse_deskew_page_range, DeskewScope, DeskewTextFocus};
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
use super::stamp_manager_modal::{
    ensure_asset_subdirs, load_png_as_stamp_buffer, rasterize_text_stamp_rgba,
    resolve_portable_assets_root, StampBorderStyle, PRESET_STAMPS, STAMP_COLORS,
};
use super::state::{InputMode, MouseMode, PdfViewerApp, PdfWorkspaceMode, PendingDialog};
use super::theme::{DocKind, UiTheme};
use super::ui_draw::*;
use super::watermark_modal::{draw_rotated_text_preview, WatermarkFocus, WM_COLORS};
use crate::engine::{ImageExportFormat, PdfEngine, WatermarkConfig, WatermarkPlacement};
use crate::ocr::{discover_ocr_sidecars, ensure_ocr_dirs};
use crate::optimize::{ColorMode, OptimizeOptions, OptimizePreset, ScanOptimizeMode};
use crate::page_edit::{inspect_text_object, replace_text_object_styled, AlignKind, PageObjKind};
use std::path::PathBuf;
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

#[derive(Clone, Debug)]
pub(super) struct WatermarkInspectorState {
    pub(super) cfg: WatermarkConfig,
    pub(super) all_pages: bool,
    pub(super) custom_range: String,
    pub(super) focus: WatermarkFocus,
    pub(super) font_idx: usize,
    pub(super) status_msg: Option<String>,
}

impl WatermarkInspectorState {
    pub(super) fn new() -> Self {
        Self {
            cfg: WatermarkConfig::default(),
            all_pages: true,
            custom_range: String::new(),
            focus: WatermarkFocus::None,
            font_idx: 0,
            status_msg: None,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct StampsInspectorState {
    pub(super) saved_signatures: Vec<(String, PathBuf)>,
    pub(super) saved_stamps: Vec<(String, PathBuf)>,
    pub(super) stamp_color_idx: usize,
    pub(super) stamp_border: StampBorderStyle,
}

impl StampsInspectorState {
    pub(super) fn load() -> Self {
        let mut st = Self {
            saved_signatures: Vec::new(),
            saved_stamps: Vec::new(),
            stamp_color_idx: 0,
            stamp_border: StampBorderStyle::Boxed,
        };
        st.reload();
        st
    }

    pub(super) fn reload(&mut self) {
        self.saved_signatures.clear();
        self.saved_stamps.clear();
        let root = resolve_portable_assets_root();
        let (sigs_dir, stamps_dir) = ensure_asset_subdirs(&root);
        let read_sorted = |dir: &std::path::Path| -> Vec<(String, PathBuf)> {
            let mut out = Vec::new();
            if let Ok(rd) = std::fs::read_dir(dir) {
                let mut files: Vec<PathBuf> = rd
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| {
                        p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                            e.eq_ignore_ascii_case("png")
                                || e.eq_ignore_ascii_case("jpg")
                                || e.eq_ignore_ascii_case("jpeg")
                        })
                    })
                    .collect();
                files.sort();
                for p in files {
                    let name = p
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Asset")
                        .to_string();
                    out.push((name, p));
                }
            }
            out
        };
        self.saved_signatures = read_sorted(&sigs_dir);
        self.saved_stamps = read_sorted(&stamps_dir);
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub(super) enum SecurityFieldFocus {
    #[default]
    None,
    Password,
    Passphrase,
}

#[derive(Clone, Debug)]
pub(super) struct SecurityInspectorState {
    pub(super) password_input: String,
    pub(super) allow_print: bool,
    pub(super) allow_copy: bool,
    pub(super) allow_modify: bool,
    pub(super) p12_path: Option<PathBuf>,
    pub(super) passphrase_input: String,
    pub(super) focus: SecurityFieldFocus,
    pub(super) verify_summary: Option<String>,
}

impl Default for SecurityInspectorState {
    fn default() -> Self {
        Self {
            password_input: String::new(),
            allow_print: true,
            allow_copy: false,
            allow_modify: false,
            p12_path: None,
            passphrase_input: String::new(),
            focus: SecurityFieldFocus::None,
            verify_summary: None,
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
    Watermark(WatermarkInspectorState),
    Deskew,
    Stamps(StampsInspectorState),
    Security(SecurityInspectorState),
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
            Self::Watermark(_) => "Watermark (Live Preview)",
            Self::Deskew => "Deskew Page (Matrix)",
            Self::Stamps(_) => "Stamps & Signatures",
            Self::Security(_) => "Sign & Protect (AES-128)",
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
    // Watermark (Wave B)
    WmTextBox,
    WmFont(usize),
    WmSizeDown,
    WmSizeUp,
    WmOpacityDown,
    WmOpacityUp,
    WmOpacityPreset(u8),
    WmAnglePreset(i32),
    WmAngleDown,
    WmAngleUp,
    WmColor(usize),
    WmPlacement(u8),
    WmScopeAll,
    WmScopeCustom,
    WmRangeBox,
    WmReset,
    WmApply,
    // Deskew (Wave B)
    DeskewStep(i16),
    DeskewReset,
    DeskewAngleBox,
    DeskewToggleGrid,
    DeskewToggleGuideline,
    DeskewScopeCurrent,
    DeskewScopeRange,
    DeskewRangeBox,
    DeskewApply,
    // Stamps (Wave B)
    StampPreset(usize),
    StampColor(usize),
    StampBorder(StampBorderStyle),
    StampPlaceSavedSig(usize),
    StampPlaceSavedStamp(usize),
    StampOpenPadModal,
    StampRefresh,
    StampCancelPlace,
    // Security (Wave B)
    SecPasswordBox,
    SecTogglePrint,
    SecToggleCopy,
    SecToggleModify,
    SecEncryptSave,
    SecPickP12,
    SecPassphraseBox,
    SecSignSave,
    SecVerifySigs,
    SecToggleIncremental,
    SecFlattenUnlock,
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
            InspectorPanel::Watermark(st) => st.focus != WatermarkFocus::None,
            InspectorPanel::Deskew => self
                .deskew_bar
                .as_ref()
                .is_some_and(|d| d.focus != DeskewTextFocus::None),
            InspectorPanel::Security(st) => st.focus != SecurityFieldFocus::None,
            InspectorPanel::Optimize(_) | InspectorPanel::Stamps(_) | InspectorPanel::None => false,
        }
    }

    pub(super) fn blur_inspector_text_focus(&mut self) {
        match &mut self.inspector_panel {
            InspectorPanel::Export(st) => st.images.editing_range = false,
            InspectorPanel::Ocr(st) => st.focus = OcrFieldFocus::None,
            InspectorPanel::ObjectEdit(st) => st.editing_text = false,
            InspectorPanel::Watermark(st) => st.focus = WatermarkFocus::None,
            InspectorPanel::Deskew => {
                if let Some(ref mut d) = self.deskew_bar {
                    d.focus = DeskewTextFocus::None;
                    d.angle_input = format!("{:.1}", d.angle_deg);
                }
            }
            InspectorPanel::Security(st) => st.focus = SecurityFieldFocus::None,
            InspectorPanel::Optimize(_) | InspectorPanel::Stamps(_) | InspectorPanel::None => {}
        }
    }

    /// Closes the right inspector and immediately drops all panel state (0 B idle RAM).
    pub(super) fn close_inspector_panel(&mut self) {
        let was_open = self.inspector_panel.is_open();
        let was_object_edit = matches!(self.inspector_panel, InspectorPanel::ObjectEdit(_));
        let was_deskew = matches!(self.inspector_panel, InspectorPanel::Deskew);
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
        if was_deskew {
            self.deskew_bar = None;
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
        let incoming_is_deskew = matches!(panel, InspectorPanel::Deskew);
        let outgoing_was_deskew = matches!(self.inspector_panel, InspectorPanel::Deskew);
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
        if outgoing_was_deskew && !incoming_is_deskew {
            self.deskew_bar = None;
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
            InspectorPanel::Watermark(st) => {
                // Watermark Text
                y += lbl_h + (3.0 * s).round() as i32;
                hits.push(InspBox {
                    x: ix,
                    y,
                    w: iw,
                    h: btn_h,
                    hit: InspectorHit::WmTextBox,
                    in_body: true,
                });
                y += btn_h as i32 + (9.0 * s).round() as i32;

                // Font Family (3 pills)
                y += lbl_h + (3.0 * s).round() as i32;
                let fw = (iw.saturating_sub((gap * 2) as u32)) / 3;
                for i in 0..3 {
                    hits.push(InspBox {
                        x: ix + (i as i32) * (fw as i32 + gap),
                        y,
                        w: if i == 2 { iw.saturating_sub((fw + gap as u32) * 2) } else { fw },
                        h: sm_h,
                        hit: InspectorHit::WmFont(i),
                        in_body: true,
                    });
                }
                y += sm_h as i32 + (9.0 * s).round() as i32;

                // Font Size stepper
                let step_sz = (24.0 * s).round() as u32;
                let val_w = (46.0 * s).round() as u32;
                let plus_x = ix + iw as i32 - step_sz as i32;
                let minus_x = plus_x - val_w as i32 - step_sz as i32;
                hits.push(InspBox { x: minus_x, y, w: step_sz, h: sm_h, hit: InspectorHit::WmSizeDown, in_body: true });
                hits.push(InspBox { x: plus_x, y, w: step_sz, h: sm_h, hit: InspectorHit::WmSizeUp, in_body: true });
                y += sm_h as i32 + (8.0 * s).round() as i32;

                // Opacity stepper + 3 presets
                hits.push(InspBox { x: minus_x, y, w: step_sz, h: sm_h, hit: InspectorHit::WmOpacityDown, in_body: true });
                hits.push(InspBox { x: plus_x, y, w: step_sz, h: sm_h, hit: InspectorHit::WmOpacityUp, in_body: true });
                y += sm_h as i32 + (4.0 * s).round() as i32;
                for (i, pct) in [15u8, 30, 50].iter().enumerate() {
                    hits.push(InspBox {
                        x: ix + (i as i32) * (fw as i32 + gap),
                        y,
                        w: if i == 2 { iw.saturating_sub((fw + gap as u32) * 2) } else { fw },
                        h: sm_h,
                        hit: InspectorHit::WmOpacityPreset(*pct),
                        in_body: true,
                    });
                }
                y += sm_h as i32 + (9.0 * s).round() as i32;

                // Rotation stepper + 3 presets
                hits.push(InspBox { x: minus_x, y, w: step_sz, h: sm_h, hit: InspectorHit::WmAngleDown, in_body: true });
                hits.push(InspBox { x: plus_x, y, w: step_sz, h: sm_h, hit: InspectorHit::WmAngleUp, in_body: true });
                y += sm_h as i32 + (4.0 * s).round() as i32;
                for (i, deg) in [-45i32, 0, 45].iter().enumerate() {
                    hits.push(InspBox {
                        x: ix + (i as i32) * (fw as i32 + gap),
                        y,
                        w: if i == 2 { iw.saturating_sub((fw + gap as u32) * 2) } else { fw },
                        h: sm_h,
                        hit: InspectorHit::WmAnglePreset(*deg),
                        in_body: true,
                    });
                }
                y += sm_h as i32 + (9.0 * s).round() as i32;

                // 6 Color swatches
                y += lbl_h + (3.0 * s).round() as i32;
                let sw_gap = (4.0 * s).round() as i32;
                let sw_w = (iw.saturating_sub((sw_gap * 5) as u32)) / 6;
                let sw_h = (20.0 * s).round() as u32;
                for i in 0..WM_COLORS.len() {
                    hits.push(InspBox {
                        x: ix + (i as i32) * (sw_w as i32 + sw_gap),
                        y,
                        w: if i == 5 { iw.saturating_sub((sw_w + sw_gap as u32) * 5) } else { sw_w },
                        h: sw_h,
                        hit: InspectorHit::WmColor(i),
                        in_body: true,
                    });
                }
                y += sw_h as i32 + (9.0 * s).round() as i32;

                // Placement (3 pills)
                y += lbl_h + (3.0 * s).round() as i32;
                for i in 0..3u8 {
                    hits.push(InspBox {
                        x: ix + (i as i32) * (fw as i32 + gap),
                        y,
                        w: if i == 2 { iw.saturating_sub((fw + gap as u32) * 2) } else { fw },
                        h: sm_h,
                        hit: InspectorHit::WmPlacement(i),
                        in_body: true,
                    });
                }
                y += sm_h as i32 + (9.0 * s).round() as i32;

                // Page Scope (2 pills)
                y += lbl_h + (3.0 * s).round() as i32;
                let hw = (iw.saturating_sub(gap as u32)) / 2;
                let rw = iw.saturating_sub(hw + gap as u32);
                hits.push(InspBox { x: ix, y, w: hw, h: sm_h, hit: InspectorHit::WmScopeAll, in_body: true });
                hits.push(InspBox { x: ix + hw as i32 + gap, y, w: rw, h: sm_h, hit: InspectorHit::WmScopeCustom, in_body: true });
                y += sm_h as i32 + (6.0 * s).round() as i32;

                if !st.all_pages {
                    hits.push(InspBox { x: ix, y, w: iw, h: btn_h, hit: InspectorHit::WmRangeBox, in_body: true });
                    y += btn_h as i32 + (6.0 * s).round() as i32;
                }
                if st.status_msg.is_some() {
                    y += (34.0 * s).round() as i32 + (6.0 * s).round() as i32;
                }

                // Footer: Reset | Apply
                hits.push(InspBox { x: ix, y: fy_btn, w: hw, h: btn_h, hit: InspectorHit::WmReset, in_body: false });
                hits.push(InspBox { x: ix + hw as i32 + gap, y: fy_btn, w: rw, h: btn_h, hit: InspectorHit::WmApply, in_body: false });
            }
            InspectorPanel::Deskew => {
                // Angle readout card
                let card_h = (44.0 * s).round() as u32;
                hits.push(InspBox { x: ix, y, w: iw, h: card_h, hit: InspectorHit::DeskewAngleBox, in_body: true });
                y += card_h as i32 + (8.0 * s).round() as i32;

                // Fine / coarse step row
                let q_w = (iw.saturating_sub((gap * 3) as u32)) / 4;
                for (i, tenths) in [-10i16, -1, 1, 10].iter().enumerate() {
                    hits.push(InspBox {
                        x: ix + (i as i32) * (q_w as i32 + gap),
                        y,
                        w: if i == 3 { iw.saturating_sub((q_w + gap as u32) * 3) } else { q_w },
                        h: sm_h,
                        hit: InspectorHit::DeskewStep(*tenths),
                        in_body: true,
                    });
                }
                y += sm_h as i32 + (8.0 * s).round() as i32;

                // Angle gauge
                y += (18.0 * s).round() as i32 + (10.0 * s).round() as i32;

                // Grid & Guideline checkboxes + hint
                let cb_h = (22.0 * s).round() as u32;
                hits.push(InspBox { x: ix, y, w: iw, h: cb_h, hit: InspectorHit::DeskewToggleGrid, in_body: true });
                y += cb_h as i32 + (4.0 * s).round() as i32;
                hits.push(InspBox { x: ix, y, w: iw, h: cb_h, hit: InspectorHit::DeskewToggleGuideline, in_body: true });
                y += cb_h as i32 + (2.0 * s).round() as i32;
                y += (28.0 * s).round() as i32 + (8.0 * s).round() as i32 + (10.0 * s).round() as i32;

                // Page Scope
                y += lbl_h + (3.0 * s).round() as i32;
                let hw = (iw.saturating_sub(gap as u32)) / 2;
                let rw = iw.saturating_sub(hw + gap as u32);
                hits.push(InspBox { x: ix, y, w: hw, h: sm_h, hit: InspectorHit::DeskewScopeCurrent, in_body: true });
                hits.push(InspBox { x: ix + hw as i32 + gap, y, w: rw, h: sm_h, hit: InspectorHit::DeskewScopeRange, in_body: true });
                y += sm_h as i32 + (6.0 * s).round() as i32;

                if self.deskew_bar.as_ref().is_some_and(|d| d.scope == DeskewScope::PageRange) {
                    hits.push(InspBox { x: ix, y, w: iw, h: btn_h, hit: InspectorHit::DeskewRangeBox, in_body: true });
                    y += btn_h as i32 + (6.0 * s).round() as i32;
                }

                // Footer: Reset | Apply Deskew
                hits.push(InspBox { x: ix, y: fy_btn, w: hw, h: btn_h, hit: InspectorHit::DeskewReset, in_body: false });
                hits.push(InspBox { x: ix + hw as i32 + gap, y: fy_btn, w: rw, h: btn_h, hit: InspectorHit::DeskewApply, in_body: false });
            }
            InspectorPanel::Stamps(st) => {
                // Preset Stamps (2-col grid)
                y += lbl_h + (3.0 * s).round() as i32;
                let hw = (iw.saturating_sub(gap as u32)) / 2;
                let rw = iw.saturating_sub(hw + gap as u32);
                for i in 0..PRESET_STAMPS.len() {
                    let col = (i % 2) as i32;
                    let row = (i / 2) as i32;
                    hits.push(InspBox {
                        x: ix + col * (hw as i32 + gap),
                        y: y + row * (sm_h as i32 + gap),
                        w: if col == 1 { rw } else { hw },
                        h: sm_h,
                        hit: InspectorHit::StampPreset(i),
                        in_body: true,
                    });
                }
                let preset_rows = PRESET_STAMPS.len().div_ceil(2) as i32;
                y += preset_rows * (sm_h as i32 + gap) + (4.0 * s).round() as i32;

                // 5 stamp colors
                y += lbl_h + (3.0 * s).round() as i32;
                let sw_gap = (4.0 * s).round() as i32;
                let sw_w = (iw.saturating_sub((sw_gap * 4) as u32)) / 5;
                let sw_h = (20.0 * s).round() as u32;
                for i in 0..STAMP_COLORS.len() {
                    hits.push(InspBox {
                        x: ix + (i as i32) * (sw_w as i32 + sw_gap),
                        y,
                        w: if i == 4 { iw.saturating_sub((sw_w + sw_gap as u32) * 4) } else { sw_w },
                        h: sw_h,
                        hit: InspectorHit::StampColor(i),
                        in_body: true,
                    });
                }
                y += sw_h as i32 + (8.0 * s).round() as i32;

                // Border Style
                y += lbl_h + (3.0 * s).round() as i32;
                let fw = (iw.saturating_sub((gap * 2) as u32)) / 3;
                for (i, bs) in [StampBorderStyle::Boxed, StampBorderStyle::Double, StampBorderStyle::Plain].iter().enumerate() {
                    hits.push(InspBox {
                        x: ix + (i as i32) * (fw as i32 + gap),
                        y,
                        w: if i == 2 { iw.saturating_sub((fw + gap as u32) * 2) } else { fw },
                        h: sm_h,
                        hit: InspectorHit::StampBorder(*bs),
                        in_body: true,
                    });
                }
                y += sm_h as i32 + (10.0 * s).round() as i32 + (8.0 * s).round() as i32;

                // Saved Signatures
                y += lbl_h + (3.0 * s).round() as i32;
                if st.saved_signatures.is_empty() {
                    y += (22.0 * s).round() as i32 + (6.0 * s).round() as i32;
                } else {
                    for i in 0..st.saved_signatures.len() {
                        hits.push(InspBox { x: ix, y, w: iw, h: sm_h, hit: InspectorHit::StampPlaceSavedSig(i), in_body: true });
                        y += sm_h as i32 + (4.0 * s).round() as i32;
                    }
                    y += (4.0 * s).round() as i32;
                }

                // Saved Stamps (if any)
                if !st.saved_stamps.is_empty() {
                    y += lbl_h + (3.0 * s).round() as i32;
                    for i in 0..st.saved_stamps.len() {
                        hits.push(InspBox { x: ix, y, w: iw, h: sm_h, hit: InspectorHit::StampPlaceSavedStamp(i), in_body: true });
                        y += sm_h as i32 + (4.0 * s).round() as i32;
                    }
                    y += (4.0 * s).round() as i32;
                }

                // Open full-size centered Signature Drawing Pad modal
                hits.push(InspBox { x: ix, y, w: iw, h: btn_h, hit: InspectorHit::StampOpenPadModal, in_body: true });
                y += btn_h as i32 + (6.0 * s).round() as i32;

                // Footer: Cancel Placement (when armed) | Refresh Library
                hits.push(InspBox {
                    x: ix,
                    y: fy_btn,
                    w: iw,
                    h: btn_h,
                    hit: if self.mouse_mode == MouseMode::StampImage {
                        InspectorHit::StampCancelPlace
                    } else {
                        InspectorHit::StampRefresh
                    },
                    in_body: false,
                });
            }
            InspectorPanel::Security(st) => {
                // AES-128 Encryption
                y += lbl_h + (3.0 * s).round() as i32;
                hits.push(InspBox { x: ix, y, w: iw, h: btn_h, hit: InspectorHit::SecPasswordBox, in_body: true });
                y += btn_h as i32 + (7.0 * s).round() as i32;

                let cb_h = (22.0 * s).round() as u32;
                hits.push(InspBox { x: ix, y, w: iw, h: cb_h, hit: InspectorHit::SecTogglePrint, in_body: true });
                y += cb_h as i32 + (2.0 * s).round() as i32;
                hits.push(InspBox { x: ix, y, w: iw, h: cb_h, hit: InspectorHit::SecToggleCopy, in_body: true });
                y += cb_h as i32 + (2.0 * s).round() as i32;
                hits.push(InspBox { x: ix, y, w: iw, h: cb_h, hit: InspectorHit::SecToggleModify, in_body: true });
                y += cb_h as i32 + (6.0 * s).round() as i32;

                hits.push(InspBox { x: ix, y, w: iw, h: btn_h, hit: InspectorHit::SecEncryptSave, in_body: true });
                y += btn_h as i32 + (10.0 * s).round() as i32 + (8.0 * s).round() as i32;

                // PKCS#12 Digital Signature
                y += lbl_h + (3.0 * s).round() as i32;
                hits.push(InspBox { x: ix, y, w: iw, h: btn_h, hit: InspectorHit::SecPickP12, in_body: true });
                y += btn_h as i32 + (6.0 * s).round() as i32;
                hits.push(InspBox { x: ix, y, w: iw, h: btn_h, hit: InspectorHit::SecPassphraseBox, in_body: true });
                y += btn_h as i32 + (6.0 * s).round() as i32;
                hits.push(InspBox { x: ix, y, w: iw, h: btn_h, hit: InspectorHit::SecSignSave, in_body: true });
                y += btn_h as i32 + (10.0 * s).round() as i32 + (8.0 * s).round() as i32;

                // Verification & Save Mode
                y += lbl_h + (3.0 * s).round() as i32;
                hits.push(InspBox { x: ix, y, w: iw, h: sm_h, hit: InspectorHit::SecVerifySigs, in_body: true });
                y += sm_h as i32 + (6.0 * s).round() as i32;
                if st.verify_summary.is_some() {
                    y += (44.0 * s).round() as i32 + (6.0 * s).round() as i32;
                }
                hits.push(InspBox { x: ix, y, w: iw, h: cb_h, hit: InspectorHit::SecToggleIncremental, in_body: true });
                y += cb_h as i32 + (8.0 * s).round() as i32;
                hits.push(InspBox { x: ix, y, w: iw, h: btn_h, hit: InspectorHit::SecFlattenUnlock, in_body: true });
                y += btn_h as i32 + (6.0 * s).round() as i32;

                // Footer: Protect PDF (AES-128)...
                hits.push(InspBox { x: ix, y: fy_btn, w: iw, h: btn_h, hit: InspectorHit::SecEncryptSave, in_body: false });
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
            InspectorPanel::Watermark(st) => {
                // Watermark Text
                if y + lbl_h > ct && y < cb {
                    draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, "Watermark Text", sec_sz, theme.text_primary, true);
                }
                y += lbl_h + (3.0 * s).round() as i32;
                if y + btn_h as i32 > ct && y < cb {
                    let focused = st.focus == WatermarkFocus::Text;
                    fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, btn_h, rad, theme.surface_bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, btn_h, rad, if focused { theme.accent } else { theme.border_subtle });
                    let disp = if focused {
                        format!("{}|", st.cfg.text)
                    } else if st.cfg.text.is_empty() {
                        "CONFIDENTIAL".to_string()
                    } else {
                        st.cfg.text.clone()
                    };
                    let fg = if st.cfg.text.is_empty() && !focused { theme.text_muted } else { theme.text_primary };
                    draw_text_vcenter(buffer, buf_w, buf_h, ix + 7, y, btn_h, ix + iw as i32 - 6, &disp, body_sz, fg, false);
                }
                y += btn_h as i32 + (9.0 * s).round() as i32;

                // Font Family
                if y + lbl_h > ct && y < cb {
                    draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, "Font Family", sec_sz, theme.text_primary, true);
                }
                y += lbl_h + (3.0 * s).round() as i32;
                let fw = (iw.saturating_sub((gap * 2) as u32)) / 3;
                for (i, lbl) in ["Helvetica", "Times", "Courier"].iter().enumerate() {
                    let w = if i == 2 { iw.saturating_sub((fw + gap as u32) * 2) } else { fw };
                    draw_seg_button(
                        buffer, buf_w, buf_h, ix + (i as i32) * (fw as i32 + gap), y, w, sm_h,
                        lbl, hint_sz, st.font_idx == i, is_hov(InspectorHit::WmFont(i)), theme, rad, ct, cb,
                    );
                }
                y += sm_h as i32 + (9.0 * s).round() as i32;

                // Font Size stepper
                let step_sz = (24.0 * s).round() as u32;
                let val_w = (46.0 * s).round() as u32;
                let plus_x = ix + iw as i32 - step_sz as i32;
                let minus_x = plus_x - val_w as i32 - step_sz as i32;
                if y + sm_h as i32 > ct && y < cb {
                    draw_text_vcenter(buffer, buf_w, buf_h, ix, y, sm_h, minus_x - 4, "Font Size", sec_sz, theme.text_primary, true);
                    draw_outline_button(buffer, buf_w, buf_h, minus_x, y, step_sz, sm_h, "-", body_sz, false, is_hov(InspectorHit::WmSizeDown), false, false, theme, 4.0 * s, ct, cb);
                    let lbl = format!("{:.0} pt", st.cfg.font_size);
                    let tw = measure_text(&lbl, hint_sz, false);
                    draw_text_vcenter(buffer, buf_w, buf_h, minus_x + step_sz as i32 + ((val_w as f32 - tw) * 0.5).max(0.0).round() as i32, y, sm_h, plus_x, &lbl, hint_sz, theme.text_primary, false);
                    draw_outline_button(buffer, buf_w, buf_h, plus_x, y, step_sz, sm_h, "+", body_sz, false, is_hov(InspectorHit::WmSizeUp), false, false, theme, 4.0 * s, ct, cb);
                }
                y += sm_h as i32 + (8.0 * s).round() as i32;

                // Opacity stepper + presets
                if y + sm_h as i32 > ct && y < cb {
                    draw_text_vcenter(buffer, buf_w, buf_h, ix, y, sm_h, minus_x - 4, "Opacity", sec_sz, theme.text_primary, true);
                    draw_outline_button(buffer, buf_w, buf_h, minus_x, y, step_sz, sm_h, "-", body_sz, false, is_hov(InspectorHit::WmOpacityDown), false, false, theme, 4.0 * s, ct, cb);
                    let lbl = format!("{}%", st.cfg.opacity_pct);
                    let tw = measure_text(&lbl, hint_sz, false);
                    draw_text_vcenter(buffer, buf_w, buf_h, minus_x + step_sz as i32 + ((val_w as f32 - tw) * 0.5).max(0.0).round() as i32, y, sm_h, plus_x, &lbl, hint_sz, theme.text_primary, false);
                    draw_outline_button(buffer, buf_w, buf_h, plus_x, y, step_sz, sm_h, "+", body_sz, false, is_hov(InspectorHit::WmOpacityUp), false, false, theme, 4.0 * s, ct, cb);
                }
                y += sm_h as i32 + (4.0 * s).round() as i32;
                for (i, (pct, lbl)) in [(15u8, "15%"), (30u8, "30%"), (50u8, "50%")].iter().enumerate() {
                    let w = if i == 2 { iw.saturating_sub((fw + gap as u32) * 2) } else { fw };
                    draw_outline_button(
                        buffer, buf_w, buf_h, ix + (i as i32) * (fw as i32 + gap), y, w, sm_h,
                        lbl, hint_sz, st.cfg.opacity_pct == *pct, is_hov(InspectorHit::WmOpacityPreset(*pct)),
                        false, false, theme, 4.0 * s, ct, cb,
                    );
                }
                y += sm_h as i32 + (9.0 * s).round() as i32;

                // Rotation stepper + presets
                if y + sm_h as i32 > ct && y < cb {
                    draw_text_vcenter(buffer, buf_w, buf_h, ix, y, sm_h, minus_x - 4, "Rotation", sec_sz, theme.text_primary, true);
                    draw_outline_button(buffer, buf_w, buf_h, minus_x, y, step_sz, sm_h, "-", body_sz, false, is_hov(InspectorHit::WmAngleDown), false, false, theme, 4.0 * s, ct, cb);
                    let lbl = format!("{:.0}°", st.cfg.rotation_deg);
                    let tw = measure_text(&lbl, hint_sz, false);
                    draw_text_vcenter(buffer, buf_w, buf_h, minus_x + step_sz as i32 + ((val_w as f32 - tw) * 0.5).max(0.0).round() as i32, y, sm_h, plus_x, &lbl, hint_sz, theme.text_primary, false);
                    draw_outline_button(buffer, buf_w, buf_h, plus_x, y, step_sz, sm_h, "+", body_sz, false, is_hov(InspectorHit::WmAngleUp), false, false, theme, 4.0 * s, ct, cb);
                }
                y += sm_h as i32 + (4.0 * s).round() as i32;
                for (i, (deg, lbl)) in [(-45i32, "-45°"), (0i32, "0°"), (45i32, "45°")].iter().enumerate() {
                    let w = if i == 2 { iw.saturating_sub((fw + gap as u32) * 2) } else { fw };
                    draw_outline_button(
                        buffer, buf_w, buf_h, ix + (i as i32) * (fw as i32 + gap), y, w, sm_h,
                        lbl, hint_sz, (st.cfg.rotation_deg - *deg as f32).abs() < 0.5,
                        is_hov(InspectorHit::WmAnglePreset(*deg)), false, false, theme, 4.0 * s, ct, cb,
                    );
                }
                y += sm_h as i32 + (9.0 * s).round() as i32;

                // 6 color swatches
                if y + lbl_h > ct && y < cb {
                    draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, "Color", sec_sz, theme.text_primary, true);
                }
                y += lbl_h + (3.0 * s).round() as i32;
                let sw_gap = (4.0 * s).round() as i32;
                let sw_w = (iw.saturating_sub((sw_gap * 5) as u32)) / 6;
                let sw_h = (20.0 * s).round() as u32;
                if y + sw_h as i32 > ct && y < cb {
                    for (i, &(_, (r, g, b))) in WM_COLORS.iter().enumerate() {
                        let col_rgb = ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);
                        let sx = ix + (i as i32) * (sw_w as i32 + sw_gap);
                        let w = if i == 5 { iw.saturating_sub((sw_w + sw_gap as u32) * 5) } else { sw_w };
                        fill_rounded_rect(buffer, buf_w, buf_h, sx, y, w, sw_h, 3.0 * s, col_rgb);
                        let bcol = if st.cfg.color_rgb == (r, g, b) { theme.accent } else { theme.border_subtle };
                        stroke_rounded_rect(buffer, buf_w, buf_h, sx, y, w, sw_h, 3.0 * s, bcol);
                    }
                }
                y += sw_h as i32 + (9.0 * s).round() as i32;

                // Placement
                if y + lbl_h > ct && y < cb {
                    draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, "Placement", sec_sz, theme.text_primary, true);
                }
                y += lbl_h + (3.0 * s).round() as i32;
                let p_idx = match st.cfg.placement {
                    WatermarkPlacement::Centered => 0u8,
                    WatermarkPlacement::Tiled { .. } => 1,
                    WatermarkPlacement::Custom { .. } => 2,
                };
                for (i, lbl) in ["Centered", "Tiled", "Custom"].iter().enumerate() {
                    let w = if i == 2 { iw.saturating_sub((fw + gap as u32) * 2) } else { fw };
                    draw_seg_button(
                        buffer, buf_w, buf_h, ix + (i as i32) * (fw as i32 + gap), y, w, sm_h,
                        lbl, hint_sz, p_idx == i as u8, is_hov(InspectorHit::WmPlacement(i as u8)),
                        theme, rad, ct, cb,
                    );
                }
                y += sm_h as i32 + (9.0 * s).round() as i32;

                // Page Scope
                if y + lbl_h > ct && y < cb {
                    draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, "Page Scope", sec_sz, theme.text_primary, true);
                }
                y += lbl_h + (3.0 * s).round() as i32;
                let hw = (iw.saturating_sub(gap as u32)) / 2;
                let rw = iw.saturating_sub(hw + gap as u32);
                draw_seg_button(buffer, buf_w, buf_h, ix, y, hw, sm_h, "All Pages", hint_sz, st.all_pages, is_hov(InspectorHit::WmScopeAll), theme, rad, ct, cb);
                draw_seg_button(buffer, buf_w, buf_h, ix + hw as i32 + gap, y, rw, sm_h, "Range", hint_sz, !st.all_pages, is_hov(InspectorHit::WmScopeCustom), theme, rad, ct, cb);
                y += sm_h as i32 + (6.0 * s).round() as i32;

                if !st.all_pages {
                    if y + btn_h as i32 > ct && y < cb {
                        let focused = st.focus == WatermarkFocus::CustomRange;
                        fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, btn_h, rad, theme.surface_bg);
                        stroke_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, btn_h, rad, if focused { theme.accent } else { theme.border_subtle });
                        let disp = if focused {
                            format!("{}|", st.custom_range)
                        } else if st.custom_range.is_empty() {
                            "e.g. 1-3, 5".to_string()
                        } else {
                            st.custom_range.clone()
                        };
                        let fg = if st.custom_range.is_empty() && !focused { theme.text_muted } else { theme.text_primary };
                        draw_text_vcenter(buffer, buf_w, buf_h, ix + 7, y, btn_h, ix + iw as i32 - 6, &disp, body_sz, fg, false);
                    }
                    y += btn_h as i32 + (6.0 * s).round() as i32;
                }

                if let Some(ref msg) = st.status_msg {
                    let msg_h = (34.0 * s).round() as u32;
                    if y + msg_h as i32 > ct && y < cb {
                        fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, msg_h, rad, theme.danger_soft_bg);
                        stroke_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, msg_h, rad, theme.danger);
                        let lines = wrap_lines(msg, iw as f32 - 14.0 * s, hint_sz, false, 2);
                        for (li, ln) in lines.iter().enumerate() {
                            draw_text_clipped(buffer, buf_w, buf_h, ix + 7, y + 4 + (li as i32) * (13.0 * s).round() as i32, ix + iw as i32 - 6, ln, hint_sz, theme.danger, false);
                        }
                    }
                }
            }
            InspectorPanel::Deskew => {
                let (angle_deg, angle_input, scope, range_input, focus, show_grid, draw_guideline) =
                    match self.deskew_bar.as_ref() {
                        Some(d) => (
                            d.angle_deg,
                            d.angle_input.as_str(),
                            d.scope,
                            d.range_input.as_str(),
                            d.focus,
                            d.show_grid,
                            d.draw_guideline,
                        ),
                        None => (0.0, "0.0", DeskewScope::CurrentPage, "", DeskewTextFocus::None, true, false),
                    };

                // Angle readout card
                let card_h = (44.0 * s).round() as u32;
                if y + card_h as i32 > ct && y < cb {
                    let focused = focus == DeskewTextFocus::Angle;
                    fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, card_h, rad, theme.surface_bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, card_h, rad, if focused { theme.accent } else { theme.border_subtle });
                    draw_text_clipped(buffer, buf_w, buf_h, ix + 8, y + 5, ix + iw as i32 - 6, "Rotation Angle (click to type)", hint_sz, theme.text_muted, false);
                    let val_str = if focused {
                        format!("{angle_input}°|")
                    } else {
                        format!("Angle: {:+.1}°", angle_deg)
                    };
                    draw_text_clipped(buffer, buf_w, buf_h, ix + 8, y + 22, ix + iw as i32 - 6, &val_str, title_sz, theme.accent, true);
                }
                y += card_h as i32 + (8.0 * s).round() as i32;

                // Fine / coarse step row
                let q_w = (iw.saturating_sub((gap * 3) as u32)) / 4;
                for (i, (tenths, lbl)) in [(-10i16, "-1°"), (-1, "-0.1°"), (1, "+0.1°"), (10, "+1°")].iter().enumerate() {
                    let w = if i == 3 { iw.saturating_sub((q_w + gap as u32) * 3) } else { q_w };
                    draw_outline_button(
                        buffer, buf_w, buf_h, ix + (i as i32) * (q_w as i32 + gap), y, w, sm_h,
                        lbl, hint_sz, false, is_hov(InspectorHit::DeskewStep(*tenths)), false, false,
                        theme, 4.0 * s, ct, cb,
                    );
                }
                y += sm_h as i32 + (8.0 * s).round() as i32;

                // Visual angle gauge (-15..+15)
                let gauge_h = (18.0 * s).round() as u32;
                if y + gauge_h as i32 > ct && y < cb {
                    let track_h = (6.0 * s).round().max(4.0) as u32;
                    let track_y = y + ((gauge_h.saturating_sub(track_h)) / 2) as i32;
                    fill_rounded_rect(buffer, buf_w, buf_h, ix, track_y, iw, track_h, 3.0 * s, theme.surface_bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, ix, track_y, iw, track_h, 3.0 * s, theme.border_subtle);
                    let mid_x = ix + (iw / 2) as i32;
                    fill_rect_clipped(buffer, buf_w, buf_h, mid_x, y + 2, 1, gauge_h.saturating_sub(4), theme.border_subtle);
                    let norm = (angle_deg.clamp(-15.0, 15.0) + 15.0) / 30.0;
                    let knob_w = (8.0 * s).round().max(6.0) as u32;
                    let kx = ix + ((iw.saturating_sub(knob_w) as f32) * norm).round() as i32;
                    fill_rounded_rect(buffer, buf_w, buf_h, kx, y + 1, knob_w, gauge_h.saturating_sub(2), 3.0 * s, theme.accent);
                }
                y += gauge_h as i32 + (10.0 * s).round() as i32;

                let cb_h = (22.0 * s).round() as u32;
                draw_checkbox_row(buffer, buf_w, buf_h, ix, y, iw, cb_h, "Show Alignment Grid", show_grid, is_hov(InspectorHit::DeskewToggleGrid), body_sz, theme, s, ct, cb);
                y += cb_h as i32 + (4.0 * s).round() as i32;
                draw_checkbox_row(buffer, buf_w, buf_h, ix, y, iw, cb_h, "Draw Guideline Mode", draw_guideline, is_hov(InspectorHit::DeskewToggleGuideline), body_sz, theme, s, ct, cb);
                y += cb_h as i32 + (2.0 * s).round() as i32;
                let hint_h = (28.0 * s).round() as u32;
                if y + hint_h as i32 > ct && y < cb {
                    let lines = wrap_lines("Drag a line along a tilted text baseline or table edge on the page.", iw as f32 - 4.0 * s, hint_sz, false, 2);
                    for (li, ln) in lines.iter().enumerate() {
                        draw_text_clipped(buffer, buf_w, buf_h, ix, y + (li as i32) * (13.0 * s).round() as i32, ix + iw as i32, ln, hint_sz, theme.text_muted, false);
                    }
                }
                y += hint_h as i32 + (8.0 * s).round() as i32;

                if y >= ct && y < cb {
                    fill_rect_clipped(buffer, buf_w, buf_h, ix, y, iw, 1, theme.divider);
                }
                y += (10.0 * s).round() as i32;

                if y + lbl_h > ct && y < cb {
                    draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, "Page Scope", sec_sz, theme.text_primary, true);
                }
                y += lbl_h + (3.0 * s).round() as i32;
                let hw = (iw.saturating_sub(gap as u32)) / 2;
                let rw = iw.saturating_sub(hw + gap as u32);
                draw_seg_button(buffer, buf_w, buf_h, ix, y, hw, sm_h, "Current Page", hint_sz, scope == DeskewScope::CurrentPage, is_hov(InspectorHit::DeskewScopeCurrent), theme, rad, ct, cb);
                draw_seg_button(buffer, buf_w, buf_h, ix + hw as i32 + gap, y, rw, sm_h, "Page Range", hint_sz, scope == DeskewScope::PageRange, is_hov(InspectorHit::DeskewScopeRange), theme, rad, ct, cb);
                y += sm_h as i32 + (6.0 * s).round() as i32;

                if scope == DeskewScope::PageRange {
                    if y + btn_h as i32 > ct && y < cb {
                        let focused = focus == DeskewTextFocus::Range;
                        fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, btn_h, rad, theme.surface_bg);
                        stroke_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, btn_h, rad, if focused { theme.accent } else { theme.border_subtle });
                        let disp = if focused {
                            format!("{range_input}|")
                        } else if range_input.is_empty() {
                            "e.g. 1-3, 5".to_string()
                        } else {
                            range_input.to_string()
                        };
                        let fg = if range_input.is_empty() && !focused { theme.text_muted } else { theme.text_primary };
                        draw_text_vcenter(buffer, buf_w, buf_h, ix + 7, y, btn_h, ix + iw as i32 - 6, &disp, body_sz, fg, false);
                    }
                }
            }
            InspectorPanel::Stamps(st) => {
                if y + lbl_h > ct && y < cb {
                    draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, "Preset Stamps", sec_sz, theme.text_primary, true);
                }
                y += lbl_h + (3.0 * s).round() as i32;
                let stamp_rgb = STAMP_COLORS[st.stamp_color_idx % STAMP_COLORS.len()].1;
                let stamp_col = ((stamp_rgb.0 as u32) << 16) | ((stamp_rgb.1 as u32) << 8) | (stamp_rgb.2 as u32);
                let hw = (iw.saturating_sub(gap as u32)) / 2;
                let rw = iw.saturating_sub(hw + gap as u32);
                for (i, label) in PRESET_STAMPS.iter().enumerate() {
                    let col = (i % 2) as i32;
                    let row = (i / 2) as i32;
                    let bx = ix + col * (hw as i32 + gap);
                    let by = y + row * (sm_h as i32 + gap);
                    let bw = if col == 1 { rw } else { hw };
                    if by + sm_h as i32 > ct && by < cb {
                        let hov = is_hov(InspectorHit::StampPreset(i));
                        fill_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, sm_h, 4.0 * s, if hov { theme.hover_bg } else { theme.surface_bg });
                        stroke_rounded_rect(buffer, buf_w, buf_h, bx, by, bw, sm_h, 4.0 * s, stamp_col);
                        let tw = measure_text(label, hint_sz, true);
                        let tx = bx + ((bw as f32 - tw) * 0.5).max(3.0).round() as i32;
                        draw_text_vcenter(buffer, buf_w, buf_h, tx, by, sm_h, bx + bw as i32 - 3, label, hint_sz, stamp_col, true);
                    }
                }
                let preset_rows = PRESET_STAMPS.len().div_ceil(2) as i32;
                y += preset_rows * (sm_h as i32 + gap) + (4.0 * s).round() as i32;

                // 5 stamp colors
                if y + lbl_h > ct && y < cb {
                    draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, "Stamp Color", sec_sz, theme.text_primary, true);
                }
                y += lbl_h + (3.0 * s).round() as i32;
                let sw_gap = (4.0 * s).round() as i32;
                let sw_w = (iw.saturating_sub((sw_gap * 4) as u32)) / 5;
                let sw_h = (20.0 * s).round() as u32;
                if y + sw_h as i32 > ct && y < cb {
                    for (i, &(_, (r, g, b))) in STAMP_COLORS.iter().enumerate() {
                        let c = ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);
                        let sx = ix + (i as i32) * (sw_w as i32 + sw_gap);
                        let w = if i == 4 { iw.saturating_sub((sw_w + sw_gap as u32) * 4) } else { sw_w };
                        fill_rounded_rect(buffer, buf_w, buf_h, sx, y, w, sw_h, 3.0 * s, c);
                        stroke_rounded_rect(buffer, buf_w, buf_h, sx, y, w, sw_h, 3.0 * s, if st.stamp_color_idx == i { theme.accent } else { theme.border_subtle });
                    }
                }
                y += sw_h as i32 + (8.0 * s).round() as i32;

                // Border style
                if y + lbl_h > ct && y < cb {
                    draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, "Border Style", sec_sz, theme.text_primary, true);
                }
                y += lbl_h + (3.0 * s).round() as i32;
                let fw = (iw.saturating_sub((gap * 2) as u32)) / 3;
                for (i, (bs, lbl)) in [
                    (StampBorderStyle::Boxed, "Boxed"),
                    (StampBorderStyle::Double, "Double"),
                    (StampBorderStyle::Plain, "Plain"),
                ]
                .iter()
                .enumerate()
                {
                    let w = if i == 2 { iw.saturating_sub((fw + gap as u32) * 2) } else { fw };
                    draw_seg_button(
                        buffer, buf_w, buf_h, ix + (i as i32) * (fw as i32 + gap), y, w, sm_h,
                        lbl, hint_sz, st.stamp_border == *bs, is_hov(InspectorHit::StampBorder(*bs)),
                        theme, rad, ct, cb,
                    );
                }
                y += sm_h as i32 + (10.0 * s).round() as i32;

                if y >= ct && y < cb {
                    fill_rect_clipped(buffer, buf_w, buf_h, ix, y, iw, 1, theme.divider);
                }
                y += (8.0 * s).round() as i32;

                // Saved Signatures
                if y + lbl_h > ct && y < cb {
                    draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, "Saved Signatures", sec_sz, theme.text_primary, true);
                }
                y += lbl_h + (3.0 * s).round() as i32;
                if st.saved_signatures.is_empty() {
                    let eh = (22.0 * s).round() as u32;
                    if y + eh as i32 > ct && y < cb {
                        draw_text_vcenter(buffer, buf_w, buf_h, ix, y, eh, ix + iw as i32, "No saved signatures yet", hint_sz, theme.text_muted, false);
                    }
                    y += eh as i32 + (6.0 * s).round() as i32;
                } else {
                    for (i, (name, _)) in st.saved_signatures.iter().enumerate() {
                        draw_outline_button(
                            buffer, buf_w, buf_h, ix, y, iw, sm_h, name, hint_sz, false,
                            is_hov(InspectorHit::StampPlaceSavedSig(i)), false, false, theme, 4.0 * s, ct, cb,
                        );
                        y += sm_h as i32 + (4.0 * s).round() as i32;
                    }
                    y += (4.0 * s).round() as i32;
                }

                // Saved Stamps (if any)
                if !st.saved_stamps.is_empty() {
                    if y + lbl_h > ct && y < cb {
                        draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, "Saved Stamps", sec_sz, theme.text_primary, true);
                    }
                    y += lbl_h + (3.0 * s).round() as i32;
                    for (i, (name, _)) in st.saved_stamps.iter().enumerate() {
                        draw_outline_button(
                            buffer, buf_w, buf_h, ix, y, iw, sm_h, name, hint_sz, false,
                            is_hov(InspectorHit::StampPlaceSavedStamp(i)), false, false, theme, 4.0 * s, ct, cb,
                        );
                        y += sm_h as i32 + (4.0 * s).round() as i32;
                    }
                    y += (4.0 * s).round() as i32;
                }

                // Full-size centered Signature Drawing Pad button (Decision 6)
                draw_outline_button(
                    buffer, buf_w, buf_h, ix, y, iw, btn_h, "Draw Signature / Manage Library...",
                    hint_sz, true, is_hov(InspectorHit::StampOpenPadModal), false, false, theme, rad, ct, cb,
                );
            }
            InspectorPanel::Security(st) => {
                // AES-128 Encryption
                if y + lbl_h > ct && y < cb {
                    draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, "AES-128 Password Protection", sec_sz, theme.text_primary, true);
                }
                y += lbl_h + (3.0 * s).round() as i32;
                if y + btn_h as i32 > ct && y < cb {
                    let focused = st.focus == SecurityFieldFocus::Password;
                    fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, btn_h, rad, theme.surface_bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, btn_h, rad, if focused { theme.accent } else { theme.border_subtle });
                    let masked: String = std::iter::repeat_n('•', st.password_input.chars().count()).collect();
                    let disp = if focused {
                        format!("{masked}|")
                    } else if masked.is_empty() {
                        "Enter open password...".to_string()
                    } else {
                        masked
                    };
                    let fg = if st.password_input.is_empty() && !focused { theme.text_muted } else { theme.text_primary };
                    draw_text_vcenter(buffer, buf_w, buf_h, ix + 7, y, btn_h, ix + iw as i32 - 6, &disp, body_sz, fg, false);
                }
                y += btn_h as i32 + (7.0 * s).round() as i32;

                let cb_h = (22.0 * s).round() as u32;
                draw_checkbox_row(buffer, buf_w, buf_h, ix, y, iw, cb_h, "Allow Printing", st.allow_print, is_hov(InspectorHit::SecTogglePrint), body_sz, theme, s, ct, cb);
                y += cb_h as i32 + (2.0 * s).round() as i32;
                draw_checkbox_row(buffer, buf_w, buf_h, ix, y, iw, cb_h, "Allow Copying", st.allow_copy, is_hov(InspectorHit::SecToggleCopy), body_sz, theme, s, ct, cb);
                y += cb_h as i32 + (2.0 * s).round() as i32;
                draw_checkbox_row(buffer, buf_w, buf_h, ix, y, iw, cb_h, "Allow Modifying", st.allow_modify, is_hov(InspectorHit::SecToggleModify), body_sz, theme, s, ct, cb);
                y += cb_h as i32 + (6.0 * s).round() as i32;

                draw_outline_button(
                    buffer, buf_w, buf_h, ix, y, iw, btn_h, "Protect & Save Copy...", hint_sz,
                    false, is_hov(InspectorHit::SecEncryptSave), false, false, theme, rad, ct, cb,
                );
                y += btn_h as i32 + (10.0 * s).round() as i32;

                if y >= ct && y < cb {
                    fill_rect_clipped(buffer, buf_w, buf_h, ix, y, iw, 1, theme.divider);
                }
                y += (8.0 * s).round() as i32;

                // Digital Signature (PKCS#12)
                if y + lbl_h > ct && y < cb {
                    draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, "Digital Signature (PKCS#12)", sec_sz, theme.text_primary, true);
                }
                y += lbl_h + (3.0 * s).round() as i32;
                let cert_lbl = st
                    .p12_path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .and_then(|n| n.to_str())
                    .map(|n| format!("Cert: {n}"))
                    .unwrap_or_else(|| "Choose .pfx / .p12 Certificate...".to_string());
                draw_outline_button(
                    buffer, buf_w, buf_h, ix, y, iw, btn_h, &cert_lbl, hint_sz,
                    st.p12_path.is_some(), is_hov(InspectorHit::SecPickP12), false, false, theme, rad, ct, cb,
                );
                y += btn_h as i32 + (6.0 * s).round() as i32;

                if y + btn_h as i32 > ct && y < cb {
                    let focused = st.focus == SecurityFieldFocus::Passphrase;
                    fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, btn_h, rad, theme.surface_bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, btn_h, rad, if focused { theme.accent } else { theme.border_subtle });
                    let masked: String = std::iter::repeat_n('•', st.passphrase_input.chars().count()).collect();
                    let disp = if focused {
                        format!("{masked}|")
                    } else if masked.is_empty() {
                        "Certificate passphrase...".to_string()
                    } else {
                        masked
                    };
                    let fg = if st.passphrase_input.is_empty() && !focused { theme.text_muted } else { theme.text_primary };
                    draw_text_vcenter(buffer, buf_w, buf_h, ix + 7, y, btn_h, ix + iw as i32 - 6, &disp, body_sz, fg, false);
                }
                y += btn_h as i32 + (6.0 * s).round() as i32;

                draw_outline_button(
                    buffer, buf_w, buf_h, ix, y, iw, btn_h, "Sign & Save Copy...", hint_sz,
                    false, is_hov(InspectorHit::SecSignSave), false, false, theme, rad, ct, cb,
                );
                y += btn_h as i32 + (10.0 * s).round() as i32;

                if y >= ct && y < cb {
                    fill_rect_clipped(buffer, buf_w, buf_h, ix, y, iw, 1, theme.divider);
                }
                y += (8.0 * s).round() as i32;

                // Verification & Save Mode
                if y + lbl_h > ct && y < cb {
                    draw_text_clipped(buffer, buf_w, buf_h, ix, y, ix + iw as i32, "Verification & Save Mode", sec_sz, theme.text_primary, true);
                }
                y += lbl_h + (3.0 * s).round() as i32;
                draw_outline_button(
                    buffer, buf_w, buf_h, ix, y, iw, sm_h, "Verify Digital Signatures", hint_sz,
                    false, is_hov(InspectorHit::SecVerifySigs), false, false, theme, rad, ct, cb,
                );
                y += sm_h as i32 + (6.0 * s).round() as i32;

                if let Some(ref sum) = st.verify_summary {
                    let sh = (44.0 * s).round() as u32;
                    if y + sh as i32 > ct && y < cb {
                        fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, sh, rad, theme.surface_bg);
                        stroke_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, sh, rad, theme.border_subtle);
                        let lines = wrap_lines(sum, iw as f32 - 14.0 * s, hint_sz, false, 3);
                        for (li, ln) in lines.iter().enumerate() {
                            draw_text_clipped(buffer, buf_w, buf_h, ix + 7, y + 4 + (li as i32) * (13.0 * s).round() as i32, ix + iw as i32 - 6, ln, hint_sz, theme.text_secondary, false);
                        }
                    }
                    y += sh as i32 + (6.0 * s).round() as i32;
                }

                draw_checkbox_row(buffer, buf_w, buf_h, ix, y, iw, cb_h, "Incremental Save (keep sigs)", self.save_incremental, is_hov(InspectorHit::SecToggleIncremental), hint_sz, theme, s, ct, cb);
                y += cb_h as i32 + (8.0 * s).round() as i32;

                draw_outline_button(
                    buffer, buf_w, buf_h, ix, y, iw, btn_h, "Flatten & Unlock PDF", hint_sz,
                    false, is_hov(InspectorHit::SecFlattenUnlock), true, false, theme, rad, ct, cb,
                );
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
            InspectorPanel::Watermark(_) => {
                let half_w = (iw.saturating_sub(gap as u32)) / 2;
                let rw = iw.saturating_sub(half_w + gap as u32);
                draw_outline_button(
                    buffer, buf_w, buf_h, ix, fy_btn, half_w, btn_h, "Reset", body_sz,
                    false, is_hov(InspectorHit::WmReset), false, false, theme, rad,
                    f.footer_y, f.footer_y + f.footer_h as i32,
                );
                draw_seg_button(
                    buffer, buf_w, buf_h, ix + half_w as i32 + gap, fy_btn, rw, btn_h, "Apply", body_sz,
                    true, is_hov(InspectorHit::WmApply), theme, rad,
                    f.footer_y, f.footer_y + f.footer_h as i32,
                );
            }
            InspectorPanel::Deskew => {
                let half_w = (iw.saturating_sub(gap as u32)) / 2;
                let rw = iw.saturating_sub(half_w + gap as u32);
                draw_outline_button(
                    buffer, buf_w, buf_h, ix, fy_btn, half_w, btn_h, "Reset", body_sz,
                    false, is_hov(InspectorHit::DeskewReset), false, false, theme, rad,
                    f.footer_y, f.footer_y + f.footer_h as i32,
                );
                draw_seg_button(
                    buffer, buf_w, buf_h, ix + half_w as i32 + gap, fy_btn, rw, btn_h, "Apply Deskew", hint_sz,
                    true, is_hov(InspectorHit::DeskewApply), theme, rad,
                    f.footer_y, f.footer_y + f.footer_h as i32,
                );
            }
            InspectorPanel::Stamps(_) => {
                if self.mouse_mode == MouseMode::StampImage {
                    draw_outline_button(
                        buffer, buf_w, buf_h, ix, fy_btn, iw, btn_h, "Cancel Placement", body_sz,
                        false, is_hov(InspectorHit::StampCancelPlace), true, false, theme, rad,
                        f.footer_y, f.footer_y + f.footer_h as i32,
                    );
                } else {
                    draw_outline_button(
                        buffer, buf_w, buf_h, ix, fy_btn, iw, btn_h, "Refresh Library", body_sz,
                        false, is_hov(InspectorHit::StampRefresh), false, false, theme, rad,
                        f.footer_y, f.footer_y + f.footer_h as i32,
                    );
                }
            }
            InspectorPanel::Security(_) => {
                draw_seg_button(
                    buffer, buf_w, buf_h, ix, fy_btn, iw, btn_h, "Protect PDF (AES-128)...", hint_sz,
                    true, is_hov(InspectorHit::SecEncryptSave), theme, rad,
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
            // === Watermark ===
            InspectorHit::WmTextBox => {
                if let InspectorPanel::Watermark(ref mut st) = self.inspector_panel {
                    st.focus = WatermarkFocus::Text;
                }
                self.request_redraw();
            }
            InspectorHit::WmFont(idx) => {
                if let InspectorPanel::Watermark(ref mut st) = self.inspector_panel {
                    st.font_idx = idx % 3;
                    st.cfg.font_name = match st.font_idx {
                        1 => "Times-Roman Bold (Built-in)",
                        2 => "Courier Bold (Built-in)",
                        _ => "Helvetica Bold (Built-in)",
                    }
                    .to_string();
                }
                self.request_redraw();
            }
            InspectorHit::WmSizeDown => {
                if let InspectorPanel::Watermark(ref mut st) = self.inspector_panel {
                    st.cfg.font_size = (st.cfg.font_size - 4.0).max(10.0);
                }
                self.request_redraw();
            }
            InspectorHit::WmSizeUp => {
                if let InspectorPanel::Watermark(ref mut st) = self.inspector_panel {
                    st.cfg.font_size = (st.cfg.font_size + 4.0).min(160.0);
                }
                self.request_redraw();
            }
            InspectorHit::WmOpacityDown => {
                if let InspectorPanel::Watermark(ref mut st) = self.inspector_panel {
                    st.cfg.opacity_pct = st.cfg.opacity_pct.saturating_sub(5).max(5);
                }
                self.request_redraw();
            }
            InspectorHit::WmOpacityUp => {
                if let InspectorPanel::Watermark(ref mut st) = self.inspector_panel {
                    st.cfg.opacity_pct = (st.cfg.opacity_pct + 5).min(100);
                }
                self.request_redraw();
            }
            InspectorHit::WmOpacityPreset(pct) => {
                if let InspectorPanel::Watermark(ref mut st) = self.inspector_panel {
                    st.cfg.opacity_pct = pct.clamp(5, 100);
                }
                self.request_redraw();
            }
            InspectorHit::WmAnglePreset(deg) => {
                if let InspectorPanel::Watermark(ref mut st) = self.inspector_panel {
                    st.cfg.rotation_deg = (deg as f32).clamp(-180.0, 180.0);
                }
                self.request_redraw();
            }
            InspectorHit::WmAngleDown => {
                if let InspectorPanel::Watermark(ref mut st) = self.inspector_panel {
                    st.cfg.rotation_deg = (st.cfg.rotation_deg - 5.0).max(-180.0);
                }
                self.request_redraw();
            }
            InspectorHit::WmAngleUp => {
                if let InspectorPanel::Watermark(ref mut st) = self.inspector_panel {
                    st.cfg.rotation_deg = (st.cfg.rotation_deg + 5.0).min(180.0);
                }
                self.request_redraw();
            }
            InspectorHit::WmColor(i) => {
                if let (InspectorPanel::Watermark(st), Some(&(_, rgb))) =
                    (&mut self.inspector_panel, WM_COLORS.get(i))
                {
                    st.cfg.color_rgb = rgb;
                }
                self.request_redraw();
            }
            InspectorHit::WmPlacement(p) => {
                if let InspectorPanel::Watermark(ref mut st) = self.inspector_panel {
                    st.cfg.placement = match p {
                        1 => WatermarkPlacement::Tiled { gap_x_pt: 90.0, gap_y_pt: 90.0 },
                        2 => WatermarkPlacement::Custom { x_pct: 0.5, y_pct: 0.5 },
                        _ => WatermarkPlacement::Centered,
                    };
                }
                self.request_redraw();
            }
            InspectorHit::WmScopeAll => {
                if let InspectorPanel::Watermark(ref mut st) = self.inspector_panel {
                    st.all_pages = true;
                    st.focus = WatermarkFocus::None;
                }
                self.request_redraw();
            }
            InspectorHit::WmScopeCustom | InspectorHit::WmRangeBox => {
                if let InspectorPanel::Watermark(ref mut st) = self.inspector_panel {
                    st.all_pages = false;
                    st.focus = WatermarkFocus::CustomRange;
                }
                self.request_redraw();
            }
            InspectorHit::WmReset => {
                self.inspector_panel = InspectorPanel::Watermark(WatermarkInspectorState::new());
                self.request_redraw();
            }
            InspectorHit::WmApply => self.apply_watermark_from_inspector(),
            // === Deskew ===
            InspectorHit::DeskewStep(tenths) => {
                if let Some(ref mut d) = self.deskew_bar {
                    d.set_angle(d.angle_deg + (tenths as f32) / 10.0);
                    d.focus = DeskewTextFocus::None;
                }
                self.request_redraw();
            }
            InspectorHit::DeskewReset => {
                if let Some(ref mut d) = self.deskew_bar {
                    d.set_angle(0.0);
                    d.guide_start = None;
                    d.guide_end = None;
                    d.guide_dragging = false;
                    d.focus = DeskewTextFocus::None;
                }
                self.request_redraw();
            }
            InspectorHit::DeskewAngleBox => {
                if let Some(ref mut d) = self.deskew_bar {
                    d.focus = DeskewTextFocus::Angle;
                }
                self.request_redraw();
            }
            InspectorHit::DeskewToggleGrid => {
                if let Some(ref mut d) = self.deskew_bar {
                    d.show_grid = !d.show_grid;
                }
                self.request_redraw();
            }
            InspectorHit::DeskewToggleGuideline => {
                if let Some(ref mut d) = self.deskew_bar {
                    d.draw_guideline = !d.draw_guideline;
                    if !d.draw_guideline {
                        d.guide_start = None;
                        d.guide_end = None;
                        d.guide_dragging = false;
                    }
                }
                self.request_redraw();
            }
            InspectorHit::DeskewScopeCurrent => {
                if let Some(ref mut d) = self.deskew_bar {
                    d.scope = DeskewScope::CurrentPage;
                    d.focus = DeskewTextFocus::None;
                }
                self.request_redraw();
            }
            InspectorHit::DeskewScopeRange | InspectorHit::DeskewRangeBox => {
                if let Some(ref mut d) = self.deskew_bar {
                    d.scope = DeskewScope::PageRange;
                    d.focus = DeskewTextFocus::Range;
                }
                self.request_redraw();
            }
            InspectorHit::DeskewApply => self.apply_deskew_from_bar(),
            // === Stamps ===
            InspectorHit::StampPreset(i) => {
                if let (Some(&label), InspectorPanel::Stamps(st)) =
                    (PRESET_STAMPS.get(i), &self.inspector_panel)
                {
                    let rgb = STAMP_COLORS[st.stamp_color_idx % STAMP_COLORS.len()].1;
                    let buf = rasterize_text_stamp_rgba(label, rgb, st.stamp_border);
                    self.pending_stamp_image = Some(buf);
                    self.mouse_mode = MouseMode::StampImage;
                    self.status_notice = Some(format!(
                        "Stamp '{label}' armed — click or drag on the page to place (Esc cancels)"
                    ));
                    self.update_title_bar();
                }
                self.request_redraw();
            }
            InspectorHit::StampColor(i) => {
                if let InspectorPanel::Stamps(ref mut st) = self.inspector_panel {
                    st.stamp_color_idx = i % STAMP_COLORS.len();
                }
                self.request_redraw();
            }
            InspectorHit::StampBorder(bs) => {
                if let InspectorPanel::Stamps(ref mut st) = self.inspector_panel {
                    st.stamp_border = bs;
                }
                self.request_redraw();
            }
            InspectorHit::StampPlaceSavedSig(i) => {
                let item = match &self.inspector_panel {
                    InspectorPanel::Stamps(st) => st.saved_signatures.get(i).cloned(),
                    _ => None,
                };
                if let Some((name, path)) = item {
                    match load_png_as_stamp_buffer(&path) {
                        Ok(buf) => {
                            self.pending_stamp_image = Some(buf);
                            self.mouse_mode = MouseMode::StampImage;
                            self.status_notice = Some(format!(
                                "Signature '{name}' armed — click or drag on the page to place (Esc cancels)"
                            ));
                            self.update_title_bar();
                        }
                        Err(e) => {
                            self.status_notice = Some(format!("Could not load '{name}': {e}"));
                        }
                    }
                }
                self.request_redraw();
            }
            InspectorHit::StampPlaceSavedStamp(i) => {
                let item = match &self.inspector_panel {
                    InspectorPanel::Stamps(st) => st.saved_stamps.get(i).cloned(),
                    _ => None,
                };
                if let Some((name, path)) = item {
                    match load_png_as_stamp_buffer(&path) {
                        Ok(buf) => {
                            self.pending_stamp_image = Some(buf);
                            self.mouse_mode = MouseMode::StampImage;
                            self.status_notice = Some(format!(
                                "Stamp '{name}' armed — click or drag on the page to place (Esc cancels)"
                            ));
                            self.update_title_bar();
                        }
                        Err(e) => {
                            self.status_notice = Some(format!("Could not load '{name}': {e}"));
                        }
                    }
                }
                self.request_redraw();
            }
            InspectorHit::StampOpenPadModal => {
                self.open_stamp_manager_modal_direct();
            }
            InspectorHit::StampRefresh => {
                if let InspectorPanel::Stamps(ref mut st) = self.inspector_panel {
                    st.reload();
                }
                self.request_redraw();
            }
            InspectorHit::StampCancelPlace => {
                self.pending_stamp_image = None;
                if self.mouse_mode == MouseMode::StampImage {
                    self.mouse_mode = MouseMode::Select;
                }
                self.status_notice = Some("Cancelled stamp placement".to_string());
                self.update_title_bar();
                self.request_redraw();
            }
            // === Security ===
            InspectorHit::SecPasswordBox => {
                if let InspectorPanel::Security(ref mut st) = self.inspector_panel {
                    st.focus = SecurityFieldFocus::Password;
                }
                self.request_redraw();
            }
            InspectorHit::SecTogglePrint => {
                if let InspectorPanel::Security(ref mut st) = self.inspector_panel {
                    st.allow_print = !st.allow_print;
                }
                self.request_redraw();
            }
            InspectorHit::SecToggleCopy => {
                if let InspectorPanel::Security(ref mut st) = self.inspector_panel {
                    st.allow_copy = !st.allow_copy;
                }
                self.request_redraw();
            }
            InspectorHit::SecToggleModify => {
                if let InspectorPanel::Security(ref mut st) = self.inspector_panel {
                    st.allow_modify = !st.allow_modify;
                }
                self.request_redraw();
            }
            InspectorHit::SecEncryptSave => self.encrypt_pdf_from_inspector(),
            InspectorHit::SecPickP12 => {
                if let Some(p12_path) = rfd::FileDialog::new()
                    .set_title("Choose PKCS#12 Signing Certificate (.pfx / .p12)")
                    .add_filter("PKCS#12 Certificate", &["p12", "pfx"])
                    .pick_file()
                {
                    if let InspectorPanel::Security(ref mut st) = self.inspector_panel {
                        st.p12_path = Some(p12_path);
                        st.focus = SecurityFieldFocus::Passphrase;
                    }
                }
                self.request_redraw();
            }
            InspectorHit::SecPassphraseBox => {
                if let InspectorPanel::Security(ref mut st) = self.inspector_panel {
                    st.focus = SecurityFieldFocus::Passphrase;
                }
                self.request_redraw();
            }
            InspectorHit::SecSignSave => self.sign_pdf_from_inspector(),
            InspectorHit::SecVerifySigs => {
                let msg = if let Some(doc) = self.doc.as_ref() {
                    if let Ok(bytes) = doc.save_to_bytes() {
                        let sigs = crate::pdf_security::inspect_pdf_signatures(&bytes);
                        if sigs.is_empty() {
                            "0 signatures found (unsigned PDF)".to_string()
                        } else {
                            let summary: Vec<String> = sigs
                                .iter()
                                .map(|s| {
                                    let status = if s.byte_range_ok && s.covers_whole_file {
                                        "Valid (Whole File)"
                                    } else if s.byte_range_ok {
                                        "Modified After Sign"
                                    } else {
                                        "Invalid / Incomplete"
                                    };
                                    format!("{} [{}]", s.signer_name, status)
                                })
                                .collect();
                            format!("{} sig(s): {}", sigs.len(), summary.join("; "))
                        }
                    } else {
                        "Could not read PDF bytes".to_string()
                    }
                } else {
                    "No open PDF".to_string()
                };
                if let InspectorPanel::Security(ref mut st) = self.inspector_panel {
                    st.verify_summary = Some(msg.clone());
                }
                self.status_notice = Some(format!("Digital Signatures: {msg}"));
                self.request_redraw();
            }
            InspectorHit::SecToggleIncremental => {
                self.save_incremental = !self.save_incremental;
                self.status_notice = Some(if self.save_incremental {
                    "Save Mode: Incremental (preserves existing signatures)".to_string()
                } else {
                    "Save Mode: Full Rewrite (compact file size)".to_string()
                });
                self.request_redraw();
            }
            InspectorHit::SecFlattenUnlock => {
                self.flatten_and_unlock_current_pdf();
            }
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
            InspectorPanel::Optimize(_) | InspectorPanel::Stamps(_) | InspectorPanel::None => false,
            InspectorPanel::Watermark(_) => {
                match key {
                    Key::Named(NamedKey::Escape) => self.blur_inspector_text_focus(),
                    Key::Named(NamedKey::Enter) => self.apply_watermark_from_inspector(),
                    Key::Named(NamedKey::Backspace) => {
                        if let InspectorPanel::Watermark(ref mut st) = self.inspector_panel {
                            match st.focus {
                                WatermarkFocus::Text => { st.cfg.text.pop(); }
                                WatermarkFocus::CustomRange => { st.custom_range.pop(); }
                                WatermarkFocus::None => {}
                            }
                        }
                    }
                    _ if !self.cmd_or_ctrl_pressed && !self.alt_pressed => {
                        if let (Some(t), InspectorPanel::Watermark(st)) = (text, &mut self.inspector_panel) {
                            for ch in t.chars() {
                                if ch.is_control() {
                                    continue;
                                }
                                match st.focus {
                                    WatermarkFocus::Text if st.cfg.text.len() < 48 => st.cfg.text.push(ch),
                                    WatermarkFocus::CustomRange
                                        if (ch.is_ascii_digit() || matches!(ch, '-' | ',' | ' '))
                                            && st.custom_range.len() < 36 =>
                                    {
                                        st.custom_range.push(ch);
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                    _ => {}
                }
                self.request_redraw();
                true
            }
            InspectorPanel::Deskew => {
                let mut should_apply = false;
                if let Some(ref mut d) = self.deskew_bar {
                    match key {
                        Key::Named(NamedKey::Escape) => {
                            d.focus = DeskewTextFocus::None;
                            d.angle_input = format!("{:.1}", d.angle_deg);
                        }
                        Key::Named(NamedKey::Enter) => {
                            if d.focus == DeskewTextFocus::Angle {
                                if let Ok(v) = d.angle_input.trim().parse::<f32>() {
                                    d.set_angle(v);
                                }
                                d.focus = DeskewTextFocus::None;
                            } else {
                                should_apply = true;
                            }
                        }
                        Key::Named(NamedKey::Backspace) => match d.focus {
                            DeskewTextFocus::Angle => { d.angle_input.pop(); }
                            DeskewTextFocus::Range => { d.range_input.pop(); }
                            DeskewTextFocus::None => {}
                        },
                        _ if !self.cmd_or_ctrl_pressed && !self.alt_pressed => {
                            if let Some(t) = text {
                                for ch in t.chars() {
                                    match d.focus {
                                        DeskewTextFocus::Angle
                                            if (ch.is_ascii_digit() || matches!(ch, '-' | '+' | '.'))
                                                && d.angle_input.len() < 8 =>
                                        {
                                            d.angle_input.push(ch);
                                        }
                                        DeskewTextFocus::Range
                                            if (ch.is_ascii_digit() || matches!(ch, '-' | ',' | ' '))
                                                && d.range_input.len() < 36 =>
                                        {
                                            d.range_input.push(ch);
                                        }
                                        _ => {}
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if should_apply {
                    self.apply_deskew_from_bar();
                } else {
                    self.request_redraw();
                }
                true
            }
            InspectorPanel::Security(_) => {
                let mut action: Option<bool> = None;
                match key {
                    Key::Named(NamedKey::Escape) => self.blur_inspector_text_focus(),
                    Key::Named(NamedKey::Enter) => {
                        if let InspectorPanel::Security(ref st) = self.inspector_panel {
                            action = Some(st.focus == SecurityFieldFocus::Passphrase);
                        }
                    }
                    Key::Named(NamedKey::Backspace) => {
                        if let InspectorPanel::Security(ref mut st) = self.inspector_panel {
                            match st.focus {
                                SecurityFieldFocus::Password => { st.password_input.pop(); }
                                SecurityFieldFocus::Passphrase => { st.passphrase_input.pop(); }
                                SecurityFieldFocus::None => {}
                            }
                        }
                    }
                    _ if !self.cmd_or_ctrl_pressed && !self.alt_pressed => {
                        if let (Some(t), InspectorPanel::Security(st)) = (text, &mut self.inspector_panel) {
                            for ch in t.chars() {
                                if ch.is_control() {
                                    continue;
                                }
                                match st.focus {
                                    SecurityFieldFocus::Password if st.password_input.len() < 128 => {
                                        st.password_input.push(ch);
                                    }
                                    SecurityFieldFocus::Passphrase if st.passphrase_input.len() < 128 => {
                                        st.passphrase_input.push(ch);
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                    _ => {}
                }
                match action {
                    Some(false) => self.encrypt_pdf_from_inspector(),
                    Some(true) => self.sign_pdf_from_inspector(),
                    None => self.request_redraw(),
                }
                true
            }
        }
    }

    /// Draws the live direct-on-canvas watermark preview when `InspectorPanel::Watermark` is open.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_live_watermark_canvas_preview(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        sidebar_w: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        sf: f64,
    ) {
        let InspectorPanel::Watermark(ref st) = self.inspector_panel else {
            return;
        };
        if st.cfg.text.trim().is_empty() || !self.view.view_mode.is_page_view() {
            return;
        }
        let canvas_right = self.canvas_right_px(buf_w, sf);
        let clip_x0 = sidebar_w as i32;
        let clip_y0 = top_bars_h as i32;
        let clip_x1 = canvas_right as i32;
        let clip_y1 = buf_h.saturating_sub(status_bar_h) as i32;

        let mut rects: Vec<(i32, i32, u32, u32)> = Vec::new();
        if self.is_continuous_scroll() {
            for &(_, r) in &self.continuous_draw_rects {
                rects.push(r);
            }
        } else {
            if self.page_draw_rect.2 > 8 && self.page_draw_rect.3 > 8 {
                rects.push(self.page_draw_rect);
            }
            if let Some(r2) = self.second_page_draw_rect {
                if r2.2 > 8 && r2.3 > 8 {
                    rects.push(r2);
                }
            }
        }

        for (px, py, pw, ph) in rects {
            let scale_pt_to_px = (pw as f32) / 612.0;
            let preview_font_px = (st.cfg.font_size * scale_pt_to_px).clamp(8.0, 68.0);
            let centers: Vec<(f32, f32)> = match st.cfg.placement {
                WatermarkPlacement::Centered => {
                    vec![(px as f32 + pw as f32 * 0.5, py as f32 + ph as f32 * 0.5)]
                }
                WatermarkPlacement::Custom { x_pct, y_pct } => vec![(
                    px as f32 + pw as f32 * x_pct.clamp(0.05, 0.95),
                    py as f32 + ph as f32 * y_pct.clamp(0.05, 0.95),
                )],
                WatermarkPlacement::Tiled { gap_x_pt, gap_y_pt } => {
                    let tw_px = measure_text(&st.cfg.text, preview_font_px, true).max(24.0);
                    let sx = (tw_px * 0.85 + gap_x_pt * scale_pt_to_px).max(40.0);
                    let sy = (preview_font_px * 1.4 + gap_y_pt * scale_pt_to_px).max(32.0);
                    let mut pts = Vec::new();
                    let mut row_i = 0usize;
                    let mut ty = py as f32 + sy * 0.5;
                    while ty < (py + ph as i32) as f32 + sy * 0.5 {
                        let offset_x = if row_i % 2 == 1 { sx * 0.5 } else { 0.0 };
                        let mut tx = px as f32 + offset_x;
                        while tx < (px + pw as i32) as f32 + sx * 0.5 {
                            pts.push((tx, ty));
                            tx += sx;
                        }
                        ty += sy;
                        row_i += 1;
                    }
                    pts
                }
            };
            for (cx, cy) in centers {
                draw_rotated_text_preview(
                    buffer,
                    buf_w,
                    buf_h,
                    clip_x0.max(px),
                    clip_y0.max(py),
                    clip_x1.min(px + pw as i32),
                    clip_y1.min(py + ph as i32),
                    cx,
                    cy,
                    &st.cfg.text,
                    preview_font_px,
                    st.cfg.color_rgb,
                    st.cfg.opacity_pct,
                    st.cfg.rotation_deg,
                );
            }
        }
    }

    fn apply_watermark_from_inspector(&mut self) {
        let (cfg, all_pages, custom_range) = match &self.inspector_panel {
            InspectorPanel::Watermark(st) => (st.cfg.clone(), st.all_pages, st.custom_range.clone()),
            _ => return,
        };
        if cfg.text.trim().is_empty() {
            if let InspectorPanel::Watermark(ref mut st) = self.inspector_panel {
                st.status_msg = Some("Enter watermark text first".to_string());
            }
            self.request_redraw();
            return;
        }
        let total = self.total_pages();
        let pages: Vec<u16> = if all_pages {
            (0..total).collect()
        } else {
            match parse_deskew_page_range(&custom_range, total) {
                Some(p) => p,
                None => {
                    if let InspectorPanel::Watermark(ref mut st) = self.inspector_panel {
                        st.status_msg = Some(format!("Invalid range (1-{total}, e.g. 1-3, 5)"));
                    }
                    self.request_redraw();
                    return;
                }
            }
        };
        self.push_undo_snapshot();
        let res = match self.doc.as_mut() {
            Some(doc) => PdfEngine::apply_watermark_full(doc, &cfg, &pages),
            None => return,
        };
        match res {
            Ok(()) => {
                self.history.has_unsaved_edits = true;
                self.grid.thumbnail_cache.clear();
                self.status_notice = Some(format!(
                    "Applied watermark '{}' ({}) to {} page(s) — Ctrl+Z to undo, S to save",
                    cfg.text.trim(),
                    cfg.font_name,
                    pages.len()
                ));
                self.close_inspector_panel();
            }
            Err(e) => {
                let _ = self.history.undo_stack.pop_back();
                if let InspectorPanel::Watermark(ref mut st) = self.inspector_panel {
                    st.status_msg = Some(format!("Watermark failed: {e}"));
                }
                self.request_redraw();
            }
        }
    }

    fn encrypt_pdf_from_inspector(&mut self) {
        let (pw, allow_print, allow_copy, allow_modify) = match &self.inspector_panel {
            InspectorPanel::Security(st) => (
                st.password_input.clone(),
                st.allow_print,
                st.allow_copy,
                st.allow_modify,
            ),
            _ => return,
        };
        if pw.is_empty() {
            self.status_notice = Some("Enter an open password first".to_string());
            self.request_redraw();
            return;
        }
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let default_name = format!(
            "{}_protected.pdf",
            self.file_path.file_stem().and_then(|s| s.to_str()).unwrap_or("document")
        );
        if let Some(out_path) = rfd::FileDialog::new()
            .set_file_name(&default_name)
            .add_filter("PDF Document", &["pdf"])
            .save_file()
        {
            let opts = crate::pdf_security::PdfEncryptionOptions {
                user_password: pw.clone(),
                owner_password: pw,
                allow_print,
                allow_copy,
                allow_modify,
            };
            let res = doc
                .save_to_bytes()
                .map_err(|e| anyhow::anyhow!("{e}"))
                .and_then(|bytes| crate::pdf_security::encrypt_pdf_bytes_aes128(&bytes, &opts))
                .and_then(|enc| PdfEngine::write_atomic(&out_path, &enc));
            match res {
                Ok(()) => {
                    self.status_notice = Some(format!(
                        "Saved AES-128 password-protected PDF to '{}'",
                        out_path.display()
                    ));
                }
                Err(e) => {
                    self.status_notice = Some(format!("PDF encryption failed: {e}"));
                }
            }
        }
        self.request_redraw();
    }

    fn sign_pdf_from_inspector(&mut self) {
        let (p12_opt, pass) = match &self.inspector_panel {
            InspectorPanel::Security(st) => (st.p12_path.clone(), st.passphrase_input.clone()),
            _ => return,
        };
        let Some(p12_path) = p12_opt else {
            self.status_notice = Some("Choose a PKCS#12 (.pfx/.p12) certificate first".to_string());
            self.request_redraw();
            return;
        };
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let default_name = format!(
            "{}_signed.pdf",
            self.file_path.file_stem().and_then(|s| s.to_str()).unwrap_or("document")
        );
        if let Some(out_path) = rfd::FileDialog::new()
            .set_file_name(&default_name)
            .add_filter("PDF Document", &["pdf"])
            .save_file()
        {
            let res = doc
                .save_to_bytes()
                .map_err(|e| anyhow::anyhow!("{e}"))
                .and_then(|bytes| {
                    crate::pdf_security::sign_pdf_with_pkcs12(
                        &bytes,
                        &p12_path,
                        &pass,
                        "MicroPDF Signer",
                        "Digitally signed with MicroPDF",
                    )
                })
                .and_then(|signed| PdfEngine::write_atomic(&out_path, &signed));
            match res {
                Ok(()) => {
                    self.status_notice = Some(format!(
                        "Digitally signed PDF saved to '{}'",
                        out_path.display()
                    ));
                }
                Err(e) => {
                    self.status_notice = Some(format!("Digital signing failed: {e}"));
                }
            }
        }
        self.request_redraw();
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
