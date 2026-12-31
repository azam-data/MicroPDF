use crate::engine::{
    AnnotationColor, Bookmark, HeaderFooterProfile, MarginPosition, PdfEngine, SearchMatch,
    StampImageBuffer,
};
use anyhow::Result;
use pdfium_render::prelude::*;
use softbuffer::{Context as SoftContext, Surface};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};
use winit::window::Window;

use super::book_ui::{
    AaPopoverHit, BookInfoPopoverHit, BookSidebarHit, BookSidebarTab, BookSelectionPillHit,
    EpubBookData, EpubBottomHit, EpubFontChoice, EpubReaderPrefs, EpubWordHit, LineSpacingPreset,
    MarginPreset,
};
use super::bottom_bar::BottomBarAction;
use super::combine_modal::{CombineHit, CombineModalState};
use super::compare_mode::{CompareHit, CompareModeState};
use super::deskew::{DeskewBarState, DeskewHit};
use super::doc_props_modal::{
    ActiveNotePopover, AnnotContextHit, AnnotationContextMenuState, DocPropsHit,
    DocPropsModalState, NotePopoverHit, UnsavedChangesHit, UnsavedChangesModalState,
};
use super::doc_tools_modal::{
    HeaderFooterHit, HeaderFooterModalState, PageNumberHit, PageNumberModalState,
};
use super::excel_export_modal::{ExcelExportHit, ExcelExportModalState};
use super::image_tools_modal::{
    CreatePdfImagesHit, CreatePdfImagesModalState, ExportImagesHit, ExportImagesModalState,
};
use super::measure::{MeasureBarHit, MeasureUnit, MeasurementResult};
use super::ocr_modal::{OcrHit, OcrJobState, OcrModalState};
use super::overlays::OverlayHit;
use super::print_preview::{ManualDuplexHit, ManualDuplexWaitState, PrintPreviewHit, PrintPreviewState};
use super::split_pages_modal::{SplitPagesHit, SplitPagesModalState};
use super::stamp_manager_modal::{StampManagerHit, StampManagerModalState};
use super::text_view::{CachedTextViewPage, TextViewHit};
use super::theme::{DocKind, UiSkin, UiTheme, UiThemeMode};
use super::toolbar::{CustomizeHit, ToolbarAction, ToolbarConfig};
use super::user_guide::{UserGuideHit, UserGuideState};
use super::watermark_modal::{WatermarkHit, WatermarkModalState};

#[allow(dead_code)]
pub(super) const BG_COLOR_U32: u32 = 0x00E9EEF5;
#[allow(dead_code)]
pub(super) const SIDEBAR_BG_U32: u32 = 0x00F8FAFC;
pub(super) const SIDEBAR_WIDTH_LOGICAL: u32 = 248;
/// Unified top bar hosting both menus (`File..Help`) and the inline customizable icon toolbar.
pub(super) const MENU_BAR_HEIGHT_LOGICAL: u32 = 32;
pub(super) const TAB_BAR_HEIGHT_LOGICAL: u32 = 28;
/// Centered bottom page-view & status bar.
pub(super) const STATUS_BAR_HEIGHT_LOGICAL: u32 = 30;
/// Docubench 5-zone shell heights (logical px @ 100% UI scale).
pub(super) const DOCUBENCH_ROW1_HEIGHT_LOGICAL: u32 = 30;
pub(super) const DOCUBENCH_ROW2_HEIGHT_LOGICAL: u32 = 32;
pub(super) const DOCUBENCH_HUB_STATUS_HEIGHT_LOGICAL: u32 = 22;
pub(super) const DOCUBENCH_DOC_STATUS_HEIGHT_LOGICAL: u32 = 28;
pub(super) const DOCUBENCH_LEFT_RAIL_WIDTH_LOGICAL: u32 = 34;
pub(super) const DOCUBENCH_LEFT_SIDEBAR_WIDTH_LOGICAL: u32 = 248;
pub(super) const PAGE_MARGIN_PX: u32 = 24;
pub(super) const SPREAD_GAP_PX: u32 = 12;
pub(super) const THUMB_W: u32 = 140;
pub(super) const THUMB_H: u32 = 198;
pub(super) const MAX_THUMB_CACHE_ENTRIES: usize = 300;
pub(super) const TILE_SIZE_PX: u32 = 512;
pub(super) const MAX_TILE_CACHE_BYTES: usize = 16 * 1024 * 1024;
pub(super) const MAX_TILE_CACHE_ENTRIES: usize =
    MAX_TILE_CACHE_BYTES / ((TILE_SIZE_PX as usize) * (TILE_SIZE_PX as usize) * 4);
pub(super) const MIN_ZOOM_LEVEL: f32 = 0.25;
pub(super) const MAX_ZOOM_LEVEL: f32 = 8.0;
pub(super) const MIN_UI_SCALE: f32 = 0.80;
pub(super) const MAX_UI_SCALE: f32 = 2.00;
pub(super) const MIN_UI_FONT_SCALE: f32 = 1.00;
pub(super) const MAX_UI_FONT_SCALE: f32 = 2.00;
pub(super) const MIN_MENUBAR_HEIGHT_SCALE: f32 = 1.00;
pub(super) const MAX_MENUBAR_HEIGHT_SCALE: f32 = 2.00;
pub(super) const MAX_NAV_HISTORY: usize = 50;
pub(super) const MAX_RECENT_FILES: usize = 10;
pub(super) const MAX_LAST_POSITIONS: usize = 50;
pub(super) const MAX_UNDO_STATES: usize = 24;
/// v1.1: total RAM allowed for undo snapshots per tab. The oldest snapshots are dropped first;
/// the most recent one is always kept even if it alone exceeds the budget.
pub(super) const UNDO_BYTES_BUDGET: usize = 64 * 1024 * 1024;
/// Serialized PDFs at or above this size (4 MB) automatically run `lopdf` metadata
/// embedding and disk temp-file writing on a background worker thread so the UI never freezes.
pub(super) const BG_PDF_SAVE_THRESHOLD_BYTES: usize = 4 * 1024 * 1024;
/// Window in which a second `U` press confirms Flatten & Unlock on a signed document.
pub(super) const FLATTEN_CONFIRM_WINDOW: Duration = Duration::from_secs(5);

/// Top Menu Bar categories on the unified top bar.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MenuCategory {
    File,
    View,
    Edit,
    Page,
    Tools,
    Export,
    Favorites,
    Help,
}

impl MenuCategory {
    pub const ALL: [MenuCategory; 8] = [
        MenuCategory::File,
        MenuCategory::View,
        MenuCategory::Edit,
        MenuCategory::Page,
        MenuCategory::Tools,
        MenuCategory::Export,
        MenuCategory::Favorites,
        MenuCategory::Help,
    ];

    pub fn label(self) -> &'static str {
        match self {
            MenuCategory::File => "File",
            MenuCategory::View => "View",
            MenuCategory::Edit => "Edit",
            MenuCategory::Page => "Page",
            MenuCategory::Tools => "Tools",
            MenuCategory::Export => "Export",
            MenuCategory::Favorites => "Favorites",
            MenuCategory::Help => "Help",
        }
    }

    pub fn items(self) -> &'static [&'static str] {
        match self {
            MenuCategory::File => &[
                "Open Documents in Tab (O)",
                "Create PDF from Images...",
                "Combine Multiple PDFs... (Shift+M)",
                "Import Bookmarks .txt (L)",
                "Document Properties & Privacy...",
                "Save PDF (S)",
                "Save As... (Ctrl+Shift+S)",
                "Print... (Ctrl+P / Cmd+P)",
                "Close Tab (Ctrl+W)",
                "Close Other Tabs",
                "Close All Tabs",
                "Obfuscate Portable Config (micropdf.ini)",
                "Edit Metadata (Title | Author | Subject | Keywords)...",
                "Protect / Encrypt PDF (AES-256 Password)...",
                "Verify Digital Signatures",
                "Save Mode: Incremental (Preserves Signatures)",
                "Sign PDF with Certificate (.pfx / .p12)...",
            ],
            MenuCategory::View => &[
                "Fit Full Page (1)",
                "Fit Page Width (2)",
                "Fit Text Width — Crop Margins (3)",
                "Two-Page Side-by-Side (4)",
                "Scroll: Single Page",
                "Scroll: Continuous Vertical (5)",
                "Scroll: Continuous Horizontal Book",
                "Scroll: Magazine / Book",
                "Magazine Page-Turn Speed...",
                "Text View — Reflowable Reader (T)",
                "Zoom In (+ / Ctrl+Wheel Up)",
                "Zoom Out (- / Ctrl+Wheel Down)",
                "Reset Zoom 100% (0)",
                "Toggle Thumbnail Grid (Tab)",
                "Toggle Bookmark Sidebar (B)",
                "Cycle Reading Mode (E-Ink / Sepia / Sage / Dark / Night) (V)",
                "Toggle Fullscreen (F11)",
                "Presentation Mode (F5)",
                "Show Toolbar",
                "Customize Toolbar...",
                "UI Scale: Larger (+10%)",
                "UI Scale: Smaller (-10%)",
                "UI Scale: Reset 100%",
                "Switch Light / Dark UI",
                "PDF Layers (Show / Hide)...",
            ],
            MenuCategory::Edit => &[
                "Undo (Ctrl+Z / Cmd+Z)",
                "Redo (Ctrl+Y / Ctrl+Shift+Z)",
                "Copy Selected Text (Ctrl+C / Cmd+C)",
                "Find in the document... (Ctrl+F / Cmd+F)",
                "Mouse Mode: Select Text / Fill Forms",
                "Annotate: Highlight Text",
                "Annotate: Underline Text",
                "Annotate: Strikethrough Text",
                "Annotate: Sticky Note / Comment",
                "Annotate: Freehand Pen (Ink)",
                "Annotate: Text Box (FreeText)",
                "Annotate: Rectangle Shape",
                "Annotate: Arrow Shape",
                "Cycle Annotation Color",
                "Measure Distance & Area (Ruler)",
                "Mouse Mode: Black-Box Redact",
                "Mouse Mode: Crop Page Area",
                "Edit Page Objects (Move / Resize / Delete)",
                "Insert Image onto Page...",
                "Annotate: Circle / Ellipse",
                "Annotate: Straight Line",
                "Whiteout & Type Over (Visual Cover-Up)",
                "Add Link (URL or Page Jump)...",
                "Cycle Stroke Width (1 - 12 pt)",
                "Form Builder: Add Text Field",
                "Form Builder: Add Checkbox",
            ],
            MenuCategory::Page => &[
                "Jump to Page... (G)",
                "Rotate Current Page 90° (Ctrl+R)",
                "Deskew Page(s)...",
                "Insert Blank Page After (Ctrl+Shift+I)",
                "Insert Blank Page Before",
                "Insert PDF(s) Before / After Page...",
                "Delete Current Page (Shift+Delete)",
                "Convert Page to Black & White (Ctrl+Shift+K)",
                "Reset Page Crop",
            ],
            MenuCategory::Tools => &[
                "Page Numbering... (N)",
                "Header & Footer / Clear Existing... (H)",
                "Add Watermark... (W)",
                "Stamps & Signatures... (P)",
                "Split / Extract Pages... (X)",
                "Split to Single-Page PDFs...",
                "Compare with Another PDF...",
                "Flatten & Unlock PDF (U)",
                "Optimize... (Ctrl+Shift+O)",
                "Batch Optimize Folder...",
                "OCR — Recognize Text...",
                "Snip & OCR Region...",
                "Export Annotations Summary (.md)...",
                "Data Scrape (Recipe Book)...",
            ],
            MenuCategory::Export => &[
                "Export as Word (.docx)...",
                "Export as Excel (.xlsx)...",
                "Export as Markdown (.md)...",
                "Export as LaTeX (.tex)...",
                "Export Pages as Images (PNG/JPG)...",
                "Export as EPUB (.epub)...",
            ],
            MenuCategory::Favorites => &[
                "Open Favorites Library... (Ctrl+D)",
                "Add Current Document to Favorites",
            ],
            MenuCategory::Help => &[
                "User Guide (How to Use)",
                "Keyboard & Mouse Shortcuts (? / F1)",
                "Bookmark Import Format (.txt)",
                "UI Skin: Classic / Distinct",
                "Landing Page: Classic / Quran (Ampara)",
                "Open Today View / Password...",
                "Bottom Bar in Today & Quran",
                "About MicroPDF",
            ],
        }
    }
}

/// Interactive Mouse Drag / Click Mode in Single-Page / Spread Views.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MouseMode {
    Select,
    Hand,
    Highlight,
    Underline,
    Strikethrough,
    StickyNote,
    InkPen,
    FreeText,
    RectShape,
    ArrowShape,
    CircleShape,
    LineShape,
    Measure,
    Redact,
    Whiteout,
    Crop,
    StampImage,
    OcrSnip,
    EditObject,
    InsertImage,
    AddLink,
    AddFormText,
    AddFormCheckbox,
    ScreenCapture,
}

impl MouseMode {
    pub fn short_label(self) -> &'static str {
        match self {
            MouseMode::Select => "Select",
            MouseMode::Hand => "Hand",
            MouseMode::Highlight => "Highlight",
            MouseMode::Underline => "Underline",
            MouseMode::Strikethrough => "Strike",
            MouseMode::StickyNote => "Note",
            MouseMode::InkPen => "Pen",
            MouseMode::FreeText => "TextBox",
            MouseMode::RectShape => "Rect",
            MouseMode::ArrowShape => "Arrow",
            MouseMode::CircleShape => "Circle",
            MouseMode::LineShape => "Line",
            MouseMode::Measure => "Ruler",
            MouseMode::Redact => "REDACT",
            MouseMode::Whiteout => "WHITEOUT",
            MouseMode::Crop => "CROP",
            MouseMode::StampImage => "STAMP",
            MouseMode::OcrSnip => "OCR SNIP",
            MouseMode::EditObject => "EDIT OBJ",
            MouseMode::InsertImage => "ADD IMG",
            MouseMode::AddLink => "ADD LINK",
            MouseMode::AddFormText => "FORM TXT",
            MouseMode::AddFormCheckbox => "FORM CHK",
            MouseMode::ScreenCapture => "CAPTURE",
        }
    }

    pub fn uses_annotation_color(self) -> bool {
        matches!(
            self,
            MouseMode::Highlight
                | MouseMode::Underline
                | MouseMode::Strikethrough
                | MouseMode::StickyNote
                | MouseMode::InkPen
                | MouseMode::FreeText
                | MouseMode::RectShape
                | MouseMode::ArrowShape
                | MouseMode::CircleShape
                | MouseMode::LineShape
        )
    }
}

/// Zero-RAM CPU-rendered Reading Filter (`V` key, Bottom Bar picker, or `View` menu).
/// Research-backed palettes tuned to reduce luminance glare in daytime and halation/blue-light at night.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ReadingFilter {
    Normal,
    /// Matte neutral low-glare paper (recommended for daytime reading).
    PaperEInk,
    /// Warm book parchment / cream.
    WarmSepia,
    /// Ultra-pale desaturated mint paper for long study sessions.
    SageEyeCare,
    /// Anti-halation soft charcoal dark mode for dim rooms.
    DarkInvert,
    /// Deep espresso dark with warm amber text (recommended for night reading).
    NightAmber,
}

impl ReadingFilter {
    pub const ALL: [Self; 6] = [
        Self::Normal,
        Self::PaperEInk,
        Self::WarmSepia,
        Self::SageEyeCare,
        Self::DarkInvert,
        Self::NightAmber,
    ];

    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|&m| m == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    /// Short compact label for the Bottom Bar pill.
    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::PaperEInk => "E-Ink",
            Self::WarmSepia => "Sepia",
            Self::SageEyeCare => "Sage",
            Self::DarkInvert => "Dark",
            Self::NightAmber => "Night",
        }
    }

    /// Descriptive title shown in the Reading Mode picker popover (including Best for day / night labels).
    pub fn picker_title(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::PaperEInk => "Paper (E-Ink) — Best for day",
            Self::WarmSepia => "Sepia (Cream)",
            Self::SageEyeCare => "Sage (Eye Care)",
            Self::DarkInvert => "Soft Dark",
            Self::NightAmber => "Night Amber — Best for night",
        }
    }

    /// Secondary guidance subtitle shown in the Reading Mode picker popover.
    pub fn picker_hint(self) -> &'static str {
        match self {
            Self::Normal => "Original PDF colors",
            Self::PaperEInk => "Matte low-glare neutral gray paper",
            Self::WarmSepia => "Warm book parchment · day & dusk",
            Self::SageEyeCare => "Soft pale mint · long study sessions",
            Self::DarkInvert => "Anti-halation charcoal · dim rooms",
            Self::NightAmber => "Warm amber on dark · lowest blue light",
        }
    }

    /// `(background_rgb, text_rgb)` preview swatch colors for the picker popover.
    pub fn swatch_colors(self) -> (u32, u32) {
        match self {
            Self::Normal => (0x00FF_FFFF, 0x001E_293B),
            Self::PaperEInk => (0x00EA_EBE6, 0x001E_1F1D),
            Self::WarmSepia => (0x00F7_F0DF, 0x002B_2318),
            Self::SageEyeCare => (0x00E9_F2EA, 0x001D_271F),
            Self::DarkInvert => (0x001E_2024, 0x00D8_DCE2),
            Self::NightAmber => (0x001A_1713, 0x00E5_CFA8),
        }
    }

    pub fn to_ini_str(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::PaperEInk => "PaperEInk",
            Self::WarmSepia => "WarmSepia",
            Self::SageEyeCare => "SageEyeCare",
            Self::DarkInvert => "DarkInvert",
            Self::NightAmber => "NightAmber",
        }
    }

    pub fn from_ini_str(s: &str) -> Self {
        match s.trim() {
            "PaperEInk" => Self::PaperEInk,
            "WarmSepia" => Self::WarmSepia,
            "SageEyeCare" => Self::SageEyeCare,
            "DarkInvert" => Self::DarkInvert,
            "NightAmber" => Self::NightAmber,
            _ => Self::Normal,
        }
    }
}

/// Independent page scrolling flow combined orthogonally with Fit/Layout (`ViewMode`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ScrollMode {
    /// Classic discrete page turns (zero neighbor prefetch).
    SinglePage,
    /// Smooth continuous vertical scroll across all pages (works with FitPage, FitWidth, FitTextWidth, TwoPageSpread).
    ContinuousVertical,
    /// Smooth continuous horizontal "book ribbon" scroll across all pages left-to-right.
    ContinuousHorizontal,
    /// Two-page open Magazine / Book spread with spine crease and 220 ms page-turn animation (PDF, EPUB, MD, LaTeX).
    MagazineBook,
}

impl ScrollMode {
    pub fn next(self) -> Self {
        match self {
            Self::SinglePage => Self::ContinuousVertical,
            Self::ContinuousVertical => Self::ContinuousHorizontal,
            Self::ContinuousHorizontal => Self::MagazineBook,
            Self::MagazineBook => Self::SinglePage,
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::SinglePage => "Single",
            Self::ContinuousVertical => "Vert",
            Self::ContinuousHorizontal => "Book",
            Self::MagazineBook => "Mag",
        }
    }

    pub fn status_label(self) -> &'static str {
        match self {
            Self::SinglePage => "Single Page",
            Self::ContinuousVertical => "Continuous Vertical Scroll",
            Self::ContinuousHorizontal => "Continuous Horizontal Book Scroll",
            Self::MagazineBook => "Magazine / Book Mode",
        }
    }

    pub fn to_ini_str(self) -> &'static str {
        match self {
            Self::SinglePage => "SinglePage",
            Self::ContinuousVertical => "ContinuousVertical",
            Self::ContinuousHorizontal => "ContinuousHorizontal",
            Self::MagazineBook => "MagazineBook",
        }
    }

    pub const ALL: [Self; 4] = [
        Self::SinglePage,
        Self::ContinuousVertical,
        Self::ContinuousHorizontal,
        Self::MagazineBook,
    ];

    pub fn picker_title(self) -> &'static str {
        match self {
            Self::SinglePage => "Single Page",
            Self::ContinuousVertical => "Continuous Vertical",
            Self::ContinuousHorizontal => "Continuous Horizontal",
            Self::MagazineBook => "Magazine / Book",
        }
    }

    pub fn picker_hint(self) -> &'static str {
        match self {
            Self::SinglePage => "Discrete page-by-page turning",
            Self::ContinuousVertical => "Smooth top-to-bottom scroll (5)",
            Self::ContinuousHorizontal => "Side-by-side horizontal ribbon",
            Self::MagazineBook => "Cover page + 2-page spreads & flip",
        }
    }

    pub fn badge_label(self) -> &'static str {
        match self {
            Self::SinglePage => "1P",
            Self::ContinuousVertical => "↕",
            Self::ContinuousHorizontal => "↔",
            Self::MagazineBook => "2P",
        }
    }

    pub fn from_ini_str(s: &str) -> Self {
        match s.trim() {
            "ContinuousVertical" => Self::ContinuousVertical,
            "ContinuousHorizontal" => Self::ContinuousHorizontal,
            "MagazineBook" | "magazinebook" | "magazine" => Self::MagazineBook,
            _ => Self::SinglePage,
        }
    }
}

/// Page-turn animation state for Apple Books 3D curl & Magazine / Book mode.
/// `prev_spread` is allocated ONLY while the ~420 ms animation is running and dropped immediately on finish.
#[derive(Clone, Debug)]
pub(super) struct PageTurnAnim {
    pub(super) started_at: Instant,
    pub(super) duration_ms: u64,
    /// `+1` for turning forward (next page/spread), `-1` for turning backward.
    pub(super) direction: i8,
    /// Outgoing spread scroll offset so frame 0 can render the outgoing spread into `prev_spread`.
    pub(super) from_scroll_y: Option<f32>,
    /// Temporary outgoing spread pixel buffer `(w, h, pixels)` freed when animation ends.
    pub(super) prev_spread: Option<(u32, u32, Vec<u32>)>,
    /// Screen rectangle `(x, y, w, h)` corresponding to `prev_spread`.
    pub(super) prev_rect: Option<(i32, i32, u32, u32)>,
}

/// Full-text search hit inside an EPUB, Markdown, or LaTeX `MarkdownDoc`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MdSearchMatch {
    pub(super) ast_block_idx: usize,
    pub(super) word_start: usize,
    pub(super) word_end: usize,
    pub(super) snippet: String,
}

/// Bounded 24 MB on-demand decoded image cache for EPUB/Markdown/LaTeX so large image-heavy
/// books never freeze on UI zoom / layout rebuilds while keeping zero RAM on inactive tabs.
pub(super) const MAX_MD_IMAGE_CACHE_BYTES: usize = 24 * 1024 * 1024;

#[derive(Default)]
pub(super) struct MdDecodedImageCache {
    pub(super) entries: HashMap<(String, u32, u32), (u32, u32, Vec<u32>)>,
    pub(super) total_bytes: usize,
    pub(super) dims: HashMap<String, (u32, u32)>,
    pub(super) base_dir: Option<PathBuf>,
}

impl MdDecodedImageCache {
    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.total_bytes = 0;
        self.dims.clear();
        self.base_dir = None;
    }

    pub(super) fn insert_decoded(&mut self, key: (String, u32, u32), w: u32, h: u32, px: Vec<u32>) {
        let bytes = px.len() * std::mem::size_of::<u32>() + 64;
        if let Some((_, _, old_px)) = self.entries.remove(&key) {
            let old_bytes = old_px.len() * std::mem::size_of::<u32>() + 64;
            self.total_bytes = self.total_bytes.saturating_sub(old_bytes);
        }
        if self.total_bytes + bytes > MAX_MD_IMAGE_CACHE_BYTES {
            self.entries.clear();
            self.total_bytes = 0;
        }
        if bytes <= MAX_MD_IMAGE_CACHE_BYTES {
            self.total_bytes += bytes;
            self.entries.insert(key, (w, h, px));
        }
    }
}

/// Page, Text & Grid View Modes (`1`, `2`, `3`, `4`, `5`, `T`, and `Tab`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ViewMode {
    FitPage,
    FitWidth,
    FitTextWidth,
    TwoPageSpread,
    ContinuousScroll,
    TextView,
    ThumbnailGrid,
}

impl ViewMode {
    #[allow(dead_code)]
    pub fn short_label(self) -> &'static str {
        match self {
            ViewMode::FitPage => "FitPage",
            ViewMode::FitWidth => "FitWidth",
            ViewMode::FitTextWidth => "FitText",
            ViewMode::TwoPageSpread => "2-Page",
            ViewMode::ContinuousScroll => "Cont",
            ViewMode::TextView => "Text",
            ViewMode::ThumbnailGrid => "Grid",
        }
    }

    pub fn is_page_view(self) -> bool {
        !matches!(self, ViewMode::ThumbnailGrid | ViewMode::TextView)
    }

    pub fn to_ini_str(self) -> &'static str {
        match self {
            ViewMode::FitPage => "FitPage",
            ViewMode::FitWidth => "FitWidth",
            ViewMode::FitTextWidth => "FitTextWidth",
            ViewMode::TwoPageSpread => "TwoPageSpread",
            ViewMode::ContinuousScroll => "ContinuousScroll",
            ViewMode::TextView => "TextView",
            ViewMode::ThumbnailGrid => "ThumbnailGrid",
        }
    }

    pub fn from_ini_str(s: &str) -> Self {
        match s.trim() {
            "FitWidth" => ViewMode::FitWidth,
            "FitTextWidth" => ViewMode::FitTextWidth,
            "TwoPageSpread" => ViewMode::TwoPageSpread,
            "ContinuousScroll" => ViewMode::ContinuousScroll,
            "TextView" => ViewMode::TextView,
            "ThumbnailGrid" => ViewMode::ThumbnailGrid,
            _ => ViewMode::FitPage,
        }
    }
}

/// Comic Book (.cbz) page fitting mode.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub(super) enum ComicFitMode {
    #[default]
    FitPage,
    FitWidth,
    FitHeight,
}

#[allow(dead_code)]
impl ComicFitMode {
    pub(super) fn label(self) -> &'static str {
        match self {
            ComicFitMode::FitPage => "Fit Page",
            ComicFitMode::FitWidth => "Fit Width",
            ComicFitMode::FitHeight => "Fit Height",
        }
    }

    pub(super) fn short_label(self) -> &'static str {
        match self {
            ComicFitMode::FitPage => "Fit",
            ComicFitMode::FitWidth => "Width",
            ComicFitMode::FitHeight => "Height",
        }
    }

    pub(super) fn next(self) -> Self {
        match self {
            ComicFitMode::FitPage => ComicFitMode::FitWidth,
            ComicFitMode::FitWidth => ComicFitMode::FitHeight,
            ComicFitMode::FitHeight => ComicFitMode::FitPage,
        }
    }

    pub(super) fn to_ini_str(self) -> &'static str {
        match self {
            ComicFitMode::FitPage => "page",
            ComicFitMode::FitWidth => "width",
            ComicFitMode::FitHeight => "height",
        }
    }

    pub(super) fn from_ini_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "width" => ComicFitMode::FitWidth,
            "height" => ComicFitMode::FitHeight,
            _ => ComicFitMode::FitPage,
        }
    }
}

/// Comic Book (.cbz) layout mode: Single Page, 2-Page Spread, or Vertical Strip (Webtoon).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub(super) enum ComicLayoutMode {
    #[default]
    SinglePage,
    TwoPageSpread,
    VerticalStrip,
}

#[allow(dead_code)]
impl ComicLayoutMode {
    pub(super) fn label(self) -> &'static str {
        match self {
            ComicLayoutMode::SinglePage => "Single Page",
            ComicLayoutMode::TwoPageSpread => "2-Page Spread",
            ComicLayoutMode::VerticalStrip => "Vertical Strip",
        }
    }

    pub(super) fn short_label(self) -> &'static str {
        match self {
            ComicLayoutMode::SinglePage => "Single",
            ComicLayoutMode::TwoPageSpread => "2-Page",
            ComicLayoutMode::VerticalStrip => "Strip",
        }
    }

    pub(super) fn next(self) -> Self {
        match self {
            ComicLayoutMode::SinglePage => ComicLayoutMode::TwoPageSpread,
            ComicLayoutMode::TwoPageSpread => ComicLayoutMode::VerticalStrip,
            ComicLayoutMode::VerticalStrip => ComicLayoutMode::SinglePage,
        }
    }

    pub(super) fn to_ini_str(self) -> &'static str {
        match self {
            ComicLayoutMode::SinglePage => "single",
            ComicLayoutMode::TwoPageSpread => "spread",
            ComicLayoutMode::VerticalStrip => "strip",
        }
    }

    pub(super) fn from_ini_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "spread" | "twopage" | "2page" => ComicLayoutMode::TwoPageSpread,
            "strip" | "vertical" | "webtoon" => ComicLayoutMode::VerticalStrip,
            _ => ComicLayoutMode::SinglePage,
        }
    }
}

/// Persisted Comic Book (.cbz) reader preferences.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ComicPrefs {
    pub(super) rtl_manga: bool,
    pub(super) layout_mode: ComicLayoutMode,
    pub(super) cover_first: bool,
    pub(super) fit_mode: ComicFitMode,
    pub(super) crisp_upscale: bool,
}

impl Default for ComicPrefs {
    fn default() -> Self {
        Self {
            rtl_manga: false,
            layout_mode: ComicLayoutMode::SinglePage,
            cover_first: true,
            fit_mode: ComicFitMode::FitPage,
            crisp_upscale: true,
        }
    }
}

/// Bounded LRU cached decoded comic page or thumbnail bitmap.
pub(super) struct ComicCachedEntry {
    pub(super) bitmap: crate::comic::ComicPageBitmap,
    pub(super) last_tick: u64,
}

/// Bounded (max 2-entry) cached Catmull-Rom + CAS upscaled comic page pixels for instant redraws.
pub(super) struct ComicScaledEntry {
    pub(super) page_idx: usize,
    pub(super) dst_w: u32,
    pub(super) dst_h: u32,
    pub(super) pixels: Vec<u32>,
}

/// Saved tab state persisted in `micropdf.ini` on exit.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct SavedSessionTab {
    pub(super) path: PathBuf,
    pub(super) page_index: u16,
    pub(super) view_mode: ViewMode,
}

/// Remembered reading position `(page_index, zoom_level)` for a file in the 50-entry LRU table.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct LastPositionEntry {
    pub(super) path: PathBuf,
    pub(super) page_index: u16,
    pub(super) zoom_level: f32,
}

/// Parsed contents of `micropdf.ini` (open tabs, active tab, recent files, UI preferences & saved profiles).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct SessionConfig {
    pub(super) active_tab: usize,
    pub(super) tabs: Vec<SavedSessionTab>,
    pub(super) recent_files: Vec<PathBuf>,
    pub(super) last_positions: Vec<LastPositionEntry>,
    pub(super) ui_theme: UiThemeMode,
    pub(super) ui_skin: UiSkin,
    pub(super) crash_recovery_enabled: bool,
    pub(super) ui_scale: f32,
    pub(super) ui_font_scale: f32,
    pub(super) menubar_height_scale: f32,
    pub(super) scroll_mode: ScrollMode,
    pub(super) page_turn_anim_ms: u64,
    pub(super) reading_filter: ReadingFilter,
    pub(super) epub_prefs: EpubReaderPrefs,
    pub(super) comic_prefs: ComicPrefs,
    pub(super) md_code_font_px: f32,
    pub(super) md_preview_font_px: f32,
    pub(super) md_line_spacing: f32,
    pub(super) md_word_spacing_px: f32,
    pub(super) md_para_spacing_mult: f32,
    pub(super) show_toolbar: bool,
    pub(super) toolbar_config: ToolbarConfig,
    pub(super) hf_profiles: Vec<HeaderFooterProfile>,
    pub(super) encrypt_config: bool,
    pub(super) favorites: crate::favorites::FavoritesTree,
    pub(super) landing_page_mode: LandingPageMode,
    pub(super) startup_view: StartupView,
    pub(super) start_hub_hero_size: StartHubHeroSize,
    pub(super) start_hub_valign: StartHubVAlign,
    pub(super) show_bottom_bar_in_home_and_quran: bool,
    pub(super) vault_setup_dismissed: bool,
    pub(super) vault_stealth_on_wrong_pw: bool,
    pub(super) quran_pane_slots: [QuranPaneKind; 3],
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            active_tab: 0,
            tabs: Vec::new(),
            recent_files: Vec::new(),
            last_positions: Vec::new(),
            ui_theme: UiThemeMode::Light,
            ui_skin: UiSkin::Docubench,
            crash_recovery_enabled: true,
            ui_scale: 1.0,
            ui_font_scale: 1.0,
            menubar_height_scale: 1.0,
            scroll_mode: ScrollMode::SinglePage,
            page_turn_anim_ms: 450,
            reading_filter: ReadingFilter::Normal,
            epub_prefs: EpubReaderPrefs::default(),
            comic_prefs: ComicPrefs::default(),
            md_code_font_px: 13.5,
            md_preview_font_px: 14.5,
            md_line_spacing: 1.56,
            md_word_spacing_px: 0.0,
            md_para_spacing_mult: 1.0,
            show_toolbar: true,
            toolbar_config: ToolbarConfig::default(),
            hf_profiles: Vec::new(),
            encrypt_config: true,
            favorites: crate::favorites::FavoritesTree::default(),
            landing_page_mode: LandingPageMode::Classic,
            startup_view: StartupView::StartHub,
            start_hub_hero_size: StartHubHeroSize::Tall,
            start_hub_valign: StartHubVAlign::Top,
            show_bottom_bar_in_home_and_quran: false,
            vault_setup_dismissed: false,
            vault_stealth_on_wrong_pw: false,
            quran_pane_slots: [
                QuranPaneKind::Arabic,
                QuranPaneKind::Translation,
                QuranPaneKind::Tafsir,
            ],
        }
    }
}

/// Holds a single visible page's rasterized 0x00RRGGBB pixels.
pub(super) struct CachedPageBitmap {
    pub(super) page_index: u16,
    pub(super) view_mode: ViewMode,
    pub(super) zoom_bits: u32,
    pub(super) viewport_width: u32,
    pub(super) viewport_height: u32,
    pub(super) bitmap_width: u32,
    pub(super) bitmap_height: u32,
    pub(super) content_min_x: f32,
    pub(super) content_max_x: f32,
    pub(super) content_min_y: f32,
    pub(super) content_max_y: f32,
    pub(super) rotation_deg: i32,
    pub(super) pixels: Vec<u32>,
}

/// Lightweight 140x198 thumbnail bitmap entry, allocated ONLY while Grid View is active
/// and freed immediately upon returning to Page View or switching tabs.
pub(super) struct ThumbnailEntry {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) pixels: Vec<u32>,
}

/// Key identifying a single 512x512 rendered page tile when zoomed above 2x screen size.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct TileKey {
    pub(super) page_index: u16,
    pub(super) virtual_w: u32,
    pub(super) virtual_h: u32,
    pub(super) rotation_deg: i32,
    pub(super) tile_col: u16,
    pub(super) tile_row: u16,
}

/// Cached 512x512 tile bitmap with LRU access tick (`tile_cache` max 16 MB).
pub(super) struct TileEntry {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) last_used: u64,
    pub(super) pixels: Vec<u32>,
}

/// Resolved target of a PDF link annotation under the cursor.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum ResolvedLinkTarget {
    InternalPage(u16),
    ExternalUrl(String),
}

/// Cached PDFium character box for the current page only (freed immediately on page change).
#[derive(Copy, Clone, Debug)]
pub(super) struct PageCharBox {
    pub(super) ch: char,
    pub(super) rect: Option<PdfRect>,
}

/// Lightweight command-pattern Undo/Redo diff for Tier 2 page-object transforms (Move/Resize/Rotate).
/// Costs 0 bytes of PDF snapshot RAM even on 200 MB PDFs.
#[derive(Clone, Copy, Debug)]
pub(super) struct ObjectTransformUndo {
    pub(super) page_idx: u16,
    pub(super) obj_idx: usize,
    /// Matrix applied when popping this entry (`M⁻¹` on Undo, `M` on Redo).
    pub(super) apply_mat: crate::page_edit::AffineMatrix,
    /// Opposite matrix stored on the counter-entry pushed to the other stack.
    pub(super) counter_mat: crate::page_edit::AffineMatrix,
}

/// Lightweight command-pattern & single-page delta Undo/Redo operations.
/// RAII handle to a temporary disk-backed undo PDF file; unlinked automatically when evicted or dropped.
#[derive(Debug)]
pub(super) struct DiskUndoFile {
    pub(super) path: PathBuf,
}

impl Drop for DiskUndoFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

const MAX_DISK_UNDO_FILES: usize = 3;

/// Eliminates full-document `save_to_bytes()` freezes on large (100+ MB) PDFs.
#[derive(Clone, Debug)]
pub(super) enum UndoDelta {
    /// O(1) affine matrix inverse for Move/Resize/Rotate (0 B).
    ObjectTransform(ObjectTransformUndo),
    /// O(1) page rotation delta (0 B).
    PageRotate {
        page_idx: u16,
        old_rot: PdfPageRenderRotation,
        new_rot: PdfPageRenderRotation,
    },
    /// O(1) page move/reorder delta (0 B).
    PageMove {
        from_idx: u16,
        to_idx: u16,
    },
    /// Single-page PDF snapshot (~1/N RAM, ~15 ms) covering all single-page edits
    /// (highlights, notes, ink, shapes, whiteout, redaction, crop, deskew, stamps, text/form edits).
    PageSnapshot {
        page_idx: u16,
        single_page_pdf: Vec<u8>,
    },
    /// Reverses a page insertion by deleting `page_idx` (and capturing it as `PageDeleted` for Redo).
    PageInserted {
        page_idx: u16,
    },
    /// Reverses a page deletion by re-inserting `single_page_pdf` at `page_idx`.
    PageDeleted {
        page_idx: u16,
        single_page_pdf: Vec<u8>,
    },
    /// Disk-backed full-document snapshot (0 B RAM) for large (`>= 16 MB` / `> 64 MB`) PDFs
    /// with bookmarks, internal links, or forms so full Undo/Redo works without RAM bloat.
    DiskSnapshot(std::sync::Arc<DiskUndoFile>),
}

impl UndoDelta {
    pub(super) fn byte_len(&self) -> usize {
        match self {
            Self::PageSnapshot { single_page_pdf, .. }
            | Self::PageDeleted { single_page_pdf, .. } => single_page_pdf.len(),
            Self::ObjectTransform(_)
            | Self::PageRotate { .. }
            | Self::PageMove { .. }
            | Self::PageInserted { .. }
            | Self::DiskSnapshot(_) => 0,
        }
    }
}

/// Metadata-aware Undo / Redo snapshot.
/// When `pdf_bytes` is `None`, the edit only mutated metadata or a lightweight [`UndoDelta`].
#[derive(Clone, Debug)]
pub(super) struct UndoSnapshot {
    pub(super) pdf_bytes: Option<Vec<u8>>,
    pub(super) delta: Option<UndoDelta>,
    pub(super) bookmarks: Vec<Bookmark>,
    pub(super) bw_pages: HashSet<u16>,
    pub(super) roman_end: usize,
    pub(super) skip_pages: usize,
    pub(super) redacted: bool,
    pub(super) generation: u64,
}

impl UndoSnapshot {
    pub(super) fn byte_len(&self) -> usize {
        self.pdf_bytes.as_ref().map_or(0, Vec::len)
            + self.delta.as_ref().map_or(0, UndoDelta::byte_len)
    }
}

/// Wraps an in-memory PDF password and overwrites its buffer with NUL bytes on drop.
#[derive(Clone, Default)]
pub(super) struct ZeroizedPassword(String);

impl ZeroizedPassword {
    pub(super) fn new(s: String) -> Self {
        Self(s)
    }

    pub(super) fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl std::ops::Deref for ZeroizedPassword {
    type Target = str;
    fn deref(&self) -> &Self::Target {
        self.0.as_str()
    }
}

impl Drop for ZeroizedPassword {
    fn drop(&mut self) {
        let len = self.0.len();
        self.0.clear();
        for _ in 0..len {
            self.0.push('\0');
        }
        self.0.clear();
    }
}

/// Per-tab edit history, dirty/redaction flags, file mtime, and B/W page overrides —
/// shared identically between `DocumentTab` and `PdfViewerApp` for 1-line `std::mem::take` tab swaps (A2-1).
#[derive(Default)]
pub(super) struct TabHistoryState {
    pub(super) undo_stack: VecDeque<UndoSnapshot>,
    pub(super) redo_stack: VecDeque<UndoSnapshot>,
    pub(super) undo_generation: u64,
    pub(super) saved_undo_generation: u64,
    /// Strictly monotonic counter so Edit -> Save -> Undo -> New Edit never reuses a saved generation.
    pub(super) next_undo_generation: u64,
    /// True once any redaction has been applied; forces the strict save path.
    pub(super) redacted: bool,
    /// True once metadata has been scrubbed; forces a full rewrite (disables incremental save).
    pub(super) metadata_scrubbed: bool,
    /// Unlocked PDF password retained in memory for Undo & post-redaction saves; zeroed on drop.
    pub(super) pdf_password: Option<ZeroizedPassword>,
    /// True once any unsaved edit has been made to this tab since load/save.
    pub(super) has_unsaved_edits: bool,
    /// True once the user has confirmed overwriting a digitally signed PDF in this tab.
    pub(super) signed_save_warning_shown: bool,
    /// Last observed disk modification time of `file_path` for 1s auto-reload polling.
    pub(super) last_file_mtime: Option<std::time::SystemTime>,
    pub(super) bw_pages: HashSet<u16>,
}

impl TabHistoryState {
    #[inline]
    pub(super) fn bump_generation(&mut self) {
        self.next_undo_generation = self
            .next_undo_generation
            .max(self.undo_generation)
            .wrapping_add(1);
        self.undo_generation = self.next_undo_generation;
        self.has_unsaved_edits = self.undo_generation != self.saved_undo_generation;
    }
}

/// Per-tab outline bookmarks & page-numbering metadata —
/// shared identically between `DocumentTab` and `PdfViewerApp` (A2-1).
#[derive(Default)]
pub(super) struct TabBookmarksState {
    pub(super) roman_end: usize,
    /// Number of leading unnumbered cover/picture pages set via Page Numbering.
    pub(super) skip_pages: usize,
    pub(super) bookmarks: Vec<Bookmark>,
    /// True only when the user added, edited, or deleted bookmarks in MicroPDF.
    /// When false, normal PDF save preserves the original `/Outlines` tree verbatim.
    pub(super) bookmarks_dirty: bool,
    /// True if the PDF's outline exceeded the 4,000-entry UI cap on load; prevents rewriting
    /// `/Outlines` so entries beyond 4,000 are never dropped on page delete or save.
    pub(super) bookmarks_truncated: bool,
    pub(super) selected_bookmark: Option<usize>,
    pub(super) bookmark_scroll_y: usize,
}

/// Per-tab viewport, scroll, zoom, and navigation history state —
/// shared identically between `DocumentTab` and `PdfViewerApp` for 1-line `std::mem::take` tab swaps (A2-2).
pub(super) struct TabViewportState {
    pub(super) current_page_index: u16,
    /// Active View Mode (`FitPage`, `FitWidth`, `FitTextWidth`, `TwoPageSpread`, `ContinuousScroll`, `ThumbnailGrid`).
    pub(super) view_mode: ViewMode,
    pub(super) last_page_view_mode: ViewMode,
    /// Independent scroll flow (`SinglePage`, `ContinuousVertical`, `ContinuousHorizontal`).
    pub(super) scroll_mode: ScrollMode,
    /// Zoom factor (`0.25..=8.0`, i.e. 25%–800%, default `1.0`).
    pub(super) zoom_level: f32,
    /// Horizontal pan offset in physical pixels when the zoomed page width exceeds the viewport width.
    pub(super) pan_x: f32,
    /// Vertical scroll offset in physical pixels when zoomed or in vertical continuous scroll.
    pub(super) scroll_y: f32,
    /// Horizontal scroll offset in physical pixels when in `ScrollMode::ContinuousHorizontal` (book ribbon).
    pub(super) scroll_x: f32,
    /// Navigation history of `(page_index, scroll_y)` entries (capped at `MAX_NAV_HISTORY = 50`).
    pub(super) nav_back_stack: VecDeque<(u16, f32)>,
    pub(super) nav_forward_stack: Vec<(u16, f32)>,
}

impl Default for TabViewportState {
    fn default() -> Self {
        Self {
            current_page_index: 0,
            view_mode: ViewMode::FitWidth,
            last_page_view_mode: ViewMode::FitWidth,
            scroll_mode: ScrollMode::SinglePage,
            zoom_level: 1.0,
            pan_x: 0.0,
            scroll_y: 0.0,
            scroll_x: 0.0,
            nav_back_stack: VecDeque::new(),
            nav_forward_stack: Vec::new(),
        }
    }
}

/// Zero-RAM inactive document tab slot (never stores cached bitmaps or thumbnails).
pub(super) struct DocumentTab<'a> {
    /// Stable monotonic identifier for this tab slot so async background opens can target it safely.
    pub(super) tab_id: u64,
    /// `Some(job_id)` while this tab is a placeholder waiting for a background EPUB/Word parse.
    pub(super) loading_job_id: Option<u64>,
    /// Saved `(page_index, view_mode)` from session restore, applied once background loading completes.
    pub(super) pending_restore: Option<(u16, ViewMode)>,
    pub(super) doc: Option<PdfDocument<'a>>,
    pub(super) file_path: PathBuf,
    pub(super) view: TabViewportState,
    pub(super) grid_scroll_y: f32,
    pub(super) outline: TabBookmarksState,
    pub(super) history: TabHistoryState,
    /// Parsed Markdown AST when this tab is a `.md` / `.markdown` document (zero bitmaps).
    pub(super) markdown_doc: Option<crate::markdown::MarkdownDoc>,
    /// Raw Markdown/LaTeX source text when editing or inspecting source.
    pub(super) md_source: Option<String>,
    pub(super) md_editor_mode: super::text_editor::MdEditorMode,
    /// Lightweight `.cbz` archive index (zero decoded pixel buffers).
    pub(super) comic_doc: Option<crate::comic::ComicArchive>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum TabBarHit {
    TodayTab,
    #[allow(dead_code)]
    QuranTab,
    ScrollLeft,
    ScrollRight,
    SwitchTab(usize),
    FavoriteTab(usize),
    CloseTab(usize),
    NewTab,
    TabListToggle,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum TabListHit {
    SwitchTab(usize),
    CloseTab(usize),
    CloseOthers,
    CloseAll,
    InsidePopover,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum TabContextHit {
    CloseThis,
    CloseOthers,
    CloseRight,
    CloseAll,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum ThumbContextHit {
    BlankCountMinus,
    BlankCountPlus,
    InsertBlankBefore,
    InsertBlankAfter,
    InsertPdfBefore,
    InsertPdfAfter,
    RotateCw,
    ConvertBw,
    ExtractSelected,
    DeletePage,
    InsideMenu,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum ThumbBatchHit {
    RotateSelected,
    BwSelected,
    ExtractSelected,
    DeleteSelected,
    ClearSelection,
    InsideBar,
}

#[derive(Copy, Clone, Debug)]
pub(super) struct ThumbContextMenuState {
    pub(super) page_idx: u16,
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) blank_count: u16,
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) enum ThumbBadgeHit {
    None,
    Rotate,
    BwConvert,
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) enum SidebarHit {
    AddBookmarkButton,
    ImportTxtButton,
    ExportTxtButton,
    AutoDetectButton,
    MoveUpButton,
    MoveDownButton,
    OutdentButton,
    IndentButton,
    BookmarkRow { index: usize, on_delete: bool },
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum WindowControlAction {
    Minimize,
    MaximizeRestore,
    Close,
}

/// Unified hovered UI widget identifier so `CursorMoved` only redraws when hover actually changes.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum UiHit {
    AppLogo,
    MenuHeader(MenuCategory),
    MenuItem(usize),
    Toolbar(ToolbarAction),
    WindowControl(WindowControlAction),
    BottomBar(BottomBarAction),
    Tab(usize),
    TabFavorite(usize),
    TabClose(usize),
    TabScrollLeft,
    TabScrollRight,
    TabNew,
    TabListToggle,
    FormatDrawer(Option<super::theme::DocKind>),
    TabList(TabListHit),
    TabContext(TabContextHit),
    ThumbContext(ThumbContextHit),
    ThumbBatch(ThumbBatchHit),
    SidebarAdd,
    SidebarImport,
    SidebarExport,
    SidebarAuto,
    SidebarMoveUp,
    SidebarMoveDown,
    SidebarOutdent,
    SidebarIndent,
    SidebarRow(usize),
    SidebarDelete(usize),
    Scrollbar,
    HScrollbar,
    Customize(CustomizeHit),
    PrintPreview(PrintPreviewHit),
    ManualDuplex(ManualDuplexHit),
    Combine(CombineHit),
    HeaderFooter(HeaderFooterHit),
    PageNumber(PageNumberHit),
    CreatePdfImages(CreatePdfImagesHit),
    ExportImages(ExportImagesHit),
    ExcelExport(ExcelExportHit),
    SplitPages(SplitPagesHit),
    Ocr(OcrHit),
    Watermark(WatermarkHit),
    StampManager(StampManagerHit),
    DocProps(DocPropsHit),
    UnsavedChanges(UnsavedChangesHit),
    AnnotContext(AnnotContextHit),
    ScreenCapturePill(super::screen_capture::ScreenCapturePillHit),
    NotePopover(NotePopoverHit),
    Compare(CompareHit),
    Deskew(DeskewHit),
    MeasureBar(MeasureBarHit),
    UserGuide(UserGuideHit),
    ReadingModeOption(ReadingFilter),
    ScrollModeOption(ScrollMode),
    ScrollModeSpreadOption,
    TextView(TextViewHit),
    MarkdownView(super::markdown_view::MarkdownHit),
    MarkdownExport(super::markdown_export_modal::MarkdownExportHit),
    MdEditorBar(super::text_editor::EditorBarAction),
    MdSplitDivider,
    BookSidebar(BookSidebarHit),
    BookInfoPopover(BookInfoPopoverHit),
    AaPopover(AaPopoverHit),
    BookSelectionPill(BookSelectionPillHit),
    EpubBottom(EpubBottomHit),
    ComicBottom(ComicBottomHit),
    ComicSidebar(ComicSidebarHit),
    Overlay(OverlayHit),
    BookmarkFormatSaveSample,
    BookmarkFormatClose,
    NotificationClear,
    TodayTab,
    Home(HomeHit),
    Quran(QuranHit),
    Inspector(super::inspector::InspectorHit),
    VaultModal(VaultModalHit),
    DocubenchRow1(super::docubench_chrome::DocubenchRow1Hit),
    AppMenu(super::docubench_chrome::AppMenuHit),
    UiScalePopover(super::docubench_chrome::UiScalePopoverHit),
    PreferencesModal(super::docubench_chrome::PreferencesHit),
    Row2(super::docubench_row2::Row2Action),
    Row2PopoverItem(super::docubench_row2::Row2PopoverItem),
    LeftRail(super::left_rail::LeftSidebarPanel),
    LeftSidebar(super::left_rail::LeftSidebarHit),
    StartHub(super::start_hub::StartHubHit),
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub(super) enum StartupView {
    #[default]
    StartHub,
    Today,
    Quran,
}

impl StartupView {
    pub(super) const ALL: [Self; 3] = [Self::StartHub, Self::Today, Self::Quran];

    pub(super) fn to_ini_str(self) -> &'static str {
        match self {
            Self::StartHub => "hub",
            Self::Today => "today",
            Self::Quran => "quran",
        }
    }

    pub(super) fn from_ini_str(s: &str) -> Self {
        let t = s.trim();
        if t.eq_ignore_ascii_case("today") {
            Self::Today
        } else if t.eq_ignore_ascii_case("quran") {
            Self::Quran
        } else {
            Self::StartHub
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::StartHub => "Start Hub",
            Self::Today => "Today (Vault)",
            Self::Quran => "Quran (Vault)",
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub(super) enum StartHubHeroSize {
    Compact,
    Standard,
    #[default]
    Tall,
}

impl StartHubHeroSize {
    pub(super) const ALL: [Self; 3] = [Self::Compact, Self::Standard, Self::Tall];

    pub(super) fn to_ini_str(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Standard => "standard",
            Self::Tall => "tall",
        }
    }

    pub(super) fn from_ini_str(s: &str) -> Self {
        let t = s.trim();
        if t.eq_ignore_ascii_case("compact") {
            Self::Compact
        } else if t.eq_ignore_ascii_case("standard") {
            Self::Standard
        } else {
            Self::Tall
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Compact => "1×",
            Self::Standard => "1.5×",
            Self::Tall => "2.5×",
        }
    }

    pub(super) fn logical_height(self) -> f32 {
        match self {
            Self::Compact => 86.0,
            Self::Standard => 130.0,
            Self::Tall => 215.0,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub(super) enum StartHubVAlign {
    #[default]
    Top,
    Center,
}

impl StartHubVAlign {
    pub(super) const ALL: [Self; 2] = [Self::Top, Self::Center];

    pub(super) fn to_ini_str(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Center => "center",
        }
    }

    pub(super) fn from_ini_str(s: &str) -> Self {
        if s.trim().eq_ignore_ascii_case("center") {
            Self::Center
        } else {
            Self::Top
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Top => "Top",
            Self::Center => "Center",
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub(super) enum PdfWorkspaceMode {
    #[default]
    Read,
    Annotate,
    Edit,
    Pages,
    Tools,
}

impl PdfWorkspaceMode {
    pub(super) const ALL: [Self; 5] = [
        Self::Read,
        Self::Annotate,
        Self::Edit,
        Self::Pages,
        Self::Tools,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Read => "Read",
            Self::Annotate => "Annotate",
            Self::Edit => "Edit",
            Self::Pages => "Pages",
            Self::Tools => "Tools",
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum LandingPageMode {
    Classic,
    QuranAmpara,
}

impl LandingPageMode {
    pub(super) fn to_ini_str(self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::QuranAmpara => "quran",
        }
    }

    pub(super) fn from_ini_str(s: &str) -> Self {
        if s.trim().eq_ignore_ascii_case("quran") {
            Self::QuranAmpara
        } else {
            Self::Classic
        }
    }

    pub(super) fn toggle(self) -> Self {
        match self {
            Self::Classic => Self::QuranAmpara,
            Self::QuranAmpara => Self::Classic,
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Classic => "Classic (Clean)",
            Self::QuranAmpara => "Quran (Ampara)",
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum QuranLang {
    En,
    Bn,
    Both,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum QuranPaneKind {
    Arabic,
    Translation,
    Tafsir,
}

impl QuranPaneKind {
    pub(super) fn to_code(self) -> &'static str {
        match self {
            Self::Arabic => "ar",
            Self::Translation => "tr",
            Self::Tafsir => "tf",
        }
    }

    pub(super) fn from_code(s: &str) -> Option<Self> {
        match s.trim() {
            "ar" => Some(Self::Arabic),
            "tr" => Some(Self::Translation),
            "tf" => Some(Self::Tafsir),
            _ => None,
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Arabic => "Arabic",
            Self::Translation => "Translation",
            Self::Tafsir => "Tafsir",
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum HomeFocusField {
    None,
    Scratchpad,
    DiaryInput,
    Finder(u8),
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum PomodoroMode {
    Focus,
    ShortBreak,
    LongBreak,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum CardDrillMode {
    Default,
    CalendarMonths(i32),
    CalendarDays(i32, u8),
    DayEntries(String),
    Finder,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum BooksDrillMode {
    Default,
    CalendarMonths(i32),
    MonthFiltered(i32, u8),
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum TodoSortMode {
    Priority,
    OpenFirst,
    CompletedFirst,
}

impl TodoSortMode {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Priority => "Importance + Deadline",
            Self::OpenFirst => "Nearest Deadline",
            Self::CompletedFirst => "Completed First",
        }
    }

    pub(super) fn next(self) -> Self {
        match self {
            Self::Priority => Self::OpenFirst,
            Self::OpenFirst => Self::CompletedFirst,
            Self::CompletedFirst => Self::Priority,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum TodoFilterMode {
    All,
    Today,
    ThisWeek,
    NextWeek,
    ThisMonth,
    Later,
}

impl TodoFilterMode {
    pub(super) const ALL: [Self; 6] = [
        Self::All,
        Self::Today,
        Self::ThisWeek,
        Self::NextWeek,
        Self::ThisMonth,
        Self::Later,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Today => "Today",
            Self::ThisWeek => "This Week",
            Self::NextWeek => "Next Week",
            Self::ThisMonth => "This Month",
            Self::Later => "Later",
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum HomeHit {
    GreetingColorSettings,
    PrayerSettings,
    HydrationSettings,
    OpenQuranTab,
    WaterDelta(i8),
    WaterReset,
    TodoAdd,
    TodoFilter(TodoFilterMode),
    TodoOpenDetail(usize),
    TodoToggle(usize),
    TodoExpandToggle(u64),
    TodoSubtaskToggle(usize, usize),
    TodoClearDone,
    TodoSortCycle,
    TodoPriorityToggle(usize),
    TodoSetPriority(usize, crate::vault::TodoPriority),
    Scratchpad,
    ScratchpadSave,
    ScratchpadClear,
    ScratchClearConfirmSave,
    ScratchClearConfirmDiscard,
    ScratchClearConfirmCancel,
    DiaryInput,
    DiarySave,
    DiaryClear,
    TargetDelta(i8),
    MarkCurrentEpubFinished,
    BooksCalendarToggle,
    BooksYearDelta(i8),
    BooksSelectMonth(u8),
    BooksBackDefault,
    TodoScrollArea,
    ScratchScrollArea,
    DiaryScrollArea,
    BooksScrollArea,
    PageScrollArea,
    // Pomodoro Timer
    TimerMode(PomodoroMode),
    TimerStartPause,
    TimerReset,
    TimerSkip,
    TimerMuteToggle,
    // Card collapse toggles (0=Prayer, 1=Focus, 2=Scratch, 3=Diary, 4=Timer, 5=Hydration, 6=Momentum, 7=Books)
    ToggleCollapse(u8),
    // Bottom resize drag handles (0=Focus, 1=Scratch, 2=Diary, 3=Books)
    ResizeCard(u8),
    // Vertical column width splitters (0=Left<->Middle, 1=Middle<->Right)
    ResizeCol(u8),
    // Formatting toolbar buttons (card_idx: 1=Scratchpad, 2=Diary; kind: 0=B, 1=I, 2=U, 3=Bullet)
    FormatText(u8, u8),
    // Left 3 cards Expand, Calendar & Finder drill-downs (card 0=Focus, 1=Scratch, 2=Diary)
    CardExpandBtn(u8),
    CardExpandClose,
    CardCalendarBtn(u8),
    CardFinderBtn(u8),
    CardFinderClear(u8),
    CardNewEntry(u8),
    CardBackBtn(u8),
    CardYearDelta(u8, i8),
    CardSelectMonth(u8, u8),
    CardSelectDay(u8, u8),
    CardFinderInput(u8),
    CardFinderPickDate(u8, usize),
    CardSwapSlot(u8, u8),
    NotesSelectTab(bool),
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum QuranScrollTarget {
    Arabic,
    Translation,
    Tafsir,
    Library,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum QuranSplitter {
    Sidebar,
    ArabicVertical,
    PanesHorizontal,
    Scrollbar(QuranScrollTarget),
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum QuranHit {
    SurahDropdown,
    SurahOption(usize),
    Lang(QuranLang),
    Random,
    ToggleLibrary,
    ArabicSize(i8),
    PrevAyah,
    NextAyah,
    ToggleBookmarkSelected,
    ReturnToday,
    BackToToday,
    ToggleArabic,
    ToggleTrans,
    ToggleTafsir,
    RefreshRecent,
    DragSplitter(QuranSplitter),
    DragScrollbar(QuranScrollTarget),
    SelectAyah(usize),
    OpenBookmark(usize),
    RemoveBookmark(usize),
    BackToReader,
    ArabicScroll,
    TransScroll,
    TafsirScroll,
    LibraryScroll,
    SwapPaneSlot(QuranPaneKind, usize),
    ImportDataset,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum VaultModalMode {
    Setup,
    Unlock,
    Manage,
    ConfirmReset,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum VaultModalHit {
    Field(u8),
    ToggleMask,
    ToggleStealth,
    Submit,
    CancelOrSkip,
    LockNow,
    RequestReset,
    ConfirmResetYes,
    Close,
}

#[derive(Clone)]
pub(super) struct VaultModalState {
    pub(super) mode: VaultModalMode,
    pub(super) current_pw: String,
    pub(super) field1: String,
    pub(super) field2: String,
    pub(super) active_field: u8,
    pub(super) show_chars: bool,
    pub(super) status_msg: Option<String>,
}

impl Drop for VaultModalState {
    fn drop(&mut self) {
        crate::config_crypto::zeroize_string(&mut self.current_pw);
        crate::config_crypto::zeroize_string(&mut self.field1);
        crate::config_crypto::zeroize_string(&mut self.field2);
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum PrayerModalHit {
    CountryDropdown,
    CityDropdown,
    SelectCountry(usize),
    SelectCity(usize),
    MazhabShafi,
    MazhabHanafi,
    MethodPrev,
    MethodNext,
    ToggleDst,
    Save,
    Close,
    InsideModal,
}

#[derive(Clone, Debug)]
pub(super) struct PrayerSettingsModal {
    pub(super) country_idx: usize,
    pub(super) city_idx: usize,
    pub(super) mazhab: crate::vault::Mazhab,
    pub(super) method: crate::vault::CalcMethod,
    pub(super) dst_mode: crate::vault::DstMode,
    /// `None` = closed, `Some(0)` = Country dropdown open, `Some(1)` = City dropdown open.
    pub(super) open_dropdown: Option<u8>,
    pub(super) dropdown_scroll: usize,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum HydrationModalHit {
    Minus,
    Plus,
    Preset(u8),
    Save,
    Cancel,
    InsideModal,
}

#[derive(Clone, Debug)]
pub(super) struct HydrationSettingsModal {
    pub(super) goal: u8,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum CardColorsModalHit {
    SelectCard(usize),
    Wheel,
    ResetCard,
    ResetAll,
    Done,
    InsideModal,
}

#[derive(Clone, Debug)]
pub(super) struct CardColorsModalState {
    pub(super) selected_card: usize,
    pub(super) dragging_wheel: bool,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum MarkFinishedHit {
    TitleField,
    AuthorField,
    GenreField,
    PagesField,
    DateField,
    TimeField,
    Star(u8),
    Save,
    Cancel,
    InsideModal,
}

#[derive(Clone, Debug)]
pub(super) struct MarkFinishedModal {
    pub(super) title: String,
    pub(super) author: String,
    pub(super) genre: String,
    pub(super) pages: String,
    pub(super) finish_date: String,
    pub(super) finish_time: String,
    pub(super) rating: u8,
    pub(super) active_field: u8,
    pub(super) error: Option<String>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum TodoModalField {
    Title,
    Deadline,
    RecurrenceDays,
    SubtaskInput,
    TaskNote,
    EndingNote,
}

#[derive(Clone, Debug)]
pub(super) struct TodoModalState {
    /// `None` when creating a new task, `Some(id)` when editing an existing task.
    pub(super) editing_id: Option<u64>,
    pub(super) title: String,
    pub(super) deadline: String,
    pub(super) priority: crate::vault::TodoPriority,
    pub(super) recurring: bool,
    pub(super) recurrence: crate::vault::TodoRecurrence,
    pub(super) custom_days_text: String,
    pub(super) subtasks: Vec<crate::vault::TodoSubtask>,
    pub(super) new_subtask_text: String,
    pub(super) task_note: String,
    pub(super) ending_note: String,
    pub(super) done: bool,
    pub(super) focus: TodoModalField,
    pub(super) cursor: usize,
    pub(super) anchor: Option<usize>,
    pub(super) task_note_scroll: f32,
    pub(super) ending_note_scroll: f32,
    pub(super) error: Option<String>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum TodoModalHit {
    TitleField,
    DeadlineField,
    DeadlinePreset(i8), // 0=Today, 1=Tomorrow, 3=+3d, 7=+1w, -1=Clear
    Priority(crate::vault::TodoPriority),
    RecurringToggle(bool),
    CyclePreset(u8), // 0=Daily, 1=Weekly, 2=Biweekly, 3=Monthly, 4=Quarterly, 5=HalfYearly, 6=Yearly, 7=EveryNDays
    CustomDaysField,
    SubtaskToggle(usize),
    SubtaskDelete(usize),
    SubtaskInputField,
    SubtaskAdd,
    TaskNoteField,
    EndingNoteField,
    FormatNote(u8, u8), // (note_idx: 0=TaskNote, 1=EndingNote; kind: 0=B, 1=I, 2=U, 3=Bullet)
    ToggleDone,
    Delete,
    Cancel,
    Save,
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub(super) enum ComicBottomHit {
    ToggleSidebar,
    PageJump,
    ToggleRtl,
    CycleLayout,
    CycleFit,
    ToggleCrispUpscale,
    ToggleFilter,
    ToggleFullscreen,
    Scrubber(f32),
}

impl Eq for ComicBottomHit {}

impl ComicBottomHit {
    pub(super) fn tooltip(self) -> &'static str {
        match self {
            Self::ToggleSidebar => "Thumbnails Sidebar (B)",
            Self::PageJump => "Jump to Page (G)",
            Self::ToggleRtl => "Toggle LTR / RTL Manga Reading Direction (R)",
            Self::CycleLayout => "Cycle Layout: Single / 2-Page Spread / Vertical Strip (D)",
            Self::CycleFit => "Cycle Image Fit: Fit Page / Fit Width / Fit Height (F)",
            Self::ToggleCrispUpscale => "Smart Upscale: Bicubic + CAS Sharpening (U)",
            Self::ToggleFilter => "Cycle Eye-Care Reading Filter (V)",
            Self::ToggleFullscreen => "Toggle Fullscreen (F11)",
            Self::Scrubber(_) => "Drag or Click to Scrub Comic Pages",
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum ComicSidebarHit {
    PageThumb(usize),
}

/// One timestamped session notification stored in the bottom-left Notification Board (capped at 50).
#[derive(Clone, Debug)]
pub(super) struct NotificationEntry {
    pub(super) timestamp: String,
    pub(super) message: String,
    pub(super) is_error: bool,
}

/// Active drag-to-move state for repositioning a Sticky Note or Text Box annotation on a page.
#[derive(Clone, Debug)]
pub(super) struct DraggingAnnotation {
    pub(super) page_index: u16,
    pub(super) annot_index: usize,
    pub(super) is_sticky_note: bool,
    pub(super) orig_rect: PdfRect,
    pub(super) start_pdf_x: f32,
    pub(super) start_pdf_y: f32,
    pub(super) start_screen_x: f64,
    pub(super) start_screen_y: f64,
    pub(super) note_text: Option<String>,
}

/// Interactive Command Prompt HUD state machine in the Bottom Command Bar & Window Title Bar.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum InputMode {
    Normal,
    SearchText {
        query_input: String,
    },
    JumpToPage {
        input: String,
    },
    PageTurnSpeed {
        input: String,
    },
    #[allow(dead_code)]
    PageNumbers {
        input: String,
    },
    #[allow(dead_code)]
    HeaderFooterRange {
        range_input: String,
    },
    #[allow(dead_code)]
    HeaderFooterPosition {
        start_page: u16,
        end_page: u16,
        pos_input: String,
    },
    #[allow(dead_code)]
    HeaderFooterText {
        start_page: u16,
        end_page: u16,
        position: MarginPosition,
        text_input: String,
    },
    #[allow(dead_code)]
    ClearMargins {
        input: String,
    },
    #[allow(dead_code)]
    Watermark {
        input: String,
    },
    SplitRange {
        input: String,
    },
    AddBookmark {
        title_input: String,
    },
    EditBookmark {
        bookmark_idx: usize,
        title_input: String,
    },
    EpubNotePrompt {
        block_idx: usize,
        start_word: usize,
        end_word: usize,
        quote: String,
        color_idx: u8,
        text_input: String,
    },
    StickyNotePrompt {
        page_idx: u16,
        pdf_x: f32,
        pdf_y: f32,
        text_input: String,
    },
    FreeTextPrompt {
        page_idx: u16,
        pdf_x: f32,
        pdf_y: f32,
        text_input: String,
    },
    EditAnnotationText {
        page_idx: u16,
        annot_idx: usize,
        label: &'static str,
        text_input: String,
    },
    EditPageObjectText {
        page_idx: u16,
        obj_idx: usize,
        text_input: String,
        font_idx: usize,
        font_size_pt: f32,
        color_idx: usize,
    },
    AddLinkPrompt {
        page_idx: u16,
        pdf_rect: (f32, f32, f32, f32),
        target_input: String,
    },
    EditFormField {
        page_idx: u16,
        annot_idx: usize,
        field_name: String,
        value_input: String,
    },
    SelectFormChoice {
        page_idx: u16,
        annot_idx: usize,
        field_name: String,
        options: Vec<String>,
        selected_idx: usize,
    },
    AddFormFieldPrompt {
        page_idx: u16,
        pdf_rect: (f32, f32, f32, f32),
        kind: crate::engine::NewFormFieldKind,
        name_input: String,
    },
    /// Pragmatic "Whiteout + Type Over" prompt (visual cover-up, NOT cryptographic redaction).
    WhiteoutTypeOver {
        page_idx: u16,
        pdf_rect: PdfRect,
        bg_rgb: (u8, u8, u8),
        text_input: String,
    },
    EditMetadataPrompt {
        input: String,
    },
    EncryptPdfPrompt {
        password_input: String,
        allow_print: bool,
        allow_copy: bool,
        allow_modify: bool,
    },
    SignPdfPassphrasePrompt {
        p12_path: PathBuf,
        passphrase_input: String,
    },
    /// Interactive PDF Layers (Optional Content Groups / OCG) modal (0 bytes when closed).
    PdfLayersModal {
        layers: Vec<crate::pdf_layers::PdfLayerInfo>,
        selected_idx: usize,
        scroll_offset: usize,
    },
    ConfirmExternalUrl {
        url: String,
    },
    PasswordPrompt {
        path: PathBuf,
        password_input: String,
        attempts_left: u8,
        open_in_new_tab: bool,
    },
    RestoreSessionPrompt {
        tab_count: usize,
    },
    OptimizePrompt {
        preset: crate::optimize::OptimizePreset,
        mode: crate::optimize::ColorMode,
        clean_scans: bool,
        scan_mode: crate::optimize::ScanOptimizeMode,
        grain_despeckle: u8,
        strip_font_hinting: bool,
        previewing: bool,
    },
    /// Legacy print prompt retained for existing tests; interactive printing uses `print_preview`.
    #[allow(dead_code)]
    PrintPrompt {
        printers: Vec<String>,
        selected_printer: usize,
        copies: u16,
        range_input: String,
        /// Scale each page to the paper (`lp -o fit-to-page`).
        fit_to_page: bool,
    },
}

/// A single-instance connection being read without blocking (see `poll_single_instance_listener`).
pub(super) struct PendingIpcConnection {
    pub(super) stream: std::net::TcpStream,
    pub(super) buf: Vec<u8>,
    pub(super) accepted_at: Instant,
    pub(super) polls: u32,
}

/// Longest accepted request line (`token|absolute path`); longer connections are dropped.
pub(super) const IPC_MAX_LINE_BYTES: usize = 8 * 1024;
/// At most this many connections are kept waiting for their request line at once.
pub(super) const IPC_MAX_PENDING: usize = 8;
/// One frame at 60 Hz: a connection that has not sent its whole request line by the poll after
/// the one that accepted it, and at least this long after being accepted, is dropped.
pub(super) const IPC_FRAME: Duration = Duration::from_millis(16);

/// 16 random bytes from the OS as 32 hex characters: `/dev/urandom` on macOS/Linux,
/// `BCryptGenRandom` (system-preferred RNG) on Windows.
pub(super) fn random_token_hex() -> std::io::Result<String> {
    let mut bytes = [0u8; 16];
    #[cfg(unix)]
    {
        use std::io::Read;
        std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    }
    #[cfg(windows)]
    {
        const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
        #[link(name = "bcrypt")]
        unsafe extern "system" {
            fn BCryptGenRandom(
                h_algorithm: *mut std::ffi::c_void,
                pb_buffer: *mut u8,
                cb_buffer: u32,
                dw_flags: u32,
            ) -> i32;
        }
        let status = unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                bytes.as_mut_ptr(),
                bytes.len() as u32,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        if status != 0 {
            return Err(std::io::Error::other(format!(
                "BCryptGenRandom failed (NTSTATUS {status:#x})"
            )));
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        return Err(std::io::Error::other("no OS random source on this platform"));
    }
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Compares two tokens in time independent of where they first differ.
pub(super) fn tokens_match(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Returns true if `path` is an existing file whose extension matches any format MicroPDF supports.
pub fn is_acceptable_forwarded_document(path: &std::path::Path) -> bool {
    const SUPPORTED: &[&str] = &["pdf", "epub", "docx", "cbz", "md", "markdown", "tex"];
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| SUPPORTED.iter().any(|ext| e.eq_ignore_ascii_case(ext)))
        && path.is_file()
}

#[cfg(unix)]
pub(super) fn unix_effective_uid() -> u32 {
    unsafe extern "C" {
        fn geteuid() -> u32;
    }
    unsafe { geteuid() }
}

/// Verifies that `dir` is a real directory (not a symlink) owned by the current effective UID
/// and has no group/other access bits (`mode & 0o077 == 0`).
#[cfg(unix)]
pub(super) fn is_trusted_unix_dir(dir: &std::path::Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(meta) = std::fs::symlink_metadata(dir) else {
        return false;
    };
    meta.file_type().is_dir() && meta.uid() == unix_effective_uid() && (meta.mode() & 0o077) == 0
}

/// Returns a per-user directory (`0o700`) for lock/fallback files on shared-`/tmp` Unix systems.
#[cfg(unix)]
pub(super) fn secure_unix_temp_dir() -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
        let p = PathBuf::from(runtime);
        if is_trusted_unix_dir(&p) {
            return p;
        }
    }
    let uid = unix_effective_uid();
    let dir = std::env::temp_dir().join(format!("micropdf-{uid}"));
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    dir
}

/// A print job in progress, with the name shown in status messages.
pub(super) struct ActivePrintJob<'a> {
    pub(super) job: crate::print::PagedPrintJob<'a>,
    pub(super) title: String,
}

/// An `lp` submission in progress.
pub(super) struct ActiveLpJob {
    pub(super) job: crate::print::PendingLpJob,
    pub(super) printer: String,
}

pub(super) struct ActiveOptimizeJob {
    pub(super) job: crate::optimize::OptimizeJob,
    pub(super) out_path: PathBuf,
    pub(super) out_name: String,
    pub(super) disk_size: usize,
    pub(super) skip_pages: usize,
    pub(super) roman_end: usize,
    pub(super) bookmarks: Vec<Bookmark>,
    pub(super) redacted: bool,
    pub(super) verify_pages: bool,
}

/// Zero-idle-RAM modal state for `Tools -> Batch Optimize Folder...`.
pub(super) struct BatchOptimizeModal {
    pub(super) input_dir: Option<PathBuf>,
    pub(super) output_dir: Option<PathBuf>,
    pub(super) preset: crate::optimize::OptimizePreset,
    pub(super) scan_mode: crate::optimize::ScanOptimizeMode,
    pub(super) grain_despeckle: u8,
    pub(super) strip_font_hinting: bool,
    pub(super) skip_existing: bool,
    pub(super) write_csv: bool,
    pub(super) runner: Option<crate::optimize::BatchOptimizeRunner>,
    pub(super) last_summary: Option<String>,
}

/// Interactive handle grabbed on a selected PDF page object in `MouseMode::EditObject`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum ObjHandle {
    Move,
    NW,
    N,
    NE,
    E,
    SE,
    S,
    SW,
    W,
    Rotate,
}

/// In-flight 60 FPS live preview drag operation on a selected page object.
#[derive(Clone, Debug)]
pub(super) struct ObjectDragOp {
    pub(super) handle: ObjHandle,
    pub(super) start_pdf: (f32, f32),
    pub(super) cur_pdf: (f32, f32),
    pub(super) orig_bounds: (f32, f32, f32, f32),
}

/// Zero-idle-RAM per-page object editor state (`Option<...>` on `PdfViewerApp`).
pub(super) struct ObjectEditorState {
    pub(super) page_idx: u16,
    pub(super) entries: Vec<crate::page_edit::PageObjectEntry>,
    pub(super) selected: Option<usize>,
    pub(super) selected_extra: Vec<usize>,
    pub(super) hovered: Option<usize>,
    pub(super) drag: Option<ObjectDragOp>,
    pub(super) last_click: Option<(usize, Instant)>,
}

/// Honest status returned by document-open helpers so callers distinguish immediate opens
/// from asynchronous background parses (R1).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum OpenOutcome {
    Opened,
    LoadingInBackground,
}

/// Result produced on a background worker thread and delivered via `EventLoopProxy` wake (M2/R1).
pub(super) enum BackgroundJobResult {
    MarkdownExportDone {
        kind_label: &'static str,
        save_path: PathBuf,
        default_name: String,
        result: anyhow::Result<()>,
    },
    ExportWriteDone {
        kind_label: &'static str,
        save_path: PathBuf,
        default_name: String,
        byte_len: usize,
        result: anyhow::Result<()>,
    },
    ParsedDocumentReady {
        tab_id: u64,
        path: PathBuf,
        doc: crate::markdown::MarkdownDoc,
        mtime: Option<std::time::SystemTime>,
    },
    ParsedDocumentFailed {
        tab_id: u64,
        path: PathBuf,
        error: String,
    },
    PdfSaveTempReady {
        tab_id: u64,
        save_path: PathBuf,
        saved_generation: u64,
        expected_pages: usize,
        result: anyhow::Result<(PathBuf, Option<String>)>,
    },
}

/// Self-contained state for the encrypted personal vault (A1).
pub(super) struct VaultState {
    pub(super) setup_dismissed: bool,
    pub(super) stealth_on_wrong_pw: bool,
    pub(super) save_error: Option<String>,
    pub(super) data: crate::vault::VaultData,
    pub(super) key: Option<crate::vault::VaultKey>,
    pub(super) unlocked: bool,
    pub(super) stealth_hidden: bool,
    pub(super) modal: Option<VaultModalState>,
    pub(super) pending_finished_epub: Option<crate::vault::FinishedEpub>,
}

impl Default for VaultState {
    fn default() -> Self {
        Self {
            setup_dismissed: false,
            stealth_on_wrong_pw: false,
            save_error: None,
            data: crate::vault::VaultData::default(),
            key: None,
            unlocked: false,
            stealth_hidden: true,
            modal: None,
            pending_finished_epub: None,
        }
    }
}

/// Self-contained UI state for the Today dashboard screen (A1).
pub(super) struct TodayScreenState {
    pub(super) prayer_modal: Option<PrayerSettingsModal>,
    pub(super) hydration_modal: Option<HydrationSettingsModal>,
    pub(super) card_colors_modal: Option<CardColorsModalState>,
    pub(super) mark_finished_modal: Option<MarkFinishedModal>,
    pub(super) todo_modal: Option<TodoModalState>,
    pub(super) todo_filter: TodoFilterMode,
    pub(super) expanded_todos: std::collections::BTreeSet<u64>,
    pub(super) diary_input: String,
    pub(super) focus: HomeFocusField,
    pub(super) todo_scroll: f32,
    pub(super) scratch_scroll: f32,
    pub(super) diary_scroll: f32,
    pub(super) books_scroll: f32,
    pub(super) page_scroll: f32,
    pub(super) collapsed: [bool; 8],
    pub(super) card_modes: [CardDrillMode; 3],
    pub(super) books_mode: BooksDrillMode,
    pub(super) finder_queries: [String; 3],
    pub(super) todo_sort: TodoSortMode,
    pub(super) todo_priority_dropdown: Option<usize>,
    pub(super) expanded_card: Option<u8>,
    pub(super) scratch_last_saved: String,
    pub(super) scratch_clear_confirm: bool,
    pub(super) card_slots: [u8; 2],
    /// `false` = Scratchpad (`card_idx = 1`), `true` = Diary (`card_idx = 2`).
    pub(super) notes_show_diary: bool,
    pub(super) edit_cursor: usize,
    pub(super) edit_anchor: Option<usize>,
    pub(super) drag_resize: Option<u8>,
    pub(super) drag_col_resize: Option<u8>,
    pub(super) clock_last_sec: u8,
    pub(super) pomodoro_mode: PomodoroMode,
    pub(super) pomodoro_running: bool,
    pub(super) pomodoro_remaining_secs: u32,
    pub(super) pomodoro_last_tick: std::time::Instant,
    pub(super) pomodoro_cycles_done: u8,
    pub(super) pomodoro_muted: bool,
}

impl Default for TodayScreenState {
    fn default() -> Self {
        Self {
            prayer_modal: None,
            hydration_modal: None,
            card_colors_modal: None,
            mark_finished_modal: None,
            todo_modal: None,
            todo_filter: TodoFilterMode::All,
            expanded_todos: std::collections::BTreeSet::new(),
            diary_input: String::new(),
            focus: HomeFocusField::None,
            todo_scroll: 0.0,
            scratch_scroll: 0.0,
            diary_scroll: 0.0,
            books_scroll: 0.0,
            page_scroll: 0.0,
            collapsed: [false; 8],
            card_modes: [
                CardDrillMode::Default,
                CardDrillMode::Default,
                CardDrillMode::Default,
            ],
            books_mode: BooksDrillMode::Default,
            finder_queries: [String::new(), String::new(), String::new()],
            todo_sort: TodoSortMode::Priority,
            todo_priority_dropdown: None,
            expanded_card: None,
            scratch_last_saved: String::new(),
            scratch_clear_confirm: false,
            card_slots: [0, 1],
            notes_show_diary: false,
            edit_cursor: 0,
            edit_anchor: None,
            drag_resize: None,
            drag_col_resize: None,
            clock_last_sec: 255,
            pomodoro_mode: PomodoroMode::Focus,
            pomodoro_running: false,
            pomodoro_remaining_secs: 25 * 60,
            pomodoro_last_tick: std::time::Instant::now(),
            pomodoro_cycles_done: 0,
            pomodoro_muted: false,
        }
    }
}

impl TodayScreenState {
    pub(super) fn reset_on_lock(&mut self) {
        crate::config_crypto::zeroize_string(&mut self.diary_input);
        crate::config_crypto::zeroize_string(&mut self.scratch_last_saved);
        for q in &mut self.finder_queries {
            crate::config_crypto::zeroize_string(q);
        }
        if let Some(ref mut tm) = self.todo_modal {
            crate::config_crypto::zeroize_string(&mut tm.title);
            crate::config_crypto::zeroize_string(&mut tm.deadline);
            crate::config_crypto::zeroize_string(&mut tm.new_subtask_text);
            for sub in &mut tm.subtasks {
                crate::config_crypto::zeroize_string(&mut sub.text);
            }
            crate::config_crypto::zeroize_string(&mut tm.task_note);
            crate::config_crypto::zeroize_string(&mut tm.ending_note);
        }
        self.focus = HomeFocusField::None;
        self.prayer_modal = None;
        self.hydration_modal = None;
        self.card_colors_modal = None;
        self.mark_finished_modal = None;
        self.todo_modal = None;
        self.expanded_todos.clear();
        self.drag_resize = None;
        self.drag_col_resize = None;
    }
}

/// Self-contained UI state for the offline Ampara (Juz 30) Quran screen (A1).
pub(super) struct QuranScreenState {
    pub(super) surahs: Vec<crate::quran_data::QuranSurah>,
    pub(super) active_surah: u8,
    pub(super) selected_ayah: usize,
    pub(super) lang: QuranLang,
    pub(super) arabic_size: f32,
    pub(super) show_library: bool,
    pub(super) dropdown_open: bool,
    pub(super) dropdown_scroll: usize,
    pub(super) pending_sync_scroll: bool,
    pub(super) ar_scroll: f32,
    pub(super) tr_scroll: f32,
    pub(super) tj_scroll: f32,
    pub(super) lib_scroll: f32,
    pub(super) show_arabic: bool,
    pub(super) show_trans: bool,
    pub(super) show_tafsir: bool,
    pub(super) sidebar_w: f32,
    pub(super) arabic_frac: f32,
    pub(super) split_ratio: f32,
    pub(super) drag_splitter: Option<QuranSplitter>,
    pub(super) pane_slots: [QuranPaneKind; 3],
    pub(super) active_pane: QuranPaneKind,
    pub(super) dataset_is_external: bool,
}

impl Default for QuranScreenState {
    fn default() -> Self {
        Self {
            surahs: Vec::new(),
            active_surah: 0,
            selected_ayah: 0,
            lang: QuranLang::En,
            arabic_size: 26.0,
            show_library: false,
            dropdown_open: false,
            dropdown_scroll: 0,
            pending_sync_scroll: false,
            ar_scroll: 0.0,
            tr_scroll: 0.0,
            tj_scroll: 0.0,
            lib_scroll: 0.0,
            show_arabic: true,
            show_trans: true,
            show_tafsir: true,
            sidebar_w: 272.0,
            arabic_frac: 0.36,
            split_ratio: 0.48,
            drag_splitter: None,
            pane_slots: [
                QuranPaneKind::Arabic,
                QuranPaneKind::Translation,
                QuranPaneKind::Tafsir,
            ],
            active_pane: QuranPaneKind::Arabic,
            dataset_is_external: false,
        }
    }
}

impl QuranScreenState {
    pub(super) fn release_surahs(&mut self) {
        self.surahs.clear();
        self.surahs.shrink_to_fit();
    }
}

#[derive(Clone, Debug)]
pub(super) struct IncrementalSearchState {
    pub(super) query: String,
    #[allow(dead_code)]
    pub(super) q_chars: Vec<char>,
    pub(super) case_sensitive: bool,
    pub(super) whole_word: bool,
    pub(super) next_page: u16,
    pub(super) total_pages: u16,
    pub(super) origin_page: u16,
    pub(super) jumped_to_first: bool,
}

/// Self-contained text search & find-bar state (A1-b).
#[derive(Default)]
pub(super) struct SearchState {
    pub(super) query: String,
    pub(super) case_sensitive: bool,
    pub(super) whole_word: bool,
    pub(super) matches: Vec<SearchMatch>,
    pub(super) current_match: usize,
    pub(super) incremental: Option<IncrementalSearchState>,
    /// True while floating Find bar has active keyboard focus; false renders at 50% opacity while keeping controls clickable.
    pub(super) bar_focused: bool,
}

/// Self-contained Thumbnail Grid View state & bounded thumbnail cache (A1-b).
#[derive(Default)]
pub(super) struct GridState {
    pub(super) thumbnail_cache: HashMap<u16, ThumbnailEntry>,
    pub(super) scroll_y: f32,
    pub(super) hovered_thumb: Option<u16>,
    pub(super) drag_page: Option<(u16, f64, f64)>,
    pub(super) last_thumb_click: Option<(u16, Instant)>,
    pub(super) selected_thumbs: HashSet<u16>,
    pub(super) last_thumb_anchor: Option<u16>,
    pub(super) context_menu: Option<ThumbContextMenuState>,
}

/// Self-contained `.cbz` comic archive & strictly bounded LRU pixel caches (A1-b).
#[derive(Default)]
pub(super) struct ComicReaderState {
    pub(super) doc: Option<crate::comic::ComicArchive>,
    pub(super) prefs: ComicPrefs,
    pub(super) page_cache: HashMap<usize, ComicCachedEntry>,
    pub(super) scaled_cache: Vec<ComicScaledEntry>,
    pub(super) thumb_cache: HashMap<usize, ComicCachedEntry>,
    pub(super) page_dims: HashMap<usize, (u32, u32)>,
    pub(super) lru_tick: u64,
    pub(super) strip_rects: Vec<(usize, (i32, i32, u32, u32))>,
    pub(super) scrubber_drag: bool,
    pub(super) sidebar_scroll: usize,
}

/// Self-contained background worker channel & in-flight job tracking (A1-b).
pub(super) struct BackgroundJobsState {
    pub(super) tx: std::sync::mpsc::Sender<(u64, BackgroundJobResult)>,
    pub(super) rx: std::sync::mpsc::Receiver<(u64, BackgroundJobResult)>,
    pub(super) active: Vec<(u64, String)>,
    pub(super) next_id: u64,
    /// `Some(job_id)` when the currently active tab is a placeholder loading in the background.
    pub(super) active_loading_job_id: Option<u64>,
    #[cfg(test)]
    pub(super) force_bg_open_in_tests: bool,
}

impl BackgroundJobsState {
    pub(super) fn new(
        tx: std::sync::mpsc::Sender<(u64, BackgroundJobResult)>,
        rx: std::sync::mpsc::Receiver<(u64, BackgroundJobResult)>,
    ) -> Self {
        Self {
            tx,
            rx,
            active: Vec::new(),
            next_id: 1,
            active_loading_job_id: None,
            #[cfg(test)]
            force_bg_open_in_tests: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum PendingDialog {
    Open,
    Save,
    SaveAs,
    Merge,
    CombineMultiple,
    CombineAddFiles,
    PickImagesForPdf,
    PickComparePdf,
    ExportPagesAsImagesDir,
    SplitSinglePagesDir,
    ExportMarkdown,
    ExportLatex,
    ExportDocx,
    ExportXlsx,
    ExportMdPdf,
    ExportMdDocx,
    ExportEpub,
    ExportMdEpub,
    #[allow(dead_code)]
    PickStampImage,
    ImportStampAssetPng,
    Split(String),
    ExtractSelectedPages(Vec<u16>),
    ImportBookmarksTxt,
    ExportBookmarksTxt,
    SaveBookmarkSampleTxt,
    SaveUserGuideTxt,
    AddFavoriteFile,
    NewMarkdownFile,
    NewLatexFile,
    ImportScrapeBook,
    ExportScrapeBook,
    ScrapeBatchPdfs,
    ExportScrapeXlsx,
}

/// On-demand secondary editor window for Markdown / LaTeX tabs (0 bytes when closed).
/// Strict drop order: `surface` drops before `window`.
pub(super) struct EditorPopoutWindow {
    pub(super) surface: Option<Surface<Rc<Window>, Rc<Window>>>,
    pub(super) window: Rc<Window>,
    pub(super) cursor_pos: (f64, f64),
    pub(super) hovered_action: Option<super::text_editor::EditorBarAction>,
    pub(super) hovered_scrollbar: bool,
    pub(super) shift_pressed: bool,
    pub(super) ctrl_pressed: bool,
    pub(super) cmd_or_ctrl_pressed: bool,
    pub(super) alt_pressed: bool,
}

pub struct PdfViewerApp<'a> {
    pub(super) engine: &'a PdfEngine,
    /// Open document tabs; inactive tabs hold zero rendered bitmaps.
    pub(super) tabs: Vec<DocumentTab<'a>>,
    pub(super) active_tab: usize,
    /// Active leftmost format drawer filter (`None` = All open files, `Some(kind)` = only tabs of that format).
    pub(super) tab_format_filter: Option<super::theme::DocKind>,
    /// First visible tab index when tabs overflow the horizontal tab strip.
    pub(super) tab_scroll_offset: usize,
    /// True when the `▾` All-Tabs overflow dropdown is open.
    pub(super) show_tab_list_popover: bool,
    /// Scroll offset (first visible row) inside the `▾` All-Tabs dropdown.
    pub(super) tab_list_scroll: usize,
    /// Right-click Tab Context Menu: `Some((target_tab_idx, screen_x, screen_y))`.
    pub(super) tab_context_menu: Option<(usize, i32, i32)>,
    /// Active tab state mirrored directly for fast, conflict-free access.
    pub(super) doc: Option<PdfDocument<'a>>,
    pub(super) markdown_doc: Option<crate::markdown::MarkdownDoc>,
    pub(super) md_source: Option<String>,
    pub(super) md_editor: Option<super::text_editor::TextEditorState>,
    pub(super) md_editor_mode: super::text_editor::MdEditorMode,
    pub(super) md_split_ratio: f32,
    pub(super) md_split_drag: bool,
    pub(super) md_split_last_click: Option<Instant>,
    pub(super) pending_open_editor_popout: bool,
    pub(super) editor_popout: Option<EditorPopoutWindow>,
    pub(super) md_doc_gen: u64,
    pub(super) md_layout: Option<super::markdown_view::MdLayoutCache>,
    pub(super) md_image_cache: MdDecodedImageCache,
    pub(super) md_search_matches: Vec<MdSearchMatch>,
    pub(super) md_active_hits: Vec<super::markdown_view::MdHitRect>,
    /// Separate Code & Preview font sizes + Line / Word / Paragraph spacing for Markdown & LaTeX.
    pub(super) md_code_font_px: f32,
    pub(super) md_preview_font_px: f32,
    pub(super) md_line_spacing: f32,
    pub(super) md_word_spacing_px: f32,
    pub(super) md_para_spacing_mult: f32,
    /// Phase 2 Distinct EPUB reader preferences & per-book annotations/bookmarks/UI state.
    pub(super) epub_prefs: EpubReaderPrefs,
    pub(super) epub_book_data: EpubBookData,
    pub(super) book_sidebar_tab: BookSidebarTab,
    pub(super) book_toc_collapsed: HashSet<usize>,
    pub(super) book_toc_search: Option<String>,
    pub(super) book_info_popover: bool,
    pub(super) show_aa_popover: bool,
    pub(super) epub_font_dropdown: super::font_dropdown::FontDropdownState,
    pub(super) aa_margins_submenu: bool,
    pub(super) epub_margin_slider_drag: Option<u8>,
    pub(super) epub_scrubber_drag: bool,
    pub(super) epub_sidebar_scrollbar_drag: bool,
    pub(super) epub_cover_thumb: Option<(String, u32, u32, Vec<u32>)>,
    pub(super) epub_word_rects: Vec<EpubWordHit>,
    pub(super) epub_selection_drag: Option<((usize, usize), (usize, usize))>,
    pub(super) epub_selection_pill_rect: Option<(i32, i32, u32, u32)>,
    /// Active `.cbz` comic archive and strictly bounded LRU pixel caches (A1-b).
    pub(super) comic: ComicReaderState,
    pub(super) file_path: PathBuf,
    pub(super) view: TabViewportState,
    pub(super) outline: TabBookmarksState,
    pub(super) history: TabHistoryState,
    /// True while the MicroPDF window is focused (auto-reload mtime polling runs only while focused).
    pub(super) window_focused: bool,
    /// Timestamp of the last 1s file mtime poll.
    pub(super) last_mtime_poll: Instant,
    /// Set by the first `U` press on a signed document; a second press confirms.
    pub(super) flatten_confirm_at: Option<Instant>,
    pub(super) cached_page: Option<CachedPageBitmap>,
    /// Second page bitmap used ONLY in `ViewMode::TwoPageSpread` (`4` key).
    pub(super) cached_second_page: Option<CachedPageBitmap>,
    /// Visible pages + 1 above/below cache used ONLY in `ViewMode::ContinuousScroll` (`5` key).
    pub(super) continuous_page_cache: HashMap<u16, CachedPageBitmap>,
    /// Screen draw rectangles `(page_index, (draw_x, draw_y, bmp_w, bmp_h))` for visible pages in `ContinuousScroll`.
    pub(super) continuous_draw_rects: Vec<(u16, (i32, i32, u32, u32))>,
    /// Signed screen draw rectangle `(draw_x, draw_y, bmp_w, bmp_h)` for the primary page.
    pub(super) page_draw_rect: (i32, i32, u32, u32),
    /// Signed screen draw rectangle `(draw_x, draw_y, bmp_w, bmp_h)` for the right page in `TwoPageSpread`.
    pub(super) second_page_draw_rect: Option<(i32, i32, u32, u32)>,
    /// Current mouse cursor coordinates in window physical pixels.
    pub(super) cursor_pos: (f64, f64),
    /// Active left-click drag state in Page View: `Some((start_x, start_y))`.
    pub(super) drag_start: Option<(f64, f64)>,
    /// LRU 512x512 tile cache used when a page's zoomed size exceeds 2x the viewport size (capped at 16 MB).
    pub(super) tile_cache: HashMap<TileKey, TileEntry>,
    pub(super) tile_lru_tick: u64,
    /// Currently hovered link target on the page (triggers `CursorIcon::Pointer` hand cursor).
    pub(super) hovered_link: Option<ResolvedLinkTarget>,
    /// Currently hovered fillable form widget `(page_idx, pdf_bounds)` in `MouseMode::Select`.
    pub(super) hovered_form_field: Option<(u16, PdfRect)>,
    /// Cached character boxes `(page_index, chars)` for the current page only (freed on page change).
    pub(super) cached_char_boxes: Option<(u16, Vec<PageCharBox>)>,
    /// Currently selected text string and its page/line highlight rectangles in `MouseMode::Select`.
    pub(super) selected_text: String,
    pub(super) selected_text_page: Option<u16>,
    pub(super) selected_text_rects: Vec<PdfRect>,
    /// Tracks the last click `(page_idx, sx, sy, timestamp)` in `MouseMode::Select` to detect double-clicks.
    pub(super) last_select_click: Option<(u16, f64, f64, Instant)>,
    /// Last 10 recently opened/saved PDF file paths (shown in `File -> Recent` and persisted in `micropdf.ini`).
    pub(super) recent_files: Vec<PathBuf>,
    /// Compact 50-entry LRU remembering `(page_index, zoom_level)` per previously read PDF path.
    pub(super) last_positions: Vec<LastPositionEntry>,
    /// Saved session tabs loaded from `micropdf.ini` when starting with no file argument.
    pub(super) pending_restore_tabs: Vec<SavedSessionTab>,
    pub(super) pending_restore_active_tab: usize,
    /// Optional custom path override for `micropdf.ini` (used by unit tests).
    pub(super) custom_session_ini_path: Option<PathBuf>,
    /// When true, `micropdf.ini` is written using `config_crypto` authenticated encryption.
    pub(super) encrypt_config: bool,
    /// User's hierarchical Favorites Library (persisted in `micropdf.ini`).
    pub(super) favorites: crate::favorites::FavoritesTree,
    /// Open Favorites Library modal (0 KB RAM when closed).
    pub(super) favorites_modal: Option<super::favorites_modal::FavoritesModal>,
    /// Local loopback listener `(TcpListener, token, lock_file_path)` for single-instance tab forwarding.
    pub(super) single_instance_listener: Option<(std::net::TcpListener, String, PathBuf)>,
    /// Accepted single-instance connections whose request line has not fully arrived yet.
    pub(super) pending_ipc: Vec<PendingIpcConnection>,
    /// Verified forwarded PDF paths waiting until any blocking modal closes before switching tabs.
    pub(super) queued_ipc_paths: VecDeque<PathBuf>,
    /// Flattened one-page copy of the form page being tiled (see `ensure_tile_rendered`).
    pub(super) tile_form_copy: Option<(u16, PdfDocument<'a>)>,
    /// Paged print job sent one page per frame (Windows GDI; a fake printer in tests).
    pub(super) print_job: Option<ActivePrintJob<'a>>,
    /// `lp` submission running in the background (macOS/Linux).
    pub(super) lp_job: Option<ActiveLpJob>,
    /// The `lp` program to run; replaced by a fake in tests.
    pub(super) lp_program: std::ffi::OsString,
    /// Renames a finished save's temp file over its target. `std::fs::rename` except in tests,
    /// which substitute file-system behaviour (e.g. refusing to replace a file that is open).
    pub(super) rename_for_save: fn(&std::path::Path, &std::path::Path) -> std::io::Result<()>,
    /// Top Menu Bar open dropdown state (`[ File ] [ View ] [ Edit ] [ Page ] [ Tools ] [ Help ]`).
    pub(super) open_menu: Option<MenuCategory>,
    /// Active Mouse Mode (`Select`, `Highlight`, `Measure`, `Redact`, `Crop`, `StampImage`).
    pub(super) mouse_mode: MouseMode,
    /// Active unit & last completed measurement for `MouseMode::Measure`.
    pub(super) measure_unit: MeasureUnit,
    pub(super) last_measurement: Option<MeasurementResult>,
    /// Decoded RGBA image waiting to be stamped on the next page click/drag (`P` key).
    pub(super) pending_stamp_image: Option<StampImageBuffer>,
    /// Zero-RAM CPU-rendered Reading Filter (6 eye-care palettes).
    pub(super) reading_filter: ReadingFilter,
    /// True when the bottom-bar Reading Mode picker popover is open.
    pub(super) show_reading_mode_popover: bool,
    /// True when the bottom-bar Scroll Mode picker popover is open.
    pub(super) show_scroll_mode_popover: bool,
    /// Active text search & find-bar state (A1-b).
    pub(super) search: SearchState,
    /// Active Side-by-Side Compare Mode state (0 bytes when closed).
    pub(super) compare_mode: Option<CompareModeState<'a>>,
    /// Active Page Deskew control bar state (0 bytes when closed).
    pub(super) deskew_bar: Option<DeskewBarState>,
    /// Incremental PDF optimization job driven one `step()` per event-loop iteration (`Esc` cancels).
    pub(super) optimize_job: Option<ActiveOptimizeJob>,
    /// Active Batch Optimize Folder modal & incremental runner (0 bytes when closed).
    pub(super) batch_optimize: Option<BatchOptimizeModal>,
    /// Active Tier 2 Direct Page-Object Editor state (0 bytes when not in EditObject mode).
    pub(super) object_editor: Option<ObjectEditorState>,
    /// Pending image path chosen for `Edit -> Insert Image onto Page...` (0 bytes when idle).
    pub(super) pending_insert_image_path: Option<PathBuf>,
    /// In-memory copied page object for Ctrl+C / Ctrl+V / Ctrl+D in `EditObject` mode.
    pub(super) object_clipboard: Option<crate::page_edit::CopiedPageObject>,
    /// When true, prefers incremental saves (fast & preserves digital signatures).
    pub(super) save_incremental: bool,
    /// Thumbnail Grid View state & bounded thumbnail cache (A1-b).
    pub(super) grid: GridState,
    /// Left Bookmark Sidebar (`B` to toggle).
    pub(super) show_bookmarks: bool,
    /// Debounce timer & accumulator for MouseWheel page turning.
    pub(super) last_wheel_turn: Option<Instant>,
    pub(super) wheel_accum_y: f64,
    /// Active page-turn animation for Magazine / Book mode.
    pub(super) page_turn_anim: Option<PageTurnAnim>,
    /// User-configurable Magazine / Book page-turn animation duration in ms (`0..=3000`, default `450`).
    pub(super) page_turn_anim_ms: u64,
    pub(super) shift_pressed: bool,
    pub(super) cmd_or_ctrl_pressed: bool,
    pub(super) ctrl_pressed: bool,
    pub(super) alt_pressed: bool,
    pub(super) input_mode: InputMode,
    pub(super) pending_dialog: Option<PendingDialog>,
    pub(super) show_help_overlay: bool,
    pub(super) show_bookmark_format_overlay: bool,
    pub(super) show_about_overlay: bool,
    pub(super) show_customize_toolbar: bool,
    /// Bright Light default UI theme with Dark Mode toggle.
    pub(super) ui_theme_mode: UiThemeMode,
    /// Visual skin mode (`Distinct` default vs `Classic`).
    pub(super) ui_skin: UiSkin,
    /// User-adjustable UI interface scale multiplier (`0.80..=1.60`, persisted in `micropdf.ini`).
    pub(super) ui_scale: f32,
    pub(super) ui_font_scale: f32,
    pub(super) menubar_height_scale: f32,
    /// Inline icon toolbar beside the menus on the unified top bar (`View -> Show Toolbar`).
    pub(super) show_toolbar: bool,
    /// Per-button customization persisted in `micropdf.ini`.
    pub(super) toolbar_config: ToolbarConfig,
    /// Saved reusable Header/Footer style profiles persisted in `micropdf.ini`.
    pub(super) hf_profiles: Vec<HeaderFooterProfile>,
    /// Most recently edited Header/Footer settings so reopening the dialog lets you tweak & update cleanly.
    pub(super) last_hf_profile: HeaderFooterProfile,
    /// Active annotation color swatch (Highlight, Underline, Strikethrough, Note, Pen, TextBox, Shapes).
    pub(super) annotation_color: AnnotationColor,
    pub(super) annotation_stroke_width: f32,
    /// Live freehand pen stroke points in window physical pixels while dragging `MouseMode::InkPen`.
    pub(super) ink_stroke_screen_pts: Vec<(f32, f32)>,
    /// Floating multi-line sticky-note reader popover with Edit & Delete controls.
    pub(super) active_note_popover: Option<ActiveNotePopover>,
    /// Floating right-click annotation inspector menu (Edit Text / Color / Delete).
    pub(super) annot_context_menu: Option<AnnotationContextMenuState>,
    /// Active drag-to-move state when repositioning an existing Sticky Note or Text Box.
    pub(super) dragging_annotation: Option<DraggingAnnotation>,
    /// Active Print Preview modal state (0 bytes when closed).
    pub(super) print_preview: Option<PrintPreviewState>,
    /// Ephemeral in-memory PDF built on demand when printing a Markdown/LaTeX/Word document (0 bytes when idle).
    pub(super) print_temp_doc: Option<PdfDocument<'a>>,
    /// When true, Markdown/LaTeX/Word preview renders discrete paginated paper sheets with page breaks & footers.
    pub(super) md_paginated_view: bool,
    /// Active Manual Duplex Pass 2 wait modal state (0 bytes when closed).
    pub(super) manual_duplex_wait: Option<ManualDuplexWaitState>,
    /// Active Interactive Combine PDFs modal state (0 bytes when closed).
    pub(super) combine_modal: Option<CombineModalState>,
    /// Active visual Header & Footer modal state (0 bytes when closed).
    pub(super) header_footer_modal: Option<HeaderFooterModalState>,
    /// Active visual Page Numbering modal state (0 bytes when closed).
    pub(super) page_number_modal: Option<PageNumberModalState>,
    /// Active `Create PDF from Images` modal state (0 bytes when closed).
    pub(super) create_pdf_images_modal: Option<CreatePdfImagesModalState>,
    /// Active `Export Pages as Images` modal state (0 bytes when closed).
    pub(super) export_images_modal: Option<ExportImagesModalState>,
    /// Active `Export PDF to Excel (.xlsx)` options modal state (0 bytes when closed).
    pub(super) excel_export_modal: Option<ExcelExportModalState>,
    pub(super) markdown_export_modal: Option<super::markdown_export_modal::MarkdownExportModalState>,
    /// Remembers last chosen Hybrid Lattice/Stream Excel export options for the session.
    pub(super) excel_export_opts: crate::export::ExcelExportOptions,
    /// Active `Split to Single-Page PDFs` modal state (0 bytes when closed).
    pub(super) split_pages_modal: Option<SplitPagesModalState>,
    /// Active Portable Sidecar OCR modal state (0 bytes when closed).
    pub(super) ocr_modal: Option<OcrModalState>,
    /// Active background streaming OCR job (0 bytes when idle).
    pub(super) ocr_job: Option<OcrJobState>,
    /// Active Detailed Watermark modal with live preview (0 bytes when closed).
    pub(super) watermark_modal: Option<WatermarkModalState>,
    /// Active Portable Stamp & Signature Manager modal (0 bytes when closed).
    pub(super) stamp_manager_modal: Option<StampManagerModalState>,
    /// Active `Document Properties & Privacy` modal state (0 bytes when closed).
    pub(super) doc_props_modal: Option<DocPropsModalState>,
    /// Active `Unsaved Changes` confirmation dialog (0 bytes when closed).
    pub(super) unsaved_changes_modal: Option<UnsavedChangesModalState>,
    /// Active built-in Step-by-Step User Guide modal (`Help -> User Guide (How to Use)`).
    pub(super) user_guide_modal: Option<UserGuideState>,
    /// Set true once exit has been confirmed through the unsaved-changes guard.
    pub(super) pending_app_exit: bool,
    /// Set true when the user explicitly clicked Discard on the Exit modal so `about_to_wait` does not re-prompt.
    pub(super) confirmed_discard_exit: bool,
    /// Number of in-flight background PDF save jobs; exit/tab-close waits until this reaches 0.
    pub(super) pending_save_jobs: usize,
    /// Active background save jobs `(tab_id, saved_generation, save_path)` used to serialize
    /// overlapping saves to the same destination and avoid prompting for already-saving generations.
    pub(super) in_flight_saves: Vec<(u64, u64, std::path::PathBuf)>,
    /// Deferred tab/app close action waiting for background save jobs to finish cleanly.
    pub(super) pending_close_after_save: Option<super::doc_props_modal::PendingCloseAction>,
    /// Cached extracted blocks for `ViewMode::TextView` (0 bytes when not in Text View).
    pub(super) cached_text_view: Option<CachedTextViewPage>,
    /// Reading font size in logical pixels for `ViewMode::TextView`.
    pub(super) text_view_font_size: f32,
    /// Last computed vertical max scroll in pixels for `ViewMode::TextView` (used by scrollbar & wheel).
    pub(super) text_view_max_scroll: f32,
    /// Unified hovered UI widget to coalesce redraws and show crisp hover feedback.
    pub(super) hovered_widget: Option<UiHit>,
    /// True while dragging the right-edge overlay vertical scrollbar.
    pub(super) scrollbar_drag: bool,
    /// True while dragging the bottom-edge overlay horizontal scrollbar.
    pub(super) hscrollbar_drag: bool,
    /// Active drag anchor `(x, y)` while panning the page with `MouseMode::Hand`.
    pub(super) hand_pan_drag_last: Option<(f64, f64)>,
    /// True when `F11` fullscreen (or `F5` presentation) is active with menu/tab/status bars hidden.
    pub(super) is_fullscreen: bool,
    /// True when `F5` presentation mode is active (fullscreen, one page fit to screen, black background).
    pub(super) is_presentation: bool,
    /// Saved `(view_mode, scroll_mode, zoom_level, pan_x, scroll_y)` restored when exiting `F5` presentation mode.
    pub(super) pre_presentation_state: Option<(ViewMode, ScrollMode, f32, f32, f32)>,
    pub(super) status_notice: Option<String>,
    /// Bounded session log of timestamped status notifications (max 50 entries).
    pub(super) notifications: VecDeque<NotificationEntry>,
    /// Last notice message recorded into `notifications` so duplicates are not double-logged.
    pub(super) last_recorded_notice: Option<String>,
    /// True when the bottom-left Session Notification Board popover is open.
    pub(super) show_notifications: bool,
    /// Reusable pixel buffer so page turns never reallocate when `cached_page` is invalidated.
    pub(super) spare_pixel_buf: Vec<u32>,
    // --- Pinned Today Tab, Encrypted Vault & Dual Landing Page (A1 sub-states) ---
    pub(super) landing_page_mode: LandingPageMode,
    pub(super) startup_view: StartupView,
    pub(super) start_hub_hero_size: StartHubHeroSize,
    pub(super) start_hub_valign: StartHubVAlign,
    pub(super) show_bottom_bar_in_home_and_quran: bool,
    pub(super) last_titlebar_click: Option<std::time::Instant>,
    pub(super) showing_today_tab: bool,
    pub(super) showing_quran_tab: bool,
    pub(super) showing_landing_tab: bool,
    pub(super) vault_unlock_target_quran: bool,
    pub(super) app_menu_open: bool,
    pub(super) app_menu_category: super::docubench_chrome::DocubenchAppCategory,
    pub(super) show_ui_scale_popover: bool,
    pub(super) ui_scale_skin_dropdown_open: bool,
    pub(super) show_preferences_modal: bool,
    pub(super) prefs_skin_dropdown_open: bool,
    pub(super) prefs_startup_dropdown_open: bool,
    pub(super) prefs_scale_dropdown_open: bool,
    pub(super) prefs_menubar_dropdown_open: bool,
    pub(super) screen_capture: Option<super::screen_capture::ScreenCaptureState>,
    pub(super) pdf_mode: PdfWorkspaceMode,
    pub(super) active_row2_popover: Option<super::docubench_row2::Row2Popover>,
    pub(super) left_sidebar_panel: super::left_rail::LeftSidebarPanel,
    pub(super) left_thumbs_scroll: f32,
    pub(super) left_layers_cache: Option<super::left_rail::LeftLayersPanelState>,
    pub(super) left_annots_cache: Option<super::left_rail::LeftAnnotsPanelState>,
    pub(super) left_search_scroll: usize,
    pub(super) inspector_panel: super::inspector::InspectorPanel,
    pub(super) inspector_scroll_y: f32,
    pub(super) vault: VaultState,
    pub(super) today: TodayScreenState,
    pub(super) quran: QuranScreenState,
    pub(super) command_palette: Option<super::command_palette::CommandPaletteState>,
    pub(super) epub_finish_rating: u8,
    pub(super) epub_finish_saved_key: Option<PathBuf>,
    pub(super) ipc_wake_rx: Option<std::sync::mpsc::Receiver<PathBuf>>,
    pub(super) ipc_lock_cleanup: Option<(u16, String, PathBuf)>,
    pub(super) event_loop_proxy: Option<winit::event_loop::EventLoopProxy<super::a11y::AppUserEvent>>,
    pub(super) bg_jobs: BackgroundJobsState,
    pub(super) next_tab_id: u64,
    pub(super) session_dirty_at: Option<Instant>,
    pub(super) config_fallback_notice_shown: bool,
    pub(super) crash_recovery_enabled: bool,
    pub(super) recovery_dir: PathBuf,
    pub(super) recovery_session_id: String,
    pub(super) pending_recovery: Vec<crate::recovery::RecoveryEntry>,
    /// Queued encrypted PDF crash-recovery entry waiting for user password entry.
    pub(super) pending_encrypted_recovery: Option<crate::recovery::RecoveryEntry>,
    pub(super) last_recovery_autosave: Instant,
    pub(super) last_window_title: std::cell::RefCell<String>,
    pub(super) last_hover_probe_pos: (f64, f64),
    pub(super) a11y_active: bool,
    pub(super) a11y_focused_node: Option<accesskit::NodeId>,
    /// Fingerprint of the last pushed AccessKit tree to avoid redundant per-frame rebuilds & PDFium text extraction.
    pub(super) a11y_last_fingerprint: u64,
    /// Declared in strict drop order: `a11y_adapter` and `surface` drop before `context` and `window`.
    pub(super) a11y_adapter: Option<accesskit_winit::Adapter>,
    pub(super) surface: Option<Surface<Rc<Window>, Rc<Window>>>,
    pub(super) context: Option<SoftContext<Rc<Window>>>,
    pub(super) window: Option<Rc<Window>>,
}


impl<'a> PdfViewerApp<'a> {
    pub(super) fn ui_theme(&self) -> UiTheme {
        self.ui_theme_mode
            .theme_for(self.ui_skin, self.active_doc_kind())
    }

    pub(super) fn toggle_ui_theme_mode(&mut self) {
        self.ui_theme_mode = self.ui_theme_mode.toggle();
        self.reading_filter = match self.ui_theme_mode {
            UiThemeMode::Dark => ReadingFilter::NightAmber,
            UiThemeMode::Light => ReadingFilter::PaperEInk,
        };
        self.invalidate_page_caches();
        self.save_session_to_ini();
        self.status_notice = Some(format!(
            "UI Theme: {} • Reading Mode: {}",
            self.ui_theme_mode.label(),
            self.reading_filter.label()
        ));
    }

    pub(super) fn set_ui_skin(&mut self, skin: UiSkin) {
        self.ui_skin = skin;
        self.open_menu = None;
        self.app_menu_open = false;
        self.active_row2_popover = None;
        self.show_ui_scale_popover = false;
        self.ui_scale_skin_dropdown_open = false;
        if !skin.is_docubench() {
            self.showing_quran_tab = false;
            self.close_inspector_panel();
        } else {
            self.ensure_no_legacy_optimize_in_docubench();
        }
        self.sync_epub_tab_resources();
        self.invalidate_page_caches();
        self.save_session_to_ini();
        self.status_notice = Some(format!("UI Skin: {}", skin.label()));
        self.update_title_bar();
        self.request_redraw();
    }

    pub(super) fn active_doc_kind(&self) -> DocKind {
        let by_path = DocKind::from_path(&self.file_path);
        if self.comic.doc.is_some() && by_path == DocKind::Pdf {
            DocKind::Comic
        } else if self.markdown_doc.is_some() && by_path == DocKind::Pdf {
            DocKind::Markdown
        } else {
            by_path
        }
    }

    pub(super) fn tab_doc_kind(&self, tab_idx: usize) -> DocKind {
        if tab_idx == self.active_tab {
            self.active_doc_kind()
        } else if let Some(slot) = self.tabs.get(tab_idx) {
            let by_path = DocKind::from_path(&slot.file_path);
            if slot.comic_doc.is_some() && by_path == DocKind::Pdf {
                DocKind::Comic
            } else if slot.markdown_doc.is_some() && by_path == DocKind::Pdf {
                DocKind::Markdown
            } else {
                by_path
            }
        } else {
            DocKind::Pdf
        }
    }

    /// Effective UI scale combining OS display HiDPI `window_sf` with user's `ui_scale` preference.
    pub(super) fn effective_scale_factor(&self, window_sf: f64) -> f64 {
        (window_sf * (self.ui_scale as f64)).clamp(0.75, 4.0)
    }

    pub(super) fn adjust_ui_scale(&mut self, delta: f32) {
        let next = ((self.ui_scale + delta) * 20.0).round() / 20.0;
        self.set_ui_scale(next);
    }

    pub(super) fn set_ui_scale(&mut self, scale: f32) {
        self.ui_scale = scale.clamp(MIN_UI_SCALE, MAX_UI_SCALE);
        self.status_notice = Some(format!("UI Scale: {}%", (self.ui_scale * 100.0).round() as i32));
        self.save_session_to_ini();
        self.update_title_bar();
        self.request_redraw();
    }

    pub(super) fn reset_ui_scale(&mut self) {
        self.ui_scale = 1.0;
        self.status_notice = Some("UI Scale reset to 100%".to_string());
        self.save_session_to_ini();
        self.update_title_bar();
        self.request_redraw();
    }

    pub(super) fn adjust_ui_font_scale(&mut self, delta: f32) {
        let next = ((self.ui_font_scale + delta) * 20.0).round() / 20.0;
        self.set_ui_font_scale(next);
    }

    pub(super) fn set_ui_font_scale(&mut self, scale: f32) {
        self.ui_font_scale = scale.clamp(MIN_UI_FONT_SCALE, MAX_UI_FONT_SCALE);
        super::ui_draw::set_ui_font_scale(self.ui_font_scale);
        self.status_notice = Some(format!(
            "UI Font Size: {}%",
            (self.ui_font_scale * 100.0).round() as i32
        ));
        self.save_session_to_ini();
        self.request_redraw();
    }

    pub(super) fn reset_ui_font_scale(&mut self) {
        self.ui_font_scale = 1.0;
        super::ui_draw::set_ui_font_scale(1.0);
        self.status_notice = Some("UI Font Size reset to 100%".to_string());
        self.save_session_to_ini();
        self.request_redraw();
    }

    pub(super) fn adjust_menubar_height_scale(&mut self, delta: f32) {
        let next = ((self.menubar_height_scale + delta) * 20.0).round() / 20.0;
        self.set_menubar_height_scale(next);
    }

    pub(super) fn set_menubar_height_scale(&mut self, scale: f32) {
        self.menubar_height_scale = scale.clamp(MIN_MENUBAR_HEIGHT_SCALE, MAX_MENUBAR_HEIGHT_SCALE);
        self.status_notice = Some(format!(
            "Menubar Height: {}%",
            (self.menubar_height_scale * 100.0).round() as i32
        ));
        self.save_session_to_ini();
        self.request_redraw();
    }

    pub(super) fn reset_menubar_height_scale(&mut self) {
        self.menubar_height_scale = 1.0;
        self.status_notice = Some("Menubar Height reset to 100%".to_string());
        self.save_session_to_ini();
        self.request_redraw();
    }

    /// Effective scroll mode (supports legacy `ViewMode::ContinuousScroll` seamlessly).
    pub(super) fn effective_scroll_mode(&self) -> ScrollMode {
        if self.view.view_mode == ViewMode::ContinuousScroll {
            ScrollMode::ContinuousVertical
        } else {
            self.view.scroll_mode
        }
    }

    /// Effective page layout/fit mode (`FitPage`, `FitWidth`, `FitTextWidth`, `TwoPageSpread`).
    pub(super) fn effective_layout_mode(&self) -> ViewMode {
        if self.view.view_mode == ViewMode::ContinuousScroll {
            ViewMode::FitWidth
        } else {
            self.view.view_mode
        }
    }

    /// True when rendering continuous vertical or continuous horizontal scrolling page flow.
    pub(super) fn is_continuous_scroll(&self) -> bool {
        self.view.view_mode.is_page_view()
            && matches!(
                self.effective_scroll_mode(),
                ScrollMode::ContinuousVertical | ScrollMode::ContinuousHorizontal
            )
    }

    pub(super) fn set_scroll_mode(&mut self, mode: ScrollMode) {
        self.show_scroll_mode_popover = false;
        if self.view.view_mode == ViewMode::ContinuousScroll {
            self.view.view_mode = ViewMode::FitWidth;
            self.view.last_page_view_mode = ViewMode::FitWidth;
        }
        if !self.view.view_mode.is_page_view() {
            self.view.view_mode = self.view.last_page_view_mode;
            self.grid.thumbnail_cache.clear();
            self.cached_text_view = None;
        }
        self.view.scroll_mode = mode;
        self.view.scroll_y = 0.0;
        self.view.scroll_x = 0.0;
        self.view.pan_x = 0.0;
        self.page_turn_anim = None;
        self.invalidate_page_caches();
        self.status_notice = Some(format!("Scroll Mode: {}", mode.status_label()));
        self.save_session_to_ini();
        self.request_redraw();
    }

    pub(super) fn set_page_turn_anim_ms(&mut self, ms: u64) {
        let clamped = ms.min(3000);
        self.page_turn_anim_ms = clamped;
        self.page_turn_anim = None;
        self.status_notice = Some(if clamped == 0 {
            "Magazine Page-Turn Animation: Off (0 ms)".to_string()
        } else {
            format!("Magazine Page-Turn Speed: {clamped} ms")
        });
        self.save_session_to_ini();
        self.request_redraw();
    }

    pub(super) fn trigger_page_turn_anim(&mut self, direction: i8) {
        if self.effective_scroll_mode() == ScrollMode::MagazineBook && self.page_turn_anim_ms > 0 {
            self.page_turn_anim = Some(PageTurnAnim {
                started_at: Instant::now(),
                duration_ms: self.page_turn_anim_ms,
                direction,
                from_scroll_y: None,
                prev_spread: None,
                prev_rect: None,
            });
        }
    }

    pub(super) fn trigger_spread_curl(
        &mut self,
        direction: i8,
        rect: (i32, i32, u32, u32),
        pixels: Vec<u32>,
    ) {
        let dur = if self.page_turn_anim_ms == 0 {
            0
        } else {
            self.page_turn_anim_ms.clamp(180, 1400)
        };
        if dur == 0 || pixels.is_empty() || rect.2 < 8 || rect.3 < 8 {
            return;
        }
        self.page_turn_anim = Some(PageTurnAnim {
            started_at: Instant::now(),
            duration_ms: dur,
            direction,
            from_scroll_y: None,
            prev_spread: Some((rect.2, rect.3, pixels)),
            prev_rect: Some(rect),
        });
    }

    pub(super) fn trigger_epub_page_curl(&mut self, direction: i8, from_scroll_y: f32) {
        if !self.epub_prefs.page_curl_anim {
            return;
        }
        let dur = if self.page_turn_anim_ms == 0 {
            420
        } else {
            self.page_turn_anim_ms.clamp(220, 1200)
        };
        self.page_turn_anim = Some(PageTurnAnim {
            started_at: Instant::now(),
            duration_ms: dur,
            direction,
            from_scroll_y: Some(from_scroll_y),
            prev_spread: None,
            prev_rect: None,
        });
    }

    /// Returns linear `(t, direction)` in `0.0..1.0` while active, or `None` once finished.
    pub(super) fn page_turn_anim_linear(&mut self) -> Option<(f32, i8)> {
        let anim = self.page_turn_anim.as_ref()?;
        let elapsed_ms = anim.started_at.elapsed().as_secs_f32() * 1000.0;
        let t = (elapsed_ms / anim.duration_ms.max(1) as f32).clamp(0.0, 1.0);
        if t >= 1.0 {
            self.page_turn_anim = None;
            None
        } else {
            Some((t, anim.direction))
        }
    }

    pub(super) fn active_search_match_count(&self) -> usize {
        if self.is_markdown_tab() {
            self.md_search_matches.len()
        } else {
            self.search.matches.len()
        }
    }

    pub(super) fn set_reading_filter(&mut self, filter: ReadingFilter) {
        self.reading_filter = filter;
        self.show_reading_mode_popover = false;
        if let Some(ref mut cmp) = self.compare_mode {
            cmp.invalidate_caches();
        }
        self.status_notice = Some(format!("Reading Mode: {}", filter.picker_title()));
        self.save_session_to_ini();
        self.request_redraw();
    }

    pub fn new(engine: &'a PdfEngine, initial_path: Option<PathBuf>) -> Result<Self> {
        // Print temp files left behind by a previous run that was killed mid-print.
        crate::print::remove_stale_print_temp_files(&std::env::temp_dir());
        let (bg_job_tx, bg_job_rx) = std::sync::mpsc::channel();
        let mut app = Self {
            engine,
            tabs: Vec::new(),
            active_tab: 0,
            tab_format_filter: None,
            tab_scroll_offset: 0,
            show_tab_list_popover: false,
            tab_list_scroll: 0,
            tab_context_menu: None,
            doc: None,
            markdown_doc: None,
            md_source: None,
            md_editor: None,
            md_editor_mode: super::text_editor::MdEditorMode::Preview,
            md_split_ratio: 0.50,
            md_split_drag: false,
            md_split_last_click: None,
            pending_open_editor_popout: false,
            editor_popout: None,
            md_doc_gen: 0,
            md_layout: None,
            md_image_cache: MdDecodedImageCache::default(),
            md_search_matches: Vec::new(),
            md_active_hits: Vec::new(),
            md_code_font_px: 13.5,
            md_preview_font_px: 14.5,
            md_line_spacing: 1.56,
            md_word_spacing_px: 0.0,
            md_para_spacing_mult: 1.0,
            epub_prefs: EpubReaderPrefs::default(),
            epub_book_data: EpubBookData::default(),
            book_sidebar_tab: BookSidebarTab::Contents,
            book_toc_collapsed: HashSet::new(),
            book_toc_search: None,
            book_info_popover: false,
            show_aa_popover: false,
            epub_font_dropdown: super::font_dropdown::FontDropdownState::default(),
            aa_margins_submenu: false,
            epub_margin_slider_drag: None,
            epub_scrubber_drag: false,
            epub_sidebar_scrollbar_drag: false,
            epub_cover_thumb: None,
            epub_word_rects: Vec::new(),
            epub_selection_drag: None,
            epub_selection_pill_rect: None,
            comic: ComicReaderState::default(),
            file_path: initial_path.clone().unwrap_or_default(),
            view: TabViewportState::default(),
            outline: TabBookmarksState::default(),
            history: TabHistoryState {
                undo_stack: VecDeque::with_capacity(MAX_UNDO_STATES),
                redo_stack: VecDeque::with_capacity(MAX_UNDO_STATES),
                ..TabHistoryState::default()
            },
            window_focused: true,
            last_mtime_poll: Instant::now(),
            flatten_confirm_at: None,
            cached_page: None,
            cached_second_page: None,
            continuous_page_cache: HashMap::new(),
            continuous_draw_rects: Vec::new(),
            page_draw_rect: (0, 0, 0, 0),
            second_page_draw_rect: None,
            cursor_pos: (0.0, 0.0),
            drag_start: None,
            page_turn_anim: None,
            page_turn_anim_ms: 450,
            tile_cache: HashMap::new(),
            tile_lru_tick: 0,
            hovered_link: None,
            hovered_form_field: None,
            cached_char_boxes: None,
            selected_text: String::new(),
            selected_text_page: None,
            selected_text_rects: Vec::new(),
            last_select_click: None,
            recent_files: Vec::new(),
            last_positions: Vec::new(),
            pending_restore_tabs: Vec::new(),
            pending_restore_active_tab: 0,
            custom_session_ini_path: None,
            encrypt_config: true,
            favorites: crate::favorites::FavoritesTree::default(),
            favorites_modal: None,
            single_instance_listener: None,
            pending_ipc: Vec::new(),
            queued_ipc_paths: VecDeque::new(),
            tile_form_copy: None,
            print_job: None,
            lp_job: None,
            lp_program: "lp".into(),
            rename_for_save: |from, to| std::fs::rename(from, to),
            open_menu: None,
            mouse_mode: MouseMode::Select,
            measure_unit: MeasureUnit::Mm,
            last_measurement: None,
            pending_stamp_image: None,
            reading_filter: ReadingFilter::Normal,
            show_reading_mode_popover: false,
            show_scroll_mode_popover: false,
            search: SearchState::default(),
            compare_mode: None,
            deskew_bar: None,
            optimize_job: None,
            batch_optimize: None,
            object_editor: None,
            pending_insert_image_path: None,
            object_clipboard: None,
            save_incremental: false,
            grid: GridState::default(),
            show_bookmarks: false,
            last_wheel_turn: None,
            wheel_accum_y: 0.0,
            shift_pressed: false,
            cmd_or_ctrl_pressed: false,
            ctrl_pressed: false,
            alt_pressed: false,
            input_mode: InputMode::Normal,
            pending_dialog: None,
            show_help_overlay: false,
            show_bookmark_format_overlay: false,
            show_about_overlay: false,
            show_customize_toolbar: false,
            ui_theme_mode: UiThemeMode::Light,
            ui_skin: UiSkin::Docubench,
            ui_scale: 1.0,
            ui_font_scale: 1.0,
            menubar_height_scale: 1.0,
            show_toolbar: true,
            toolbar_config: ToolbarConfig::default(),
            hf_profiles: Vec::new(),
            last_hf_profile: HeaderFooterProfile::default(),
            annotation_color: AnnotationColor::Yellow,
            annotation_stroke_width: 2.0,
            ink_stroke_screen_pts: Vec::new(),
            active_note_popover: None,
            annot_context_menu: None,
            dragging_annotation: None,
            print_preview: None,
            print_temp_doc: None,
            md_paginated_view: false,
            manual_duplex_wait: None,
            combine_modal: None,
            header_footer_modal: None,
            page_number_modal: None,
            create_pdf_images_modal: None,
            export_images_modal: None,
            excel_export_modal: None,
            markdown_export_modal: None,
            excel_export_opts: crate::export::ExcelExportOptions::default(),
            split_pages_modal: None,
            ocr_modal: None,
            ocr_job: None,
            watermark_modal: None,
            stamp_manager_modal: None,
            doc_props_modal: None,
            unsaved_changes_modal: None,
            user_guide_modal: None,
            pending_app_exit: false,
            confirmed_discard_exit: false,
            pending_save_jobs: 0,
            in_flight_saves: Vec::new(),
            pending_close_after_save: None,
            cached_text_view: None,
            text_view_font_size: 14.5,
            text_view_max_scroll: 0.0,
            hovered_widget: None,
            scrollbar_drag: false,
            hscrollbar_drag: false,
            hand_pan_drag_last: None,
            is_fullscreen: false,
            is_presentation: false,
            pre_presentation_state: None,
            status_notice: None,
            notifications: VecDeque::with_capacity(50),
            last_recorded_notice: None,
            show_notifications: false,
            spare_pixel_buf: Vec::new(),
            landing_page_mode: LandingPageMode::Classic,
            startup_view: StartupView::StartHub,
            start_hub_hero_size: StartHubHeroSize::Tall,
            start_hub_valign: StartHubVAlign::Top,
            show_bottom_bar_in_home_and_quran: false,
            last_titlebar_click: None,
            showing_today_tab: false,
            showing_quran_tab: false,
            showing_landing_tab: false,
            vault_unlock_target_quran: false,
            app_menu_open: false,
            app_menu_category: super::docubench_chrome::DocubenchAppCategory::File,
            show_ui_scale_popover: false,
            ui_scale_skin_dropdown_open: false,
            show_preferences_modal: false,
            prefs_skin_dropdown_open: false,
            prefs_startup_dropdown_open: false,
            prefs_scale_dropdown_open: false,
            prefs_menubar_dropdown_open: false,
            screen_capture: None,
            pdf_mode: PdfWorkspaceMode::Read,
            active_row2_popover: None,
            left_sidebar_panel: super::left_rail::LeftSidebarPanel::Thumbnails,
            left_thumbs_scroll: 0.0,
            left_layers_cache: None,
            left_annots_cache: None,
            left_search_scroll: 0,
            inspector_panel: super::inspector::InspectorPanel::None,
            inspector_scroll_y: 0.0,
            vault: VaultState::default(),
            today: TodayScreenState::default(),
            quran: QuranScreenState::default(),
            command_palette: None,
            epub_finish_rating: 5,
            epub_finish_saved_key: None,
            ipc_wake_rx: None,
            ipc_lock_cleanup: None,
            event_loop_proxy: None,
            bg_jobs: BackgroundJobsState::new(bg_job_tx, bg_job_rx),
            next_tab_id: 1,
            session_dirty_at: None,
            config_fallback_notice_shown: false,
            crash_recovery_enabled: true,
            recovery_dir: crate::recovery::default_recovery_dir(),
            recovery_session_id: crate::recovery::new_session_id(),
            pending_recovery: Vec::new(),
            pending_encrypted_recovery: None,
            last_recovery_autosave: Instant::now(),
            last_window_title: std::cell::RefCell::new(String::new()),
            last_hover_probe_pos: (-1e9, -1e9),
            a11y_active: false,
            a11y_focused_node: None,
            a11y_last_fingerprint: 0,
            a11y_adapter: None,
            surface: None,
            context: None,
            window: None,
        };
        app.record_status_notice_if_new();
        Self::sweep_stale_disk_undo_files();
        #[cfg(not(test))]
        app.load_session_from_ini(initial_path.is_none());
        #[cfg(not(test))]
        app.scan_pending_recovery();
        app.init_vault_on_startup(initial_path.is_none());
        if let Some(path) = initial_path {
            app.load_document(path)?;
        }
        if !engine.has_pdfium() {
            app.status_notice = Some(
                "PDF engine (PDFium) not found — Markdown, LaTeX, EPUB, Word, CBZ, Today & Quran remain available."
                    .to_string(),
            );
        }
        Ok(app)
    }

    /// True while any modal dialog, full-window overlay, or interactive prompt owns input focus.
    pub(super) fn has_blocking_modal(&self) -> bool {
        self.unsaved_changes_modal.is_some()
            || self.print_preview.is_some()
            || self.manual_duplex_wait.is_some()
            || self.combine_modal.is_some()
            || self.header_footer_modal.is_some()
            || self.page_number_modal.is_some()
            || self.create_pdf_images_modal.is_some()
            || self.export_images_modal.is_some()
            || self.excel_export_modal.is_some()
            || self.markdown_export_modal.is_some()
            || self.split_pages_modal.is_some()
            || self.ocr_modal.is_some()
            || self.watermark_modal.is_some()
            || self.stamp_manager_modal.is_some()
            || self.doc_props_modal.is_some()
            || self.user_guide_modal.is_some()
            || self.favorites_modal.is_some()
            || self.vault.modal.is_some()
            || self.command_palette.is_some()
            || self.today.prayer_modal.is_some()
            || self.today.hydration_modal.is_some()
            || self.today.card_colors_modal.is_some()
            || self.today.mark_finished_modal.is_some()
            || self.today.todo_modal.is_some()
            || self.batch_optimize.is_some()
            || self.show_customize_toolbar
            || self.show_preferences_modal
            || self.show_help_overlay
            || self.show_bookmark_format_overlay
            || self.show_about_overlay
            || match self.input_mode {
                InputMode::Normal => false,
                InputMode::SearchText { .. } => self.search.bar_focused,
                _ => true,
            }
    }

    /// True while any dropdown menu or floating popover is open above the document canvas.
    pub(super) fn has_open_popover(&self) -> bool {
        self.open_menu.is_some()
            || self.app_menu_open
            || self.active_row2_popover.is_some()
            || self.show_ui_scale_popover
            || self.show_tab_list_popover
            || self.tab_context_menu.is_some()
            || self.grid.context_menu.is_some()
            || self.annot_context_menu.is_some()
            || self.show_reading_mode_popover
            || self.show_scroll_mode_popover
            || self.show_notifications
            || self.show_aa_popover
            || self.book_info_popover
    }

    /// Dismisses all transient menus, context menus, and floating popovers.
    pub(super) fn close_all_popovers(&mut self) {
        self.open_menu = None;
        self.app_menu_open = false;
        self.active_row2_popover = None;
        self.show_ui_scale_popover = false;
        self.ui_scale_skin_dropdown_open = false;
        self.show_tab_list_popover = false;
        self.tab_context_menu = None;
        self.grid.context_menu = None;
        self.annot_context_menu = None;
        self.show_reading_mode_popover = false;
        self.show_scroll_mode_popover = false;
        self.show_notifications = false;
        self.show_aa_popover = false;
        self.epub_font_dropdown.close();
        self.aa_margins_submenu = false;
        self.book_info_popover = false;
        self.active_note_popover = None;
    }

    /// Formats the current local wall-clock time as `HH:MM:SS` using zero extra dependencies.
    fn local_hms_timestamp() -> String {
        let (_, _, _, h, m, s) = crate::prayer_times::local_now_civil_hms();
        format!("{h:02}:{m:02}:{s:02}")
    }

    /// Captures the current `self.status_notice` into the bounded session Notification Board (max 50).
    pub(super) fn record_status_notice_if_new(&mut self) {
        let Some(ref msg) = self.status_notice else {
            return;
        };
        if self.last_recorded_notice.as_deref() == Some(msg.as_str()) {
            return;
        }
        let lower = msg.to_ascii_lowercase();
        let is_error = lower.contains("error")
            || lower.contains("failed")
            || lower.contains("invalid")
            || lower.contains("cannot")
            || lower.contains("refusing");
        if self.notifications.len() >= 50 {
            self.notifications.pop_front();
        }
        self.notifications.push_back(NotificationEntry {
            timestamp: Self::local_hms_timestamp(),
            message: msg.clone(),
            is_error,
        });
        self.last_recorded_notice = Some(msg.clone());
    }

    /// Returns the portable `micropdf.ini` path next to the executable (or `custom_session_ini_path` in tests).
    pub(super) fn portable_session_ini_path(&self) -> PathBuf {
        if let Some(ref custom) = self.custom_session_ini_path {
            return custom.clone();
        }
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("micropdf.ini")))
            .unwrap_or_else(|| PathBuf::from("micropdf.ini"))
    }

    /// Returns the fallback OS config folder `micropdf.ini` path when the executable folder is not writable.
    pub(super) fn fallback_os_config_ini_path() -> PathBuf {
        #[cfg(target_os = "windows")]
        {
            if let Some(appdata) = std::env::var_os("APPDATA") {
                return PathBuf::from(appdata).join("MicroPDF").join("micropdf.ini");
            }
            if let Some(profile) = std::env::var_os("USERPROFILE") {
                return PathBuf::from(profile)
                    .join(".config")
                    .join("MicroPDF")
                    .join("micropdf.ini");
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
                return PathBuf::from(xdg).join("micropdf").join("micropdf.ini");
            }
            if let Some(home) = std::env::var_os("HOME") {
                return PathBuf::from(home)
                    .join(".config")
                    .join("micropdf")
                    .join("micropdf.ini");
            }
        }
        #[cfg(unix)]
        {
            secure_unix_temp_dir().join("micropdf.ini")
        }
        #[cfg(not(unix))]
        {
            std::env::temp_dir().join("micropdf.ini")
        }
    }

    pub(super) fn serialize_session_ini(cfg: &SessionConfig) -> String {
        let mut out = String::from("# MicroPDF v1.4 Session, Recent Files, Last Positions & UI Preferences\n");
        out.push_str(&format!("ui_theme={}\n", cfg.ui_theme.to_ini_str()));
        out.push_str(&format!("ui_skin={}\n", cfg.ui_skin.to_ini_str()));
        out.push_str(&format!(
            "crash_recovery={}\n",
            if cfg.crash_recovery_enabled { 1 } else { 0 }
        ));
        out.push_str(&format!("ui_scale={:.2}\n", cfg.ui_scale.clamp(MIN_UI_SCALE, MAX_UI_SCALE)));
        out.push_str(&format!("ui_font_scale={:.2}\n", cfg.ui_font_scale.clamp(MIN_UI_FONT_SCALE, MAX_UI_FONT_SCALE)));
        out.push_str(&format!("menubar_height_scale={:.2}\n", cfg.menubar_height_scale.clamp(MIN_MENUBAR_HEIGHT_SCALE, MAX_MENUBAR_HEIGHT_SCALE)));
        out.push_str(&format!("scroll_mode={}\n", cfg.scroll_mode.to_ini_str()));
        out.push_str(&format!("page_turn_anim_ms={}\n", cfg.page_turn_anim_ms.min(3000)));
        out.push_str(&format!("reading_filter={}\n", cfg.reading_filter.to_ini_str()));
        out.push_str(&format!("show_toolbar={}\n", if cfg.show_toolbar { 1 } else { 0 }));
        out.push_str(&format!("encrypt_config={}\n", if cfg.encrypt_config { 1 } else { 0 }));
        out.push_str(&format!("landing_page={}\n", cfg.landing_page_mode.to_ini_str()));
        out.push_str(&format!("startup_view={}\n", cfg.startup_view.to_ini_str()));
        out.push_str(&format!("start_hub_hero_size={}\n", cfg.start_hub_hero_size.to_ini_str()));
        out.push_str(&format!("start_hub_valign={}\n", cfg.start_hub_valign.to_ini_str()));
        out.push_str(&format!(
            "bottom_bar_in_home_quran={}\n",
            if cfg.show_bottom_bar_in_home_and_quran { 1 } else { 0 }
        ));
        out.push_str(&format!(
            "quran_slots={},{},{}\n",
            cfg.quran_pane_slots[0].to_code(),
            cfg.quran_pane_slots[1].to_code(),
            cfg.quran_pane_slots[2].to_code(),
        ));
        out.push_str(&format!(
            "vault_setup_dismissed={}\n",
            if cfg.vault_setup_dismissed { 1 } else { 0 }
        ));
        out.push_str(&format!(
            "vault_stealth_on_wrong_pw={}\n",
            if cfg.vault_stealth_on_wrong_pw { 1 } else { 0 }
        ));
        out.push_str(&format!("epub_font={}\n", cfg.epub_prefs.font_choice.to_ini_str()));
        out.push_str(&format!("epub_font_size={:.1}\n", cfg.epub_prefs.font_size_px.clamp(11.0, 32.0)));
        out.push_str(&format!("epub_line_spacing={}\n", cfg.epub_prefs.line_spacing.to_ini_str()));
        out.push_str(&format!("epub_line_mult={:.2}\n", cfg.epub_prefs.effective_line_mult()));
        out.push_str(&format!("epub_word_spacing={:.1}\n", cfg.epub_prefs.word_spacing_px.clamp(0.0, 8.0)));
        out.push_str(&format!("epub_para_spacing={:.2}\n", cfg.epub_prefs.paragraph_spacing_mult.clamp(0.5, 2.5)));
        out.push_str(&format!("epub_margins={}\n", cfg.epub_prefs.margins.to_ini_str()));
        out.push_str(&format!("epub_margin_ratio={:.3}\n", cfg.epub_prefs.effective_margin_ratio()));
        out.push_str(&format!("epub_margin_top={:.3}\n", cfg.epub_prefs.margin_part(0)));
        out.push_str(&format!("epub_margin_bottom={:.3}\n", cfg.epub_prefs.margin_part(1)));
        out.push_str(&format!("epub_margin_outer={:.3}\n", cfg.epub_prefs.margin_part(2)));
        out.push_str(&format!("epub_margin_inner={:.3}\n", cfg.epub_prefs.margin_part(3)));
        out.push_str(&format!("epub_justify={}\n", if cfg.epub_prefs.justify { 1 } else { 0 }));
        out.push_str(&format!("epub_hyphenate={}\n", if cfg.epub_prefs.hyphenate { 1 } else { 0 }));
        out.push_str(&format!("epub_spread={}\n", if cfg.epub_prefs.two_page_spread { 1 } else { 0 }));
        out.push_str(&format!("epub_page_curl={}\n", if cfg.epub_prefs.page_curl_anim { 1 } else { 0 }));
        out.push_str(&format!("comic_rtl={}\n", if cfg.comic_prefs.rtl_manga { 1 } else { 0 }));
        out.push_str(&format!("comic_layout={}\n", cfg.comic_prefs.layout_mode.to_ini_str()));
        out.push_str(&format!("comic_cover_first={}\n", if cfg.comic_prefs.cover_first { 1 } else { 0 }));
        out.push_str(&format!("comic_fit={}\n", cfg.comic_prefs.fit_mode.to_ini_str()));
        out.push_str(&format!(
            "comic_crisp_upscale={}\n",
            if cfg.comic_prefs.crisp_upscale { 1 } else { 0 }
        ));
        out.push_str(&format!("md_code_font_size={:.1}\n", cfg.md_code_font_px.clamp(10.0, 28.0)));
        out.push_str(&format!("md_preview_font_size={:.1}\n", cfg.md_preview_font_px.clamp(10.0, 30.0)));
        out.push_str(&format!("md_line_spacing={:.2}\n", cfg.md_line_spacing.clamp(1.20, 2.20)));
        out.push_str(&format!("md_word_spacing={:.1}\n", cfg.md_word_spacing_px.clamp(0.0, 8.0)));
        out.push_str(&format!("md_para_spacing={:.2}\n", cfg.md_para_spacing_mult.clamp(0.5, 2.5)));
        out.push_str(&format!("toolbar_items={}\n", cfg.toolbar_config.to_ini_str()));
        for prof in &cfg.hf_profiles {
            out.push_str(&format!("hf_profile={}\n", prof.to_ini_str()));
        }
        out.push_str(&format!("active_tab={}\n", cfg.active_tab));
        for tab in &cfg.tabs {
            let p_str = tab.path.to_string_lossy().replace('\n', "").replace('\r', "");
            if !p_str.is_empty() {
                out.push_str(&format!(
                    "tab={}|{}|{}\n",
                    tab.page_index,
                    tab.view_mode.to_ini_str(),
                    p_str
                ));
            }
        }
        for rec in cfg.recent_files.iter().take(MAX_RECENT_FILES) {
            let r_str = rec.to_string_lossy().replace('\n', "").replace('\r', "");
            if !r_str.is_empty() {
                out.push_str(&format!("recent={}\n", r_str));
            }
        }
        for lp in cfg.last_positions.iter().take(MAX_LAST_POSITIONS) {
            let p_str = lp.path.to_string_lossy().replace('\n', "").replace('\r', "");
            if !p_str.is_empty() {
                out.push_str(&format!(
                    "last_pos={}|{:.2}|{}\n",
                    lp.page_index,
                    lp.zoom_level.clamp(MIN_ZOOM_LEVEL, MAX_ZOOM_LEVEL),
                    p_str
                ));
            }
        }
        for fl in cfg.favorites.to_ini_lines() {
            out.push_str(&fl);
            out.push('\n');
        }
        out
    }

    pub(super) fn parse_session_ini(content: &str) -> SessionConfig {
        let mut cfg = SessionConfig::default();
        let mut fav_lines: Vec<&str> = Vec::new();
        for raw_line in content.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if line.starts_with("fav_folder=") || line.starts_with("fav_doc=") {
                fav_lines.push(line);
                continue;
            }
            if let Some(val) = line.strip_prefix("ui_theme=") {
                cfg.ui_theme = UiThemeMode::from_ini_str(val);
            } else if let Some(val) = line.strip_prefix("ui_skin=") {
                cfg.ui_skin = UiSkin::from_ini_str(val);
            } else if let Some(val) = line.strip_prefix("crash_recovery=") {
                let v = val.trim().to_ascii_lowercase();
                cfg.crash_recovery_enabled = !matches!(v.as_str(), "0" | "false" | "off" | "no");
            } else if let Some(val) = line.strip_prefix("ui_scale=") {
                if let Ok(sc) = val.trim().parse::<f32>() {
                    if sc.is_finite() {
                        cfg.ui_scale = sc.clamp(MIN_UI_SCALE, MAX_UI_SCALE);
                    }
                }
            } else if let Some(val) = line.strip_prefix("ui_font_scale=") {
                if let Ok(sc) = val.trim().parse::<f32>() {
                    if sc.is_finite() {
                        cfg.ui_font_scale = sc.clamp(MIN_UI_FONT_SCALE, MAX_UI_FONT_SCALE);
                    }
                }
            } else if let Some(val) = line.strip_prefix("menubar_height_scale=") {
                if let Ok(sc) = val.trim().parse::<f32>() {
                    if sc.is_finite() {
                        cfg.menubar_height_scale =
                            sc.clamp(MIN_MENUBAR_HEIGHT_SCALE, MAX_MENUBAR_HEIGHT_SCALE);
                    }
                }
            } else if let Some(val) = line.strip_prefix("scroll_mode=") {
                cfg.scroll_mode = ScrollMode::from_ini_str(val);
            } else if let Some(val) = line.strip_prefix("page_turn_anim_ms=") {
                if let Ok(ms) = val.trim().parse::<u64>() {
                    cfg.page_turn_anim_ms = ms.min(3000);
                }
            } else if let Some(val) = line.strip_prefix("reading_filter=") {
                cfg.reading_filter = ReadingFilter::from_ini_str(val);
            } else if let Some(val) = line.strip_prefix("show_toolbar=") {
                let v = val.trim();
                cfg.show_toolbar = !(v == "0" || v.eq_ignore_ascii_case("false"));
            } else if let Some(val) = line.strip_prefix("encrypt_config=") {
                let v = val.trim();
                cfg.encrypt_config = v == "1" || v.eq_ignore_ascii_case("true");
            } else if let Some(val) = line.strip_prefix("landing_page=") {
                cfg.landing_page_mode = LandingPageMode::from_ini_str(val);
            } else if let Some(val) = line.strip_prefix("startup_view=") {
                cfg.startup_view = StartupView::from_ini_str(val);
            } else if let Some(val) = line.strip_prefix("start_hub_hero_size=") {
                cfg.start_hub_hero_size = StartHubHeroSize::from_ini_str(val);
            } else if let Some(val) = line.strip_prefix("start_hub_valign=") {
                cfg.start_hub_valign = StartHubVAlign::from_ini_str(val);
            } else if let Some(val) = line.strip_prefix("bottom_bar_in_home_quran=") {
                cfg.show_bottom_bar_in_home_and_quran = matches!(val.trim(), "1" | "true" | "yes" | "on");
            } else if let Some(val) = line.strip_prefix("quran_slots=") {
                let parts: Vec<QuranPaneKind> = val
                    .split(',')
                    .filter_map(QuranPaneKind::from_code)
                    .collect();
                if parts.len() == 3
                    && parts[0] != parts[1]
                    && parts[1] != parts[2]
                    && parts[0] != parts[2]
                {
                    cfg.quran_pane_slots = [parts[0], parts[1], parts[2]];
                }
            } else if let Some(val) = line.strip_prefix("vault_setup_dismissed=") {
                let v = val.trim();
                cfg.vault_setup_dismissed = v == "1" || v.eq_ignore_ascii_case("true");
            } else if let Some(val) = line.strip_prefix("vault_stealth_on_wrong_pw=") {
                let v = val.trim();
                cfg.vault_stealth_on_wrong_pw = v == "1" || v.eq_ignore_ascii_case("true");
            } else if let Some(val) = line.strip_prefix("epub_font=") {
                cfg.epub_prefs.font_choice = EpubFontChoice::from_ini_str(val);
            } else if let Some(val) = line.strip_prefix("epub_font_size=") {
                if let Ok(sz) = val.trim().parse::<f32>() {
                    if sz.is_finite() {
                        cfg.epub_prefs.font_size_px = sz.clamp(11.0, 32.0);
                    }
                }
            } else if let Some(val) = line.strip_prefix("epub_line_spacing=") {
                cfg.epub_prefs.set_line_spacing_preset(LineSpacingPreset::from_ini_str(val));
            } else if let Some(val) = line.strip_prefix("epub_line_mult=") {
                if let Ok(v) = val.trim().parse::<f32>() {
                    if v.is_finite() {
                        cfg.epub_prefs.line_spacing_mult = v.clamp(1.20, 2.20);
                    }
                }
            } else if let Some(val) = line.strip_prefix("epub_word_spacing=") {
                if let Ok(v) = val.trim().parse::<f32>() {
                    if v.is_finite() {
                        cfg.epub_prefs.word_spacing_px = v.clamp(0.0, 8.0);
                    }
                }
            } else if let Some(val) = line.strip_prefix("epub_para_spacing=") {
                if let Ok(v) = val.trim().parse::<f32>() {
                    if v.is_finite() {
                        cfg.epub_prefs.paragraph_spacing_mult = v.clamp(0.5, 2.5);
                    }
                }
            } else if let Some(val) = line.strip_prefix("epub_margins=") {
                cfg.epub_prefs.set_margin_preset(MarginPreset::from_ini_str(val));
            } else if let Some(val) = line.strip_prefix("epub_margin_ratio=") {
                if let Ok(r) = val.trim().parse::<f32>() {
                    if r.is_finite() {
                        cfg.epub_prefs.set_margin_ratio(r);
                    }
                }
            } else if let Some(val) = line.strip_prefix("epub_margin_top=") {
                if let Ok(r) = val.trim().parse::<f32>() {
                    if r.is_finite() {
                        cfg.epub_prefs.set_margin_part(0, r);
                    }
                }
            } else if let Some(val) = line.strip_prefix("epub_margin_bottom=") {
                if let Ok(r) = val.trim().parse::<f32>() {
                    if r.is_finite() {
                        cfg.epub_prefs.set_margin_part(1, r);
                    }
                }
            } else if let Some(val) = line.strip_prefix("epub_margin_outer=") {
                if let Ok(r) = val.trim().parse::<f32>() {
                    if r.is_finite() {
                        cfg.epub_prefs.set_margin_part(2, r);
                    }
                }
            } else if let Some(val) = line.strip_prefix("epub_margin_inner=") {
                if let Ok(r) = val.trim().parse::<f32>() {
                    if r.is_finite() {
                        cfg.epub_prefs.set_margin_part(3, r);
                    }
                }
            } else if let Some(val) = line.strip_prefix("epub_justify=") {
                let v = val.trim();
                cfg.epub_prefs.justify = !(v == "0" || v.eq_ignore_ascii_case("false"));
            } else if let Some(val) = line.strip_prefix("epub_hyphenate=") {
                let v = val.trim();
                cfg.epub_prefs.hyphenate = !(v == "0" || v.eq_ignore_ascii_case("false"));
            } else if let Some(val) = line.strip_prefix("epub_spread=") {
                let v = val.trim();
                cfg.epub_prefs.two_page_spread = !(v == "0" || v.eq_ignore_ascii_case("false"));
            } else if let Some(val) = line.strip_prefix("epub_page_curl=") {
                let v = val.trim();
                cfg.epub_prefs.page_curl_anim = !(v == "0" || v.eq_ignore_ascii_case("false"));
            } else if let Some(val) = line.strip_prefix("comic_rtl=") {
                let v = val.trim();
                cfg.comic_prefs.rtl_manga = v == "1" || v.eq_ignore_ascii_case("true");
            } else if let Some(val) = line.strip_prefix("comic_layout=") {
                cfg.comic_prefs.layout_mode = ComicLayoutMode::from_ini_str(val);
            } else if let Some(val) = line.strip_prefix("comic_cover_first=") {
                let v = val.trim();
                cfg.comic_prefs.cover_first = !(v == "0" || v.eq_ignore_ascii_case("false"));
            } else if let Some(val) = line.strip_prefix("comic_fit=") {
                cfg.comic_prefs.fit_mode = ComicFitMode::from_ini_str(val);
            } else if let Some(val) = line.strip_prefix("comic_crisp_upscale=") {
                let v = val.trim();
                cfg.comic_prefs.crisp_upscale = !(v == "0" || v.eq_ignore_ascii_case("false"));
            } else if let Some(val) = line.strip_prefix("md_code_font_size=") {
                if let Ok(v) = val.trim().parse::<f32>() {
                    if v.is_finite() {
                        cfg.md_code_font_px = v.clamp(10.0, 28.0);
                    }
                }
            } else if let Some(val) = line.strip_prefix("md_preview_font_size=") {
                if let Ok(v) = val.trim().parse::<f32>() {
                    if v.is_finite() {
                        cfg.md_preview_font_px = v.clamp(10.0, 30.0);
                    }
                }
            } else if let Some(val) = line.strip_prefix("md_line_spacing=") {
                if let Ok(v) = val.trim().parse::<f32>() {
                    if v.is_finite() {
                        cfg.md_line_spacing = v.clamp(1.20, 2.20);
                    }
                }
            } else if let Some(val) = line.strip_prefix("md_word_spacing=") {
                if let Ok(v) = val.trim().parse::<f32>() {
                    if v.is_finite() {
                        cfg.md_word_spacing_px = v.clamp(0.0, 8.0);
                    }
                }
            } else if let Some(val) = line.strip_prefix("md_para_spacing=") {
                if let Ok(v) = val.trim().parse::<f32>() {
                    if v.is_finite() {
                        cfg.md_para_spacing_mult = v.clamp(0.5, 2.5);
                    }
                }
            } else if let Some(val) = line.strip_prefix("toolbar_items=") {
                cfg.toolbar_config = ToolbarConfig::from_ini_str(val);
            } else if let Some(val) = line.strip_prefix("hf_profile=") {
                if let Some(prof) = HeaderFooterProfile::from_ini_str(val) {
                    if cfg.hf_profiles.len() < 24 {
                        cfg.hf_profiles.push(prof);
                    }
                }
            } else if let Some(val) = line.strip_prefix("active_tab=") {
                if let Ok(idx) = val.trim().parse::<usize>() {
                    cfg.active_tab = idx;
                }
            } else if let Some(val) = line.strip_prefix("tab=") {
                let mut parts = val.splitn(3, '|');
                if let (Some(p_str), Some(vm_str), Some(path_str)) =
                    (parts.next(), parts.next(), parts.next())
                {
                    let page_index = p_str.trim().parse::<u16>().unwrap_or(0);
                    let view_mode = ViewMode::from_ini_str(vm_str);
                    let path = PathBuf::from(path_str.trim());
                    if !path.as_os_str().is_empty() {
                        cfg.tabs.push(SavedSessionTab {
                            path,
                            page_index,
                            view_mode,
                        });
                    }
                }
            } else if let Some(val) = line.strip_prefix("recent=") {
                let path = PathBuf::from(val.trim());
                if !path.as_os_str().is_empty()
                    && cfg.recent_files.len() < MAX_RECENT_FILES
                    && !cfg.recent_files.contains(&path)
                {
                    cfg.recent_files.push(path);
                }
            } else if let Some(val) = line.strip_prefix("last_pos=") {
                let mut parts = val.splitn(3, '|');
                if let (Some(p_str), Some(z_str), Some(path_str)) =
                    (parts.next(), parts.next(), parts.next())
                {
                    let page_index = p_str.trim().parse::<u16>().unwrap_or(0);
                    let zoom_level = z_str
                        .trim()
                        .parse::<f32>()
                        .ok()
                        .filter(|z| z.is_finite())
                        .unwrap_or(1.0)
                        .clamp(MIN_ZOOM_LEVEL, MAX_ZOOM_LEVEL);
                    let path = PathBuf::from(path_str.trim());
                    if !path.as_os_str().is_empty()
                        && cfg.last_positions.len() < MAX_LAST_POSITIONS
                        && !cfg.last_positions.iter().any(|e| e.path == path)
                    {
                        cfg.last_positions.push(LastPositionEntry {
                            path,
                            page_index,
                            zoom_level,
                        });
                    }
                }
            }
        }
        cfg.favorites = crate::favorites::FavoritesTree::from_ini_entries(&fav_lines);
        cfg
    }

    /// Records `(page_index, zoom_level)` for `path` at the front of the 50-entry LRU table.
    pub(super) fn record_last_position(
        &mut self,
        path: &std::path::Path,
        page_index: u16,
        zoom_level: f32,
    ) {
        if path.as_os_str().is_empty() || !path.exists() {
            return;
        }
        let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.last_positions
            .retain(|e| e.path != resolved && e.path != path);
        self.last_positions.insert(
            0,
            LastPositionEntry {
                path: resolved,
                page_index,
                zoom_level: zoom_level.clamp(MIN_ZOOM_LEVEL, MAX_ZOOM_LEVEL),
            },
        );
        self.last_positions.truncate(MAX_LAST_POSITIONS);
    }

    /// Looks up a previously saved `(page_index, zoom_level)` for `path` in the 50-entry LRU table.
    pub(super) fn lookup_last_position(&self, path: &std::path::Path) -> Option<(u16, f32)> {
        if path.as_os_str().is_empty() {
            return None;
        }
        let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.last_positions
            .iter()
            .find(|e| e.path == resolved || e.path == path)
            .map(|e| (e.page_index, e.zoom_level))
    }

    /// Adds `path` to the front of `self.recent_files` (deduplicated, capped at `MAX_RECENT_FILES = 10`).
    pub(super) fn record_recent_file(&mut self, path: &std::path::Path) {
        if path.as_os_str().is_empty() || !path.exists() {
            return;
        }
        let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.recent_files.retain(|p| p != &resolved && p != path);
        self.recent_files.insert(0, resolved);
        self.recent_files.truncate(MAX_RECENT_FILES);
    }

    /// Saves open tabs, current page, view mode, recent files, last positions, and UI preferences to `micropdf.ini`
    /// next to the executable, falling back to the OS config folder if not writable.
    ///
    /// IMPORTANT: Never calls `sync_active_tab_to_slot()` (which moves `self.doc` out into the slot),
    /// so saving preferences mid-session (e.g. toggling theme or UI scale) leaves the active PDF intact!
    pub(super) fn save_session_to_ini(&mut self) {
        if cfg!(test) && self.custom_session_ini_path.is_none() {
            return;
        }
        // Record active and inactive tab reading positions into the 50-entry LRU table
        let encode_pos = |p: &std::path::Path, pg: u16, sy: f32| -> u16 {
            if DocKind::from_path(p).is_reflowable() {
                sy.round().clamp(0.0, 65535.0) as u16
            } else {
                pg
            }
        };
        let tab_positions: Vec<(PathBuf, u16, f32)> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, tab)| {
                if i == self.active_tab {
                    (
                        self.file_path.clone(),
                        encode_pos(&self.file_path, self.view.current_page_index, self.view.scroll_y),
                        self.view.zoom_level,
                    )
                } else {
                    (
                        tab.file_path.clone(),
                        encode_pos(&tab.file_path, tab.view.current_page_index, tab.view.scroll_y),
                        tab.view.zoom_level,
                    )
                }
            })
            .collect();
        for (p, pg, zm) in tab_positions {
            self.record_last_position(&p, pg, zm);
        }
        if self.tabs.is_empty() && !self.file_path.as_os_str().is_empty() {
            let p = self.file_path.clone();
            let pg = encode_pos(&p, self.view.current_page_index, self.view.scroll_y);
            self.record_last_position(&p, pg, self.view.zoom_level);
        }

        let mut saved_tabs = Vec::new();
        let mut mapped_active_tab: Option<usize> = None;
        for (i, tab) in self.tabs.iter().enumerate() {
            let (path, page_index, vm, last_vm) = if i == self.active_tab {
                (
                    &self.file_path,
                    self.view.current_page_index,
                    self.view.view_mode,
                    self.view.last_page_view_mode,
                )
            } else {
                (
                    &tab.file_path,
                    tab.view.current_page_index,
                    tab.view.view_mode,
                    tab.view.last_page_view_mode,
                )
            };
            if !path.as_os_str().is_empty() && path.exists() {
                if i == self.active_tab {
                    mapped_active_tab = Some(saved_tabs.len());
                }
                saved_tabs.push(SavedSessionTab {
                    path: path.clone(),
                    page_index,
                    view_mode: if vm.is_page_view() { vm } else { last_vm },
                });
            }
        }
        // If no tabs slice entry exists yet but a doc is loaded directly on self
        if self.tabs.is_empty() && !self.file_path.as_os_str().is_empty() && self.file_path.exists()
        {
            mapped_active_tab = Some(0);
            saved_tabs.push(SavedSessionTab {
                path: self.file_path.clone(),
                page_index: self.view.current_page_index,
                view_mode: if self.view.view_mode.is_page_view() {
                    self.view.view_mode
                } else {
                    self.view.last_page_view_mode
                },
            });
        }
        let cfg = SessionConfig {
            active_tab: mapped_active_tab
                .unwrap_or_else(|| self.active_tab.min(saved_tabs.len().saturating_sub(1))),
            tabs: saved_tabs,
            recent_files: self.recent_files.clone(),
            last_positions: self.last_positions.clone(),
            ui_theme: self.ui_theme_mode,
            ui_skin: self.ui_skin,
            crash_recovery_enabled: self.crash_recovery_enabled,
            ui_scale: self.ui_scale,
            ui_font_scale: self.ui_font_scale,
            menubar_height_scale: self.menubar_height_scale,
            scroll_mode: self.view.scroll_mode,
            page_turn_anim_ms: self.page_turn_anim_ms,
            reading_filter: self.reading_filter,
            show_toolbar: self.show_toolbar,
            toolbar_config: self.toolbar_config.clone(),
            hf_profiles: self.hf_profiles.clone(),
            encrypt_config: self.encrypt_config,
            favorites: self.favorites.clone(),
            landing_page_mode: self.landing_page_mode,
            startup_view: self.startup_view,
            start_hub_hero_size: self.start_hub_hero_size,
            start_hub_valign: self.start_hub_valign,
            show_bottom_bar_in_home_and_quran: self.show_bottom_bar_in_home_and_quran,
            vault_setup_dismissed: self.vault.setup_dismissed,
            vault_stealth_on_wrong_pw: self.vault.stealth_on_wrong_pw,
            quran_pane_slots: self.quran.pane_slots,
            epub_prefs: self.epub_prefs.clone(),
            comic_prefs: self.comic.prefs.clone(),
            md_code_font_px: self.md_code_font_px,
            md_preview_font_px: self.md_preview_font_px,
            md_line_spacing: self.md_line_spacing,
            md_word_spacing_px: self.md_word_spacing_px,
            md_para_spacing_mult: self.md_para_spacing_mult,
        };
        let ini_text = Self::serialize_session_ini(&cfg);
        let payload = if self.encrypt_config {
            match crate::config_crypto::encrypt_config(&ini_text) {
                Ok(enc) => enc,
                Err(e) => {
                    self.session_dirty_at = Some(Instant::now());
                    if !self.config_fallback_notice_shown {
                        self.config_fallback_notice_shown = true;
                        self.status_notice = Some(format!("Settings could not be saved: {e}"));
                    }
                    return;
                }
            }
        } else {
            ini_text
        };
        let primary_path = self.portable_session_ini_path();
        let fallback_path = Self::fallback_os_config_ini_path();

        match PdfEngine::write_atomic_private(&primary_path, payload.as_bytes()) {
            Ok(()) => {
                self.session_dirty_at = None;
                if fallback_path != primary_path && fallback_path.exists() {
                    let _ = std::fs::remove_file(&fallback_path);
                }
                return;
            }
            Err(primary_err) => {
                // Fallback to OS config folder when portable directory is not writable
                if let Some(parent) = fallback_path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
                    }
                }
                match PdfEngine::write_atomic_private(&fallback_path, payload.as_bytes()) {
                    Ok(()) => {
                        self.session_dirty_at = None;
                        if !self.config_fallback_notice_shown {
                            self.config_fallback_notice_shown = true;
                            self.status_notice = Some(format!(
                                "Exe folder not writable — saved micropdf.ini to OS config folder ({})",
                                fallback_path.display()
                            ));
                        }
                    }
                    Err(fb_err) => {
                        self.session_dirty_at = Some(Instant::now());
                        if !self.config_fallback_notice_shown {
                            self.config_fallback_notice_shown = true;
                            self.status_notice = Some(format!(
                                "Settings could not be saved: {primary_err}; fallback failed: {fb_err}"
                            ));
                        }
                    }
                }
            }
        }
    }

    pub(super) fn mark_session_dirty(&mut self) {
        self.session_dirty_at = Some(Instant::now());
    }

    pub(super) fn flush_dirty_session_ini(&mut self) {
        if self.session_dirty_at.is_some() {
            self.save_session_to_ini();
        }
    }

    pub(super) fn flush_dirty_session_ini_if_due(&mut self) {
        if self
            .session_dirty_at
            .is_some_and(|t| t.elapsed() >= Duration::from_millis(1500))
        {
            self.save_session_to_ini();
        }
    }

    /// Loads `micropdf.ini` (from next to executable or OS config fallback) and optionally offers
    /// to restore the saved session when starting with no file argument.
    pub(super) fn load_session_from_ini(&mut self, offer_restore: bool) {
        let primary_path = self.portable_session_ini_path();
        let fallback_path = Self::fallback_os_config_ini_path();

        let primary_raw = std::fs::read_to_string(&primary_path).ok();
        let fallback_raw = if fallback_path != primary_path {
            std::fs::read_to_string(&fallback_path).ok()
        } else {
            None
        };
        let (raw_content, used_fallback) = match (primary_raw, fallback_raw) {
            (Some(p_str), Some(f_str)) => {
                let p_mtime = std::fs::metadata(&primary_path).and_then(|m| m.modified()).ok();
                let f_mtime = std::fs::metadata(&fallback_path).and_then(|m| m.modified()).ok();
                if f_mtime.is_some() && f_mtime > p_mtime {
                    (f_str, true)
                } else {
                    (p_str, false)
                }
            }
            (Some(p_str), None) => (p_str, false),
            (None, Some(f_str)) => (f_str, true),
            (None, None) => return,
        };

        let was_encrypted = crate::config_crypto::is_encrypted_config(&raw_content);
        let content = if was_encrypted {
            match crate::config_crypto::decrypt_config(&raw_content) {
                Ok(plain) => plain,
                Err(e) => {
                    self.status_notice = Some(format!("Could not decrypt micropdf.ini: {e}"));
                    return;
                }
            }
        } else {
            raw_content
        };

        let cfg = Self::parse_session_ini(&content);
        self.ui_theme_mode = cfg.ui_theme;
        self.ui_skin = cfg.ui_skin;
        self.crash_recovery_enabled = cfg.crash_recovery_enabled;
        self.ui_scale = cfg.ui_scale;
        self.ui_font_scale = cfg.ui_font_scale;
        self.menubar_height_scale = cfg.menubar_height_scale;
        super::ui_draw::set_ui_font_scale(self.ui_font_scale);
        self.view.scroll_mode = cfg.scroll_mode;
        self.page_turn_anim_ms = cfg.page_turn_anim_ms;
        self.reading_filter = cfg.reading_filter;
        self.show_toolbar = cfg.show_toolbar;
        self.encrypt_config = was_encrypted || cfg.encrypt_config;
        self.landing_page_mode = cfg.landing_page_mode;
        self.startup_view = cfg.startup_view;
        self.start_hub_hero_size = cfg.start_hub_hero_size;
        self.start_hub_valign = cfg.start_hub_valign;
        self.show_bottom_bar_in_home_and_quran = cfg.show_bottom_bar_in_home_and_quran;
        self.quran.pane_slots = cfg.quran_pane_slots;
        self.vault.setup_dismissed = cfg.vault_setup_dismissed;
        self.vault.stealth_on_wrong_pw = cfg.vault_stealth_on_wrong_pw;
        self.favorites = cfg.favorites;
        self.epub_prefs = cfg.epub_prefs;
        self.comic.prefs = cfg.comic_prefs;
        self.md_code_font_px = cfg.md_code_font_px;
        self.md_preview_font_px = cfg.md_preview_font_px;
        self.md_line_spacing = cfg.md_line_spacing;
        self.md_word_spacing_px = cfg.md_word_spacing_px;
        self.md_para_spacing_mult = cfg.md_para_spacing_mult;
        self.toolbar_config = cfg.toolbar_config;
        self.hf_profiles = cfg.hf_profiles;
        self.last_positions = cfg.last_positions;
        // Saved Header/Footer profiles stay opt-in via < > in the dialog; never auto-fill every PDF.
        self.last_hf_profile = HeaderFooterProfile::default();
        self.recent_files = cfg
            .recent_files
            .into_iter()
            .filter(|p| p.exists())
            .take(MAX_RECENT_FILES)
            .collect();

        if used_fallback {
            self.status_notice = Some(format!(
                "Loaded micropdf.ini from OS config folder ({})",
                fallback_path.display()
            ));
        }

        if offer_restore {
            let valid_tabs: Vec<SavedSessionTab> =
                cfg.tabs.into_iter().filter(|t| t.path.exists()).collect();
            if !valid_tabs.is_empty() {
                let count = valid_tabs.len();
                self.pending_restore_tabs = valid_tabs;
                self.pending_restore_active_tab = cfg.active_tab.min(count.saturating_sub(1));
                self.input_mode = InputMode::RestoreSessionPrompt { tab_count: count };
            }
        }
    }

    /// Restores the saved session tabs from `self.pending_restore_tabs`.
    /// Inactive PDF tabs are created as zero-RAM deferred stubs and opened on demand
    /// when clicked, preventing multi-PDF startup freezes.
    pub(super) fn restore_pending_session(&mut self) {
        let tabs_to_restore = std::mem::take(&mut self.pending_restore_tabs);
        let target_active = self.pending_restore_active_tab;
        if tabs_to_restore.is_empty() {
            return;
        }
        let target_idx = target_active.min(tabs_to_restore.len().saturating_sub(1));
        let mut restored_count = 0usize;
        let mut loading_count = 0usize;
        let mut deferred_count = 0usize;
        for (idx, saved) in tabs_to_restore.into_iter().enumerate() {
            let is_pdf = !Self::is_doc_reader_path(&saved.path) && !Self::is_comic_path(&saved.path);
            if is_pdf && idx != target_idx && saved.path.is_file() {
                // Lazy PDF stub: zero disk/PDFium work and zero RAM until clicked.
                let tab_id = self.alloc_tab_id();
                let last_page_vm = if saved.view_mode.is_page_view() {
                    saved.view_mode
                } else {
                    ViewMode::FitPage
                };
                self.tabs.push(DocumentTab {
                    tab_id,
                    loading_job_id: None,
                    pending_restore: Some((saved.page_index, saved.view_mode)),
                    doc: None,
                    file_path: saved.path,
                    view: TabViewportState {
                        current_page_index: saved.page_index,
                        view_mode: saved.view_mode,
                        last_page_view_mode: last_page_vm,
                        scroll_mode: self.view.scroll_mode,
                        ..TabViewportState::default()
                    },
                    outline: TabBookmarksState::default(),
                    grid_scroll_y: 0.0,
                    history: TabHistoryState::default(),
                    markdown_doc: None,
                    md_source: None,
                    md_editor_mode: super::text_editor::MdEditorMode::Preview,
                    comic_doc: None,
                });
                deferred_count += 1;
                continue;
            }
            let open_in_new = !self.tabs.is_empty();
            match self.open_document_with_outcome(saved.path, open_in_new) {
                Ok(OpenOutcome::Opened) => {
                    let total = self.total_pages();
                    if total > 0 {
                        self.view.current_page_index = saved.page_index.min(total - 1);
                    }
                    self.view.view_mode = saved.view_mode;
                    self.view.last_page_view_mode = if saved.view_mode.is_page_view() {
                        saved.view_mode
                    } else {
                        ViewMode::FitPage
                    };
                    if self.active_tab < self.tabs.len() {
                        self.tabs[self.active_tab].view.current_page_index = self.view.current_page_index;
                        self.tabs[self.active_tab].view.view_mode = self.view.view_mode;
                        self.tabs[self.active_tab].view.last_page_view_mode = self.view.last_page_view_mode;
                    }
                    restored_count += 1;
                }
                Ok(OpenOutcome::LoadingInBackground) => {
                    if self.active_tab < self.tabs.len() {
                        self.tabs[self.active_tab].pending_restore =
                            Some((saved.page_index, saved.view_mode));
                    }
                    loading_count += 1;
                }
                Err(_) => {}
            }
        }
        if target_idx < self.tabs.len() && target_idx != self.active_tab {
            self.switch_to_tab(target_idx);
        }
        self.invalidate_page_caches();
        let total_ready = restored_count + deferred_count;
        self.status_notice = Some(if loading_count == 0 {
            format!("Restored previous session ({total_ready} tab(s))")
        } else if total_ready == 0 {
            format!("Restoring previous session ({loading_count} tab(s) loading...)")
        } else {
            format!(
                "Restored previous session ({total_ready} ready, {loading_count} loading...)"
            )
        });
        self.update_title_bar();
        self.request_redraw();
    }

    pub fn default_single_instance_lock_path() -> PathBuf {
        #[cfg(unix)]
        {
            secure_unix_temp_dir().join("micropdf_instance.lock")
        }
        #[cfg(not(unix))]
        {
            std::env::temp_dir().join("micropdf_instance.lock")
        }
    }

    /// Starts the local loopback single-instance listener (`127.0.0.1:0`) and writes `port|token`
    /// to the lock file so a second process can forward a supported document path and exit within 200 ms.
    pub(super) fn start_single_instance_listener(
        &mut self,
        custom_lock_path: Option<PathBuf>,
    ) -> Result<()> {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        // Random, so another local program cannot guess it and push files into the viewer.
        let token = random_token_hex()?;
        let use_default_dir = custom_lock_path.is_none();
        let lock_path =
            custom_lock_path.unwrap_or_else(Self::default_single_instance_lock_path);
        if let Some(parent) = lock_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            let _ = std::fs::create_dir_all(parent);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
                if use_default_dir && !is_trusted_unix_dir(parent) {
                    anyhow::bail!(
                        "Refusing to place single-instance lock in untrusted directory {:?}",
                        parent
                    );
                }
            }
            #[cfg(not(unix))]
            let _ = use_default_dir;
        }
        let _ = std::fs::remove_file(&lock_path);
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&lock_path)?;
        let pid = std::process::id();
        f.write_all(format!("{port}|{token}|{pid}\n").as_bytes())?;
        self.single_instance_listener = Some((listener, token, lock_path));
        Ok(())
    }

    /// Moves the single-instance listener onto a dedicated blocking accept thread that pushes
    /// validated paths and wakes the winit event loop immediately via `EventLoopProxy` (M3).
    pub(super) fn attach_ipc_event_wake(
        &mut self,
        proxy: winit::event_loop::EventLoopProxy<super::a11y::AppUserEvent>,
    ) {
        use std::io::Read;
        let Some((listener, token, lock_path)) = self.single_instance_listener.take() else {
            return;
        };
        let Ok(addr) = listener.local_addr() else {
            self.single_instance_listener = Some((listener, token, lock_path));
            return;
        };
        if listener.set_nonblocking(false).is_err() {
            self.single_instance_listener = Some((listener, token, lock_path));
            return;
        }
        self.ipc_lock_cleanup = Some((addr.port(), token.clone(), lock_path));
        let (tx, rx) = std::sync::mpsc::channel::<PathBuf>();
        self.ipc_wake_rx = Some(rx);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else {
                    break;
                };
                let deadline =
                    std::time::Instant::now() + std::time::Duration::from_millis(250);
                let mut buf = Vec::new();
                let mut chunk = [0u8; 1024];
                while buf.len() <= IPC_MAX_LINE_BYTES {
                    let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now())
                    else {
                        break;
                    };
                    if remaining.is_zero() {
                        break;
                    }
                    let _ = stream.set_read_timeout(Some(remaining.min(IPC_FRAME * 4)));
                    match stream.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => {
                            buf.extend_from_slice(&chunk[..n]);
                            if buf.contains(&b'\n') {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
                if let Some(end) = buf.iter().position(|&b| b == b'\n') {
                    if end <= IPC_MAX_LINE_BYTES {
                        let line = String::from_utf8_lossy(&buf[..end]);
                        let line = line.trim_end_matches('\r');
                        if let Some((tok, path_str)) = line.split_once('|') {
                            if tokens_match(tok.as_bytes(), token.as_bytes())
                                && !path_str.is_empty()
                            {
                                let path = PathBuf::from(path_str);
                                if is_acceptable_forwarded_document(&path) && tx.send(path).is_ok()
                                {
                                    use std::io::Write;
                                    let _ = stream.set_write_timeout(Some(
                                        std::time::Duration::from_millis(80),
                                    ));
                                    let ack = format!("OK|{token}\n");
                                    let _ = stream.write_all(ack.as_bytes());
                                    let _ = stream.flush();
                                    let _ = proxy.send_event(super::a11y::AppUserEvent::Wake);
                                }
                            }
                        }
                    }
                }
            }
        });
    }

    pub(super) fn stop_single_instance_listener(&mut self) {
        self.flush_dirty_session_ini();
        self.pending_ipc.clear();
        self.ipc_wake_rx = None;
        if let Some((listener, token, lock_path)) = self.single_instance_listener.take() {
            if let Ok(addr) = listener.local_addr() {
                let expected = format!("{}|{}", addr.port(), token);
                if let Ok(existing) = std::fs::read_to_string(&lock_path) {
                    if existing.trim() == expected || existing.trim().starts_with(&format!("{expected}|")) {
                        let _ = std::fs::remove_file(&lock_path);
                    }
                }
            }
        }
        if let Some((port, token, lock_path)) = self.ipc_lock_cleanup.take() {
            let expected = format!("{port}|{token}");
            if let Ok(existing) = std::fs::read_to_string(&lock_path) {
                if existing.trim() == expected || existing.trim().starts_with(&format!("{expected}|")) {
                    let _ = std::fs::remove_file(&lock_path);
                }
            }
        }
    }

    /// Polls the single-instance listener (or event-driven wake channel) and opens forwarded
    /// supported document paths as new tabs.
    pub(super) fn poll_single_instance_listener(&mut self) -> usize {
        use std::io::Read;

        let mut received_paths: Vec<PathBuf> = Vec::new();
        if let Some(ref rx) = self.ipc_wake_rx {
            while let Ok(path) = rx.try_recv() {
                received_paths.push(path);
            }
        }
        if let Some((ref listener, ref expected_token, _)) = self.single_instance_listener {
            while let Ok((stream, _peer)) = listener.accept() {
                if self.pending_ipc.len() >= IPC_MAX_PENDING || stream.set_nonblocking(true).is_err() {
                    continue; // dropped: closes the connection
                }
                self.pending_ipc.push(PendingIpcConnection {
                    stream,
                    buf: Vec::new(),
                    accepted_at: Instant::now(),
                    polls: 0,
                });
            }

            let mut chunk = [0u8; 1024];
            self.pending_ipc.retain_mut(|conn| {
                conn.polls += 1;
                let mut eof = false;
                loop {
                    match conn.stream.read(&mut chunk) {
                        Ok(0) => {
                            eof = true;
                            break;
                        }
                        Ok(n) => {
                            conn.buf.extend_from_slice(&chunk[..n]);
                            if conn.buf.len() > IPC_MAX_LINE_BYTES || conn.buf.contains(&b'\n') {
                                break;
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                        Err(_) => {
                            eof = true; // reset or other error: drop it
                            break;
                        }
                    }
                }
                if let Some(end) = conn.buf.iter().position(|&b| b == b'\n') {
                    if end <= IPC_MAX_LINE_BYTES {
                        let line = String::from_utf8_lossy(&conn.buf[..end]);
                        let line = line.trim_end_matches('\r');
                        if let Some((tok, path_str)) = line.split_once('|') {
                            if tokens_match(tok.as_bytes(), expected_token.as_bytes())
                                && !path_str.is_empty()
                            {
                                use std::io::Write;
                                let ack = format!("OK|{expected_token}\n");
                                let _ = conn.stream.write_all(ack.as_bytes());
                                received_paths.push(PathBuf::from(path_str));
                            }
                        }
                    }
                    return false;
                }
                let expired = conn.polls >= 2 && conn.accepted_at.elapsed() >= IPC_FRAME;
                !(eof || conn.buf.len() > IPC_MAX_LINE_BYTES || expired)
            });
        } else {
            self.pending_ipc.clear();
        }

        for path in received_paths {
            if is_acceptable_forwarded_document(&path) {
                self.queued_ipc_paths.push_back(path);
            }
        }
        if self.has_blocking_modal() {
            return 0;
        }
        let mut opened = 0usize;
        while let Some(path) = self.queued_ipc_paths.pop_front() {
            if !is_acceptable_forwarded_document(&path) {
                continue;
            }
            self.close_all_popovers();
            let fname = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("document")
                .to_string();
            let open_in_new = self.has_any_document() || !self.tabs.is_empty();
            match self.open_document_with_outcome(path, open_in_new) {
                Ok(outcome) => {
                    opened += 1;
                    self.status_notice = Some(match outcome {
                        OpenOutcome::Opened => format!(
                            "Opened '{fname}' in Tab {} from external launch",
                            self.active_tab + 1
                        ),
                        OpenOutcome::LoadingInBackground => format!(
                            "Opening '{fname}' in Tab {} from external launch...",
                            self.active_tab + 1
                        ),
                    });
                    if let Some(w) = self.window.as_ref() {
                        super::bring_window_to_foreground(w);
                    }
                    self.update_title_bar();
                    self.request_redraw();
                }
                Err(_) => {}
            }
        }
        opened
    }

    pub(super) fn alloc_tab_id(&mut self) -> u64 {
        let id = self.next_tab_id;
        self.next_tab_id = self.next_tab_id.wrapping_add(1).max(1);
        id
    }

    #[cfg(test)]
    pub(super) fn has_active_bg_jobs(&self) -> bool {
        !self.bg_jobs.active.is_empty()
    }

    pub(super) fn bg_job_status_summary(&self) -> Option<String> {
        let (_, first_label) = self.bg_jobs.active.first()?;
        let trimmed = first_label.trim_end_matches('.');
        if self.bg_jobs.active.len() == 1 {
            Some(format!("{trimmed}..."))
        } else {
            Some(format!(
                "{trimmed}... (+{} more)",
                self.bg_jobs.active.len() - 1
            ))
        }
    }

    /// Spawns a pure-Rust background job on a worker thread and wakes the event loop upon
    /// completion via `EventLoopProxy` (M2/R1). Never drops work when another job is in flight.
    pub(super) fn spawn_background_job<F>(&mut self, label: impl Into<String>, f: F) -> u64
    where
        F: FnOnce() -> BackgroundJobResult + Send + 'static,
    {
        let job_id = self.bg_jobs.next_id;
        self.bg_jobs.next_id = self.bg_jobs.next_id.wrapping_add(1).max(1);
        let label_str = label.into();
        self.bg_jobs.active.push((job_id, label_str));
        self.status_notice = self.bg_job_status_summary();
        let tx = self.bg_jobs.tx.clone();
        let proxy = self.event_loop_proxy.clone();
        std::thread::spawn(move || {
            let result = f();
            let _ = tx.send((job_id, result));
            if let Some(p) = proxy {
                let _ = p.send_event(super::a11y::AppUserEvent::Wake);
            }
        });
        self.request_redraw();
        job_id
    }

    /// Polls all completed background worker jobs and applies their results to UI state.
    pub(super) fn poll_background_jobs(&mut self) -> bool {
        let mut processed_any = false;
        while let Ok((job_id, result)) = self.bg_jobs.rx.try_recv() {
            processed_any = true;
            if let Some(pos) = self.bg_jobs.active.iter().position(|(id, _)| *id == job_id) {
                self.bg_jobs.active.remove(pos);
            }
            match result {
                BackgroundJobResult::MarkdownExportDone {
                    kind_label,
                    save_path,
                    default_name,
                    result,
                } => match result {
                    Ok(()) => {
                        self.record_recent_file(&save_path);
                        let display_name = save_path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or(&default_name);
                        self.status_notice =
                            Some(format!("Exported {kind_label} to {display_name}"));
                    }
                    Err(e) => {
                        self.status_notice = Some(format!("{kind_label} export failed: {e}"));
                    }
                },
                BackgroundJobResult::ExportWriteDone {
                    kind_label,
                    save_path,
                    default_name,
                    byte_len,
                    result,
                } => match result {
                    Ok(()) => {
                        let fname = save_path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or(&default_name);
                        if byte_len > 0 {
                            self.status_notice = Some(format!(
                                "Exported {kind_label} to '{fname}' ({} KB)",
                                (byte_len + 1023) / 1024
                            ));
                        } else {
                            self.status_notice =
                                Some(format!("Exported {kind_label} to '{fname}'"));
                        }
                        self.update_title_bar();
                    }
                    Err(e) => {
                        self.status_notice = Some(format!("{kind_label} export failed: {e}"));
                    }
                },
                BackgroundJobResult::ParsedDocumentReady {
                    tab_id,
                    path,
                    doc,
                    mtime,
                } => {
                    self.complete_loading_markdown_tab(tab_id, path, doc, mtime);
                }
                BackgroundJobResult::ParsedDocumentFailed {
                    tab_id,
                    path,
                    error,
                } => {
                    self.fail_loading_markdown_tab(tab_id, path, error);
                }
                BackgroundJobResult::PdfSaveTempReady {
                    tab_id,
                    save_path,
                    saved_generation,
                    expected_pages,
                    result,
                } => {
                    self.complete_background_pdf_save(
                        tab_id,
                        save_path,
                        saved_generation,
                        expected_pages,
                        result,
                    );
                }
            }
        }
        if processed_any {
            if let Some(summary) = self.bg_job_status_summary() {
                if self.status_notice.is_none() {
                    self.status_notice = Some(summary);
                }
            }
            self.request_redraw();
        }
        processed_any
    }

    pub(super) fn read_file_mtime(path: &std::path::Path) -> Option<std::time::SystemTime> {
        std::fs::metadata(path).ok().and_then(|m| m.modified().ok())
    }

    pub(super) fn is_markdown_tab(&self) -> bool {
        self.markdown_doc.is_some()
    }

    pub(super) fn is_comic_tab(&self) -> bool {
        self.comic.doc.is_some()
    }

    pub(super) fn has_any_document(&self) -> bool {
        self.doc.is_some()
            || self.is_markdown_tab()
            || self.is_comic_tab()
            || self.bg_jobs.active_loading_job_id.is_some()
    }

    pub(super) fn is_showing_landing_page(&self) -> bool {
        !self.showing_today_tab
            && !self.showing_quran_tab
            && (self.showing_landing_tab || !self.has_any_document())
    }

    /// Checks if the active tab's file changed on disk (`mtime > self.history.last_file_mtime`).
    /// - If `self.history.has_unsaved_edits` is true (for ANY document format), preserves edits and notifies the user.
    /// - Otherwise reloads cleanly from disk.
    pub(super) fn check_and_auto_reload_active_file(&mut self) -> bool {
        if !self.has_any_document() || self.file_path.as_os_str().is_empty() {
            return false;
        }
        let Some(disk_mtime) = Self::read_file_mtime(&self.file_path) else {
            return false;
        };
        let Some(prev_mtime) = self.history.last_file_mtime else {
            self.history.last_file_mtime = Some(disk_mtime);
            return false;
        };
        if disk_mtime <= prev_mtime {
            return false;
        }

        if self.history.has_unsaved_edits {
            self.history.last_file_mtime = Some(disk_mtime);
            if self.active_tab < self.tabs.len() {
                self.tabs[self.active_tab].history.last_file_mtime = Some(disk_mtime);
            }
            self.status_notice = Some(
                "File changed on disk — Not auto-reloaded because you have unsaved edits (Save 'S' / Ctrl+S first)"
                    .to_string(),
            );
            if self.is_markdown_tab() && self.unsaved_changes_modal.is_none() {
                let _ = self.request_close_action(
                    super::doc_props_modal::PendingCloseAction::ReloadActiveMarkdown {
                        external_change: true,
                    },
                );
            }
            self.update_title_bar();
            self.request_redraw();
            return false;
        }

        if self.markdown_doc.is_some() {
            return self.reload_active_markdown(false);
        }
        if self.comic.doc.is_some() {
            return self.reload_active_comic();
        }

        let saved_page = self.view.current_page_index;
        let saved_scroll_y = self.view.scroll_y;
        let saved_pan_x = self.view.pan_x;
        let saved_zoom = self.view.zoom_level;
        let saved_view_mode = self.view.view_mode;

        // If the external writer (e.g. pdflatex) is mid-write, leave last_file_mtime unchanged so the next poll retries.
        let Ok(new_doc) = self.engine.load_pdf_safe(&self.file_path) else {
            return false;
        };
        let new_total = new_doc.pages().len();
        let (skip_pages, roman_end) = PdfEngine::read_page_labels_skip_and_roman_from_doc(&new_doc);
        let (loaded_bookmarks, bookmarks_truncated) =
            PdfEngine::load_bookmarks_with_skip_and_truncated(
                &new_doc,
                &self.file_path,
                skip_pages,
                roman_end,
            );

        self.invalidate_page_caches();
        self.grid.thumbnail_cache.clear();
        self.grid.thumbnail_cache.shrink_to_fit();

        self.doc = Some(new_doc);
        // v1.2.1: snapshots from before the reload must not be restorable, otherwise Ctrl+Z
        // would silently bring back the old file content over the external change.
        self.history.undo_stack.clear();
        self.history.undo_stack.shrink_to_fit();
        self.history.redo_stack.clear();
        self.history.redo_stack.shrink_to_fit();
        self.history.undo_generation = 0;
        self.history.saved_undo_generation = 0;
        self.history.redacted = false;
        self.history.last_file_mtime = Some(disk_mtime);
        self.outline.skip_pages = skip_pages;
        self.outline.roman_end = roman_end;
        self.outline.bookmarks = loaded_bookmarks;
        self.outline.bookmarks_truncated = bookmarks_truncated;
        self.outline.selected_bookmark = if self.outline.bookmarks.is_empty() {
            None
        } else {
            Some(0)
        };
        self.view.current_page_index = if new_total > 0 {
            saved_page.min(new_total - 1)
        } else {
            0
        };
        self.view.scroll_y = saved_scroll_y;
        self.view.pan_x = saved_pan_x;
        self.view.zoom_level = saved_zoom;
        self.view.view_mode = saved_view_mode;

        if self.active_tab < self.tabs.len() {
            let slot = &mut self.tabs[self.active_tab];
            slot.history.last_file_mtime = Some(disk_mtime);
            slot.view.current_page_index = self.view.current_page_index;
            slot.view.scroll_y = self.view.scroll_y;
            slot.view.pan_x = self.view.pan_x;
            slot.view.zoom_level = self.view.zoom_level;
            slot.view.view_mode = self.view.view_mode;
            slot.outline.skip_pages = self.outline.skip_pages;
            slot.outline.roman_end = self.outline.roman_end;
            slot.outline.bookmarks = self.outline.bookmarks.clone();
            slot.history.undo_stack.clear();
            slot.history.redo_stack.clear();
            slot.history.undo_generation = 0;
            slot.history.saved_undo_generation = 0;
            slot.history.redacted = false;
        }

        let fname = self.filename_display();
        self.status_notice = Some(format!(
            "Auto-reloaded '{fname}' from disk (Page {}, scroll preserved)",
            self.view.current_page_index + 1
        ));
        self.update_title_bar();
        self.request_redraw();
        true
    }

    /// Polls the active file's modification time every 1 s while the window is focused.
    pub(super) fn poll_auto_reload_if_due(&mut self) {
        if !self.window_focused || !self.has_any_document() {
            return;
        }
        if self.last_mtime_poll.elapsed() >= Duration::from_secs(1) {
            self.last_mtime_poll = Instant::now();
            self.check_and_auto_reload_active_file();
        }
    }

    /// Scans `self.recovery_dir` on startup for any orphaned unsaved snapshots left by prior crashed sessions.
    pub(super) fn scan_pending_recovery(&mut self) {
        let entries: Vec<_> = crate::recovery::list_recovery_entries(&self.recovery_dir)
            .into_iter()
            .filter(|e| e.session_id != self.recovery_session_id)
            .collect();
        if !entries.is_empty() {
            let n = entries.len();
            self.pending_recovery = entries;
            self.status_notice = Some(format!(
                "Crash Recovery: {n} unsaved document(s) found — press Ctrl+K -> 'Restore Crash Recovery' or 'Dismiss'"
            ));
        }
    }

    pub(super) fn has_any_dirty_tab(&self) -> bool {
        self.history.has_unsaved_edits || self.tabs.iter().any(|t| t.history.has_unsaved_edits)
    }

    /// Periodically snapshots all dirty tabs (PDF <= 64 MB, Markdown, LaTeX) to this session's
    /// isolated subfolder inside `micropdf_recovery/`.
    pub(super) fn poll_crash_recovery_autosave_if_due(&mut self) {
        if !self.crash_recovery_enabled || !self.has_any_document() {
            return;
        }
        if self.last_recovery_autosave.elapsed()
            < Duration::from_secs(crate::recovery::RECOVERY_INTERVAL_SECS)
        {
            return;
        }
        self.last_recovery_autosave = Instant::now();
        self.run_crash_recovery_autosave();
    }

    /// Writes portable recovery snapshots for the active tab and all dirty background tabs
    /// (both Markdown/LaTeX and PDF <= 64 MB) into this session's isolated subfolder.
    pub(super) fn run_crash_recovery_autosave(&mut self) {
        if !self.crash_recovery_enabled {
            return;
        }
        let sess_dir = crate::recovery::session_dir(&self.recovery_dir, &self.recovery_session_id);
        let active_tab_id = self
            .tabs
            .get(self.active_tab)
            .map(|t| t.tab_id)
            .unwrap_or(0);
        if self.history.has_unsaved_edits {
            let id = format!("tab_{active_tab_id}");
            let title = self
                .file_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Untitled".to_string());
            if self.is_markdown_tab()
                && !Self::is_epub_path(&self.file_path)
                && !Self::is_word_path(&self.file_path)
            {
                let kind = if Self::is_latex_path(&self.file_path) {
                    "latex"
                } else {
                    "markdown"
                };
                let text = if let Some(ref ed) = self.md_editor {
                    ed.to_text()
                } else {
                    self.md_source.clone().unwrap_or_default()
                };
                if !text.is_empty() {
                    let _ = crate::recovery::save_recovery_snapshot_with_flags(
                        &sess_dir,
                        &id,
                        &self.file_path,
                        kind,
                        &title,
                        text.as_bytes(),
                        false,
                        false,
                    );
                }
            } else if let Some(doc) = self.doc.as_ref() {
                let on_disk_ok = self.file_path.as_os_str().is_empty()
                    || std::fs::metadata(&self.file_path)
                        .map(|m| m.len() as usize <= crate::recovery::MAX_RECOVERY_PDF_BYTES)
                        .unwrap_or(true);
                if on_disk_ok {
                    if let Ok(bytes) = doc.save_to_bytes() {
                        if !bytes.is_empty() && bytes.len() <= crate::recovery::MAX_RECOVERY_PDF_BYTES {
                            let _ = crate::recovery::save_recovery_snapshot_with_flags(
                                &sess_dir,
                                &id,
                                &self.file_path,
                                "pdf",
                                &title,
                                &bytes,
                                self.history.redacted,
                                self.history.metadata_scrubbed,
                            );
                        }
                    }
                }
            }
        }
        // Also snapshot inactive dirty tabs (both Markdown/LaTeX and PDF <= 64 MB)
        for (idx, tab) in self.tabs.iter().enumerate() {
            if idx == self.active_tab || !tab.history.has_unsaved_edits {
                continue;
            }
            let id = format!("tab_{}", tab.tab_id);
            let title = tab
                .file_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Untitled".to_string());
            if tab.markdown_doc.is_some()
                && !Self::is_epub_path(&tab.file_path)
                && !Self::is_word_path(&tab.file_path)
            {
                let kind = if Self::is_latex_path(&tab.file_path) {
                    "latex"
                } else {
                    "markdown"
                };
                let text = tab.md_source.as_deref().unwrap_or("");
                if !text.is_empty() {
                    let _ = crate::recovery::save_recovery_snapshot_with_flags(
                        &sess_dir,
                        &id,
                        &tab.file_path,
                        kind,
                        &title,
                        text.as_bytes(),
                        false,
                        false,
                    );
                }
            } else if let Some(doc) = tab.doc.as_ref() {
                let on_disk_ok = tab.file_path.as_os_str().is_empty()
                    || std::fs::metadata(&tab.file_path)
                        .map(|m| m.len() as usize <= crate::recovery::MAX_RECOVERY_PDF_BYTES)
                        .unwrap_or(true);
                if on_disk_ok {
                    if let Ok(bytes) = doc.save_to_bytes() {
                        if !bytes.is_empty() && bytes.len() <= crate::recovery::MAX_RECOVERY_PDF_BYTES {
                            let _ = crate::recovery::save_recovery_snapshot_with_flags(
                                &sess_dir,
                                &id,
                                &tab.file_path,
                                "pdf",
                                &title,
                                &bytes,
                                tab.history.redacted,
                                tab.history.metadata_scrubbed,
                            );
                        }
                    }
                }
            }
        }
    }

    /// Removes the active tab's crash-recovery snapshot (called after successful save).
    pub(super) fn clear_active_tab_recovery(&self) {
        if let Some(tab) = self.tabs.get(self.active_tab) {
            let sess_dir = crate::recovery::session_dir(&self.recovery_dir, &self.recovery_session_id);
            crate::recovery::clear_recovery_snapshot(&sess_dir, &format!("tab_{}", tab.tab_id));
        }
    }

    /// Restores all pending crash-recovery entries into tabs marked with `has_unsaved_edits = true`
    /// so the user can review and press `Ctrl+S` to save over the original file.
    pub(super) fn restore_pending_recovery(&mut self) -> usize {
        let entries = std::mem::take(&mut self.pending_recovery);
        if entries.is_empty() {
            self.status_notice = Some("No pending crash-recovery documents to restore".to_string());
            self.request_redraw();
            return 0;
        }
        let mut restored = 0usize;
        for entry in entries {
            let Ok(payload) = std::fs::read(&entry.payload_path) else {
                continue;
            };
            match entry.doc_kind.as_str() {
                "markdown" | "latex" => {
                    let src = String::from_utf8_lossy(&payload).into_owned();
                    let target_path = if entry.orig_path.as_os_str().is_empty() {
                        PathBuf::from(if entry.doc_kind == "latex" {
                            "recovered.tex"
                        } else {
                            "recovered.md"
                        })
                    } else {
                        entry.orig_path.clone()
                    };
                    let parsed = if entry.doc_kind == "latex" {
                        crate::latex::parse_latex(&src, &entry.tab_title, target_path.parent())
                    } else {
                        crate::markdown::parse_markdown(&src, &entry.tab_title)
                    };
                    if self.open_recovered_markdown_tab(target_path, src, parsed) {
                        restored += 1;
                        crate::recovery::clear_recovery_entry(&self.recovery_dir, &entry);
                    }
                }
                "pdf" => {
                    let target_path = if entry.orig_path.as_os_str().is_empty() {
                        PathBuf::from("recovered.pdf")
                    } else {
                        entry.orig_path.clone()
                    };
                    match self.open_bytes_in_new_tab(payload, target_path) {
                        Ok(()) => {
                            self.history.redacted = entry.redacted;
                            self.history.metadata_scrubbed = entry.metadata_scrubbed;
                            restored += 1;
                            crate::recovery::clear_recovery_entry(&self.recovery_dir, &entry);
                        }
                        Err(e) if PdfEngine::is_password_error(&e) => {
                            if self.pending_encrypted_recovery.is_none() {
                                self.pending_encrypted_recovery = Some(entry.clone());
                                self.input_mode = InputMode::PasswordPrompt {
                                    path: entry.payload_path.clone(),
                                    password_input: String::new(),
                                    attempts_left: 3,
                                    open_in_new_tab: true,
                                };
                            } else {
                                self.pending_recovery.push(entry);
                            }
                        }
                        Err(_) => {}
                    }
                }
                _ => {}
            }
        }
        if self.pending_encrypted_recovery.is_some() {
            let fname = self
                .pending_encrypted_recovery
                .as_ref()
                .map(|e| e.tab_title.clone())
                .unwrap_or_else(|| "recovered.pdf".to_string());
            self.status_notice = Some(format!(
                "Enter password to restore encrypted recovery backup '{fname}'"
            ));
        } else {
            self.status_notice = Some(if restored > 0 {
                format!("Restored {restored} recovered document(s) — review and press Ctrl+S to save")
            } else {
                "Could not restore any crash-recovery snapshots".to_string()
            });
        }
        self.update_title_bar();
        self.request_redraw();
        restored
    }

    /// Discards all stale crash-recovery snapshots from disk (preserving live sessions of other windows).
    pub(super) fn dismiss_pending_recovery(&mut self) {
        self.pending_recovery.clear();
        self.pending_encrypted_recovery = None;
        crate::recovery::dismiss_stale_recovery_snapshots(
            &self.recovery_dir,
            Some(&self.recovery_session_id),
        );
        self.status_notice = Some("Dismissed crash-recovery snapshots".to_string());
        self.request_redraw();
    }

    pub(super) fn invalidate_page_caches(&mut self) {
        if let Some(old) = self.cached_page.take() {
            if old.pixels.capacity() > self.spare_pixel_buf.capacity() {
                self.spare_pixel_buf = old.pixels;
            }
        }
        self.cached_second_page = None;
        self.second_page_draw_rect = None;
        for (_, old) in self.continuous_page_cache.drain() {
            if old.pixels.capacity() > self.spare_pixel_buf.capacity() {
                self.spare_pixel_buf = old.pixels;
            }
        }
        self.continuous_page_cache.shrink_to_fit();
        self.continuous_draw_rects.clear();
        for (_, old_tile) in self.tile_cache.drain() {
            if old_tile.pixels.capacity() > self.spare_pixel_buf.capacity() {
                self.spare_pixel_buf = old_tile.pixels;
            }
        }
        self.tile_cache.shrink_to_fit();
        self.tile_form_copy = None;
        self.comic.page_cache.clear();
        self.comic.page_cache.shrink_to_fit();
        self.comic.scaled_cache.clear();
        self.comic.scaled_cache.shrink_to_fit();
        self.comic.thumb_cache.clear();
        self.comic.thumb_cache.shrink_to_fit();
        self.comic.page_dims.clear();
        self.comic.page_dims.shrink_to_fit();
        self.comic.strip_rects.clear();
        self.comic.strip_rects.shrink_to_fit();
        // RAM rule: Character boxes for the current page only; free immediately on page/cache invalidation.
        self.cached_char_boxes = None;
        self.cached_text_view = None;
        self.active_note_popover = None;
        self.annot_context_menu = None;
        self.hovered_form_field = None;
        if let Some(ref mut cmp) = self.compare_mode {
            cmp.invalidate_caches();
        }
        if let Some(ref mut d) = self.deskew_bar {
            d.preview_cache = None;
        }
        self.selected_text.clear();
        self.selected_text_page = None;
        self.selected_text_rects.clear();
    }

    pub(super) fn trim_snapshot_stack(stack: &mut VecDeque<UndoSnapshot>) {
        while stack.len() > MAX_UNDO_STATES {
            stack.pop_front();
        }
        let mut total: usize = stack.iter().map(UndoSnapshot::byte_len).sum();
        while stack.len() > 1 && total > UNDO_BYTES_BUDGET {
            if let Some(old) = stack.pop_front() {
                total = total.saturating_sub(old.byte_len());
            }
        }
        // Keep at most MAX_DISK_UNDO_FILES temporary disk-backed undo files per stack.
        // Drop the evicted DiskSnapshot AND everything older than it (`..=pos`) so earlier
        // relative deltas (PageRotate/PageMove) can never replay against the wrong base revision.
        let mut disk_count = stack
            .iter()
            .filter(|s| matches!(s.delta, Some(UndoDelta::DiskSnapshot(_))))
            .count();
        while disk_count > MAX_DISK_UNDO_FILES {
            if let Some(pos) = stack
                .iter()
                .position(|s| matches!(s.delta, Some(UndoDelta::DiskSnapshot(_))))
            {
                stack.drain(..=pos);
                disk_count = stack
                    .iter()
                    .filter(|s| matches!(s.delta, Some(UndoDelta::DiskSnapshot(_))))
                    .count();
            } else {
                break;
            }
        }
        stack.shrink_to(MAX_UNDO_STATES);
    }

    /// Enforces the 64 MB `UNDO_BYTES_BUDGET` across BOTH `undo_stack` and `redo_stack`
    /// combined, evicting oldest entries from the secondary stack first, then the primary
    /// stack (while always preserving at least 1 snapshot in `primary` so large PDFs keep
    /// 1-step undo/redo).
    pub(super) fn trim_combined_undo_budget(
        primary: &mut VecDeque<UndoSnapshot>,
        secondary: &mut VecDeque<UndoSnapshot>,
    ) {
        Self::trim_snapshot_stack(primary);
        Self::trim_snapshot_stack(secondary);
        let mut total: usize = primary.iter().map(UndoSnapshot::byte_len).sum::<usize>()
            + secondary.iter().map(UndoSnapshot::byte_len).sum::<usize>();
        while !secondary.is_empty() && total > UNDO_BYTES_BUDGET {
            if let Some(old) = secondary.pop_front() {
                total = total.saturating_sub(old.byte_len());
            }
        }
        while primary.len() > 1 && total > UNDO_BYTES_BUDGET {
            if let Some(old) = primary.pop_front() {
                total = total.saturating_sub(old.byte_len());
            }
        }
    }

    #[cfg(test)]
    pub(super) fn undo_redo_total_bytes(&self) -> usize {
        self.history.undo_stack.iter().map(UndoSnapshot::byte_len).sum::<usize>()
            + self.history.redo_stack.iter().map(UndoSnapshot::byte_len).sum::<usize>()
    }

    /// Exports a single page (`page_idx`) into a tiny standalone PDF byte buffer (~1/N RAM, ~15 ms)
    /// so single-page edits never serialize a 180 MB document for Undo/Redo.
    pub(super) fn export_single_page_bytes(&self, page_idx: u16) -> Option<Vec<u8>> {
        let doc = self.doc.as_ref()?;
        if page_idx >= doc.pages().len() {
            return None;
        }
        let mut tmp = self.engine.pdfium().ok()?.create_new_pdf().ok()?;
        tmp.pages_mut()
            .copy_page_from_document(doc, page_idx, 0)
            .ok()?;
        tmp.save_to_bytes().ok()
    }

    fn capture_snapshot(&self, include_pdf_bytes: bool) -> Option<UndoSnapshot> {
        let pdf_bytes = if include_pdf_bytes {
            let doc = self.doc.as_ref()?;
            Some(doc.save_to_bytes().ok()?)
        } else {
            None
        };
        Some(UndoSnapshot {
            pdf_bytes,
            delta: None,
            bookmarks: self.outline.bookmarks.clone(),
            bw_pages: self.history.bw_pages.clone(),
            roman_end: self.outline.roman_end,
            skip_pages: self.outline.skip_pages,
            redacted: self.history.redacted,
            generation: self.history.undo_generation,
        })
    }

    fn push_delta_snapshot(&mut self, delta: UndoDelta) {
        if let Some(mut snap) = self.capture_snapshot(false) {
            snap.delta = Some(delta);
            self.history.redo_stack.clear();
            self.history.redo_stack.shrink_to_fit();
            self.history.undo_stack.push_back(snap);
            Self::trim_snapshot_stack(&mut self.history.undo_stack);
            self.history.bump_generation();
        }
    }

    /// Captures a 0-byte-PDF command-pattern transform diff for Tier 2 Move/Resize/Rotate
    /// so object transforms undo/redo instantly without cloning document bytes.
    pub(super) fn push_object_transform_undo(
        &mut self,
        page_idx: u16,
        obj_idx: usize,
        forward_mat: crate::page_edit::AffineMatrix,
        inv_mat: crate::page_edit::AffineMatrix,
    ) {
        self.push_delta_snapshot(UndoDelta::ObjectTransform(ObjectTransformUndo {
            page_idx,
            obj_idx,
            apply_mat: inv_mat,
            counter_mat: forward_mat,
        }));
    }

    /// Captures a 0-byte O(1) delta for rotating a single page.
    pub(super) fn push_page_rotate_undo(
        &mut self,
        page_idx: u16,
        old_rot: PdfPageRenderRotation,
        new_rot: PdfPageRenderRotation,
    ) {
        self.push_delta_snapshot(UndoDelta::PageRotate {
            page_idx,
            old_rot,
            new_rot,
        });
    }

    /// Captures a 0-byte O(1) delta for moving a page from `from_idx` to `to_idx`.
    pub(super) fn push_page_move_undo(&mut self, from_idx: u16, to_idx: u16) {
        self.push_delta_snapshot(UndoDelta::PageMove { from_idx, to_idx });
    }

    /// Captures a 0-byte delta for inserting a new page at `page_idx` (Undo deletes it).
    pub(super) fn push_page_inserted_undo(&mut self, page_idx: u16) {
        self.push_delta_snapshot(UndoDelta::PageInserted { page_idx });
    }

    /// Captures a single-page delta before deleting `page_idx` (Undo re-inserts it).
    /// Returns `true` only when single-page delta undo (`PageSnapshot` / `PageDeleted`) is safe:
    /// the file on disk is very large (`>= 16 MB`) AND has no bookmarks, AcroForm fields, or
    /// internal links whose page object references would be broken by replacing a page copy.
    /// Normal-sized files always use full-document undo so bookmarks, links, and forms stay intact.
    fn can_use_single_page_delta_undo(&self) -> bool {
        const SINGLE_PAGE_DELTA_MIN_BYTES: usize = 16 * 1024 * 1024;
        let is_very_large = !self.file_path.as_os_str().is_empty()
            && std::fs::metadata(&self.file_path)
                .map(|m| m.len() as usize >= SINGLE_PAGE_DELTA_MIN_BYTES)
                .unwrap_or(false);
        if !is_very_large {
            return false;
        }
        if !self.outline.bookmarks.is_empty() {
            return false;
        }
        let Some(doc) = self.doc.as_ref() else {
            return false;
        };
        if doc.bookmarks().iter().next().is_some() {
            return false;
        }
        if doc.form().is_some() {
            return false;
        }
        for page in doc.pages().iter() {
            for link in page.links().iter() {
                if matches!(
                    link.action(),
                    Some(pdfium_render::prelude::PdfAction::LocalDestination(_))
                ) {
                    return false;
                }
            }
        }
        true
    }

    pub(super) fn push_page_deleted_undo(&mut self, page_idx: u16) {
        if self.can_use_single_page_delta_undo() {
            if let Some(single_page_pdf) = self.export_single_page_bytes(page_idx) {
                self.push_delta_snapshot(UndoDelta::PageDeleted {
                    page_idx,
                    single_page_pdf,
                });
                return;
            }
        }
        self.push_undo_snapshot();
    }

    /// Captures an undo snapshot before editing `page_idx`. Uses full-document undo for normal
    /// files (and any file with bookmarks, internal links, or form fields) so cross-page
    /// references are never orphaned; uses lightweight single-page delta undo only on very large
    /// (`>= 16 MB`) documents without bookmarks, links, or forms.
    pub(super) fn push_page_undo_snapshot(&mut self, page_idx: u16) {
        if self.can_use_single_page_delta_undo() {
            if let Some(single_page_pdf) = self.export_single_page_bytes(page_idx) {
                self.push_delta_snapshot(UndoDelta::PageSnapshot {
                    page_idx,
                    single_page_pdf,
                });
                return;
            }
        }
        self.push_undo_snapshot();
    }

    /// Removes leftover `micropdf-undo.micropdf-save-<pid>-*` temp files from prior crashed
    /// MicroPDF processes while preserving files owned by currently running windows.
    pub(super) fn sweep_stale_disk_undo_files() {
        let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else {
            return;
        };
        let my_pid = std::process::id();
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let Some(rest) = name.strip_prefix("micropdf-undo.micropdf-save-") else {
                continue;
            };
            let pid_opt = rest.split('-').next().and_then(|s| s.parse::<u32>().ok());
            match pid_opt {
                Some(pid) if pid == my_pid || crate::recovery::is_process_alive(pid) => continue,
                _ => {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
    }

    /// Streams the active PDF directly to a private temporary file on disk (0 B RAM) for
    /// disk-backed Undo/Redo on large (`>= 16 MB`) documents with bookmarks, links, or forms.
    fn spill_doc_to_disk_undo(&self) -> Option<std::sync::Arc<DiskUndoFile>> {
        let doc = self.doc.as_ref()?;
        let placeholder = std::env::temp_dir().join("micropdf-undo.pdf");
        let temp_path = PdfEngine::save_doc_to_temp_next_to(doc, &placeholder).ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&temp_path, std::fs::Permissions::from_mode(0o600));
        }
        Some(std::sync::Arc::new(DiskUndoFile { path: temp_path }))
    }

    /// Captures the current document's serialized PDF AND metadata onto `self.history.undo_stack`.
    /// For files `>= 16 MB` on disk (including `> 64 MB` files with bookmarks, links, or forms),
    /// streams a disk-backed snapshot (0 B RAM, up to 3 steps) instead of allocating tens of MB in
    /// RAM or silently losing undo. If disk spill fails, always warns the user immediately.
    pub(super) fn push_undo_snapshot(&mut self) {
        const DISK_UNDO_MIN_BYTES: usize = 16 * 1024 * 1024;
        let use_disk_undo = !self.file_path.as_os_str().is_empty()
            && std::fs::metadata(&self.file_path)
                .map(|m| m.len() as usize >= DISK_UNDO_MIN_BYTES)
                .unwrap_or(false);
        if use_disk_undo {
            if let Some(disk_file) = self.spill_doc_to_disk_undo() {
                self.push_delta_snapshot(UndoDelta::DiskSnapshot(disk_file));
                return;
            }
            self.history.undo_stack.clear();
            self.history.undo_stack.shrink_to_fit();
            self.history.redo_stack.clear();
            self.history.redo_stack.shrink_to_fit();
            self.history.bump_generation();
            self.status_notice = Some(
                "Warning: Could not create disk undo backup for this large file — this edit cannot be undone."
                    .to_string(),
            );
            return;
        }
        if let Some(snap) = self.capture_snapshot(true) {
            self.history.redo_stack.clear();
            self.history.redo_stack.shrink_to_fit();
            self.history.undo_stack.push_back(snap);
            Self::trim_snapshot_stack(&mut self.history.undo_stack);
            self.history.bump_generation();
        }
    }

    /// Captures a 0-byte-PDF metadata-only snapshot (for bookmark add/edit/delete/reorder/indent/import)
    /// so metadata edits are also Undoable & Redoable without allocating PDF bytes.
    pub(super) fn push_metadata_undo_snapshot(&mut self) {
        if let Some(snap) = self.capture_snapshot(false) {
            self.history.redo_stack.clear();
            self.history.redo_stack.shrink_to_fit();
            self.history.undo_stack.push_back(snap);
            Self::trim_snapshot_stack(&mut self.history.undo_stack);
            self.history.bump_generation();
        }
    }

    fn apply_snapshot(&mut self, snap: UndoSnapshot, push_target_is_redo: bool) -> Result<(), String> {
        let needs_pdf_reload = snap.pdf_bytes.is_some();
        let mut current_snap = self.capture_snapshot(needs_pdf_reload);
        if let Some(delta) = snap.delta {
            match delta {
                UndoDelta::ObjectTransform(tr) => {
                    if let Some(doc) = self.doc.as_mut() {
                        crate::page_edit::transform_page_object(doc, tr.page_idx, tr.obj_idx, tr.apply_mat)
                            .map_err(|e| e.to_string())?;
                        self.invalidate_page_caches();
                        self.grid.thumbnail_cache.clear();
                        if let Some(ref mut cur) = current_snap {
                            cur.delta = Some(UndoDelta::ObjectTransform(ObjectTransformUndo {
                                page_idx: tr.page_idx,
                                obj_idx: tr.obj_idx,
                                apply_mat: tr.counter_mat,
                                counter_mat: tr.apply_mat,
                            }));
                        }
                    }
                }
                UndoDelta::PageRotate { page_idx, old_rot, new_rot } => {
                    if let Some(doc) = self.doc.as_mut() {
                        if let Ok(mut page) = doc.pages_mut().get(page_idx) {
                            page.set_rotation(old_rot);
                        }
                        self.invalidate_page_caches();
                        self.grid.thumbnail_cache.remove(&page_idx);
                        if let Some(ref mut cur) = current_snap {
                            cur.delta = Some(UndoDelta::PageRotate {
                                page_idx,
                                old_rot: new_rot,
                                new_rot: old_rot,
                            });
                        }
                    }
                }
                UndoDelta::PageMove { from_idx, to_idx } => {
                    if let Some(doc) = self.doc.as_mut() {
                        self.engine
                            .move_page_in_doc(doc, to_idx, from_idx)
                            .map_err(|e| e.to_string())?;
                        self.invalidate_page_caches();
                        self.grid.thumbnail_cache.clear();
                        if let Some(ref mut cur) = current_snap {
                            cur.delta = Some(UndoDelta::PageMove {
                                from_idx: to_idx,
                                to_idx: from_idx,
                            });
                        }
                    }
                }
                UndoDelta::PageSnapshot { page_idx, single_page_pdf } => {
                    let cur_page_bytes = self.export_single_page_bytes(page_idx);
                    if let Some(doc) = self.doc.as_mut() {
                        let saved_page_doc = self
                            .engine
                            .load_pdf_from_bytes_safe(single_page_pdf)
                            .map_err(|e| e.to_string())?;
                        doc.pages_mut()
                            .copy_page_from_document(&saved_page_doc, 0, page_idx)
                            .map_err(|e| format!("Failed to restore page snapshot: {e}"))?;
                        if let Ok(old_page) = doc.pages_mut().get(page_idx + 1) {
                            old_page
                                .delete()
                                .map_err(|e| format!("Failed to remove displaced page: {e}"))?;
                        }
                        self.invalidate_page_caches();
                        self.grid.thumbnail_cache.remove(&page_idx);
                        if let Some(bytes) = cur_page_bytes {
                            if let Some(cur) = current_snap.as_mut() {
                                cur.delta = Some(UndoDelta::PageSnapshot {
                                    page_idx,
                                    single_page_pdf: bytes,
                                });
                            }
                        } else {
                            current_snap = None;
                        }
                    }
                }
                UndoDelta::PageInserted { page_idx } => {
                    let removed_bytes = self.export_single_page_bytes(page_idx);
                    if let Some(doc) = self.doc.as_mut() {
                        if let Ok(p) = doc.pages_mut().get(page_idx) {
                            p.delete().map_err(|e| format!("Failed to undo page insert: {e}"))?;
                        }
                        let new_total = doc.pages().len();
                        if self.view.current_page_index >= new_total && new_total > 0 {
                            self.view.current_page_index = new_total - 1;
                        }
                        self.invalidate_page_caches();
                        self.grid.thumbnail_cache.clear();
                        if let Some(bytes) = removed_bytes {
                            if let Some(cur) = current_snap.as_mut() {
                                cur.delta = Some(UndoDelta::PageDeleted {
                                    page_idx,
                                    single_page_pdf: bytes,
                                });
                            }
                        } else {
                            current_snap = None;
                        }
                    }
                }
                UndoDelta::PageDeleted { page_idx, single_page_pdf } => {
                    if let Some(doc) = self.doc.as_mut() {
                        let saved_page_doc = self
                            .engine
                            .load_pdf_from_bytes_safe(single_page_pdf)
                            .map_err(|e| e.to_string())?;
                        let insert_at = page_idx.min(doc.pages().len());
                        doc.pages_mut()
                            .copy_page_from_document(&saved_page_doc, 0, insert_at)
                            .map_err(|e| format!("Failed to restore deleted page: {e}"))?;
                        self.invalidate_page_caches();
                        self.grid.thumbnail_cache.clear();
                        if let Some(ref mut cur) = current_snap {
                            cur.delta = Some(UndoDelta::PageInserted {
                                page_idx: insert_at,
                            });
                        }
                    }
                }
                UndoDelta::DiskSnapshot(disk_file) => {
                    let cur_disk = self.spill_doc_to_disk_undo();
                    let bytes = std::fs::read(&disk_file.path)
                        .map_err(|e| format!("Failed to read disk undo snapshot: {e}"))?;
                    let restored_doc = self
                        .engine
                        .load_pdf_from_bytes_safe_with_password(
                            bytes,
                            self.history.pdf_password.as_ref().map(|p| p.as_str()),
                        )
                        .map_err(|e| e.to_string())?;
                    let new_total = restored_doc.pages().len();
                    if self.view.current_page_index >= new_total && new_total > 0 {
                        self.view.current_page_index = new_total - 1;
                    }
                    self.doc = Some(restored_doc);
                    self.invalidate_page_caches();
                    self.grid.thumbnail_cache.clear();
                    if let Some(d) = cur_disk {
                        if let Some(ref mut cur) = current_snap {
                            cur.delta = Some(UndoDelta::DiskSnapshot(d));
                        }
                    } else {
                        current_snap = None;
                    }
                }
            }
        } else if let Some(bytes) = snap.pdf_bytes {
            let restored_doc = self
                .engine
                .load_pdf_from_bytes_safe_with_password(
                    bytes,
                    self.history.pdf_password.as_ref().map(|p| p.as_str()),
                )
                .map_err(|e| e.to_string())?;
            let new_total = restored_doc.pages().len();
            if self.view.current_page_index >= new_total && new_total > 0 {
                self.view.current_page_index = new_total - 1;
            }
            self.doc = Some(restored_doc);
            self.invalidate_page_caches();
            self.grid.thumbnail_cache.clear();
        }
        if self.mouse_mode == MouseMode::EditObject {
            self.refresh_object_editor_index();
        }
        let bookmarks_changed = self.outline.bookmarks != snap.bookmarks;
        self.outline.bookmarks = snap.bookmarks;
        if bookmarks_changed {
            self.outline.bookmarks_dirty = true;
        }
        self.outline.selected_bookmark = self
            .outline
            .selected_bookmark
            .filter(|&i| i < self.outline.bookmarks.len())
            .or_else(|| if self.outline.bookmarks.is_empty() { None } else { Some(0) });
        self.history.bw_pages = snap.bw_pages;
        self.outline.roman_end = snap.roman_end;
        self.outline.skip_pages = snap.skip_pages;
        self.history.redacted = snap.redacted;
        self.history.undo_generation = snap.generation;
        self.history.has_unsaved_edits = self.history.undo_generation != self.history.saved_undo_generation;
        self.grid.selected_thumbs.clear();

        if let Some(cur) = current_snap {
            if push_target_is_redo {
                self.history.redo_stack.push_back(cur);
                Self::trim_combined_undo_budget(
                    &mut self.history.redo_stack,
                    &mut self.history.undo_stack,
                );
            } else {
                self.history.undo_stack.push_back(cur);
                Self::trim_combined_undo_budget(
                    &mut self.history.undo_stack,
                    &mut self.history.redo_stack,
                );
            }
        }
        Ok(())
    }

    /// Pops the latest snapshot from `self.history.undo_stack`, pushes the current state to `self.history.redo_stack`,
    /// and restores both PDF bytes (when modified) and all document metadata.
    pub(super) fn perform_undo(&mut self) {
        let Some(prev_snap) = self.history.undo_stack.pop_back() else {
            self.status_notice = Some("Nothing to undo (0 steps left)".to_string());
            self.update_title_bar();
            self.request_redraw();
            return;
        };
        match self.apply_snapshot(prev_snap, true) {
            Ok(()) => {
                let steps_left = self.history.undo_stack.len();
                self.status_notice = Some(format!(
                    "Undo successful ({steps_left} undo / {} redo)",
                    self.history.redo_stack.len()
                ));
            }
            Err(e) => {
                self.status_notice = Some(format!("Undo failed: {e}"));
            }
        }
        self.update_title_bar();
        self.request_redraw();
    }

    /// Pops the latest snapshot from `self.history.redo_stack`, pushes the current state to `self.history.undo_stack`,
    /// and re-applies both PDF bytes (when modified) and all document metadata.
    pub(super) fn perform_redo(&mut self) {
        let Some(next_snap) = self.history.redo_stack.pop_back() else {
            self.status_notice = Some("Nothing to redo (0 steps left)".to_string());
            self.update_title_bar();
            self.request_redraw();
            return;
        };
        match self.apply_snapshot(next_snap, false) {
            Ok(()) => {
                let redo_left = self.history.redo_stack.len();
                self.status_notice = Some(format!(
                    "Redo successful ({} undo / {redo_left} redo)",
                    self.history.undo_stack.len()
                ));
            }
            Err(e) => {
                self.status_notice = Some(format!("Redo failed: {e}"));
            }
        }
        self.update_title_bar();
        self.request_redraw();
    }

    pub(super) fn total_pages(&self) -> u16 {
        if let Some(ref c) = self.comic.doc {
            c.page_count().min(u16::MAX as usize) as u16
        } else {
            self.doc.as_ref().map(|d| d.pages().len()).unwrap_or(0)
        }
    }

    pub(super) fn rotation_degrees_of_page(page: &PdfPage<'_>) -> i32 {
        match page.rotation().unwrap_or(PdfPageRenderRotation::None) {
            PdfPageRenderRotation::None => 0,
            PdfPageRenderRotation::Degrees90 => 90,
            PdfPageRenderRotation::Degrees180 => 180,
            PdfPageRenderRotation::Degrees270 => 270,
        }
    }

    pub(super) fn page_rotation_degrees(&self, page_idx: u16) -> i32 {
        let Some(doc) = self.doc.as_ref() else {
            return 0;
        };
        let Ok(page) = doc.pages().get(page_idx) else {
            return 0;
        };
        Self::rotation_degrees_of_page(&page)
    }

    pub(super) fn filename_display(&self) -> String {
        if !self.has_any_document() && self.file_path.as_os_str().is_empty() {
            return "No PDF Open".to_string();
        }
        self.file_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("document.pdf")
            .to_string()
    }

    pub(super) fn format_rail_width_px(&self, scale_factor: f64) -> u32 {
        if self.ui_skin.is_docubench()
            || self.is_fullscreen
            || self.is_presentation
            || self.tabs.is_empty()
            || self.showing_today_tab
            || self.showing_quran_tab
            || (self.is_showing_landing_page() && self.should_show_quran_landing())
        {
            return 0;
        }
        (38.0 * scale_factor).round() as u32
    }

    pub(super) fn format_rail_items(&self) -> Vec<(Option<super::theme::DocKind>, usize)> {
        use super::theme::DocKind;
        if self.tabs.is_empty() {
            return Vec::new();
        }
        let mut out = vec![(None, self.tabs.len())];
        for kind in [
            DocKind::Pdf,
            DocKind::Word,
            DocKind::Comic,
            DocKind::Epub,
            DocKind::Markdown,
            DocKind::LaTeX,
        ] {
            let count = (0..self.tabs.len())
                .filter(|&i| self.tab_doc_kind(i) == kind)
                .count();
            if count > 0 {
                out.push((Some(kind), count));
            }
        }
        out
    }

    pub(super) fn visible_tab_indices(&self) -> Vec<usize> {
        match self.tab_format_filter {
            None => (0..self.tabs.len()).collect(),
            Some(kind) => (0..self.tabs.len())
                .filter(|&i| self.tab_doc_kind(i) == kind)
                .collect(),
        }
    }

    pub(super) fn docubench_nav_rail_width_px(&self, scale_factor: f64) -> u32 {
        if !self.ui_skin.is_docubench()
            || self.is_fullscreen
            || self.is_presentation
            || self.active_screen() != super::screen::ActiveScreen::Document
        {
            return 0;
        }
        ((DOCUBENCH_LEFT_RAIL_WIDTH_LOGICAL as f64) * scale_factor).round() as u32
    }

    pub(super) fn left_rail_width_px(&self, scale_factor: f64) -> u32 {
        if self.ui_skin.is_docubench() {
            self.docubench_nav_rail_width_px(scale_factor)
        } else {
            self.format_rail_width_px(scale_factor)
        }
    }

    pub(super) fn sidebar_panel_width_px(&self, scale_factor: f64) -> u32 {
        if self.is_fullscreen || self.is_presentation || !self.show_bookmarks {
            return 0;
        }
        if self.ui_skin.is_docubench() {
            return if self.active_screen() == super::screen::ActiveScreen::Document {
                ((DOCUBENCH_LEFT_SIDEBAR_WIDTH_LOGICAL as f64) * scale_factor).round() as u32
            } else {
                0
            };
        }
        let base_w = if self.is_distinct_epub_mode() {
            320.0
        } else if self.is_distinct_comic_mode() {
            220.0
        } else {
            SIDEBAR_WIDTH_LOGICAL as f64
        };
        (base_w * scale_factor).round() as u32
    }

    pub(super) fn sidebar_width_px(&self, scale_factor: f64) -> u32 {
        if self.is_fullscreen || self.is_presentation {
            return 0;
        }
        self.left_rail_width_px(scale_factor) + self.sidebar_panel_width_px(scale_factor)
    }

    pub(super) fn uses_docubench_search_sidebar(&self) -> bool {
        self.ui_skin.is_docubench()
            && self.active_screen() == super::screen::ActiveScreen::Document
            && !self.is_comic_tab()
    }

    pub(super) fn open_find_ui(&mut self) {
        if self.doc.is_none() && !self.is_markdown_tab() {
            return;
        }
        self.input_mode = InputMode::SearchText {
            query_input: self.search.query.clone(),
        };
        self.search.bar_focused = true;
        self.status_notice = None;
        if self.uses_docubench_search_sidebar() {
            self.left_sidebar_panel = super::left_rail::LeftSidebarPanel::Search;
            self.show_bookmarks = true;
            self.left_search_scroll = 0;
            self.invalidate_page_caches();
        }
        self.update_title_bar();
        self.request_redraw();
    }

    pub(super) fn menu_bar_height_px(&self, scale_factor: f64) -> u32 {
        if self.is_fullscreen || self.is_presentation {
            return 0;
        }
        let logical = if self.ui_skin.is_docubench() {
            DOCUBENCH_ROW1_HEIGHT_LOGICAL
        } else {
            MENU_BAR_HEIGHT_LOGICAL
        };
        ((logical as f64) * scale_factor).round() as u32
    }

    pub(super) fn uses_custom_titlebar_controls(&self) -> bool {
        !cfg!(target_os = "macos") && !self.is_fullscreen && !self.is_presentation
    }

    /// Returns `(x, y, size)` for the clickable MicroPDF app logo on the unified top bar.
    pub(super) fn app_logo_rect_px(&self, menu_bar_h: u32, scale_factor: f64) -> Option<(i32, i32, u32)> {
        if self.is_fullscreen || self.is_presentation || menu_bar_h == 0 {
            return None;
        }
        let s = scale_factor as f32;
        let sz = (20.0 * s).round().clamp(16.0, (menu_bar_h.saturating_sub(6) as f32).max(16.0)) as u32;
        let y = ((menu_bar_h.saturating_sub(sz)) / 2) as i32;
        #[cfg(target_os = "macos")]
        let x = (74.0 * s).round() as i32;
        #[cfg(not(target_os = "macos"))]
        let x = (7.0 * s).round() as i32;
        Some((x, y, sz))
    }

    /// Left horizontal inset on the unified Title + Menu + Toolbar bar:
    /// - macOS: clears native traffic lights + clickable MicroPDF logo (~100px logical).
    /// - Windows/Linux: clears clickable MicroPDF logo (~32px logical).
    pub(super) fn menu_bar_left_inset_px(&self, scale_factor: f64) -> i32 {
        if self.is_fullscreen || self.is_presentation {
            return 0;
        }
        #[cfg(target_os = "macos")]
        {
            (100.0 * scale_factor).round() as i32
        }
        #[cfg(not(target_os = "macos"))]
        {
            (32.0 * scale_factor).round() as i32
        }
    }

    /// Right-side width reserved for custom Minimize / Maximize / Close buttons on Windows & Linux.
    pub(super) fn window_controls_width_px(&self, scale_factor: f64) -> i32 {
        if !self.uses_custom_titlebar_controls() {
            return 0;
        }
        let btn_w = (38.0 * scale_factor).round() as i32;
        btn_w * 3 + (6.0 * scale_factor).round() as i32
    }

    pub(super) fn tab_bar_height_px(&self, scale_factor: f64) -> u32 {
        if self.is_fullscreen || self.is_presentation {
            return 0;
        }
        if self.ui_skin.is_docubench() {
            if self.active_screen() == super::screen::ActiveScreen::Document {
                ((DOCUBENCH_ROW2_HEIGHT_LOGICAL as f64)
                    * (self.menubar_height_scale as f64)
                    * scale_factor)
                    .round() as u32
            } else {
                0
            }
        } else {
            ((TAB_BAR_HEIGHT_LOGICAL as f64) * scale_factor).round() as u32
        }
    }

    pub(super) fn top_bars_height_px(&self, scale_factor: f64) -> u32 {
        self.menu_bar_height_px(scale_factor) + self.tab_bar_height_px(scale_factor)
    }

    pub(super) fn status_bar_height_px(&self, scale_factor: f64) -> u32 {
        if (self.is_fullscreen || self.is_presentation) && self.input_mode == InputMode::Normal {
            return 0;
        }
        let screen = self.active_screen();
        if !self.show_bottom_bar_in_home_and_quran
            && self.input_mode == InputMode::Normal
            && matches!(
                screen,
                super::screen::ActiveScreen::Today | super::screen::ActiveScreen::QuranLanding
            )
        {
            return 0;
        }
        let logical = if self.ui_skin.is_docubench() {
            if screen == super::screen::ActiveScreen::Document {
                DOCUBENCH_DOC_STATUS_HEIGHT_LOGICAL
            } else {
                DOCUBENCH_HUB_STATUS_HEIGHT_LOGICAL
            }
        } else {
            STATUS_BAR_HEIGHT_LOGICAL
        };
        ((logical as f64) * scale_factor).round() as u32
    }

    /// Toggles `F11` fullscreen mode with top/bottom/sidebar bars hidden.
    pub(super) fn toggle_fullscreen(&mut self) {
        if self.is_presentation {
            self.exit_presentation_or_fullscreen();
            return;
        }
        self.is_fullscreen = !self.is_fullscreen;
        self.close_all_popovers();
        if let Some(w) = self.window.as_ref() {
            w.set_fullscreen(if self.is_fullscreen {
                Some(winit::window::Fullscreen::Borderless(None))
            } else {
                None
            });
        }
        self.invalidate_page_caches();
        self.status_notice = Some(if self.is_fullscreen {
            "Fullscreen Mode ON (F11 or Esc to exit)".to_string()
        } else {
            "Fullscreen Mode OFF".to_string()
        });
        self.update_title_bar();
        self.request_redraw();
    }

    /// Enters `F5` presentation mode (fullscreen, one page fit to screen, black background, arrows/click to advance, Esc to exit).
    pub(super) fn enter_presentation_mode(&mut self) {
        if !self.is_presentation {
            self.pre_presentation_state = Some((
                self.view.view_mode,
                self.view.scroll_mode,
                self.view.zoom_level,
                self.view.pan_x,
                self.view.scroll_y,
            ));
        }
        self.is_presentation = true;
        self.is_fullscreen = true;
        self.close_all_popovers();
        self.view.view_mode = ViewMode::FitPage;
        self.view.scroll_mode = ScrollMode::SinglePage;
        self.view.zoom_level = 1.0;
        self.view.pan_x = 0.0;
        self.view.scroll_y = 0.0;
        self.view.scroll_x = 0.0;
        if let Some(w) = self.window.as_ref() {
            w.set_fullscreen(Some(winit::window::Fullscreen::Borderless(None)));
        }
        self.invalidate_page_caches();
        self.status_notice = Some(
            "Presentation Mode (Arrows/Click to advance, Esc to exit)".to_string(),
        );
        self.update_title_bar();
        self.request_redraw();
    }

    /// Exits `F5` presentation mode or `F11` fullscreen mode and restores previous view state.
    pub(super) fn exit_presentation_or_fullscreen(&mut self) {
        if !self.is_presentation && !self.is_fullscreen {
            return;
        }
        let was_presentation = self.is_presentation;
        self.is_presentation = false;
        self.is_fullscreen = false;
        if was_presentation {
            if let Some((vm, sm, zoom, px, sy)) = self.pre_presentation_state.take() {
                self.view.view_mode = vm;
                self.view.scroll_mode = sm;
                self.view.zoom_level = zoom;
                self.view.pan_x = px;
                self.view.scroll_y = sy;
            }
        }
        if let Some(w) = self.window.as_ref() {
            w.set_fullscreen(None);
        }
        self.invalidate_page_caches();
        self.status_notice = Some("Exited Fullscreen / Presentation Mode".to_string());
        self.update_title_bar();
        self.request_redraw();
    }


    pub(super) fn update_title_bar(&self) {
        let Some(window) = self.window.as_ref() else {
            return;
        };

        let title = if !self.has_any_document() {
            "MicroPDF".to_string()
        } else if self.doc.is_some() || self.comic.doc.is_some() {
            let filename = self.filename_display();
            let dirty = if self.history.has_unsaved_edits { "• " } else { "" };
            let total = self.total_pages();
            let cur = if total > 0 { self.view.current_page_index + 1 } else { 0 };
            format!("{dirty}{filename} ({cur}/{total}) — MicroPDF")
        } else {
            let filename = self.filename_display();
            let dirty = if self.history.has_unsaved_edits { "• " } else { "" };
            format!("{dirty}{filename} — MicroPDF")
        };

        let mut last = self.last_window_title.borrow_mut();
        if *last != title {
            window.set_title(&title);
            *last = title;
        }
    }

    pub(super) fn request_redraw(&self) {
        if let Some(window) = self.window.as_ref() {
            window.request_redraw();
        }
        if let Some(pop) = self.editor_popout.as_ref() {
            pop.window.request_redraw();
        }
    }
}
