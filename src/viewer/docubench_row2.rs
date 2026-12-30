//! Docubench Row 2 (`32px`) contextual mode strips for all 6 document formats (`PDF`, `EPUB`,
//! `Markdown`, `LaTeX`, `Word`, `Comic`) plus anchored Row 2 popovers.
//!
//! Zero idle RAM: layout vectors are built on demand during draw / hit-test and dropped immediately.
//! On PDF tabs, the far-right utility cluster (`Save · Undo · Redo · Print` + accent `Export ▾`)
//! is anchored right-to-left first so center controls clip cleanly before any overlap can occur.

use super::book_ui::BookSidebarTab;
use super::render::fill_rect_clipped;
use super::screen::ActiveScreen;
use super::state::{
    ComicFitMode, ComicLayoutMode, InputMode, MouseMode, PdfViewerApp, PdfWorkspaceMode,
    PendingDialog, UiHit, ViewMode,
};
use super::text_editor::{EditorBarAction, MdEditorMode};
use super::theme::DocKind;
use super::ui_draw::*;
use crate::engine::{AnnotationColor, NewFormFieldKind};

pub(super) const STROKE_WIDTH_PRESETS: [(f32, &str); 8] = [
    (1.0, "1 pt"),
    (2.0, "2 pt"),
    (3.5, "3.5 pt"),
    (5.0, "5 pt"),
    (6.0, "6 pt"),
    (8.0, "8 pt"),
    (10.0, "10 pt"),
    (12.0, "12 pt"),
];

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum Row2Popover {
    Shapes,
    Color,
    Stroke,
    Form,
    Insert,
    Split,
    HeaderFooterNum,
    MdHeadings,
    ComicFit,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum Row2Action {
    // PDF left mode switcher
    PdfMode(PdfWorkspaceMode),
    // PDF Read mode
    Select,
    Hand,
    Search,
    Bookmark,
    Measure,
    Compare,
    TextView,
    // PDF Annotate mode
    Highlight,
    Underline,
    Strike,
    StickyNote,
    InkPen,
    FreeText,
    ShapesMenu,
    ColorMenu,
    StrokeMenu,
    ScreenCapture,
    // PDF Edit mode
    EditObjects,
    Whiteout,
    InsertImage,
    AddLink,
    Stamp,
    FormMenu,
    Redact,
    // PDF Pages mode
    Rotate90,
    Crop,
    Deskew,
    InsertMenu,
    DeletePage,
    SplitMenu,
    Combine,
    HeaderFooterNumMenu,
    Grid,
    // PDF Tools mode
    Ocr,
    DataScrape,
    Optimize,
    Watermark,
    SignProtectMenu,
    Layers,
    Properties,
    Flatten,
    // PDF far-right always-visible utilities
    PdfSave,
    PdfUndo,
    PdfRedo,
    PdfPrint,
    PdfExportMenu,
    // EPUB
    EpubToc,
    EpubAa,
    EpubBookmarks,
    EpubSearch,
    EpubMarkFinished,
    // Markdown / LaTeX
    MdModePreview,
    MdModeSplit,
    MdModeEdit,
    MdHeadingsMenu,
    MdBold,
    MdItalic,
    MdCode,
    MdList,
    MdLink,
    MdTable,
    LatexSection,
    LatexBold,
    LatexEmph,
    LatexMath,
    LatexEq,
    LatexFrac,
    LatexSum,
    LatexList,
    CodeFontDown,
    CodeFontUp,
    MdPopOut,
    MdSave,
    MdReload,
    MdTogglePaginated,
    // Word
    WordOutline,
    WordAa,
    WordSearch,
    WordReload,
    // Comic
    ComicThumbnails,
    ComicRtl,
    ComicLayout(ComicLayoutMode),
    ComicCoverFirst,
    ComicFitMenu,
    ComicCrispUpscale,
    ComicReload,
    // Shared non-PDF primary right action
    DocExportPrint,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum Row2PopoverItem {
    Shape(MouseMode),
    Color(AnnotationColor),
    StrokeWidth(usize),
    FormText,
    FormCheckbox,
    InsertBlankAfter,
    InsertBlankBefore,
    InsertPdf,
    CreateFromImages,
    SplitExtractRange,
    SplitSinglePages,
    HeaderFooterModal,
    PageNumberModal,
    MdH1,
    MdH2,
    MdH3,
    ComicFit(ComicFitMode),
}

#[derive(Clone)]
pub(super) struct Row2Btn {
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) w: u32,
    pub(super) h: u32,
    pub(super) action: Row2Action,
    pub(super) label: Option<String>,
    pub(super) icon: Option<UiIcon>,
    pub(super) active: bool,
    pub(super) dimmed: bool,
    pub(super) danger: bool,
    pub(super) primary: bool,
    pub(super) dropdown: bool,
    pub(super) dirty_dot: bool,
    pub(super) swatch_rgb: Option<u32>,
    pub(super) in_segmented: bool,
}

pub(super) struct Row2Layout {
    pub(super) buttons: Vec<Row2Btn>,
    pub(super) seg_box: Option<(i32, i32, u32, u32)>,
    pub(super) dividers: Vec<i32>,
}

struct BtnSpec {
    action: Row2Action,
    label: Option<String>,
    icon: Option<UiIcon>,
    active: bool,
    dimmed: bool,
    danger: bool,
    primary: bool,
    dropdown: bool,
    dirty_dot: bool,
    swatch_rgb: Option<u32>,
    in_segmented: bool,
}

impl BtnSpec {
    fn txt(action: Row2Action, label: impl Into<String>) -> Self {
        Self {
            action,
            label: Some(label.into()),
            icon: None,
            active: false,
            dimmed: false,
            danger: false,
            primary: false,
            dropdown: false,
            dirty_dot: false,
            swatch_rgb: None,
            in_segmented: false,
        }
    }

    fn ic_txt(action: Row2Action, icon: UiIcon, label: impl Into<String>) -> Self {
        Self {
            action,
            label: Some(label.into()),
            icon: Some(icon),
            active: false,
            dimmed: false,
            danger: false,
            primary: false,
            dropdown: false,
            dirty_dot: false,
            swatch_rgb: None,
            in_segmented: false,
        }
    }

    fn ic(action: Row2Action, icon: UiIcon) -> Self {
        Self {
            action,
            label: None,
            icon: Some(icon),
            active: false,
            dimmed: false,
            danger: false,
            primary: false,
            dropdown: false,
            dirty_dot: false,
            swatch_rgb: None,
            in_segmented: false,
        }
    }

    fn active(mut self, v: bool) -> Self {
        self.active = v;
        self
    }

    fn dimmed(mut self, v: bool) -> Self {
        self.dimmed = v;
        self
    }

    fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    fn primary(mut self) -> Self {
        self.primary = true;
        self
    }

    fn dropdown(mut self) -> Self {
        self.dropdown = true;
        self
    }

    fn dirty_dot(mut self, v: bool) -> Self {
        self.dirty_dot = v;
        self
    }

    fn swatch(mut self, rgb: u32) -> Self {
        self.swatch_rgb = Some(rgb);
        self
    }

    fn segmented(mut self) -> Self {
        self.in_segmented = true;
        self
    }
}

#[inline]
fn pt_in(x: i32, y: i32, r: (i32, i32, u32, u32)) -> bool {
    x >= r.0 && x < r.0 + r.2 as i32 && y >= r.1 && y < r.1 + r.3 as i32
}

fn measure_btn_width(spec: &BtnSpec, font_sz: f32, icon_sz: u32, s: f32) -> u32 {
    let pad_x = if spec.in_segmented {
        (8.0 * s).round() as u32
    } else {
        (7.0 * s).round() as u32
    };
    let mut w = pad_x * 2;
    let mut items = 0u32;
    if spec.icon.is_some() {
        w += icon_sz;
        items += 1;
    }
    if spec.swatch_rgb.is_some() {
        w += (10.0 * s).round().max(8.0) as u32;
        items += 1;
    }
    if let Some(ref lbl) = spec.label {
        w += measure_text(lbl, font_sz, spec.active || spec.primary).ceil() as u32;
        items += 1;
    }
    if spec.dirty_dot {
        w += (8.0 * s).round().max(6.0) as u32;
    }
    if spec.dropdown {
        w += (10.0 * s).round().max(8.0) as u32;
    }
    if items > 1 {
        w += (items - 1) * (4.0 * s).round().max(3.0) as u32;
    }
    if spec.icon.is_some() && spec.label.is_none() && spec.swatch_rgb.is_none() && !spec.dropdown {
        w = w.max((24.0 * s).round() as u32);
    }
    w
}

pub(super) fn popover_trigger_action(pop: Row2Popover) -> Row2Action {
    match pop {
        Row2Popover::Shapes => Row2Action::ShapesMenu,
        Row2Popover::Color => Row2Action::ColorMenu,
        Row2Popover::Stroke => Row2Action::StrokeMenu,
        Row2Popover::Form => Row2Action::FormMenu,
        Row2Popover::Insert => Row2Action::InsertMenu,
        Row2Popover::Split => Row2Action::SplitMenu,
        Row2Popover::HeaderFooterNum => Row2Action::HeaderFooterNumMenu,
        Row2Popover::MdHeadings => Row2Action::MdHeadingsMenu,
        Row2Popover::ComicFit => Row2Action::ComicFitMenu,
    }
}

impl Row2Action {
    pub(super) fn tooltip(self) -> &'static str {
        match self {
            Row2Action::PdfUndo => "Undo (Ctrl+Z)",
            Row2Action::PdfRedo => "Redo (Ctrl+Y)",
            Row2Action::PdfSave | Row2Action::MdSave => "Save Document (Ctrl+S)",
            Row2Action::PdfPrint => "Print Document (Ctrl+P)",
            Row2Action::PdfExportMenu | Row2Action::DocExportPrint => "Export Document",
            Row2Action::ScreenCapture => "Screen Capture (drag region to copy or save PNG)",
            Row2Action::MdTogglePaginated => "Toggle Paginated Sheet Preview (A4 pages)",
            Row2Action::Redact => "Permanent Redact (irreversible)",
            _ => "",
        }
    }
}

fn format_stroke_short(w: f32) -> &'static str {
    if w < 1.5 {
        "1 pt"
    } else if w < 2.8 {
        "2 pt"
    } else if w < 4.2 {
        "3.5 pt"
    } else if w < 5.5 {
        "5 pt"
    } else if w < 7.0 {
        "6 pt"
    } else if w < 9.0 {
        "8 pt"
    } else if w < 11.0 {
        "10 pt"
    } else {
        "12 pt"
    }
}

impl<'a> PdfViewerApp<'a> {
    pub(super) fn row2_widget_rect(
        &self,
        action: Row2Action,
        buf_w: u32,
        row1_h: u32,
        row2_h: u32,
        sf: f64,
    ) -> Option<(i32, i32, u32, u32)> {
        if row2_h == 0 || self.active_screen() != ActiveScreen::Document {
            return None;
        }
        let lay = self.compute_docubench_row2_layout(buf_w, row1_h, row2_h, sf);
        lay.buttons
            .into_iter()
            .find(|b| b.action == action)
            .map(|b| (b.x, b.y, b.w, b.h))
    }

    fn active_editor_dims(&self, sf: f64) -> (u32, f32) {
        if let Some(w) = self.window.as_ref() {
            let sz = w.inner_size();
            let top_h = self.top_bars_height_px(sf);
            let bot_h = self.status_bar_height_px(sf);
            let ew = (sz.width / 2).max(200);
            let eh = sz.height.saturating_sub(top_h + bot_h).max(200) as f32;
            (ew, eh)
        } else {
            (520, 620.0)
        }
    }

    fn toggle_row2_popover(&mut self, pop: Row2Popover) {
        if self.active_row2_popover == Some(pop) {
            self.active_row2_popover = None;
        } else {
            self.close_all_popovers();
            self.active_row2_popover = Some(pop);
        }
        self.request_redraw();
    }

    fn row2_popover_rows(&self, pop: Row2Popover) -> Vec<(Row2PopoverItem, String, bool, Option<u32>)> {
        match pop {
            Row2Popover::Shapes => vec![
                (
                    Row2PopoverItem::Shape(MouseMode::RectShape),
                    "Rectangle".to_string(),
                    self.mouse_mode == MouseMode::RectShape,
                    None,
                ),
                (
                    Row2PopoverItem::Shape(MouseMode::ArrowShape),
                    "Arrow".to_string(),
                    self.mouse_mode == MouseMode::ArrowShape,
                    None,
                ),
                (
                    Row2PopoverItem::Shape(MouseMode::CircleShape),
                    "Circle / Ellipse".to_string(),
                    self.mouse_mode == MouseMode::CircleShape,
                    None,
                ),
                (
                    Row2PopoverItem::Shape(MouseMode::LineShape),
                    "Straight Line".to_string(),
                    self.mouse_mode == MouseMode::LineShape,
                    None,
                ),
            ],
            Row2Popover::Color => AnnotationColor::ALL
                .iter()
                .map(|&c| {
                    (
                        Row2PopoverItem::Color(c),
                        c.label().to_string(),
                        self.annotation_color == c,
                        Some(c.u32_rgb()),
                    )
                })
                .collect(),
            Row2Popover::Stroke => STROKE_WIDTH_PRESETS
                .iter()
                .enumerate()
                .map(|(i, &(w, lbl))| {
                    let act = (self.annotation_stroke_width - w).abs() < 0.4;
                    (Row2PopoverItem::StrokeWidth(i), lbl.to_string(), act, None)
                })
                .collect(),
            Row2Popover::Form => vec![
                (
                    Row2PopoverItem::FormText,
                    "Add Text Field".to_string(),
                    self.mouse_mode == MouseMode::AddFormText,
                    None,
                ),
                (
                    Row2PopoverItem::FormCheckbox,
                    "Add Checkbox".to_string(),
                    self.mouse_mode == MouseMode::AddFormCheckbox,
                    None,
                ),
            ],
            Row2Popover::Insert => vec![
                (Row2PopoverItem::InsertBlankAfter, "Blank Page After".to_string(), false, None),
                (Row2PopoverItem::InsertBlankBefore, "Blank Page Before".to_string(), false, None),
                (Row2PopoverItem::InsertPdf, "Insert PDF Pages...".to_string(), false, None),
                (Row2PopoverItem::CreateFromImages, "Create PDF from Images...".to_string(), false, None),
            ],
            Row2Popover::Split => vec![
                (Row2PopoverItem::SplitExtractRange, "Extract Page Range...".to_string(), false, None),
                (Row2PopoverItem::SplitSinglePages, "Split to Single-Page PDFs...".to_string(), false, None),
            ],
            Row2Popover::HeaderFooterNum => vec![
                (Row2PopoverItem::HeaderFooterModal, "Header & Footer (H)...".to_string(), false, None),
                (Row2PopoverItem::PageNumberModal, "Page Numbering (N)...".to_string(), false, None),
            ],
            Row2Popover::MdHeadings => vec![
                (Row2PopoverItem::MdH1, "Heading 1 (# H1)".to_string(), false, None),
                (Row2PopoverItem::MdH2, "Heading 2 (## H2)".to_string(), false, None),
                (Row2PopoverItem::MdH3, "Heading 3 (### H3)".to_string(), false, None),
            ],
            Row2Popover::ComicFit => [ComicFitMode::FitPage, ComicFitMode::FitWidth, ComicFitMode::FitHeight]
                .iter()
                .map(|&m| {
                    (
                        Row2PopoverItem::ComicFit(m),
                        m.label().to_string(),
                        self.comic.prefs.fit_mode == m,
                        None,
                    )
                })
                .collect(),
        }
    }

    pub(super) fn compute_docubench_row2_layout(
        &self,
        buf_w: u32,
        row1_h: u32,
        row2_h: u32,
        sf: f64,
    ) -> Row2Layout {
        let mut buttons = Vec::new();
        let mut dividers = Vec::new();
        let mut seg_box = None;
        if row2_h == 0 || self.active_screen() != ActiveScreen::Document {
            return Row2Layout { buttons, seg_box, dividers };
        }
        let s = sf as f32;
        let top_y = row1_h as i32;
        let btn_h = row2_h.saturating_sub((8.0 * s).round() as u32).max(20);
        let btn_y = top_y + ((row2_h.saturating_sub(btn_h)) / 2) as i32;
        let font_sz = (11.0 * s).clamp(9.0, 17.0);
        let icon_sz = (12.0 * s).round().clamp(10.0, 20.0) as u32;
        let pad_edge = (8.0 * s).round() as i32;
        let gap = (3.0 * s).round() as i32;
        let div_pad = (6.0 * s).round() as i32;

        let kind = self.active_doc_kind();
        let pop = self.active_row2_popover;
        let seg_specs: Vec<BtnSpec>;
        let center_specs: Vec<BtnSpec>;
        let right_specs: Vec<BtnSpec>;

        match kind {
            DocKind::Pdf => {
                let has_doc = self.doc.is_some();
                seg_specs = PdfWorkspaceMode::ALL
                    .iter()
                    .map(|&m| BtnSpec::txt(Row2Action::PdfMode(m), m.label()).segmented().active(self.pdf_mode == m))
                    .collect();
                center_specs = match self.pdf_mode {
                    PdfWorkspaceMode::Read => vec![
                        BtnSpec::ic_txt(Row2Action::Select, UiIcon::Select, "Select")
                            .active(self.mouse_mode == MouseMode::Select),
                        BtnSpec::ic_txt(Row2Action::Hand, UiIcon::Hand, "Hand")
                            .active(self.mouse_mode == MouseMode::Hand),
                        BtnSpec::ic_txt(Row2Action::Search, UiIcon::Search, "Search")
                            .active(matches!(self.input_mode, InputMode::SearchText { .. }))
                            .dimmed(!has_doc),
                        BtnSpec::ic_txt(Row2Action::Bookmark, UiIcon::Sidebar, "Bookmark")
                            .active(
                                self.show_bookmarks
                                    && self.left_sidebar_panel == super::left_rail::LeftSidebarPanel::Bookmarks,
                            )
                            .dimmed(!has_doc),
                        BtnSpec::txt(Row2Action::Measure, "Measure")
                            .active(self.mouse_mode == MouseMode::Measure)
                            .dimmed(!has_doc),
                        BtnSpec::txt(Row2Action::Compare, "Compare")
                            .active(self.compare_mode.is_some())
                            .dimmed(!has_doc),
                        BtnSpec::ic_txt(Row2Action::TextView, UiIcon::TextView, "Text View")
                            .active(self.view.view_mode == ViewMode::TextView)
                            .dimmed(!has_doc),
                    ],
                    PdfWorkspaceMode::Annotate => {
                        let is_shape = matches!(
                            self.mouse_mode,
                            MouseMode::RectShape
                                | MouseMode::ArrowShape
                                | MouseMode::CircleShape
                                | MouseMode::LineShape
                        );
                        vec![
                            BtnSpec::ic_txt(Row2Action::Highlight, UiIcon::Highlight, "Highlight")
                                .active(self.mouse_mode == MouseMode::Highlight)
                                .dimmed(!has_doc),
                            BtnSpec::txt(Row2Action::Underline, "Underline")
                                .active(self.mouse_mode == MouseMode::Underline)
                                .dimmed(!has_doc),
                            BtnSpec::txt(Row2Action::Strike, "Strike")
                                .active(self.mouse_mode == MouseMode::Strikethrough)
                                .dimmed(!has_doc),
                            BtnSpec::txt(Row2Action::StickyNote, "Note")
                                .active(self.mouse_mode == MouseMode::StickyNote)
                                .dimmed(!has_doc),
                            BtnSpec::txt(Row2Action::InkPen, "Pen")
                                .active(self.mouse_mode == MouseMode::InkPen)
                                .dimmed(!has_doc),
                            BtnSpec::txt(Row2Action::FreeText, "Text Box")
                                .active(self.mouse_mode == MouseMode::FreeText)
                                .dimmed(!has_doc),
                            BtnSpec::txt(Row2Action::ShapesMenu, "Shapes")
                                .dropdown()
                                .active(is_shape || pop == Some(Row2Popover::Shapes))
                                .dimmed(!has_doc),
                            BtnSpec::txt(Row2Action::ColorMenu, self.annotation_color.label())
                                .swatch(self.annotation_color.u32_rgb())
                                .dropdown()
                                .active(pop == Some(Row2Popover::Color))
                                .dimmed(!has_doc),
                            BtnSpec::txt(Row2Action::StrokeMenu, format_stroke_short(self.annotation_stroke_width))
                                .dropdown()
                                .active(pop == Some(Row2Popover::Stroke))
                                .dimmed(!has_doc),
                            BtnSpec::ic_txt(Row2Action::ScreenCapture, UiIcon::Crop, "Capture")
                                .active(
                                    self.mouse_mode == MouseMode::ScreenCapture
                                        || self.screen_capture.is_some(),
                                )
                                .dimmed(!has_doc),
                        ]
                    }
                    PdfWorkspaceMode::Edit => {
                        let is_form = matches!(
                            self.mouse_mode,
                            MouseMode::AddFormText | MouseMode::AddFormCheckbox
                        );
                        vec![
                            BtnSpec::txt(Row2Action::EditObjects, "Edit Objects")
                                .active(
                                    self.mouse_mode == MouseMode::EditObject
                                        || matches!(self.inspector_panel, super::inspector::InspectorPanel::ObjectEdit(_)),
                                )
                                .dimmed(!has_doc),
                            BtnSpec::txt(Row2Action::Whiteout, "Whiteout")
                                .active(self.mouse_mode == MouseMode::Whiteout)
                                .dimmed(!has_doc),
                            BtnSpec::txt(Row2Action::InsertImage, "Insert Image")
                                .active(self.mouse_mode == MouseMode::InsertImage)
                                .dimmed(!has_doc),
                            BtnSpec::txt(Row2Action::AddLink, "Add Link")
                                .active(self.mouse_mode == MouseMode::AddLink)
                                .dimmed(!has_doc),
                            BtnSpec::ic_txt(Row2Action::Stamp, UiIcon::Stamp, "Stamp")
                                .active(
                                    self.stamp_manager_modal.is_some()
                                        || matches!(self.inspector_panel, super::inspector::InspectorPanel::Stamps(_))
                                        || self.mouse_mode == MouseMode::StampImage,
                                )
                                .dimmed(!has_doc),
                            BtnSpec::txt(Row2Action::FormMenu, "Form")
                                .dropdown()
                                .active(is_form || pop == Some(Row2Popover::Form))
                                .dimmed(!has_doc),
                            BtnSpec::ic_txt(Row2Action::Redact, UiIcon::Redact, "Redact")
                                .danger()
                                .active(self.mouse_mode == MouseMode::Redact)
                                .dimmed(!has_doc),
                        ]
                    }
                    PdfWorkspaceMode::Pages => vec![
                        BtnSpec::ic_txt(Row2Action::Rotate90, UiIcon::Rotate, "Rotate 90°")
                            .dimmed(!has_doc),
                        BtnSpec::ic_txt(Row2Action::Crop, UiIcon::Crop, "Crop")
                            .active(self.mouse_mode == MouseMode::Crop)
                            .dimmed(!has_doc),
                        BtnSpec::txt(Row2Action::Deskew, "Deskew")
                            .active(
                                self.deskew_bar.is_some()
                                    || matches!(self.inspector_panel, super::inspector::InspectorPanel::Deskew),
                            )
                            .dimmed(!has_doc),
                        BtnSpec::txt(Row2Action::InsertMenu, "Insert")
                            .dropdown()
                            .active(pop == Some(Row2Popover::Insert))
                            .dimmed(!has_doc),
                        BtnSpec::ic_txt(Row2Action::DeletePage, UiIcon::Trash, "Delete")
                            .dimmed(!has_doc),
                        BtnSpec::txt(Row2Action::SplitMenu, "Split")
                            .dropdown()
                            .active(pop == Some(Row2Popover::Split))
                            .dimmed(!has_doc),
                        BtnSpec::txt(Row2Action::Combine, "Combine"),
                        BtnSpec::txt(Row2Action::HeaderFooterNumMenu, "Headers / Page #")
                            .dropdown()
                            .active(pop == Some(Row2Popover::HeaderFooterNum))
                            .dimmed(!has_doc),
                        BtnSpec::ic_txt(Row2Action::Grid, UiIcon::Grid, "Grid")
                            .active(self.view.view_mode == ViewMode::ThumbnailGrid)
                            .dimmed(!has_doc),
                    ],
                    PdfWorkspaceMode::Tools => vec![
                        BtnSpec::txt(Row2Action::Ocr, "OCR")
                            .active(
                                self.ocr_modal.is_some()
                                    || matches!(self.inspector_panel, super::inspector::InspectorPanel::Ocr(_)),
                            )
                            .dimmed(!has_doc),
                        BtnSpec::txt(Row2Action::DataScrape, "Data Scrape")
                            .active(matches!(
                                self.inspector_panel,
                                super::inspector::InspectorPanel::Scrape(_)
                            ))
                            .dimmed(!has_doc),
                        BtnSpec::txt(Row2Action::Optimize, "Optimize")
                            .active(
                                matches!(self.input_mode, InputMode::OptimizePrompt { .. })
                                    || matches!(self.inspector_panel, super::inspector::InspectorPanel::Optimize(_)),
                            )
                            .dimmed(!has_doc),
                        BtnSpec::txt(Row2Action::Watermark, "Watermark")
                            .active(
                                self.watermark_modal.is_some()
                                    || matches!(self.inspector_panel, super::inspector::InspectorPanel::Watermark(_)),
                            )
                            .dimmed(!has_doc),
                        BtnSpec::txt(Row2Action::SignProtectMenu, "Sign & Protect")
                            .active(matches!(
                                self.inspector_panel,
                                super::inspector::InspectorPanel::Security(_)
                            ))
                            .dimmed(!has_doc),
                        BtnSpec::ic_txt(Row2Action::Layers, UiIcon::Layers, "Layers")
                            .active(
                                self.show_bookmarks
                                    && self.left_sidebar_panel == super::left_rail::LeftSidebarPanel::Layers,
                            )
                            .dimmed(!has_doc),
                        BtnSpec::txt(Row2Action::Properties, "Properties")
                            .active(self.doc_props_modal.is_some())
                            .dimmed(!has_doc),
                        BtnSpec::txt(Row2Action::Flatten, "Flatten").dimmed(!has_doc),
                    ],
                };
                right_specs = vec![
                    BtnSpec::ic_txt(Row2Action::PdfSave, UiIcon::Save, "Save")
                        .dirty_dot(self.history.has_unsaved_edits)
                        .dimmed(!has_doc),
                    BtnSpec::ic(Row2Action::PdfUndo, UiIcon::Undo)
                        .dimmed(self.history.undo_stack.is_empty()),
                    BtnSpec::ic(Row2Action::PdfRedo, UiIcon::Redo)
                        .dimmed(self.history.redo_stack.is_empty()),
                    BtnSpec::ic_txt(Row2Action::PdfPrint, UiIcon::Print, "Print")
                        .dimmed(!has_doc),
                    BtnSpec::ic_txt(Row2Action::PdfExportMenu, UiIcon::Export, "Export")
                        .primary()
                        .active(matches!(self.inspector_panel, super::inspector::InspectorPanel::Export(_)))
                        .dimmed(!has_doc),
                ];
            }
            DocKind::Epub => {
                seg_specs = Vec::new();
                center_specs = vec![
                    BtnSpec::ic_txt(Row2Action::EpubToc, UiIcon::Sidebar, "TOC")
                        .active(self.show_bookmarks && self.book_sidebar_tab == BookSidebarTab::Contents),
                    BtnSpec::txt(Row2Action::EpubAa, "Aa Typography")
                        .active(self.show_aa_popover),
                    BtnSpec::txt(Row2Action::EpubBookmarks, "Bookmarks")
                        .active(self.show_bookmarks && self.book_sidebar_tab == BookSidebarTab::Bookmarks),
                    BtnSpec::ic_txt(Row2Action::EpubSearch, UiIcon::Search, "Search")
                        .active(matches!(self.input_mode, InputMode::SearchText { .. })),
                    BtnSpec::ic_txt(Row2Action::EpubMarkFinished, UiIcon::Check, "Mark Finished"),
                ];
                right_specs = vec![
                    BtnSpec::ic_txt(Row2Action::DocExportPrint, UiIcon::Export, "Export / Print").primary(),
                ];
            }
            DocKind::Markdown => {
                seg_specs = vec![
                    BtnSpec::txt(Row2Action::MdModePreview, "Preview")
                        .segmented()
                        .active(self.md_editor_mode == MdEditorMode::Preview),
                    BtnSpec::txt(Row2Action::MdModeSplit, "Split")
                        .segmented()
                        .active(self.md_editor_mode == MdEditorMode::Split),
                    BtnSpec::txt(Row2Action::MdModeEdit, "Edit")
                        .segmented()
                        .active(self.md_editor_mode == MdEditorMode::Edit),
                ];
                center_specs = vec![
                    BtnSpec::txt(Row2Action::MdHeadingsMenu, "H1-H3")
                        .dropdown()
                        .active(pop == Some(Row2Popover::MdHeadings)),
                    BtnSpec::txt(Row2Action::MdBold, "Bold"),
                    BtnSpec::txt(Row2Action::MdItalic, "Italic"),
                    BtnSpec::txt(Row2Action::MdCode, "Code"),
                    BtnSpec::txt(Row2Action::MdList, "List"),
                    BtnSpec::txt(Row2Action::MdLink, "Link"),
                    BtnSpec::txt(Row2Action::MdTable, "Table"),
                    BtnSpec::txt(Row2Action::CodeFontDown, "A-"),
                    BtnSpec::txt(Row2Action::CodeFontUp, "A+"),
                    BtnSpec::txt(Row2Action::MdTogglePaginated, "Paginated")
                        .active(self.md_paginated_view),
                    BtnSpec::txt(Row2Action::MdPopOut, if self.editor_popout.is_some() { "Dock" } else { "Pop Out" }),
                    BtnSpec::ic_txt(Row2Action::MdSave, UiIcon::Save, "Save")
                        .dirty_dot(self.history.has_unsaved_edits),
                    BtnSpec::txt(Row2Action::MdReload, "Reload"),
                ];
                right_specs = vec![
                    BtnSpec::ic_txt(Row2Action::PdfPrint, UiIcon::Print, "Print"),
                    BtnSpec::ic_txt(Row2Action::DocExportPrint, UiIcon::Export, "Export").primary(),
                ];
            }
            DocKind::LaTeX => {
                seg_specs = vec![
                    BtnSpec::txt(Row2Action::MdModePreview, "Preview")
                        .segmented()
                        .active(self.md_editor_mode == MdEditorMode::Preview),
                    BtnSpec::txt(Row2Action::MdModeSplit, "Split")
                        .segmented()
                        .active(self.md_editor_mode == MdEditorMode::Split),
                    BtnSpec::txt(Row2Action::MdModeEdit, "Edit")
                        .segmented()
                        .active(self.md_editor_mode == MdEditorMode::Edit),
                ];
                center_specs = vec![
                    BtnSpec::txt(Row2Action::LatexSection, "\\section"),
                    BtnSpec::txt(Row2Action::LatexBold, "\\textbf"),
                    BtnSpec::txt(Row2Action::LatexEmph, "\\emph"),
                    BtnSpec::txt(Row2Action::LatexMath, "$x$"),
                    BtnSpec::txt(Row2Action::LatexEq, "Equation"),
                    BtnSpec::txt(Row2Action::LatexFrac, "\\frac"),
                    BtnSpec::txt(Row2Action::LatexSum, "\\sum"),
                    BtnSpec::txt(Row2Action::LatexList, "List"),
                    BtnSpec::txt(Row2Action::CodeFontDown, "A-"),
                    BtnSpec::txt(Row2Action::CodeFontUp, "A+"),
                    BtnSpec::txt(Row2Action::MdTogglePaginated, "Paginated")
                        .active(self.md_paginated_view),
                    BtnSpec::txt(Row2Action::MdPopOut, if self.editor_popout.is_some() { "Dock" } else { "Pop Out" }),
                    BtnSpec::ic_txt(Row2Action::MdSave, UiIcon::Save, "Save")
                        .dirty_dot(self.history.has_unsaved_edits),
                    BtnSpec::txt(Row2Action::MdReload, "Reload"),
                ];
                right_specs = vec![
                    BtnSpec::ic_txt(Row2Action::PdfPrint, UiIcon::Print, "Print"),
                    BtnSpec::ic_txt(Row2Action::DocExportPrint, UiIcon::Export, "Export").primary(),
                ];
            }
            DocKind::Word => {
                seg_specs = Vec::new();
                center_specs = vec![
                    BtnSpec::ic_txt(Row2Action::WordOutline, UiIcon::Sidebar, "Outline")
                        .active(self.show_bookmarks),
                    BtnSpec::txt(Row2Action::WordAa, "Aa Typography")
                        .active(self.show_aa_popover),
                    BtnSpec::ic_txt(Row2Action::WordSearch, UiIcon::Search, "Search")
                        .active(matches!(self.input_mode, InputMode::SearchText { .. })),
                    BtnSpec::txt(Row2Action::MdTogglePaginated, "Paginated")
                        .active(self.md_paginated_view),
                    BtnSpec::txt(Row2Action::WordReload, "Reload"),
                ];
                right_specs = vec![
                    BtnSpec::ic_txt(Row2Action::PdfPrint, UiIcon::Print, "Print"),
                    BtnSpec::ic_txt(Row2Action::DocExportPrint, UiIcon::Export, "Export").primary(),
                ];
            }
            DocKind::Comic => {
                seg_specs = vec![
                    BtnSpec::txt(Row2Action::ComicLayout(ComicLayoutMode::SinglePage), "Single")
                        .segmented()
                        .active(self.comic.prefs.layout_mode == ComicLayoutMode::SinglePage),
                    BtnSpec::txt(Row2Action::ComicLayout(ComicLayoutMode::TwoPageSpread), "Spread")
                        .segmented()
                        .active(self.comic.prefs.layout_mode == ComicLayoutMode::TwoPageSpread),
                    BtnSpec::txt(Row2Action::ComicLayout(ComicLayoutMode::VerticalStrip), "Strip")
                        .segmented()
                        .active(self.comic.prefs.layout_mode == ComicLayoutMode::VerticalStrip),
                ];
                center_specs = vec![
                    BtnSpec::ic_txt(Row2Action::ComicThumbnails, UiIcon::Sidebar, "Thumbnails")
                        .active(self.show_bookmarks),
                    BtnSpec::txt(Row2Action::ComicRtl, if self.comic.prefs.rtl_manga { "RTL" } else { "LTR" })
                        .active(self.comic.prefs.rtl_manga),
                    BtnSpec::txt(Row2Action::ComicCoverFirst, "Cover 1st")
                        .active(self.comic.prefs.cover_first),
                    BtnSpec::txt(Row2Action::ComicFitMenu, self.comic.prefs.fit_mode.short_label())
                        .dropdown()
                        .active(pop == Some(Row2Popover::ComicFit)),
                    BtnSpec::txt(Row2Action::ComicCrispUpscale, "Crisp Upscale")
                        .active(self.comic.prefs.crisp_upscale),
                    BtnSpec::txt(Row2Action::ComicReload, "Reload"),
                ];
                right_specs = Vec::new();
            }
        }

        // 1. Anchor right cluster right-to-left FIRST so center never overlaps it.
        let mut rx = buf_w as i32 - pad_edge;
        let mut right_placed: Vec<Row2Btn> = Vec::with_capacity(right_specs.len());
        for spec in right_specs.into_iter().rev() {
            let bw = measure_btn_width(&spec, font_sz, icon_sz, s);
            let bx = rx - bw as i32;
            rx = bx - gap;
            right_placed.push(Row2Btn {
                x: bx,
                y: btn_y,
                w: bw,
                h: btn_h,
                action: spec.action,
                label: spec.label,
                icon: spec.icon,
                active: spec.active,
                dimmed: spec.dimmed,
                danger: spec.danger,
                primary: spec.primary,
                dropdown: spec.dropdown,
                dirty_dot: spec.dirty_dot,
                swatch_rgb: spec.swatch_rgb,
                in_segmented: spec.in_segmented,
            });
        }
        right_placed.reverse();
        let right_min_x = if right_placed.is_empty() {
            buf_w as i32 - pad_edge
        } else {
            rx + gap - div_pad
        };
        if !right_placed.is_empty() {
            dividers.push(right_min_x);
        }

        // 2. Lay out left segmented mode pill group (PDF / MD / LaTeX / Comic).
        let mut cx = pad_edge;
        if !seg_specs.is_empty() {
            let seg_pad = (2.0 * s).round().max(2.0) as i32;
            let seg_x0 = cx;
            cx += seg_pad;
            let seg_btn_h = btn_h.saturating_sub((seg_pad * 2) as u32).max(16);
            let seg_btn_y = btn_y + seg_pad;
            for (i, spec) in seg_specs.into_iter().enumerate() {
                if i > 0 {
                    cx += (1.0 * s).round().max(1.0) as i32;
                }
                let bw = measure_btn_width(&spec, font_sz, icon_sz, s);
                buttons.push(Row2Btn {
                    x: cx,
                    y: seg_btn_y,
                    w: bw,
                    h: seg_btn_h,
                    action: spec.action,
                    label: spec.label,
                    icon: spec.icon,
                    active: spec.active,
                    dimmed: spec.dimmed,
                    danger: spec.danger,
                    primary: spec.primary,
                    dropdown: spec.dropdown,
                    dirty_dot: spec.dirty_dot,
                    swatch_rgb: spec.swatch_rgb,
                    in_segmented: true,
                });
                cx += bw as i32;
            }
            cx += seg_pad;
            seg_box = Some((seg_x0, btn_y, (cx - seg_x0).max(0) as u32, btn_h));
            cx += div_pad;
            dividers.push(cx);
            cx += div_pad;
        }

        // 3. Center-align contextual ribbon controls cleanly inside `[cx, center_limit]`.
        let left_start = cx;
        let center_limit = right_min_x - (4.0 * s).round() as i32;
        let avail_w = (center_limit - left_start).max(0) as u32;
        let mut fitting: Vec<(BtnSpec, u32)> = Vec::with_capacity(center_specs.len());
        let mut used_w = 0u32;
        for spec in center_specs {
            let bw = measure_btn_width(&spec, font_sz, icon_sz, s);
            let step = if fitting.is_empty() { bw } else { gap as u32 + bw };
            if used_w + step > avail_w {
                break;
            }
            used_w += step;
            fitting.push((spec, bw));
        }
        let mut center_x = left_start + ((avail_w.saturating_sub(used_w)) / 2) as i32;
        for (spec, bw) in fitting {
            buttons.push(Row2Btn {
                x: center_x,
                y: btn_y,
                w: bw,
                h: btn_h,
                action: spec.action,
                label: spec.label,
                icon: spec.icon,
                active: spec.active,
                dimmed: spec.dimmed,
                danger: spec.danger,
                primary: spec.primary,
                dropdown: spec.dropdown,
                dirty_dot: spec.dirty_dot,
                swatch_rgb: spec.swatch_rgb,
                in_segmented: false,
            });
            center_x += bw as i32 + gap;
        }

        buttons.extend(right_placed);
        Row2Layout { buttons, seg_box, dividers }
    }

    #[inline(never)]
    pub(super) fn draw_docubench_row2(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        row1_h: u32,
        row2_h: u32,
        sf: f64,
    ) {
        if row2_h == 0 || self.active_screen() != ActiveScreen::Document {
            return;
        }
        let theme = self.ui_theme();
        let s = sf as f32;
        let top_y = row1_h as i32;
        fill_rect_clipped(buffer, buf_w, buf_h, 0, top_y, buf_w, row2_h, theme.topbar_bg);
        fill_rect_clipped(
            buffer,
            buf_w,
            buf_h,
            0,
            top_y + row2_h.saturating_sub(1) as i32,
            buf_w,
            1,
            theme.divider,
        );

        let lay = self.compute_docubench_row2_layout(buf_w, row1_h, row2_h, sf);
        let font_sz = (11.0 * s).clamp(9.0, 17.0);
        let icon_sz = (12.0 * s).round().clamp(10.0, 20.0) as u32;
        let rad = (4.5 * s).clamp(3.0, 7.0);

        if let Some((sx, sy, sw, sh)) = lay.seg_box {
            fill_rounded_rect(buffer, buf_w, buf_h, sx, sy, sw, sh, rad + 1.0, theme.surface_elevated);
            stroke_rounded_rect(buffer, buf_w, buf_h, sx, sy, sw, sh, rad + 1.0, theme.border_subtle);
        }

        let div_h = ((row2_h as f32 * 0.50).round() as u32).max((16.0 * s).round() as u32);
        let div_y = top_y + ((row2_h.saturating_sub(div_h)) / 2) as i32;
        for dx in lay.dividers {
            fill_rect_clipped(buffer, buf_w, buf_h, dx, div_y, 1, div_h, theme.divider);
        }

        for b in &lay.buttons {
            let hov = !b.dimmed && self.hovered_widget == Some(UiHit::Row2(b.action));
            let b_rad = if b.in_segmented { (rad - 1.0).max(2.5) } else { rad };

            let (bg, border, fg) = if b.primary {
                if b.dimmed {
                    (theme.surface_elevated, Some(theme.border_subtle), theme.text_muted)
                } else {
                    (theme.accent, Some(theme.accent), theme.text_on_accent)
                }
            } else if b.danger {
                if b.active {
                    (theme.danger, Some(theme.danger), 0xFFFFFF)
                } else if hov {
                    (theme.hover_bg, Some(theme.danger), theme.danger)
                } else {
                    (0, None, if b.dimmed { theme.text_muted } else { theme.danger })
                }
            } else if b.active {
                (theme.accent_soft_bg, Some(theme.accent), theme.accent_soft_fg)
            } else if hov {
                (theme.hover_bg, Some(theme.border_subtle), theme.text_primary)
            } else if b.dimmed {
                (0, None, theme.text_muted)
            } else {
                (0, None, theme.text_secondary)
            };

            if bg != 0 {
                fill_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, b_rad, bg);
            }
            if let Some(bc) = border {
                stroke_rounded_rect(buffer, buf_w, buf_h, b.x, b.y, b.w, b.h, b_rad, bc);
            }

            let pad_x = if b.in_segmented {
                (8.0 * s).round() as i32
            } else {
                (7.0 * s).round() as i32
            };
            let item_gap = (4.0 * s).round().max(3.0) as i32;
            let mut tx = b.x + pad_x;
            if let Some(ic) = b.icon {
                let ix = if b.label.is_none() && b.swatch_rgb.is_none() && !b.dropdown {
                    b.x + ((b.w.saturating_sub(icon_sz)) / 2) as i32
                } else {
                    tx
                };
                let iy = b.y + ((b.h.saturating_sub(icon_sz)) / 2) as i32;
                draw_icon(buffer, buf_w, buf_h, ic, ix, iy, icon_sz, fg);
                tx += icon_sz as i32 + item_gap;
            }
            if let Some(rgb) = b.swatch_rgb {
                let sw_r = (4.0 * s).clamp(3.0, 6.0);
                fill_circle_aa(
                    buffer,
                    buf_w,
                    buf_h,
                    tx as f32 + sw_r + 1.0,
                    b.y as f32 + b.h as f32 * 0.5,
                    sw_r,
                    rgb,
                );
                tx += (10.0 * s).round().max(8.0) as i32 + item_gap;
            }
            if let Some(ref lbl) = b.label {
                let bold = b.active || b.primary || b.danger;
                draw_text_vcenter(
                    buffer,
                    buf_w,
                    buf_h,
                    tx,
                    b.y,
                    b.h,
                    b.x + b.w as i32 - 3,
                    lbl,
                    font_sz,
                    fg,
                    bold,
                );
                tx += measure_text(lbl, font_sz, bold).ceil() as i32;
            }
            if b.dirty_dot {
                let dr = (3.0 * s).clamp(2.5, 4.5);
                fill_circle_aa(
                    buffer,
                    buf_w,
                    buf_h,
                    tx as f32 + dr + (2.0 * s).max(1.5),
                    b.y as f32 + b.h as f32 * 0.5,
                    dr,
                    theme.accent,
                );
            }
            if b.dropdown {
                let ch_sz = (8.5 * s).round().max(7.0) as u32;
                let ch_x = b.x + b.w as i32 - pad_x - ch_sz as i32 + (2.0 * s).round() as i32;
                let ch_y = b.y + ((b.h.saturating_sub(ch_sz)) / 2) as i32;
                draw_icon(buffer, buf_w, buf_h, UiIcon::ChevronDown, ch_x, ch_y, ch_sz, fg);
            }
        }
    }

    pub(super) fn hit_test_docubench_row2(
        &self,
        mx: f64,
        my: f64,
        buf_w: u32,
        row1_h: u32,
        row2_h: u32,
        sf: f64,
    ) -> Option<Row2Action> {
        if row2_h == 0 || self.active_screen() != ActiveScreen::Document {
            return None;
        }
        let ix = mx.round() as i32;
        let iy = my.round() as i32;
        if iy < row1_h as i32 || iy >= (row1_h + row2_h) as i32 || ix < 0 || ix >= buf_w as i32 {
            return None;
        }
        let lay = self.compute_docubench_row2_layout(buf_w, row1_h, row2_h, sf);
        for b in lay.buttons {
            if !b.dimmed && pt_in(ix, iy, (b.x, b.y, b.w, b.h)) {
                return Some(b.action);
            }
        }
        None
    }

    fn row2_popover_rect(
        &self,
        pop: Row2Popover,
        buf_w: u32,
        buf_h: u32,
        row1_h: u32,
        row2_h: u32,
        sf: f64,
    ) -> (i32, i32, u32, u32, u32, u32) {
        let s = sf as f32;
        let rows = self.row2_popover_rows(pop);
        let row_h = (26.0 * s).round().max(22.0) as u32;
        let pad_v = (5.0 * s).round().max(4.0) as u32;
        let pw = (match pop {
            Row2Popover::Color => 148.0,
            Row2Popover::Stroke => 116.0,
            Row2Popover::ComicFit => 136.0,
            Row2Popover::MdHeadings => 176.0,
            Row2Popover::Insert | Row2Popover::Split => 228.0,
            _ => 188.0,
        } * s)
            .round()
            .min(buf_w.saturating_sub(16) as f32)
            .max(110.0) as u32;
        let ph = pad_v * 2 + (rows.len().max(1) as u32) * row_h;

        let trigger = popover_trigger_action(pop);
        let lay = self.compute_docubench_row2_layout(buf_w, row1_h, row2_h, sf);
        let anchor_x = lay
            .buttons
            .iter()
            .find(|b| b.action == trigger)
            .map(|b| b.x)
            .unwrap_or(12);
        let max_px = (buf_w as i32 - pw as i32 - 8).max(8);
        let px = anchor_x.clamp(8, max_px);
        let py = (row1_h + row2_h) as i32 + (2.0 * s).round() as i32;
        let py = py.min((buf_h as i32 - ph as i32 - 8).max(row1_h as i32 + 2));
        (px, py, pw, ph, row_h, pad_v)
    }

    #[inline(never)]
    pub(super) fn draw_docubench_row2_popover(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        row1_h: u32,
        row2_h: u32,
        sf: f64,
    ) {
        let Some(pop) = self.active_row2_popover else {
            return;
        };
        if row2_h == 0 || self.active_screen() != ActiveScreen::Document {
            return;
        }
        let theme = self.ui_theme();
        let s = sf as f32;
        let (px, py, pw, ph, row_h, pad_v) =
            self.row2_popover_rect(pop, buf_w, buf_h, row1_h, row2_h, sf);
        let rad = (7.0 * s).clamp(5.0, 10.0);
        let font_sz = (11.2 * s).clamp(9.5, 16.5);
        let rows = self.row2_popover_rows(pop);

        draw_soft_shadow(
            buffer,
            buf_w,
            buf_h,
            px,
            py,
            pw,
            ph,
            rad,
            (10.0 * s).round() as i32,
            (4.0 * s).round() as i32,
            theme.shadow_rgb,
            theme.shadow_max_alpha,
        );
        fill_rounded_rect(buffer, buf_w, buf_h, px, py, pw, ph, rad, theme.surface_bg);
        stroke_rounded_rect(buffer, buf_w, buf_h, px, py, pw, ph, rad, theme.border_subtle);

        for (i, (item, label, active, swatch)) in rows.iter().enumerate() {
            let ry = py + pad_v as i32 + (i as u32 * row_h) as i32;
            let rr = (px + 4, ry + 1, pw.saturating_sub(8), row_h.saturating_sub(2));
            let hov = self.hovered_widget == Some(UiHit::Row2PopoverItem(*item));
            if hov {
                fill_rounded_rect(buffer, buf_w, buf_h, rr.0, rr.1, rr.2, rr.3, 4.0, theme.accent);
            } else if *active {
                fill_rounded_rect(buffer, buf_w, buf_h, rr.0, rr.1, rr.2, rr.3, 4.0, theme.accent_soft_bg);
            }
            let fg = if hov {
                theme.text_on_accent
            } else if *active {
                theme.accent_soft_fg
            } else {
                theme.text_primary
            };
            let mut tx = rr.0 + (8.0 * s).round() as i32;
            if let Some(rgb) = swatch {
                let sw_r = (4.5 * s).clamp(3.5, 6.5);
                fill_circle_aa(
                    buffer,
                    buf_w,
                    buf_h,
                    tx as f32 + sw_r + 1.0,
                    rr.1 as f32 + rr.3 as f32 * 0.5,
                    sw_r,
                    *rgb,
                );
                tx += (16.0 * s).round() as i32;
            }
            let max_tx = rr.0 + rr.2 as i32 - (20.0 * s).round() as i32;
            let txt = truncate_ellipsis(label, (max_tx - tx).max(20) as f32, font_sz, *active);
            draw_text_vcenter(buffer, buf_w, buf_h, tx, rr.1, rr.3, max_tx, &txt, font_sz, fg, *active);
            if *active {
                let ic_sz = (11.0 * s).round().max(9.0) as u32;
                draw_icon(
                    buffer,
                    buf_w,
                    buf_h,
                    UiIcon::Check,
                    rr.0 + rr.2 as i32 - ic_sz as i32 - (6.0 * s).round() as i32,
                    rr.1 + ((rr.3.saturating_sub(ic_sz)) / 2) as i32,
                    ic_sz,
                    fg,
                );
            }
        }
    }

    /// Returns `Some(Some(item))` on row click, `Some(None)` on popover background click, `None` outside.
    pub(super) fn hit_test_docubench_row2_popover(
        &self,
        mx: f64,
        my: f64,
        buf_w: u32,
        buf_h: u32,
        row1_h: u32,
        row2_h: u32,
        sf: f64,
    ) -> Option<Option<Row2PopoverItem>> {
        let pop = self.active_row2_popover?;
        if row2_h == 0 || self.active_screen() != ActiveScreen::Document {
            return None;
        }
        let ix = mx.round() as i32;
        let iy = my.round() as i32;
        let (px, py, pw, ph, row_h, pad_v) =
            self.row2_popover_rect(pop, buf_w, buf_h, row1_h, row2_h, sf);
        if !pt_in(ix, iy, (px, py, pw, ph)) {
            return None;
        }
        let list_top = py + pad_v as i32;
        if iy >= list_top {
            let idx = ((iy - list_top) / row_h as i32) as usize;
            let rows = self.row2_popover_rows(pop);
            if let Some((item, _, _, _)) = rows.get(idx) {
                return Some(Some(*item));
            }
        }
        Some(None)
    }

    fn apply_md_format_action(&mut self, action: EditorBarAction, sf: f64) {
        if self.md_editor_mode == MdEditorMode::Preview {
            self.md_editor_mode = MdEditorMode::Split;
            self.ensure_md_editor_initialized();
            self.md_layout = None;
        }
        let (ew, eh) = self.active_editor_dims(sf);
        self.handle_editor_bar_action(action, ew, eh, sf);
    }

    pub(super) fn execute_docubench_row2_action(&mut self, action: Row2Action, sf: f64) {
        match action {
            Row2Action::PdfMode(m) => {
                self.pdf_mode = m;
                self.active_row2_popover = None;
                self.request_redraw();
            }
            Row2Action::Select => {
                self.mouse_mode = MouseMode::Select;
                self.hand_pan_drag_last = None;
                self.status_notice = Some("Mouse mode: Select Text".to_string());
                self.request_redraw();
            }
            Row2Action::Hand => {
                self.mouse_mode = MouseMode::Hand;
                self.hand_pan_drag_last = None;
                self.status_notice = Some("Mouse mode: Hand Tool (drag to pan, Esc for Select)".to_string());
                self.request_redraw();
            }
            Row2Action::Search | Row2Action::EpubSearch | Row2Action::WordSearch => {
                if self.uses_docubench_search_sidebar() {
                    self.toggle_or_switch_left_rail_panel(super::left_rail::LeftSidebarPanel::Search);
                } else {
                    self.open_find_ui();
                }
            }
            Row2Action::Bookmark => {
                if self.doc.is_some() {
                    self.input_mode = InputMode::AddBookmark {
                        title_input: format!("Page {}", self.view.current_page_index + 1),
                    };
                    self.request_redraw();
                }
            }
            Row2Action::Measure => {
                if self.doc.is_some() {
                    self.mouse_mode = if self.mouse_mode == MouseMode::Measure {
                        MouseMode::Select
                    } else {
                        MouseMode::Measure
                    };
                    self.status_notice = Some(if self.mouse_mode == MouseMode::Measure {
                        "Measure mode: click two points to measure distance".to_string()
                    } else {
                        "Mouse mode: Select Text".to_string()
                    });
                    self.request_redraw();
                }
            }
            Row2Action::Compare => {
                if self.doc.is_some() {
                    self.pending_dialog = Some(PendingDialog::PickComparePdf);
                    self.request_redraw();
                }
            }
            Row2Action::TextView => {
                if self.doc.is_some() {
                    let target = if self.view.view_mode == ViewMode::TextView {
                        self.view.last_page_view_mode
                    } else {
                        ViewMode::TextView
                    };
                    self.set_view_mode(target);
                }
            }
            Row2Action::Highlight => {
                self.mouse_mode = MouseMode::Highlight;
                self.status_notice = Some(format!("Annotate: Highlight ({})", self.annotation_color.label()));
                self.request_redraw();
            }
            Row2Action::Underline => {
                self.mouse_mode = MouseMode::Underline;
                self.status_notice = Some(format!("Annotate: Underline ({})", self.annotation_color.label()));
                self.request_redraw();
            }
            Row2Action::Strike => {
                self.mouse_mode = MouseMode::Strikethrough;
                self.status_notice = Some(format!("Annotate: Strikethrough ({})", self.annotation_color.label()));
                self.request_redraw();
            }
            Row2Action::StickyNote => {
                self.mouse_mode = MouseMode::StickyNote;
                self.status_notice = Some(format!("Annotate: Sticky Note ({})", self.annotation_color.label()));
                self.request_redraw();
            }
            Row2Action::InkPen => {
                self.mouse_mode = MouseMode::InkPen;
                self.status_notice = Some(format!("Annotate: Ink Pen ({})", self.annotation_color.label()));
                self.request_redraw();
            }
            Row2Action::FreeText => {
                self.mouse_mode = MouseMode::FreeText;
                self.status_notice = Some(format!("Annotate: Text Box ({})", self.annotation_color.label()));
                self.request_redraw();
            }
            Row2Action::ShapesMenu => self.toggle_row2_popover(Row2Popover::Shapes),
            Row2Action::ColorMenu => self.toggle_row2_popover(Row2Popover::Color),
            Row2Action::StrokeMenu => self.toggle_row2_popover(Row2Popover::Stroke),
            Row2Action::ScreenCapture => self.toggle_screen_capture_mode(),
            Row2Action::EditObjects => {
                if self.ui_skin.is_docubench()
                    && matches!(
                        self.inspector_panel,
                        super::inspector::InspectorPanel::ObjectEdit(_)
                    )
                {
                    self.close_inspector_panel();
                } else {
                    self.enter_edit_objects_from_row2();
                }
            }
            Row2Action::Whiteout => {
                if self.doc.is_some() {
                    self.mouse_mode = MouseMode::Whiteout;
                    self.status_notice = Some("WHITEOUT mode: drag rectangle to cover area".to_string());
                    self.request_redraw();
                }
            }
            Row2Action::InsertImage => {
                if self.doc.is_some() {
                    self.start_insert_image_mode();
                    self.request_redraw();
                }
            }
            Row2Action::AddLink => {
                if self.doc.is_some() {
                    self.mouse_mode = MouseMode::AddLink;
                    self.status_notice = Some("ADD LINK mode: drag rectangle to link URL or page".to_string());
                    self.request_redraw();
                }
            }
            Row2Action::Stamp => {
                if self.doc.is_some() {
                    if self.ui_skin.is_docubench()
                        && matches!(
                            self.inspector_panel,
                            super::inspector::InspectorPanel::Stamps(_)
                        )
                    {
                        self.close_inspector_panel();
                    } else {
                        self.open_stamp_manager_modal();
                    }
                    self.request_redraw();
                }
            }
            Row2Action::FormMenu => self.toggle_row2_popover(Row2Popover::Form),
            Row2Action::Redact => {
                if self.doc.is_some() {
                    self.mouse_mode = MouseMode::Redact;
                    self.status_notice = Some("REDACT mode: drag across sensitive region".to_string());
                    self.request_redraw();
                }
            }
            Row2Action::Rotate90 => {
                if self.doc.is_some() {
                    let p = self.view.current_page_index;
                    self.rotate_page_clockwise(p);
                }
            }
            Row2Action::Crop => {
                if self.doc.is_some() {
                    self.mouse_mode = MouseMode::Crop;
                    self.status_notice = Some("CROP mode: drag region to crop page".to_string());
                    self.request_redraw();
                }
            }
            Row2Action::Deskew => {
                if self.doc.is_some() {
                    if self.ui_skin.is_docubench()
                        && matches!(
                            self.inspector_panel,
                            super::inspector::InspectorPanel::Deskew
                        )
                    {
                        self.close_inspector_panel();
                    } else {
                        self.open_deskew_bar();
                    }
                    self.request_redraw();
                }
            }
            Row2Action::InsertMenu => self.toggle_row2_popover(Row2Popover::Insert),
            Row2Action::DeletePage => {
                if self.doc.is_some() {
                    self.delete_current_page();
                }
            }
            Row2Action::SplitMenu => self.toggle_row2_popover(Row2Popover::Split),
            Row2Action::Combine => {
                self.open_combine_modal();
                self.request_redraw();
            }
            Row2Action::HeaderFooterNumMenu => self.toggle_row2_popover(Row2Popover::HeaderFooterNum),
            Row2Action::Grid => {
                if self.doc.is_some() {
                    self.toggle_view_mode();
                }
            }
            Row2Action::Ocr => {
                if self.doc.is_some() {
                    if self.ui_skin.is_docubench()
                        && matches!(self.inspector_panel, super::inspector::InspectorPanel::Ocr(_))
                    {
                        self.close_inspector_panel();
                    } else {
                        self.open_ocr_modal();
                    }
                    self.request_redraw();
                }
            }
            Row2Action::DataScrape => {
                if self.doc.is_some() {
                    if matches!(
                        self.inspector_panel,
                        super::inspector::InspectorPanel::Scrape(_)
                    ) {
                        self.close_inspector_panel();
                    } else {
                        self.open_scrape_inspector();
                    }
                    self.request_redraw();
                }
            }
            Row2Action::Optimize => {
                if self.doc.is_some() {
                    if self.ui_skin.is_docubench()
                        && matches!(
                            self.inspector_panel,
                            super::inspector::InspectorPanel::Optimize(_)
                        )
                    {
                        self.close_inspector_panel();
                    } else {
                        self.open_optimize_prompt();
                    }
                    self.request_redraw();
                }
            }
            Row2Action::Watermark => {
                if self.doc.is_some() {
                    if self.ui_skin.is_docubench()
                        && matches!(
                            self.inspector_panel,
                            super::inspector::InspectorPanel::Watermark(_)
                        )
                    {
                        self.close_inspector_panel();
                    } else {
                        self.open_watermark_modal();
                    }
                    self.request_redraw();
                }
            }
            Row2Action::SignProtectMenu => {
                if self.doc.is_some() {
                    if matches!(
                        self.inspector_panel,
                        super::inspector::InspectorPanel::Security(_)
                    ) {
                        self.close_inspector_panel();
                    } else {
                        self.open_inspector_panel(super::inspector::InspectorPanel::Security(
                            super::inspector::SecurityInspectorState::default(),
                        ));
                    }
                    self.request_redraw();
                }
            }
            Row2Action::Layers => {
                if self.doc.is_some() {
                    if self.ui_skin.is_docubench() {
                        self.toggle_or_switch_left_rail_panel(super::left_rail::LeftSidebarPanel::Layers);
                    } else {
                        self.open_pdf_layers_modal();
                    }
                    self.request_redraw();
                }
            }
            Row2Action::Properties => {
                if self.doc.is_some() {
                    self.open_document_properties_modal();
                    self.request_redraw();
                }
            }
            Row2Action::Flatten => {
                if self.doc.is_some() {
                    self.flatten_and_unlock_current_pdf();
                }
            }
            Row2Action::PdfSave => {
                if self.doc.is_some() {
                    self.pending_dialog = Some(PendingDialog::Save);
                    self.request_redraw();
                }
            }
            Row2Action::PdfUndo => self.perform_undo(),
            Row2Action::PdfRedo => self.perform_redo(),
            Row2Action::PdfPrint => self.trigger_print(),
            Row2Action::PdfExportMenu => self.toggle_export_inspector(),
            Row2Action::EpubToc => {
                if self.show_bookmarks && self.book_sidebar_tab == BookSidebarTab::Contents {
                    self.show_bookmarks = false;
                    self.release_left_sidebar_panel_caches();
                } else {
                    self.show_bookmarks = true;
                    self.book_sidebar_tab = BookSidebarTab::Contents;
                    self.left_sidebar_panel = super::left_rail::LeftSidebarPanel::EpubContents;
                }
                self.invalidate_page_caches();
                self.request_redraw();
            }
            Row2Action::EpubAa | Row2Action::WordAa => {
                self.show_aa_popover = !self.show_aa_popover;
                self.request_redraw();
            }
            Row2Action::EpubBookmarks => {
                if self.show_bookmarks && self.book_sidebar_tab == BookSidebarTab::Bookmarks {
                    self.show_bookmarks = false;
                    self.release_left_sidebar_panel_caches();
                } else {
                    self.show_bookmarks = true;
                    self.book_sidebar_tab = BookSidebarTab::Bookmarks;
                    self.left_sidebar_panel = super::left_rail::LeftSidebarPanel::EpubBookmarks;
                }
                self.invalidate_page_caches();
                self.request_redraw();
            }
            Row2Action::EpubMarkFinished => {
                self.open_mark_finished_modal();
                self.request_redraw();
            }
            Row2Action::MdModePreview => {
                self.md_editor_mode = MdEditorMode::Preview;
                self.md_layout = None;
                self.request_redraw();
            }
            Row2Action::MdModeSplit => {
                self.md_editor_mode = MdEditorMode::Split;
                self.ensure_md_editor_initialized();
                self.md_layout = None;
                self.request_redraw();
            }
            Row2Action::MdModeEdit => {
                self.md_editor_mode = MdEditorMode::Edit;
                self.ensure_md_editor_initialized();
                self.request_redraw();
            }
            Row2Action::MdTogglePaginated => {
                self.md_paginated_view = !self.md_paginated_view;
                self.status_notice = Some(if self.md_paginated_view {
                    "Paginated sheet preview enabled — press Ctrl+P or Print to print".to_string()
                } else {
                    "Continuous scroll preview enabled".to_string()
                });
                self.request_redraw();
            }
            Row2Action::MdHeadingsMenu => self.toggle_row2_popover(Row2Popover::MdHeadings),
            Row2Action::MdBold => self.apply_md_format_action(EditorBarAction::Bold, sf),
            Row2Action::MdItalic => self.apply_md_format_action(EditorBarAction::Italic, sf),
            Row2Action::MdCode => self.apply_md_format_action(EditorBarAction::Code, sf),
            Row2Action::MdList => self.apply_md_format_action(EditorBarAction::List, sf),
            Row2Action::MdLink => self.apply_md_format_action(EditorBarAction::Link, sf),
            Row2Action::MdTable => self.apply_md_format_action(EditorBarAction::Table, sf),
            Row2Action::LatexSection => self.apply_md_format_action(EditorBarAction::LatexSec, sf),
            Row2Action::LatexBold => self.apply_md_format_action(EditorBarAction::LatexBold, sf),
            Row2Action::LatexEmph => self.apply_md_format_action(EditorBarAction::LatexEmph, sf),
            Row2Action::LatexMath => self.apply_md_format_action(EditorBarAction::LatexMath, sf),
            Row2Action::LatexEq => self.apply_md_format_action(EditorBarAction::LatexEq, sf),
            Row2Action::LatexFrac => self.apply_md_format_action(EditorBarAction::LatexFrac, sf),
            Row2Action::LatexSum => self.apply_md_format_action(EditorBarAction::LatexSum, sf),
            Row2Action::LatexList => self.apply_md_format_action(EditorBarAction::LatexList, sf),
            Row2Action::CodeFontDown => {
                let (ew, eh) = self.active_editor_dims(sf);
                self.handle_editor_bar_action(EditorBarAction::CodeFontDown, ew, eh, sf);
            }
            Row2Action::CodeFontUp => {
                let (ew, eh) = self.active_editor_dims(sf);
                self.handle_editor_bar_action(EditorBarAction::CodeFontUp, ew, eh, sf);
            }
            Row2Action::MdPopOut => {
                let (ew, eh) = self.active_editor_dims(sf);
                self.handle_editor_bar_action(EditorBarAction::PopOutOrDock, ew, eh, sf);
            }
            Row2Action::MdSave => self.save_active_markdown(),
            Row2Action::MdReload | Row2Action::WordReload => {
                let _ = self.request_close_action(
                    super::doc_props_modal::PendingCloseAction::ReloadActiveMarkdown {
                        external_change: false,
                    },
                );
            }
            Row2Action::WordOutline => {
                self.toggle_or_switch_left_rail_panel(super::left_rail::LeftSidebarPanel::Outline);
            }
            Row2Action::ComicThumbnails => {
                self.toggle_or_switch_left_rail_panel(super::left_rail::LeftSidebarPanel::Thumbnails);
            }
            Row2Action::ComicRtl => {
                self.comic.prefs.rtl_manga = !self.comic.prefs.rtl_manga;
                self.save_session_to_ini();
                self.status_notice = Some(if self.comic.prefs.rtl_manga {
                    "Comic Reading Direction: Right-to-Left (Manga)".to_string()
                } else {
                    "Comic Reading Direction: Left-to-Right".to_string()
                });
                self.request_redraw();
            }
            Row2Action::ComicLayout(layout) => {
                self.comic.prefs.layout_mode = layout;
                self.view.scroll_y = 0.0;
                self.view.pan_x = 0.0;
                self.save_session_to_ini();
                self.status_notice = Some(format!("Comic Layout: {}", layout.label()));
                self.request_redraw();
            }
            Row2Action::ComicCoverFirst => {
                self.comic.prefs.cover_first = !self.comic.prefs.cover_first;
                self.save_session_to_ini();
                self.status_notice = Some(if self.comic.prefs.cover_first {
                    "Cover-First Pairing ON (Page 1 solo)".to_string()
                } else {
                    "Cover-First Pairing OFF".to_string()
                });
                self.request_redraw();
            }
            Row2Action::ComicFitMenu => self.toggle_row2_popover(Row2Popover::ComicFit),
            Row2Action::ComicCrispUpscale => self.toggle_comic_crisp_upscale(),
            Row2Action::ComicReload => {
                self.reload_active_comic();
            }
            Row2Action::DocExportPrint => self.open_markdown_export_modal(),
        }
    }

    pub(super) fn execute_row2_popover_item(&mut self, item: Row2PopoverItem, sf: f64) {
        self.active_row2_popover = None;
        match item {
            Row2PopoverItem::Shape(mode) => {
                self.mouse_mode = mode;
                self.status_notice = Some(format!(
                    "Annotate: {} ({})",
                    mode.short_label(),
                    self.annotation_color.label()
                ));
            }
            Row2PopoverItem::Color(color) => {
                self.annotation_color = color;
                self.status_notice = Some(format!("Annotation color: {}", color.label()));
            }
            Row2PopoverItem::StrokeWidth(idx) => {
                if let Some(&(w, lbl)) = STROKE_WIDTH_PRESETS.get(idx) {
                    self.annotation_stroke_width = w;
                    self.status_notice = Some(format!("Annotation stroke width: {lbl}"));
                }
            }
            Row2PopoverItem::FormText => {
                self.mouse_mode = MouseMode::AddFormText;
                let _ = NewFormFieldKind::Text;
                self.status_notice = Some("Form: click/drag to place Text Field".to_string());
            }
            Row2PopoverItem::FormCheckbox => {
                self.mouse_mode = MouseMode::AddFormCheckbox;
                let _ = NewFormFieldKind::Checkbox;
                self.status_notice = Some("Form: click/drag to place Checkbox".to_string());
            }
            Row2PopoverItem::InsertBlankAfter => self.insert_blank_page_after_current(),
            Row2PopoverItem::InsertBlankBefore => self.insert_blank_page_before_current(),
            Row2PopoverItem::InsertPdf => {
                let p = self.view.current_page_index;
                self.open_insert_pdf_modal(false, p);
            }
            Row2PopoverItem::CreateFromImages => self.open_create_pdf_from_images_modal(),
            Row2PopoverItem::SplitExtractRange => {
                self.input_mode = InputMode::SplitRange { input: String::new() };
            }
            Row2PopoverItem::SplitSinglePages => self.open_split_pages_modal(),
            Row2PopoverItem::HeaderFooterModal => self.open_header_footer_modal(),
            Row2PopoverItem::PageNumberModal => self.open_page_number_modal(),
            Row2PopoverItem::MdH1 => self.apply_md_format_action(EditorBarAction::H1, sf),
            Row2PopoverItem::MdH2 => self.apply_md_format_action(EditorBarAction::H2, sf),
            Row2PopoverItem::MdH3 => self.apply_md_format_action(EditorBarAction::H3, sf),
            Row2PopoverItem::ComicFit(mode) => {
                self.comic.prefs.fit_mode = mode;
                self.view.zoom_level = 1.0;
                self.view.scroll_y = 0.0;
                self.view.pan_x = 0.0;
                self.save_session_to_ini();
                self.status_notice = Some(format!("Comic Fit: {}", mode.label()));
            }
        }
        self.request_redraw();
    }
}
