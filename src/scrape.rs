//! Data Scrape (Recipe Book) engine: teach MicroPDF once how to extract structured
//! attributes & values from sentences or tables across any pages of recurring PDFs,
//! save/export/import portable Recipe Books (`.json`), run on a single PDF or batch
//! of PDFs, and export a styled multi-worksheet Excel (`.xlsx`) workbook.
//!
//! Zero new Cargo dependencies: reuses `pdfium-render`, `export.rs` hybrid table
//! detection, and `rust_xlsxwriter`.

use anyhow::{anyhow, Context, Result};
use pdfium_render::prelude::PdfPage;
use rust_xlsxwriter::{Color, Format, FormatAlign, Workbook};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::export::{
    extract_page_excel_tables_hybrid, extract_page_vector_segments, extract_page_word_boxes,
    parse_excel_numeric_with_opts, CellMerge, ExcelExportMode, ExcelTableGrid, WordBox,
};

/// 10 distinct high-contrast attribute highlight colors: `(fill_rgba, border_rgb, badge_fg_rgb)`.
pub const ATTR_HIGHLIGHT_PALETTE: [(u32, u32, u32); 10] = [
    (0x58F5_9E0B, 0x00D9_7706, 0x00FF_FFFF), // 1. Amber Gold
    (0x520E_A5E9, 0x0002_84C7, 0x00FF_FFFF), // 2. Sky Cyan
    (0x5210_B981, 0x0005_9669, 0x00FF_FFFF), // 3. Emerald Mint
    (0x528B_5CF6, 0x007C_3AED, 0x00FF_FFFF), // 4. Violet
    (0x52F4_3F5E, 0x00E1_1D48, 0x00FF_FFFF), // 5. Coral Rose
    (0x5214_B8A6, 0x000D_9488, 0x00FF_FFFF), // 6. Teal
    (0x5263_66F1, 0x004F_46E5, 0x00FF_FFFF), // 7. Indigo
    (0x52F9_7316, 0x00EA_580C, 0x00FF_FFFF), // 8. Orange
    (0x52D9_46EF, 0x00C0_26D3, 0x00FF_FFFF), // 9. Fuchsia
    (0x5284_CC16, 0x0065_A30D, 0x00FF_FFFF), // 10. Lime
];

/// Highlight color for the Recipe Data Name capture (when highlighted from PDF).
pub const DATA_NAME_HIGHLIGHT: (u32, u32, u32) = (0x523B_82F6, 0x0025_63EB, 0x00FF_FFFF);

/// Highlight color for a Whole-Table Recipe (`table_recipe`) bounding box on Live Canvas.
pub const TABLE_RECIPE_HIGHLIGHT: (u32, u32, u32) = (0x340D_9488, 0x000D_9488, 0x00FF_FFFF);

#[inline]
pub fn attr_highlight_color(attr_idx: usize) -> (u32, u32, u32) {
    ATTR_HIGHLIGHT_PALETTE[attr_idx % ATTR_HIGHLIGHT_PALETTE.len()]
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub enum ScrapeTableLayout {
    #[default]
    Horizontal,
    Vertical,
}

impl ScrapeTableLayout {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Horizontal => "horizontal",
            Self::Vertical => "vertical",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "vertical" => Self::Vertical,
            _ => Self::Horizontal,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Horizontal => "Horizontal",
            Self::Vertical => "Vertical",
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub enum MatchMode {
    /// Locate `prefix ... suffix` around the text (survives line/page shifts).
    #[default]
    AutoAnchor,
    /// Extract `(row_index, col_index)` from the matched table (e.g. Row 3, Col 4).
    TableRowColIndex,
    /// Extract intersection of matching `row_header` & `col_header` in the table.
    TableRowColHeader,
    /// Extract value immediately following its paired attribute text on the same line/sentence.
    AfterAttribute,
    /// Extract whatever text falls inside `rects_norm` on `page_index`.
    FixedRegion,
}

impl MatchMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AutoAnchor => "auto_anchor",
            Self::TableRowColIndex => "table_row_col_index",
            Self::TableRowColHeader => "table_row_col_header",
            Self::AfterAttribute => "after_attribute",
            Self::FixedRegion => "fixed_region",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "table_row_col_index" => Self::TableRowColIndex,
            "table_row_col_header" => Self::TableRowColHeader,
            "after_attribute" => Self::AfterAttribute,
            "fixed_region" => Self::FixedRegion,
            _ => Self::AutoAnchor,
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::AutoAnchor => "Auto Anchor",
            Self::TableRowColIndex => "Table R·C",
            Self::TableRowColHeader => "Table Header",
            Self::AfterAttribute => "After Attr",
            Self::FixedRegion => "Fixed Box",
        }
    }

    pub fn cycle_next(self, has_table: bool) -> Self {
        if has_table {
            match self {
                Self::TableRowColIndex => Self::TableRowColHeader,
                Self::TableRowColHeader => Self::AutoAnchor,
                Self::AutoAnchor => Self::AfterAttribute,
                Self::AfterAttribute => Self::FixedRegion,
                Self::FixedRegion => Self::TableRowColIndex,
            }
        } else {
            match self {
                Self::AutoAnchor => Self::AfterAttribute,
                Self::AfterAttribute => Self::FixedRegion,
                Self::FixedRegion => Self::AutoAnchor,
                Self::TableRowColIndex | Self::TableRowColHeader => Self::AutoAnchor,
            }
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub enum PageScope {
    ExactPage,
    #[default]
    AnyPage,
}

impl PageScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ExactPage => "exact_page",
            Self::AnyPage => "any_page",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "exact_page" => Self::ExactPage,
            _ => Self::AnyPage,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableCellHint {
    pub table_index: usize,
    pub table_anchor: String,
    pub row_index: usize,
    pub col_index: usize,
    pub row_header: String,
    pub col_header: String,
    /// Optional sub-cell whitespace-token slice `(start, count)` when user highlighted part of a cell
    /// (e.g. `"September"` or `"2026"` inside `"September 2026P"`).
    pub word_start: Option<usize>,
    pub word_count: Option<usize>,
    /// Optional leading characters inside the matched slice excluded by the user's highlight (e.g. `"("`).
    pub strip_prefix: String,
    /// Optional trailing characters inside the matched slice excluded by the user's highlight (e.g. `")"`, `"P"`, `"R"`).
    pub strip_suffix: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FieldCapture {
    pub page_index: u16,
    /// Normalized PDF rects `[x0/W, y0/H, x1/W, y1/H]` in visual PDF-point coordinates (origin bottom-left).
    pub rects_norm: Vec<[f32; 4]>,
    pub sample_text: String,
    pub prefix: String,
    pub suffix: String,
    pub match_mode: MatchMode,
    pub search_scope: PageScope,
    pub table_hint: Option<TableCellHint>,
}

impl FieldCapture {
    pub fn is_empty(&self) -> bool {
        self.sample_text.trim().is_empty() && self.rects_norm.is_empty()
    }
}

/// A field composed of 1 or more captured PDF parts joined by `separator` (e.g. `"September"` + `"-"` + `"2026"` -> `"September-2026"`),
/// or an explicit `static_text` override.
#[derive(Clone, Debug, PartialEq)]
pub struct CompositeField {
    pub parts: Vec<FieldCapture>,
    pub separator: String,
    pub static_text: Option<String>,
}

impl Default for CompositeField {
    fn default() -> Self {
        Self {
            parts: Vec::new(),
            separator: "-".to_string(),
            static_text: None,
        }
    }
}

impl CompositeField {
    #[cfg(test)]
    pub fn from_static(text: impl Into<String>) -> Self {
        Self {
            parts: Vec::new(),
            separator: "-".to_string(),
            static_text: Some(text.into()),
        }
    }

    pub fn from_capture(cap: FieldCapture) -> Self {
        Self {
            parts: vec![cap],
            separator: "-".to_string(),
            static_text: None,
        }
    }

    pub fn sample_display(&self) -> String {
        if let Some(ref s) = self.static_text {
            if !s.trim().is_empty() {
                return s.trim().to_string();
            }
        }
        let non_empty: Vec<&str> = self
            .parts
            .iter()
            .map(|p| p.sample_text.trim())
            .filter(|s| !s.is_empty())
            .collect();
        non_empty.join(&self.separator)
    }

    pub fn is_configured(&self) -> bool {
        self.static_text
            .as_ref()
            .is_some_and(|s| !s.trim().is_empty())
            || !self.parts.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct AttributeRule {
    pub name_field: CompositeField,
    pub value_field: CompositeField,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub enum ScrapeRecipeKind {
    /// Normal field recipe: extracts specific attributes & values (all normal recipes export to
    /// one combined Excel worksheet separated by their table names).
    #[default]
    Fields,
    /// Whole-table recipe (`table_recipe`): captures an entire PDF table and reproduces it on
    /// its own dedicated Excel worksheet.
    Table,
}

impl ScrapeRecipeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fields => "fields",
            Self::Table => "table",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "table" | "table_recipe" => Self::Table,
            _ => Self::Fields,
        }
    }
}

/// Captures an entire detected PDF table so it can be reproduced verbatim in Excel on future PDFs.
#[derive(Clone, Debug, PartialEq)]
pub struct WholeTableCapture {
    pub page_index: u16,
    pub table_index: usize,
    pub table_anchor: String,
    /// Normalized PDF bounding box `[x0/W, y0/H, x1/W, y1/H]` (bottom-left origin).
    pub bbox_norm: [f32; 4],
    pub sample_rows: usize,
    pub sample_cols: usize,
    pub search_scope: PageScope,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScrapeRecipe {
    pub name: String,
    pub kind: ScrapeRecipeKind,
    /// Optional highlighted Data Name from the PDF (when set, dynamically extracts the Data Name per PDF).
    pub name_field: Option<CompositeField>,
    pub layout_override: Option<ScrapeTableLayout>,
    pub attributes: Vec<AttributeRule>,
    /// Populated when `kind == ScrapeRecipeKind::Table`.
    pub whole_table: Option<WholeTableCapture>,
}

impl ScrapeRecipe {
    pub fn new(name: impl Into<String>, attr_count: usize) -> Self {
        let count = attr_count.clamp(1, 32);
        Self {
            name: name.into(),
            kind: ScrapeRecipeKind::Fields,
            name_field: None,
            layout_override: None,
            attributes: (0..count).map(|_| AttributeRule::default()).collect(),
            whole_table: None,
        }
    }

    pub fn new_table_recipe(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            kind: ScrapeRecipeKind::Table,
            name_field: None,
            layout_override: None,
            attributes: Vec::new(),
            whole_table: None,
        }
    }

    pub fn is_table_recipe(&self) -> bool {
        self.kind == ScrapeRecipeKind::Table
    }

    pub fn effective_layout(&self, book_default: ScrapeTableLayout) -> ScrapeTableLayout {
        self.layout_override.unwrap_or(book_default)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecipeBook {
    pub name: String,
    pub version: u32,
    pub default_layout: ScrapeTableLayout,
    pub recipes: Vec<ScrapeRecipe>,
}

impl RecipeBook {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            version: 1,
            default_layout: ScrapeTableLayout::Horizontal,
            recipes: Vec::new(),
        }
    }
}

// ============================================================================
// Page Extraction Cache & Capture Builder
// ============================================================================

#[derive(Clone, Debug)]
pub struct ScrapePageData {
    pub page_index: u16,
    pub page_w: f32,
    pub page_h: f32,
    /// Reading-order word boxes (top-to-bottom, left-to-right).
    pub words: Vec<WordBox>,
    /// Detected Lattice + Stream tables on this page.
    pub tables: Vec<ExcelTableGrid>,
    /// Space-joined reading-order page text.
    pub full_text: String,
}

impl ScrapePageData {
    pub fn from_words_and_tables(
        page_index: u16,
        page_w: f32,
        page_h: f32,
        mut words: Vec<WordBox>,
        tables: Vec<ExcelTableGrid>,
    ) -> Self {
        // Pass 1: strict total-order sort top-to-bottom (center-Y descending), then left-to-right.
        // Never use a tolerance-based comparator directly inside `sort_by`, because Rust 1.81+
        // driftsort panics on non-transitive comparators (e.g. subscripts/skewed baselines).
        words.sort_by(|a, b| {
            let ay = (a.bottom + a.top) * 0.5;
            let by = (b.bottom + b.top) * 0.5;
            by.total_cmp(&ay).then_with(|| a.left.total_cmp(&b.left))
        });

        // Pass 2: group consecutive words into visual lines, sort each line left-to-right,
        // and flatten back into reading order while building `full_text`.
        let mut lines: Vec<(f32, f32, Vec<WordBox>)> = Vec::new();
        for w in words {
            let w_cy = (w.bottom + w.top) * 0.5;
            let w_h = (w.top - w.bottom).abs();
            if let Some((ref_cy, ref_h, line_words)) = lines.last_mut() {
                let tol = (ref_h.max(w_h) * 0.45).max(3.0);
                if (*ref_cy - w_cy).abs() <= tol {
                    *ref_h = ref_h.max(w_h);
                    line_words.push(w);
                    continue;
                }
            }
            lines.push((w_cy, w_h, vec![w]));
        }

        let mut ordered_words = Vec::new();
        let mut full_text = String::new();
        for (li, (_, _, mut line_words)) in lines.into_iter().enumerate() {
            line_words.sort_by(|a, b| a.left.total_cmp(&b.left));
            if li > 0 {
                full_text.push('\n');
            }
            for (wi, w) in line_words.into_iter().enumerate() {
                if wi > 0 {
                    full_text.push(' ');
                }
                full_text.push_str(w.text.trim());
                ordered_words.push(w);
            }
        }

        Self {
            page_index,
            page_w: page_w.max(1.0),
            page_h: page_h.max(1.0),
            words: ordered_words,
            tables,
            full_text,
        }
    }
}

/// Extracts reading-order words and hybrid Lattice/Stream tables from a single PDFium page.
pub fn extract_scrape_page_data(page: &PdfPage, page_index: u16) -> ScrapePageData {
    let page_w = page.width().value.max(1.0);
    let page_h = page.height().value.max(1.0);
    let words = extract_page_word_boxes(page);
    let (h_raw, v_raw) = extract_page_vector_segments(page);
    let tables = extract_page_excel_tables_hybrid(
        &h_raw,
        &v_raw,
        &words,
        page_index as usize + 1,
        ExcelExportMode::AutoHybrid,
    );
    ScrapePageData::from_words_and_tables(page_index, page_w, page_h, words, tables)
}

fn normalize_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn table_anchor_signature(table: &ExcelTableGrid) -> String {
    let mut parts = Vec::new();
    if let Some(first_row) = table.rows.first() {
        for cell in first_row.iter().take(6) {
            let t = normalize_ws(cell);
            if !t.is_empty() {
                parts.push(t);
            }
        }
    }
    // Include up to 6 first-column row labels (rows 1..=6) that contain alphabetic text;
    // these stay stable across monthly/yearly reports even when column date headers change.
    for row in table.rows.iter().skip(1).take(6) {
        if let Some(first_cell) = row.first() {
            let t = normalize_ws(first_cell);
            if t.chars().filter(|c| c.is_alphabetic()).count() >= 2 && !parts.contains(&t) {
                parts.push(t);
            }
        }
    }
    let joined = parts.join(" | ");
    if joined.chars().count() > 220 {
        joined.chars().take(220).collect()
    } else {
        joined
    }
}

/// Builds a rich table fingerprint including the nearest heading/title line above the table
/// (within ~48 pt above `table.bbox.3`), row-0 headers, and first-column row labels.
fn table_anchor_signature_for_page(page: &ScrapePageData, table: &ExcelTableGrid) -> String {
    let (tx0, tx1, _, ty1) = table.bbox;
    // Find words in a narrow horizontal band right above the table's top edge (`ty1`).
    let word_cy = |w: &WordBox| (w.bottom + w.top) * 0.5;
    let mut above: Vec<&WordBox> = page
        .words
        .iter()
        .filter(|w| {
            let cy = word_cy(w);
            cy > ty1 + 1.0 && cy <= ty1 + 48.0 && w.right >= tx0 - 40.0 && w.left <= tx1 + 40.0
        })
        .collect();
    let mut title_part = String::new();
    if !above.is_empty() {
        // Pick the closest line directly above `ty1` (smallest `cy`).
        above.sort_by(|a, b| word_cy(a).total_cmp(&word_cy(b)));
        let nearest_cy = word_cy(above[0]);
        let line_h = (above[0].top - above[0].bottom).max(8.0);
        let mut line_words: Vec<&WordBox> = above
            .into_iter()
            .filter(|w| (word_cy(w) - nearest_cy).abs() <= line_h * 0.7)
            .collect();
        line_words.sort_by(|a, b| a.left.total_cmp(&b.left));
        let candidate = normalize_ws(
            &line_words
                .iter()
                .map(|w| w.text.as_str())
                .collect::<Vec<_>>()
                .join(" "),
        );
        if candidate.chars().filter(|c| c.is_alphabetic()).count() >= 3 {
            title_part = candidate;
        }
    }
    let body_sig = table_anchor_signature(table);
    let combined = if title_part.is_empty() {
        body_sig
    } else if body_sig.is_empty() {
        title_part
    } else {
        format!("{title_part} | {body_sig}")
    };
    if combined.chars().count() > 240 {
        combined.chars().take(240).collect()
    } else {
        combined
    }
}

fn is_volatile_date_or_num_token(tok: &str) -> bool {
    if tok.bytes().all(|b| b.is_ascii_digit()) {
        return true;
    }
    if tok.starts_with("fy") && tok[2..].bytes().all(|b| b.is_ascii_digit() || b == b'p' || b == b'r') {
        return true;
    }
    matches!(
        tok,
        "jan" | "feb" | "mar" | "apr" | "may" | "jun" | "jul" | "aug" | "sep" | "sept" | "oct" | "nov" | "dec"
            | "january" | "february" | "march" | "april" | "june" | "july" | "august"
            | "september" | "october" | "november" | "december"
    )
}

/// Scores how strongly `table` on `page` matches a saved `anchor` (+ optional `row_header` / `expected_cols`).
/// Structural/domain words carry 4x weight while volatile month/year/number tokens carry 1x weight,
/// so a table that shifted from page 5 to page 4 or 6 easily outscores a decoy table on page 5.
fn score_table_against_anchor(
    page: &ScrapePageData,
    table: &ExcelTableGrid,
    anchor: &str,
    row_header: &str,
    expected_cols: Option<usize>,
) -> usize {
    if table.rows.is_empty() {
        return 0;
    }
    let sig = table_anchor_signature_for_page(page, table).to_ascii_lowercase();
    let mut score = 0usize;

    let anchor_l = anchor.to_ascii_lowercase();
    if !anchor_l.is_empty() {
        let mut seen = Vec::<&str>::new();
        for tok in anchor_l
            .split(|c: char| !c.is_alphanumeric())
            .filter(|t| t.len() >= 2)
        {
            if seen.contains(&tok) {
                continue;
            }
            seen.push(tok);
            if sig.contains(tok) {
                score += if is_volatile_date_or_num_token(tok) { 1 } else { 4 };
            }
        }
    }

    let rh_l = normalize_ws(row_header).to_ascii_lowercase();
    let is_generic_rh = matches!(
        rh_l.as_str(),
        "particulars" | "sl" | "sl." | "no" | "no." | "item" | "items" | "description" | "indicator" | "indicators" | "name" | "total" | "period" | "month" | "year"
    );
    if rh_l.len() >= 2 && !is_generic_rh {
        let rh_hit = table.rows.iter().any(|r| {
            r.first()
                .map(|c| normalize_ws(c).to_ascii_lowercase())
                .is_some_and(|h| h == rh_l || h.contains(&rh_l))
        });
        if rh_hit {
            score += 12;
        }
    }

    if score > 0 {
        if let Some(exp_c) = expected_cols {
            let cols = table.rows.iter().map(|r| r.len()).max().unwrap_or(0);
            if cols.abs_diff(exp_c) <= 1 {
                score += 2;
            }
        }
    }
    score
}

/// Computes optional sub-cell token slice + inner prefix/suffix stripping when the user
/// highlighted a substring of a table cell (e.g. `"2026"` inside `"September 2026P"`, or
/// `"+4.09"` inside `"(+4.09)"`).
fn compute_sub_cell_slice(
    cell_text: &str,
    selected_text: &str,
) -> (Option<usize>, Option<usize>, String, String) {
    let cell = normalize_ws(cell_text);
    let sel = normalize_ws(selected_text);
    if cell.is_empty() || sel.is_empty() || cell.eq_ignore_ascii_case(&sel) {
        return (None, None, String::new(), String::new());
    }
    let cell_tokens: Vec<&str> = cell.split_whitespace().collect();
    let sel_tokens: Vec<&str> = sel.split_whitespace().collect();
    if cell_tokens.is_empty() || sel_tokens.is_empty() {
        return (None, None, String::new(), String::new());
    }
    let sel_l = sel.to_ascii_lowercase();
    let want_len = sel_tokens.len().min(cell_tokens.len());

    // Search for a contiguous token span (preferring length == sel_tokens.len()) containing `sel`.
    for span_len in want_len..=cell_tokens.len() {
        for start in 0..=(cell_tokens.len() - span_len) {
            let joined = cell_tokens[start..start + span_len].join(" ");
            let joined_l = joined.to_ascii_lowercase();
            if let Some(pos) = joined_l.find(&sel_l) {
                let end = (pos + sel_l.len()).min(joined.len());
                let strip_prefix = joined[..pos].to_string();
                let strip_suffix = joined[end..].to_string();
                let word_start = if start == 0 && span_len == cell_tokens.len() {
                    None
                } else {
                    Some(start)
                };
                let word_count = word_start.map(|_| span_len);
                return (word_start, word_count, strip_prefix, strip_suffix);
            }
        }
    }
    (None, None, String::new(), String::new())
}

fn is_short_footnote_marker(s: &str) -> bool {
    let cnt = s.chars().count();
    (1..=2).contains(&cnt)
        && s.chars()
            .all(|c| c.is_ascii_alphabetic() || matches!(c, '*' | '†' | '‡'))
}

/// Applies any recorded sub-cell token slice and prefix/suffix stripping to an extracted table cell.
fn apply_sub_cell_slice(cell_text: &str, hint: &TableCellHint) -> String {
    let cell = normalize_ws(cell_text);
    if cell.is_empty() {
        return cell;
    }
    let mut s = if let (Some(start), Some(count)) = (hint.word_start, hint.word_count) {
        let tokens: Vec<&str> = cell.split_whitespace().collect();
        if start < tokens.len() && count > 0 {
            let end = (start + count).min(tokens.len());
            tokens[start..end].join(" ")
        } else {
            cell
        }
    } else {
        cell
    };

    if !hint.strip_prefix.is_empty() {
        if let Some(rest) = s.strip_prefix(&hint.strip_prefix) {
            s = rest.to_string();
        }
    }
    if !hint.strip_suffix.is_empty() {
        if let Some(rest) = s.strip_suffix(&hint.strip_suffix) {
            s = rest.to_string();
        } else if is_short_footnote_marker(&hint.strip_suffix) {
            // Resilient to footnote marker changes across monthly reports (e.g. `2026P` -> `2026R`).
            let trimmed_end = s.trim_end_matches(|c: char| {
                c.is_ascii_alphabetic() || matches!(c, '*' | '†' | '‡')
            });
            let stripped_len = s.chars().count().saturating_sub(trimmed_end.chars().count());
            if (1..=2).contains(&stripped_len)
                && !trimmed_end.is_empty()
                && trimmed_end.chars().last().is_some_and(|c| c.is_ascii_digit())
            {
                s = trimmed_end.to_string();
            }
        }
    }
    normalize_ws(&s)
}

/// Detects whether a PDF selection rectangle lies inside a detected table and returns its cell hint.
fn detect_table_cell_hint(
    page_data: &ScrapePageData,
    sel_rects_pdf: &[[f32; 4]],
    selected_text: &str,
) -> Option<TableCellHint> {
    if sel_rects_pdf.is_empty() || page_data.tables.is_empty() {
        return None;
    }
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for r in sel_rects_pdf {
        min_x = min_x.min(r[0].min(r[2]));
        min_y = min_y.min(r[1].min(r[3]));
        max_x = max_x.max(r[0].max(r[2]));
        max_y = max_y.max(r[1].max(r[3]));
    }
    let cx = (min_x + max_x) * 0.5;
    let cy = (min_y + max_y) * 0.5;
    let needle = normalize_ws(selected_text).to_ascii_lowercase();

    for (t_idx, table) in page_data.tables.iter().enumerate() {
        // `ExcelTableGrid.bbox` is `(min_x, max_x, min_y, max_y)`!
        let (tx0, tx1, ty0, ty1) = table.bbox;
        let pad = 6.0;
        if cx < tx0 - pad || cx > tx1 + pad || cy < ty0 - pad || cy > ty1 + pad {
            continue;
        }
        if table.rows.is_empty() {
            continue;
        }
        let n_rows = table.rows.len();
        let n_cols = table.rows.iter().map(|r| r.len()).max().unwrap_or(0);
        if n_cols == 0 {
            continue;
        }

        // 1. Exact geometric hit-test using per-row / per-column PDF bounds when available.
        let exact_row = if table.row_bounds.len() == n_rows {
            table
                .row_bounds
                .iter()
                .position(|&(rb, rt)| cy >= rb - 3.0 && cy <= rt + 3.0)
                .or_else(|| {
                    table
                        .row_bounds
                        .iter()
                        .enumerate()
                        .min_by(|(_, a), (_, b)| {
                            let da = (((a.0 + a.1) * 0.5) - cy).abs();
                            let db = (((b.0 + b.1) * 0.5) - cy).abs();
                            da.total_cmp(&db)
                        })
                        .map(|(i, _)| i)
                })
        } else {
            None
        };
        let exact_col = if table.col_bounds.len() == n_cols {
            table
                .col_bounds
                .iter()
                .position(|&(cl, cr)| cx >= cl - 3.0 && cx <= cr + 3.0)
                .or_else(|| {
                    table
                        .col_bounds
                        .iter()
                        .enumerate()
                        .min_by(|(_, a), (_, b)| {
                            let da = (((a.0 + a.1) * 0.5) - cx).abs();
                            let db = (((b.0 + b.1) * 0.5) - cx).abs();
                            da.total_cmp(&db)
                        })
                        .map(|(i, _)| i)
                })
        } else {
            None
        };

        let est_row = exact_row.unwrap_or_else(|| {
            if (ty1 - ty0).abs() > 1.0 {
                (((ty1 - cy) / (ty1 - ty0)) * n_rows as f32)
                    .floor()
                    .clamp(0.0, (n_rows - 1) as f32) as usize
            } else {
                0
            }
        });
        let est_col = exact_col.unwrap_or_else(|| {
            if (tx1 - tx0).abs() > 1.0 {
                (((cx - tx0) / (tx1 - tx0)) * n_cols as f32)
                    .floor()
                    .clamp(0.0, (n_cols - 1) as f32) as usize
            } else {
                0
            }
        });

        // If exact bounds landed directly on a cell containing `needle` (or needle is empty),
        // trust that exact cell immediately without risking cross-column text collisions.
        let exact_verified = match (exact_row, exact_col) {
            (Some(er), Some(ec)) => {
                let cell_l = table
                    .rows
                    .get(er)
                    .and_then(|r| r.get(ec))
                    .map(|c| normalize_ws(c).to_ascii_lowercase())
                    .unwrap_or_default();
                if !cell_l.is_empty() && (needle.is_empty() || cell_l.contains(&needle)) {
                    Some((er, ec))
                } else {
                    None
                }
            }
            _ => None,
        };

        let (row_index, col_index) = if let Some((er, ec)) = exact_verified {
            (er, ec)
        } else {
            let mut best: Option<(usize, usize, usize)> = None; // (row, col, dist_score)
            if !needle.is_empty() {
                for (r, row) in table.rows.iter().enumerate() {
                    for (c, cell) in row.iter().enumerate() {
                        let cn = normalize_ws(cell).to_ascii_lowercase();
                        if cn.is_empty() {
                            continue;
                        }
                        // Never allow tiny 1-2 char cells (like column number `"5"`) to match
                        // a longer needle (like `"2025"`) via `needle.contains(&cn)`.
                        let matched = cn == needle
                            || cn.contains(&needle)
                            || (cn.len() >= 3 && needle.contains(&cn));
                        if matched {
                            let dist = r.abs_diff(est_row) * 4
                                + c.abs_diff(est_col) * 4
                                + if cn == needle { 0 } else { 2 };
                            if best.is_none_or(|b| dist < b.2) {
                                best = Some((r, c, dist));
                            }
                        }
                    }
                }
            }
            best.map(|(r, c, _)| (r, c)).unwrap_or((est_row, est_col))
        };

        let cell_text = table
            .rows
            .get(row_index)
            .and_then(|r| r.get(col_index))
            .map(String::as_str)
            .unwrap_or("");
        let (word_start, word_count, strip_prefix, strip_suffix) =
            compute_sub_cell_slice(cell_text, selected_text);

        let row_header = table
            .rows
            .get(row_index)
            .and_then(|r| r.first())
            .map(|s| normalize_ws(s))
            .unwrap_or_default();
        let col_header = table
            .rows
            .first()
            .and_then(|r| r.get(col_index))
            .map(|s| normalize_ws(s))
            .unwrap_or_default();

        return Some(TableCellHint {
            table_index: t_idx,
            table_anchor: table_anchor_signature_for_page(page_data, table),
            row_index,
            col_index,
            row_header,
            col_header,
            word_start,
            word_count,
            strip_prefix,
            strip_suffix,
        });
    }
    None
}

/// Builds a `FieldCapture` from a live PDF canvas text selection or region drag.
pub fn build_field_capture_from_selection(
    page_data: &ScrapePageData,
    sel_rects_pdf: &[[f32; 4]],
    selected_text: &str,
) -> FieldCapture {
    let pw = page_data.page_w.max(1.0);
    let ph = page_data.page_h.max(1.0);
    let rects_norm: Vec<[f32; 4]> = sel_rects_pdf
        .iter()
        .map(|r| {
            [
                (r[0].min(r[2]) / pw).clamp(0.0, 1.0),
                (r[1].min(r[3]) / ph).clamp(0.0, 1.0),
                (r[0].max(r[2]) / pw).clamp(0.0, 1.0),
                (r[1].max(r[3]) / ph).clamp(0.0, 1.0),
            ]
        })
        .collect();

    // Find overlapping words in reading order to build prefix/suffix anchors.
    let mut hit_indices: Vec<usize> = Vec::new();
    for (idx, w) in page_data.words.iter().enumerate() {
        let wcx = (w.left + w.right) * 0.5;
        let wcy = (w.bottom + w.top) * 0.5;
        let overlaps = sel_rects_pdf.iter().any(|r| {
            let x0 = r[0].min(r[2]) - 2.0;
            let y0 = r[1].min(r[3]) - 2.0;
            let x1 = r[0].max(r[2]) + 2.0;
            let y1 = r[1].max(r[3]) + 2.0;
            wcx >= x0 && wcx <= x1 && wcy >= y0 && wcy <= y1
        });
        if overlaps {
            hit_indices.push(idx);
        }
    }

    let sample_text = {
        let cleaned = normalize_ws(selected_text);
        if !cleaned.is_empty() {
            cleaned
        } else {
            hit_indices
                .iter()
                .map(|&i| page_data.words[i].text.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        }
    };

    let (prefix, suffix) = if let (Some(&first_i), Some(&last_i)) =
        (hit_indices.first(), hit_indices.last())
    {
        let p_start = first_i.saturating_sub(4);
        let pre_words: Vec<&str> = page_data.words[p_start..first_i]
            .iter()
            .filter(|w| {
                // Prefer prefix on the same line or immediately preceding line
                let dy = ((w.bottom + w.top) * 0.5
                    - (page_data.words[first_i].bottom + page_data.words[first_i].top) * 0.5)
                    .abs();
                dy <= 26.0
            })
            .map(|w| w.text.as_str())
            .collect();
        let s_end = (last_i + 5).min(page_data.words.len());
        let suf_words: Vec<&str> = page_data.words[(last_i + 1)..s_end]
            .iter()
            .filter(|w| {
                let dy = ((w.bottom + w.top) * 0.5
                    - (page_data.words[last_i].bottom + page_data.words[last_i].top) * 0.5)
                    .abs();
                dy <= 26.0
            })
            .map(|w| w.text.as_str())
            .collect();
        (pre_words.join(" "), suf_words.join(" "))
    } else {
        (String::new(), String::new())
    };

    let table_hint = detect_table_cell_hint(page_data, sel_rects_pdf, &sample_text);
    let match_mode = if table_hint.is_some() {
        MatchMode::TableRowColIndex
    } else if !prefix.is_empty() || !suffix.is_empty() {
        MatchMode::AutoAnchor
    } else {
        MatchMode::FixedRegion
    };

    FieldCapture {
        page_index: page_data.page_index,
        rects_norm,
        sample_text,
        prefix,
        suffix,
        match_mode,
        search_scope: PageScope::AnyPage,
        table_hint,
    }
}

/// Detects the full `ExcelTableGrid` overlapped by a Live Canvas selection or drag box
/// and returns a `WholeTableCapture` for a `Table` (`table_recipe`).
pub fn build_whole_table_capture_from_selection(
    page_data: &ScrapePageData,
    sel_rects_pdf: &[[f32; 4]],
) -> Option<WholeTableCapture> {
    if sel_rects_pdf.is_empty() || page_data.tables.is_empty() {
        return None;
    }
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for r in sel_rects_pdf {
        min_x = min_x.min(r[0].min(r[2]));
        min_y = min_y.min(r[1].min(r[3]));
        max_x = max_x.max(r[0].max(r[2]));
        max_y = max_y.max(r[1].max(r[3]));
    }
    let cx = (min_x + max_x) * 0.5;
    let cy = (min_y + max_y) * 0.5;

    let mut best_idx: Option<(usize, f32)> = None; // (table_index, score)
    for (ti, table) in page_data.tables.iter().enumerate() {
        if table.rows.is_empty() {
            continue;
        }
        let (tx0, tx1, ty0, ty1) = table.bbox;
        let pad = 12.0;
        let contains_center = cx >= tx0 - pad && cx <= tx1 + pad && cy >= ty0 - pad && cy <= ty1 + pad;
        let ox = (max_x.min(tx1) - min_x.max(tx0)).max(0.0);
        let oy = (max_y.min(ty1) - min_y.max(ty0)).max(0.0);
        let overlap_area = ox * oy;
        if contains_center || overlap_area > 0.0 {
            let score = if contains_center { 1_000_000.0 + overlap_area } else { overlap_area };
            if best_idx.is_none_or(|b| score > b.1) {
                best_idx = Some((ti, score));
            }
        }
    }

    let (t_idx, _) = best_idx?;
    let table = &page_data.tables[t_idx];
    let pw = page_data.page_w.max(1.0);
    let ph = page_data.page_h.max(1.0);
    let (tx0, tx1, ty0, ty1) = table.bbox;
    let bbox_norm = [
        (tx0 / pw).clamp(0.0, 1.0),
        (ty0 / ph).clamp(0.0, 1.0),
        (tx1 / pw).clamp(0.0, 1.0),
        (ty1 / ph).clamp(0.0, 1.0),
    ];
    let sample_rows = table.rows.len();
    let sample_cols = table.rows.iter().map(|r| r.len()).max().unwrap_or(0);

    Some(WholeTableCapture {
        page_index: page_data.page_index,
        table_index: t_idx,
        table_anchor: table_anchor_signature_for_page(page_data, table),
        bbox_norm,
        sample_rows,
        sample_cols,
        search_scope: PageScope::AnyPage,
    })
}

// ============================================================================
// 3-Tier Hybrid + Table-Aware Extraction Engine
// ============================================================================

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MatchConfidence {
    Exact,
    Fallback,
    Missing,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExtractedField {
    pub text: String,
    pub confidence: MatchConfidence,
    pub matched_page: Option<u16>,
    pub matched_rects_norm: Vec<[f32; 4]>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExtractedAttribute {
    pub name: ExtractedField,
    pub value: ExtractedField,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExtractedRecipeRow {
    pub source_file: String,
    pub data_name: String,
    pub attributes: Vec<ExtractedAttribute>,
}

/// Extracted full table for a `ScrapeRecipeKind::Table` (`table_recipe`).
#[derive(Clone, Debug, PartialEq)]
pub struct ExtractedWholeTable {
    pub source_file: String,
    pub table_name: String,
    pub confidence: MatchConfidence,
    pub matched_page: Option<u16>,
    pub matched_bbox_norm: Option<[f32; 4]>,
    pub rows: Vec<Vec<String>>,
    pub merges: Vec<CellMerge>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExtractedRecipeResult {
    pub recipe_name: String,
    pub kind: ScrapeRecipeKind,
    pub layout: ScrapeTableLayout,
    pub rows: Vec<ExtractedRecipeRow>,
    pub tables: Vec<ExtractedWholeTable>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScrapeRunResult {
    pub book_name: String,
    pub recipes: Vec<ExtractedRecipeResult>,
}

fn ordered_page_indices(pages: &[ScrapePageData], hint_page: u16, scope: PageScope) -> Vec<usize> {
    if scope == PageScope::ExactPage {
        return pages
            .iter()
            .position(|p| p.page_index == hint_page)
            .into_iter()
            .collect();
    }
    // AnyPage: search nearest pages to `hint_page` first (e.g. 5 -> 4, 6 -> 3, 7 -> ...),
    // breaking ties by page index so shifted tables/sentences are found deterministically.
    let mut indices: Vec<usize> = (0..pages.len()).collect();
    indices.sort_by_key(|&i| {
        let p = pages[i].page_index;
        (p.abs_diff(hint_page), p)
    });
    indices
}

/// Finds the highest-scoring table across all scoped pages (nearest page to `hint_page` wins ties).
/// Only falls back to `table_index` on `hint_page` (or first table on nearest page) if no table
/// anywhere in the scoped pages matches the anchor/row_header at all.
fn find_best_table_across_pages(
    pages: &[ScrapePageData],
    hint_page: u16,
    scope: PageScope,
    table_anchor: &str,
    row_header: &str,
    table_index: usize,
    expected_cols: Option<usize>,
) -> Option<(usize, usize)> {
    let page_order = ordered_page_indices(pages, hint_page, scope);
    let has_criteria = !table_anchor.trim().is_empty() || !row_header.trim().is_empty();
    if has_criteria {
        let mut best: Option<(usize, usize, usize)> = None; // (page_pos, table_idx, score)
        for &pi in &page_order {
            let page = &pages[pi];
            for (ti, t) in page.tables.iter().enumerate() {
                let score =
                    score_table_against_anchor(page, t, table_anchor, row_header, expected_cols);
                if score > 0 && best.is_none_or(|b| score > b.2) {
                    best = Some((pi, ti, score));
                }
            }
        }
        if let Some((pi, ti, _)) = best {
            return Some((pi, ti));
        }
    }
    // Fallback: pick `table_index` (or first non-empty table) on the closest scoped page.
    for pi in page_order {
        let page = &pages[pi];
        if page.tables.get(table_index).is_some_and(|t| !t.rows.is_empty()) {
            return Some((pi, table_index));
        }
        if let Some(ti) = page.tables.iter().position(|t| !t.rows.is_empty()) {
            return Some((pi, ti));
        }
    }
    None
}

fn table_bbox_norm(page: &ScrapePageData, table: &ExcelTableGrid) -> Vec<[f32; 4]> {
    let (x0, x1, y0, y1) = table.bbox;
    vec![[
        (x0 / page.page_w).clamp(0.0, 1.0),
        (y0 / page.page_h).clamp(0.0, 1.0),
        (x1 / page.page_w).clamp(0.0, 1.0),
        (y1 / page.page_h).clamp(0.0, 1.0),
    ]]
}

fn extract_from_table_index(
    pages: &[ScrapePageData],
    cap: &FieldCapture,
) -> Option<ExtractedField> {
    let hint = cap.table_hint.as_ref()?;
    let (pi, ti) = find_best_table_across_pages(
        pages,
        cap.page_index,
        cap.search_scope,
        &hint.table_anchor,
        &hint.row_header,
        hint.table_index,
        None,
    )?;
    let page = &pages[pi];
    let table = page.tables.get(ti)?;
    if let Some(cell) = table
        .rows
        .get(hint.row_index)
        .and_then(|r| r.get(hint.col_index))
    {
        let text = apply_sub_cell_slice(cell, hint);
        let conf = if page.page_index == cap.page_index {
            MatchConfidence::Exact
        } else {
            MatchConfidence::Fallback
        };
        return Some(ExtractedField {
            text,
            confidence: conf,
            matched_page: Some(page.page_index),
            matched_rects_norm: if page.page_index == cap.page_index && !cap.rects_norm.is_empty() {
                cap.rects_norm.clone()
            } else {
                table_bbox_norm(page, table)
            },
        });
    }
    None
}

fn extract_from_table_headers(
    pages: &[ScrapePageData],
    cap: &FieldCapture,
) -> Option<ExtractedField> {
    let hint = cap.table_hint.as_ref()?;
    let rh_l = hint.row_header.trim().to_ascii_lowercase();
    let ch_l = hint.col_header.trim().to_ascii_lowercase();

    // First try the highest-scoring table across all scoped pages, then scan remaining tables if needed.
    let mut candidates: Vec<(usize, usize)> = Vec::new();
    if let Some(best) = find_best_table_across_pages(
        pages,
        cap.page_index,
        cap.search_scope,
        &hint.table_anchor,
        &hint.row_header,
        hint.table_index,
        None,
    ) {
        candidates.push(best);
    }
    for pi in ordered_page_indices(pages, cap.page_index, cap.search_scope) {
        for ti in 0..pages[pi].tables.len() {
            if !candidates.contains(&(pi, ti)) {
                candidates.push((pi, ti));
            }
        }
    }

    for (pi, ti) in candidates {
        let page = &pages[pi];
        let Some(table) = page.tables.get(ti) else {
            continue;
        };
        let row_idx = if !rh_l.is_empty() {
            table.rows.iter().position(|r| {
                r.first()
                    .map(|c| normalize_ws(c).to_ascii_lowercase())
                    .is_some_and(|h| h == rh_l || h.contains(&rh_l))
            })
        } else {
            Some(hint.row_index)
        };
        let col_idx = if !ch_l.is_empty() {
            table.rows.first().and_then(|hdr| {
                hdr.iter().position(|c| {
                    let h = normalize_ws(c).to_ascii_lowercase();
                    h == ch_l || h.contains(&ch_l)
                })
            })
        } else {
            Some(hint.col_index)
        };
        if let (Some(r), Some(c)) = (row_idx, col_idx) {
            if let Some(cell) = table.rows.get(r).and_then(|row| row.get(c)) {
                let text = apply_sub_cell_slice(cell, hint);
                let conf = if page.page_index == cap.page_index {
                    MatchConfidence::Exact
                } else {
                    MatchConfidence::Fallback
                };
                return Some(ExtractedField {
                    text,
                    confidence: conf,
                    matched_page: Some(page.page_index),
                    matched_rects_norm: table_bbox_norm(page, table),
                });
            }
        }
    }
    None
}

fn find_anchor_in_line(line: &str, prefix: &str, suffix: &str) -> Option<String> {
    let line_l = line.to_ascii_lowercase();
    let pre_l = normalize_ws(prefix).to_ascii_lowercase();
    let suf_l = normalize_ws(suffix).to_ascii_lowercase();

    if !pre_l.is_empty() {
        let pos = line_l.find(&pre_l)?;
        let after_start = (pos + pre_l.len()).min(line.len());
        let after = &line[after_start..];
        let after_trimmed = after.trim_start_matches(|c: char| c.is_whitespace() || c == ':' || c == '-');
        if !suf_l.is_empty() {
            let after_l = after_trimmed.to_ascii_lowercase();
            if let Some(end_pos) = after_l.find(&suf_l) {
                let extracted = normalize_ws(&after_trimmed[..end_pos]);
                if !extracted.is_empty() {
                    return Some(extracted);
                }
            }
        }
        let extracted = normalize_ws(after_trimmed);
        if !extracted.is_empty() {
            return Some(extracted);
        }
    } else if !suf_l.is_empty() {
        let pos = line_l.find(&suf_l)?;
        let before = normalize_ws(&line[..pos]);
        if !before.is_empty() {
            return Some(before);
        }
    }
    None
}

/// Normalizes a token for date/number-tolerant sentence anchor matching so changing months,
/// years, or figures in surrounding context (e.g. `"in September 2026"` -> `"in October 2026"`)
/// still match accurately when a sentence shifts to another page.
fn normalize_anchor_token(raw: &str) -> String {
    let trimmed = raw
        .trim_matches(|c: char| matches!(c, ',' | ';' | ':' | '(' | ')' | '[' | ']' | '"'))
        .to_ascii_lowercase();
    if trimmed.is_empty() {
        return String::new();
    }
    let clean_num = trimmed.trim_matches(|c: char| matches!(c, '.' | '%' | '+' | '-' | '−' | '–'));
    if !clean_num.is_empty()
        && clean_num.chars().any(|c| c.is_ascii_digit())
        && clean_num
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | '%' | '+' | '-' | 'p' | 'r'))
    {
        return "<num>".to_string();
    }
    if is_volatile_date_or_num_token(&trimmed) {
        return "<date>".to_string();
    }
    trimmed
}

/// Token-based date/number-tolerant anchor matcher on `line` (returns extracted original-case text).
fn find_fuzzy_anchor_in_line(line: &str, prefix: &str, suffix: &str) -> Option<String> {
    let line_words: Vec<&str> = line.split_whitespace().collect();
    if line_words.is_empty() {
        return None;
    }
    let line_norm: Vec<String> = line_words.iter().map(|w| normalize_anchor_token(w)).collect();
    let pre_norm: Vec<String> = prefix
        .split_whitespace()
        .map(normalize_anchor_token)
        .filter(|t| !t.is_empty())
        .collect();
    let suf_norm: Vec<String> = suffix
        .split_whitespace()
        .map(normalize_anchor_token)
        .filter(|t| !t.is_empty())
        .collect();

    if pre_norm.is_empty() && suf_norm.is_empty() {
        return None;
    }
    // Require at least one non-volatile word in prefix or suffix so we don't match arbitrary numbers.
    let has_solid = pre_norm
        .iter()
        .chain(suf_norm.iter())
        .any(|t| t != "<num>" && t != "<date>" && t.len() >= 2);
    if !has_solid {
        return None;
    }

    let find_subseq = |hay: &[String], needle: &[String], from: usize| -> Option<usize> {
        if needle.is_empty() || from + needle.len() > hay.len() {
            return None;
        }
        (from..=hay.len() - needle.len()).find(|&i| hay[i..i + needle.len()] == *needle)
    };

    if !pre_norm.is_empty() {
        let p_pos = find_subseq(&line_norm, &pre_norm, 0)?;
        let val_start = p_pos + pre_norm.len();
        if val_start >= line_words.len() {
            return None;
        }
        if !suf_norm.is_empty() {
            if let Some(s_pos) = find_subseq(&line_norm, &suf_norm, val_start) {
                if s_pos > val_start {
                    let extracted = normalize_ws(&line_words[val_start..s_pos].join(" "));
                    if !extracted.is_empty() {
                        return Some(extracted);
                    }
                }
            }
            return None;
        }
        let extracted = normalize_ws(&line_words[val_start..].join(" "));
        if !extracted.is_empty() {
            return Some(extracted);
        }
    } else if !suf_norm.is_empty() {
        let s_pos = find_subseq(&line_norm, &suf_norm, 0)?;
        if s_pos > 0 {
            let extracted = normalize_ws(&line_words[..s_pos].join(" "));
            if !extracted.is_empty() {
                return Some(extracted);
            }
        }
    }
    None
}

fn find_exact_both_anchors_in_line(line: &str, prefix: &str, suffix: &str) -> Option<String> {
    let pre_l = normalize_ws(prefix).to_ascii_lowercase();
    let suf_l = normalize_ws(suffix).to_ascii_lowercase();
    if pre_l.is_empty() || suf_l.is_empty() {
        return None;
    }
    let line_l = line.to_ascii_lowercase();
    let pos = line_l.find(&pre_l)?;
    let after_start = (pos + pre_l.len()).min(line.len());
    let after = &line[after_start..];
    let after_trimmed = after.trim_start_matches(|c: char| c.is_whitespace() || c == ':' || c == '-');
    let after_l = after_trimmed.to_ascii_lowercase();
    let end_pos = after_l.find(&suf_l)?;
    let extracted = normalize_ws(&after_trimmed[..end_pos]);
    if extracted.is_empty() {
        None
    } else {
        Some(extracted)
    }
}

fn extract_by_auto_anchor(
    pages: &[ScrapePageData],
    cap: &FieldCapture,
    hint_page: u16,
) -> Option<ExtractedField> {
    if cap.prefix.trim().is_empty() && cap.suffix.trim().is_empty() {
        return None;
    }
    let page_order = ordered_page_indices(pages, hint_page, cap.search_scope);
    let make_hit = |page: &ScrapePageData, text: String, exact_ok: bool| ExtractedField {
        text,
        confidence: if exact_ok && page.page_index == cap.page_index {
            MatchConfidence::Exact
        } else {
            MatchConfidence::Fallback
        },
        matched_page: Some(page.page_index),
        matched_rects_norm: if page.page_index == cap.page_index {
            cap.rects_norm.clone()
        } else {
            Vec::new()
        },
    };

    // Pass 1: Strict BOTH prefix + suffix match across all scoped pages (nearest-first).
    if !cap.prefix.trim().is_empty() && !cap.suffix.trim().is_empty() {
        for &pi in &page_order {
            let page = &pages[pi];
            for line in page.full_text.lines() {
                if let Some(found) = find_exact_both_anchors_in_line(line, &cap.prefix, &cap.suffix)
                {
                    return Some(make_hit(page, found, true));
                }
            }
            let flat = normalize_ws(&page.full_text);
            if let Some(found) = find_exact_both_anchors_in_line(&flat, &cap.prefix, &cap.suffix) {
                if found.len() <= 240 {
                    return Some(make_hit(page, found, false));
                }
            }
        }
    }

    // Pass 2: Date/number-tolerant prefix + suffix match across all scoped pages
    // (handles changing months/years/numbers in surrounding sentence text).
    for &pi in &page_order {
        let page = &pages[pi];
        for line in page.full_text.lines() {
            if let Some(found) = find_fuzzy_anchor_in_line(line, &cap.prefix, &cap.suffix) {
                return Some(make_hit(page, found, true));
            }
        }
        if !cap.prefix.trim().is_empty() && !cap.suffix.trim().is_empty() {
            let flat = normalize_ws(&page.full_text);
            if let Some(found) = find_fuzzy_anchor_in_line(&flat, &cap.prefix, &cap.suffix) {
                if found.len() <= 240 {
                    return Some(make_hit(page, found, false));
                }
            }
        }
    }

    // Pass 3: Shorter inner anchor (last 2 words of prefix + first 2 words of suffix)
    // in case earlier/later words in the 4-word window changed across documents.
    let pre_words: Vec<&str> = cap.prefix.split_whitespace().collect();
    let suf_words: Vec<&str> = cap.suffix.split_whitespace().collect();
    if pre_words.len() > 2 || suf_words.len() > 2 {
        let short_pre = if pre_words.len() > 2 {
            pre_words[pre_words.len() - 2..].join(" ")
        } else {
            cap.prefix.clone()
        };
        let short_suf = if suf_words.len() > 2 {
            suf_words[..2].join(" ")
        } else {
            cap.suffix.clone()
        };
        for &pi in &page_order {
            let page = &pages[pi];
            for line in page.full_text.lines() {
                if let Some(found) = find_fuzzy_anchor_in_line(line, &short_pre, &short_suf) {
                    return Some(make_hit(page, found, false));
                }
            }
        }
    }

    // Pass 4: Original single-sided prefix-or-suffix fallback across all scoped pages.
    for &pi in &page_order {
        let page = &pages[pi];
        for line in page.full_text.lines() {
            if let Some(found) = find_anchor_in_line(line, &cap.prefix, &cap.suffix) {
                return Some(make_hit(page, found, true));
            }
        }
    }
    None
}

fn extract_after_attribute(
    pages: &[ScrapePageData],
    cap: &FieldCapture,
    paired_attr_text: Option<&str>,
    hint_page: u16,
) -> Option<ExtractedField> {
    let attr = paired_attr_text?.trim();
    if attr.is_empty() {
        return None;
    }
    for pi in ordered_page_indices(pages, hint_page, cap.search_scope) {
        let page = &pages[pi];
        for line in page.full_text.lines() {
            if let Some(found) = find_anchor_in_line(line, attr, &cap.suffix) {
                let conf = if page.page_index == cap.page_index {
                    MatchConfidence::Exact
                } else {
                    MatchConfidence::Fallback
                };
                return Some(ExtractedField {
                    text: found,
                    confidence: conf,
                    matched_page: Some(page.page_index),
                    matched_rects_norm: if page.page_index == cap.page_index {
                        cap.rects_norm.clone()
                    } else {
                        Vec::new()
                    },
                });
            }
        }
    }
    None
}

fn extract_by_fixed_region(
    pages: &[ScrapePageData],
    cap: &FieldCapture,
    hint_page: u16,
) -> Option<ExtractedField> {
    if cap.rects_norm.is_empty() {
        return None;
    }
    let page = pages
        .iter()
        .find(|p| p.page_index == hint_page)
        .or_else(|| pages.iter().find(|p| p.page_index == cap.page_index))?;
    let mut matched_words = Vec::new();
    for w in &page.words {
        let wcx = ((w.left + w.right) * 0.5) / page.page_w;
        let wcy = ((w.bottom + w.top) * 0.5) / page.page_h;
        let hit = cap.rects_norm.iter().any(|r| {
            let tol_x = 0.004;
            let tol_y = 0.004;
            wcx >= r[0] - tol_x && wcx <= r[2] + tol_x && wcy >= r[1] - tol_y && wcy <= r[3] + tol_y
        });
        if hit {
            matched_words.push(w.text.as_str());
        }
    }
    let text = normalize_ws(&matched_words.join(" "));
    if text.is_empty() {
        return None;
    }
    Some(ExtractedField {
        text,
        confidence: if cap.match_mode == MatchMode::FixedRegion && page.page_index == cap.page_index
        {
            MatchConfidence::Exact
        } else {
            MatchConfidence::Fallback
        },
        matched_page: Some(page.page_index),
        matched_rects_norm: cap.rects_norm.clone(),
    })
}

fn extract_field_capture_with_hint(
    pages: &[ScrapePageData],
    cap: &FieldCapture,
    paired_attr_text: Option<&str>,
    hint_override: Option<u16>,
) -> ExtractedField {
    let hint_page = if cap.search_scope == PageScope::AnyPage {
        hint_override.unwrap_or(cap.page_index)
    } else {
        cap.page_index
    };
    let mut effective_cap = cap.clone();
    effective_cap.page_index = hint_page;

    let primary = match cap.match_mode {
        MatchMode::TableRowColIndex => extract_from_table_index(pages, &effective_cap)
            .or_else(|| extract_from_table_headers(pages, &effective_cap)),
        MatchMode::TableRowColHeader => extract_from_table_headers(pages, &effective_cap)
            .or_else(|| extract_from_table_index(pages, &effective_cap)),
        MatchMode::AfterAttribute => extract_after_attribute(pages, cap, paired_attr_text, hint_page)
            .or_else(|| extract_by_auto_anchor(pages, cap, hint_page)),
        MatchMode::AutoAnchor => extract_by_auto_anchor(pages, cap, hint_page),
        MatchMode::FixedRegion => extract_by_fixed_region(pages, cap, hint_page),
    };

    if let Some(hit) = primary {
        return hit;
    }
    // Graceful fallback to FixedRegion if the primary anchor/table mode missed.
    if cap.match_mode != MatchMode::FixedRegion {
        if let Some(mut fb) = extract_by_fixed_region(pages, cap, hint_page) {
            fb.confidence = MatchConfidence::Fallback;
            return fb;
        }
    }
    ExtractedField {
        text: String::new(),
        confidence: MatchConfidence::Missing,
        matched_page: None,
        matched_rects_norm: Vec::new(),
    }
}

/// Extracts a single `FieldCapture` using its primary `match_mode`, with graceful fallback.
#[allow(dead_code)]
pub fn extract_field_capture(
    pages: &[ScrapePageData],
    cap: &FieldCapture,
    paired_attr_text: Option<&str>,
) -> ExtractedField {
    extract_field_capture_with_hint(pages, cap, paired_attr_text, None)
}

fn extract_composite_field_with_shifts(
    pages: &[ScrapePageData],
    field: &CompositeField,
    paired_attr_text: Option<&str>,
    page_shifts: &std::collections::HashMap<u16, u16>,
) -> ExtractedField {
    if let Some(ref st) = field.static_text {
        if !st.trim().is_empty() {
            return ExtractedField {
                text: st.trim().to_string(),
                confidence: MatchConfidence::Exact,
                matched_page: None,
                matched_rects_norm: Vec::new(),
            };
        }
    }
    if field.parts.is_empty() {
        return ExtractedField {
            text: String::new(),
            confidence: MatchConfidence::Missing,
            matched_page: None,
            matched_rects_norm: Vec::new(),
        };
    }

    let mut texts = Vec::with_capacity(field.parts.len());
    let mut worst = MatchConfidence::Exact;
    let mut first_page = None;
    let mut all_rects = Vec::new();

    for part in &field.parts {
        let hint_override = page_shifts.get(&part.page_index).copied();
        let res = extract_field_capture_with_hint(pages, part, paired_attr_text, hint_override);
        if first_page.is_none() {
            first_page = res.matched_page;
        }
        all_rects.extend(res.matched_rects_norm);
        match res.confidence {
            MatchConfidence::Missing => worst = MatchConfidence::Missing,
            MatchConfidence::Fallback => {
                if worst == MatchConfidence::Exact {
                    worst = MatchConfidence::Fallback;
                }
            }
            MatchConfidence::Exact => {}
        }
        if !res.text.is_empty() {
            texts.push(res.text);
        }
    }

    if texts.is_empty() {
        worst = MatchConfidence::Missing;
    } else if worst == MatchConfidence::Missing {
        // Partial match across multi-part composite field -> Fallback
        worst = MatchConfidence::Fallback;
    }

    ExtractedField {
        text: texts.join(&field.separator),
        confidence: worst,
        matched_page: first_page,
        matched_rects_norm: all_rects,
    }
}

/// Evaluates a `CompositeField` (1 or more parts joined by `separator`, or `static_text`).
#[allow(dead_code)]
pub fn extract_composite_field(
    pages: &[ScrapePageData],
    field: &CompositeField,
    paired_attr_text: Option<&str>,
) -> ExtractedField {
    let empty = std::collections::HashMap::new();
    extract_composite_field_with_shifts(pages, field, paired_attr_text, &empty)
}

fn extract_whole_table_from_pages(
    pages: &[ScrapePageData],
    cap: &WholeTableCapture,
    source_file: &str,
    table_name: String,
) -> ExtractedWholeTable {
    let expected_cols = (cap.sample_cols > 0).then_some(cap.sample_cols);
    if let Some((pi, ti)) = find_best_table_across_pages(
        pages,
        cap.page_index,
        cap.search_scope,
        &cap.table_anchor,
        "",
        cap.table_index,
        expected_cols,
    ) {
        let page = &pages[pi];
        let table = &page.tables[ti];
        let bbox = table_bbox_norm(page, table).into_iter().next();
        let conf = if page.page_index == cap.page_index {
            MatchConfidence::Exact
        } else {
            MatchConfidence::Fallback
        };
        return ExtractedWholeTable {
            source_file: source_file.to_string(),
            table_name,
            confidence: conf,
            matched_page: Some(page.page_index),
            matched_bbox_norm: bbox,
            rows: table.rows.clone(),
            merges: table.merges.clone(),
        };
    }

    ExtractedWholeTable {
        source_file: source_file.to_string(),
        table_name,
        confidence: MatchConfidence::Missing,
        matched_page: None,
        matched_bbox_norm: None,
        rows: Vec::new(),
        merges: Vec::new(),
    }
}

/// Infers `template_page -> matched_page` shifts from strong table & anchor matches across
/// the recipe book so co-located attributes, headers, and FixedRegion fallbacks follow
/// shifted pages automatically (e.g. page 5 -> page 6 or page 4).
fn infer_book_page_shifts(
    book: &RecipeBook,
    pages: &[ScrapePageData],
) -> std::collections::HashMap<u16, u16> {
    let mut shifts = std::collections::HashMap::new();
    for recipe in &book.recipes {
        if let Some(ref wt) = recipe.whole_table {
            if wt.search_scope == PageScope::AnyPage && !wt.table_anchor.trim().is_empty() {
                let expected_cols = (wt.sample_cols > 0).then_some(wt.sample_cols);
                if let Some((pi, _)) = find_best_table_across_pages(
                    pages,
                    wt.page_index,
                    wt.search_scope,
                    &wt.table_anchor,
                    "",
                    wt.table_index,
                    expected_cols,
                ) {
                    let matched_p = pages[pi].page_index;
                    if matched_p != wt.page_index {
                        shifts.entry(wt.page_index).or_insert(matched_p);
                    }
                }
            }
        }
        for rule in &recipe.attributes {
            for part in rule.value_field.parts.iter().chain(rule.name_field.parts.iter()) {
                if part.search_scope != PageScope::AnyPage {
                    continue;
                }
                if let Some(ref hint) = part.table_hint {
                    if !hint.table_anchor.trim().is_empty() || !hint.row_header.trim().is_empty() {
                        if let Some((pi, _)) = find_best_table_across_pages(
                            pages,
                            part.page_index,
                            part.search_scope,
                            &hint.table_anchor,
                            &hint.row_header,
                            hint.table_index,
                            None,
                        ) {
                            let matched_p = pages[pi].page_index;
                            if matched_p != part.page_index {
                                shifts.entry(part.page_index).or_insert(matched_p);
                            }
                        }
                    }
                } else if part.match_mode == MatchMode::AutoAnchor {
                    if let Some(hit) = extract_by_auto_anchor(pages, part, part.page_index) {
                        if let Some(matched_p) = hit.matched_page {
                            if matched_p != part.page_index {
                                shifts.entry(part.page_index).or_insert(matched_p);
                            }
                        }
                    }
                }
            }
        }
    }
    shifts
}

/// Runs every recipe in `book` against the extracted pages of one PDF.
pub fn run_recipe_book_on_pages(
    book: &RecipeBook,
    source_file: &str,
    pages: &[ScrapePageData],
) -> ScrapeRunResult {
    let book_shifts = infer_book_page_shifts(book, pages);
    let mut recipes = Vec::with_capacity(book.recipes.len());
    for recipe in &book.recipes {
        let data_name = if let Some(ref nf) = recipe.name_field {
            let ex = extract_composite_field_with_shifts(pages, nf, None, &book_shifts);
            if !ex.text.is_empty() {
                ex.text
            } else {
                recipe.name.clone()
            }
        } else {
            recipe.name.clone()
        };

        if recipe.is_table_recipe() {
            let tbl = if let Some(ref wt) = recipe.whole_table {
                extract_whole_table_from_pages(pages, wt, source_file, data_name)
            } else {
                ExtractedWholeTable {
                    source_file: source_file.to_string(),
                    table_name: data_name,
                    confidence: MatchConfidence::Missing,
                    matched_page: None,
                    matched_bbox_norm: None,
                    rows: Vec::new(),
                    merges: Vec::new(),
                }
            };
            recipes.push(ExtractedRecipeResult {
                recipe_name: recipe.name.clone(),
                kind: ScrapeRecipeKind::Table,
                layout: recipe.effective_layout(book.default_layout),
                rows: Vec::new(),
                tables: vec![tbl],
            });
            continue;
        }

        let mut attrs = Vec::with_capacity(recipe.attributes.len());
        for (idx, rule) in recipe.attributes.iter().enumerate() {
            let mut attr_name =
                extract_composite_field_with_shifts(pages, &rule.name_field, None, &book_shifts);
            if attr_name.text.is_empty() {
                let fallback = rule.name_field.sample_display();
                attr_name.text = if fallback.is_empty() {
                    format!("Attribute {}", idx + 1)
                } else {
                    fallback
                };
            }
            let attr_val = extract_composite_field_with_shifts(
                pages,
                &rule.value_field,
                Some(attr_name.text.as_str()),
                &book_shifts,
            );
            attrs.push(ExtractedAttribute {
                name: attr_name,
                value: attr_val,
            });
        }

        recipes.push(ExtractedRecipeResult {
            recipe_name: recipe.name.clone(),
            kind: ScrapeRecipeKind::Fields,
            layout: recipe.effective_layout(book.default_layout),
            rows: vec![ExtractedRecipeRow {
                source_file: source_file.to_string(),
                data_name,
                attributes: attrs,
            }],
            tables: Vec::new(),
        });
    }

    ScrapeRunResult {
        book_name: book.name.clone(),
        recipes,
    }
}

/// Merges multiple single-PDF runs of the same `RecipeBook` into one batch `ScrapeRunResult`.
pub fn merge_scrape_run_results(
    book_name: &str,
    runs: Vec<ScrapeRunResult>,
) -> ScrapeRunResult {
    let mut merged: Vec<ExtractedRecipeResult> = Vec::new();
    for run in runs {
        for (i, rec) in run.recipes.into_iter().enumerate() {
            if let Some(dst) = merged.get_mut(i) {
                dst.rows.extend(rec.rows);
                dst.tables.extend(rec.tables);
            } else {
                merged.push(rec);
            }
        }
    }
    ScrapeRunResult {
        book_name: book_name.to_string(),
        recipes: merged,
    }
}

// ============================================================================
// Multi-Worksheet Styled Excel (.xlsx) Export
// ============================================================================

fn sanitize_excel_sheet_name(raw: &str, used: &mut HashSet<String>) -> String {
    let mut clean: String = raw
        .chars()
        .map(|c| match c {
            '[' | ']' | '*' | '/' | '\\' | '?' | ':' => '_',
            _ => c,
        })
        .collect();
    clean = clean.trim().trim_matches('\'').to_string();
    if clean.is_empty() {
        clean = "Sheet".to_string();
    }
    let base: String = clean.chars().take(28).collect();
    let mut cand = base.clone();
    let mut n = 2usize;
    while used.contains(&cand.to_ascii_lowercase()) {
        let suffix = format!("_{n}");
        let prefix: String = base.chars().take(31usize.saturating_sub(suffix.len())).collect();
        cand = format!("{prefix}{suffix}");
        n += 1;
    }
    used.insert(cand.to_ascii_lowercase());
    cand
}

fn write_smart_cell(
    ws: &mut rust_xlsxwriter::Worksheet,
    row: u32,
    col: u16,
    text: &str,
    text_fmt: &Format,
    num_fmt: &Format,
) -> Result<()> {
    if let Some((num, _style)) = parse_excel_numeric_with_opts(text, false) {
        ws.write_number_with_format(row, col, num, num_fmt)?;
    } else {
        ws.write_string_with_format(row, col, text, text_fmt)?;
    }
    Ok(())
}

/// Exports a `ScrapeRunResult` (single PDF or batch) to a styled multi-worksheet `.xlsx` workbook:
/// - All normal field recipes are placed together on **one combined worksheet** separated by
///   bold table-name section banners.
/// - Each Whole-Table Recipe (`table_recipe`) gets its **own dedicated worksheet**.
pub fn export_scrape_result_to_xlsx(result: &ScrapeRunResult) -> Result<Vec<u8>> {
    let mut workbook = Workbook::new();
    let section_fmt = Format::new()
        .set_bold()
        .set_font_color(Color::RGB(0x0F172A))
        .set_background_color(Color::RGB(0xE2E8F0))
        .set_align(FormatAlign::Left);
    let header_fmt = Format::new()
        .set_bold()
        .set_font_color(Color::White)
        .set_background_color(Color::RGB(0x1E3A5F))
        .set_align(FormatAlign::Left);
    let label_fmt = Format::new().set_bold().set_align(FormatAlign::Left);
    let text_fmt = Format::new().set_align(FormatAlign::Left);
    let num_fmt = Format::new().set_align(FormatAlign::Right);

    let mut used_names = HashSet::new();

    if result.recipes.is_empty() {
        let ws = workbook.add_worksheet();
        ws.set_name("Data Scrape")?;
        ws.write_string(0, 0, "No recipes in Recipe Book.")?;
        return Ok(workbook.save_to_buffer()?);
    }

    let field_recipes: Vec<&ExtractedRecipeResult> = result
        .recipes
        .iter()
        .filter(|r| r.kind == ScrapeRecipeKind::Fields)
        .collect();
    let table_recipes: Vec<&ExtractedRecipeResult> = result
        .recipes
        .iter()
        .filter(|r| r.kind == ScrapeRecipeKind::Table)
        .collect();

    // 1. All normal Field Recipes -> ONE combined worksheet separated by table names.
    if !field_recipes.is_empty() {
        let ws = workbook.add_worksheet();
        let sheet_title = if result.book_name.trim().is_empty() {
            "Data Tables"
        } else {
            result.book_name.as_str()
        };
        let sheet_name = sanitize_excel_sheet_name(sheet_title, &mut used_names);
        ws.set_name(&sheet_name)?;

        let mut col_widths: Vec<usize> = vec![16, 18];
        let mut cur_row: u32 = 0;

        for (rec_idx, rec) in field_recipes.iter().enumerate() {
            if rec_idx > 0 {
                cur_row += 1; // blank separator row between recipes
            }

            // Section banner row with the recipe's table/data name
            let banner_cols = match rec.layout {
                ScrapeTableLayout::Horizontal => {
                    let ac = rec.rows.first().map(|r| r.attributes.len()).unwrap_or(0);
                    (ac + 2).max(2)
                }
                ScrapeTableLayout::Vertical => (rec.rows.len() + 1).max(2),
            };
            for c in 0..banner_cols {
                let txt = if c == 0 { rec.recipe_name.as_str() } else { "" };
                ws.write_string_with_format(cur_row, c as u16, txt, &section_fmt)?;
            }
            if !col_widths.is_empty() {
                col_widths[0] = col_widths[0].max(rec.recipe_name.chars().count().min(36));
            }
            cur_row += 1;

            match rec.layout {
                ScrapeTableLayout::Horizontal => {
                    let first_attrs = rec
                        .rows
                        .first()
                        .map(|r| r.attributes.as_slice())
                        .unwrap_or(&[]);
                    ws.write_string_with_format(cur_row, 0, "Source File", &header_fmt)?;
                    ws.write_string_with_format(cur_row, 1, "Data Name", &header_fmt)?;
                    for (ai, attr) in first_attrs.iter().enumerate() {
                        let hdr = if attr.name.text.is_empty() {
                            format!("Attribute {}", ai + 1)
                        } else {
                            attr.name.text.clone()
                        };
                        let c_idx = ai + 2;
                        while col_widths.len() <= c_idx {
                            col_widths.push(12);
                        }
                        col_widths[c_idx] = col_widths[c_idx].max(hdr.chars().count());
                        ws.write_string_with_format(cur_row, c_idx as u16, &hdr, &header_fmt)?;
                    }
                    cur_row += 1;

                    for row in &rec.rows {
                        ws.write_string_with_format(cur_row, 0, &row.source_file, &text_fmt)?;
                        col_widths[0] = col_widths[0].max(row.source_file.chars().count());
                        ws.write_string_with_format(cur_row, 1, &row.data_name, &text_fmt)?;
                        col_widths[1] = col_widths[1].max(row.data_name.chars().count());

                        for (ai, attr) in row.attributes.iter().enumerate() {
                            let c_idx = ai + 2;
                            while col_widths.len() <= c_idx {
                                col_widths.push(12);
                            }
                            col_widths[c_idx] =
                                col_widths[c_idx].max(attr.value.text.chars().count());
                            write_smart_cell(
                                ws,
                                cur_row,
                                c_idx as u16,
                                &attr.value.text,
                                &text_fmt,
                                &num_fmt,
                            )?;
                        }
                        cur_row += 1;
                    }
                }
                ScrapeTableLayout::Vertical => {
                    let multi = rec.rows.len() > 1;
                    ws.write_string_with_format(cur_row, 0, "Attribute", &header_fmt)?;
                    if multi {
                        for (fi, row) in rec.rows.iter().enumerate() {
                            let hdr = format!("{} ({})", row.data_name, row.source_file);
                            let c_idx = fi + 1;
                            while col_widths.len() <= c_idx {
                                col_widths.push(14);
                            }
                            col_widths[c_idx] = col_widths[c_idx].max(hdr.chars().count());
                            ws.write_string_with_format(cur_row, c_idx as u16, &hdr, &header_fmt)?;
                        }
                    } else {
                        let hdr = rec
                            .rows
                            .first()
                            .map(|r| r.data_name.as_str())
                            .filter(|s| !s.is_empty())
                            .unwrap_or("Value");
                        while col_widths.len() <= 1 {
                            col_widths.push(16);
                        }
                        col_widths[1] = col_widths[1].max(hdr.chars().count());
                        ws.write_string_with_format(cur_row, 1, hdr, &header_fmt)?;
                    }
                    cur_row += 1;

                    let attr_count = rec
                        .rows
                        .iter()
                        .map(|r| r.attributes.len())
                        .max()
                        .unwrap_or(0);
                    for ai in 0..attr_count {
                        let attr_label = rec
                            .rows
                            .first()
                            .and_then(|r| r.attributes.get(ai))
                            .map(|a| a.name.text.as_str())
                            .filter(|s| !s.is_empty())
                            .unwrap_or("Attribute");
                        ws.write_string_with_format(cur_row, 0, attr_label, &label_fmt)?;
                        col_widths[0] = col_widths[0].max(attr_label.chars().count());

                        for (fi, row) in rec.rows.iter().enumerate() {
                            let val = row
                                .attributes
                                .get(ai)
                                .map(|a| a.value.text.as_str())
                                .unwrap_or("");
                            let c_idx = fi + 1;
                            while col_widths.len() <= c_idx {
                                col_widths.push(14);
                            }
                            col_widths[c_idx] = col_widths[c_idx].max(val.chars().count());
                            write_smart_cell(ws, cur_row, c_idx as u16, val, &text_fmt, &num_fmt)?;
                        }
                        cur_row += 1;
                    }
                }
            }
        }

        for (ci, w) in col_widths.iter().enumerate() {
            ws.set_column_width(ci as u16, (*w as f64 + 4.0).clamp(12.0, 56.0))?;
        }
    }

    // 2. Each Whole-Table Recipe (`table_recipe`) -> its own separate worksheet.
    for rec in table_recipes {
        let ws = workbook.add_worksheet();
        let sheet_name = sanitize_excel_sheet_name(&rec.recipe_name, &mut used_names);
        ws.set_name(&sheet_name)?;
        if rec.tables.len() == 1 {
            ws.set_freeze_panes(1, 0)?;
        }

        let mut col_widths: Vec<usize> = Vec::new();
        let mut cur_row: u32 = 0;
        let multi = rec.tables.len() > 1;

        for (ti, tbl) in rec.tables.iter().enumerate() {
            if ti > 0 {
                cur_row += 1;
            }
            if multi {
                let ncols = tbl.rows.iter().map(|r| r.len()).max().unwrap_or(1).max(1);
                let banner = format!("{} — {}", tbl.table_name, tbl.source_file);
                for c in 0..ncols {
                    let txt = if c == 0 { banner.as_str() } else { "" };
                    ws.write_string_with_format(cur_row, c as u16, txt, &section_fmt)?;
                }
                cur_row += 1;
            }
            if tbl.rows.is_empty() {
                ws.write_string_with_format(cur_row, 0, "(Table not found)", &text_fmt)?;
                cur_row += 1;
                continue;
            }

            let row_offset = cur_row;
            let nrows = tbl.rows.len();
            let ncols = tbl.rows.iter().map(|r| r.len()).max().unwrap_or(0);
            while col_widths.len() < ncols {
                col_widths.push(12);
            }

            for (ri, row) in tbl.rows.iter().enumerate() {
                let r_u32 = row_offset + ri as u32;
                let is_hdr = ri == 0;
                for (ci, cell) in row.iter().enumerate() {
                    let clean = normalize_ws(cell);
                    if ci < col_widths.len() {
                        col_widths[ci] = col_widths[ci].max(clean.chars().count());
                    }
                    if is_hdr {
                        ws.write_string_with_format(r_u32, ci as u16, &clean, &header_fmt)?;
                    } else {
                        write_smart_cell(ws, r_u32, ci as u16, &clean, &text_fmt, &num_fmt)?;
                    }
                }
            }

            // Preserve detected merged cells safely (skipping out-of-bounds merges).
            for m in &tbl.merges {
                if m.row_span == 0 || m.col_span == 0 || (m.row_span == 1 && m.col_span == 1) {
                    continue;
                }
                let r0 = m.row;
                let c0 = m.col;
                let r1 = m.row + m.row_span - 1;
                let c1 = m.col + m.col_span - 1;
                if r1 >= nrows || c1 >= ncols {
                    continue;
                }
                let val = tbl
                    .rows
                    .get(r0)
                    .and_then(|r| r.get(c0))
                    .map(|s| normalize_ws(s))
                    .unwrap_or_default();
                let fmt = if r0 == 0 { &header_fmt } else { &text_fmt };
                let _ = ws.merge_range(
                    row_offset + r0 as u32,
                    c0 as u16,
                    row_offset + r1 as u32,
                    c1 as u16,
                    &val,
                    fmt,
                );
            }

            cur_row = row_offset + nrows as u32;
        }

        for (ci, w) in col_widths.iter().enumerate() {
            ws.set_column_width(ci as u16, (*w as f64 + 4.0).clamp(10.0, 56.0))?;
        }
    }

    Ok(workbook.save_to_buffer()?)
}

// ============================================================================
// Portable Recipe Book Library & Zero-Dependency JSON Serialization
// ============================================================================

/// Returns the portable `micropdf_recipes/` directory next to the executable (or OS config fallback).
pub fn default_recipes_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let portable = dir.join("micropdf_recipes");
            if portable.is_dir() || std::fs::create_dir_all(&portable).is_ok() {
                return portable;
            }
        }
    }
    #[cfg(target_os = "windows")]
    if let Ok(appdata) = std::env::var("APPDATA") {
        return PathBuf::from(appdata)
            .join("MicroPDF")
            .join("micropdf_recipes");
    }
    #[cfg(target_os = "macos")]
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("MicroPDF")
            .join("micropdf_recipes");
    }
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        return PathBuf::from(xdg).join("micropdf").join("micropdf_recipes");
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home)
            .join(".config")
            .join("micropdf")
            .join("micropdf_recipes");
    }
    #[cfg(unix)]
    {
        if let Some(xdg) = std::env::var_os("XDG_RUNTIME_DIR") {
            return PathBuf::from(xdg).join("micropdf_recipes");
        }
        let user_tag = std::env::var("USER")
            .or_else(|_| std::env::var("LOGNAME"))
            .unwrap_or_else(|_| format!("pid{}", std::process::id()));
        let safe_user: String = user_tag
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
            .take(32)
            .collect();
        std::env::temp_dir().join(format!("micropdf_recipes_{safe_user}"))
    }
    #[cfg(not(unix))]
    {
        std::env::temp_dir().join("micropdf_recipes")
    }
}

pub fn sanitize_recipe_filename(name: &str) -> String {
    let mut slug: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    while slug.contains("__") {
        slug = slug.replace("__", "_");
    }
    let slug = slug.trim_matches('_');
    if slug.is_empty() {
        "recipe_book.json".to_string()
    } else {
        format!("{slug}.json")
    }
}

pub fn list_saved_recipe_books(dir: &Path) -> Vec<(PathBuf, String)> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("json") {
            let label = std::fs::read_to_string(&path)
                .ok()
                .and_then(|s| recipe_book_from_json(&s).ok())
                .map(|b| b.name)
                .unwrap_or_else(|| {
                    path.file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Recipe Book")
                        .to_string()
                });
            out.push((path, label));
        }
    }
    out.sort_by(|a, b| a.1.to_ascii_lowercase().cmp(&b.1.to_ascii_lowercase()));
    out
}

pub fn save_recipe_book_to_dir(dir: &Path, book: &RecipeBook) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)
        .with_context(|| format!("create recipe directory {}", dir.display()))?;
    let path = dir.join(sanitize_recipe_filename(&book.name));
    let json = recipe_book_to_json(book);
    std::fs::write(&path, json).with_context(|| format!("write recipe book {}", path.display()))?;
    Ok(path)
}

pub fn load_recipe_book_from_file(path: &Path) -> Result<RecipeBook> {
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("read recipe book {}", path.display()))?;
    recipe_book_from_json(&raw)
}

pub fn delete_recipe_book_file(path: &Path) -> Result<()> {
    if path.exists() {
        std::fs::remove_file(path)
            .with_context(|| format!("delete recipe book {}", path.display()))?;
    }
    Ok(())
}

// ---- JSON Serializer ----

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn push_indent(out: &mut String, level: usize) {
    for _ in 0..level {
        out.push_str("  ");
    }
}

fn write_field_capture_json(out: &mut String, cap: &FieldCapture, indent: usize) {
    out.push_str("{\n");
    push_indent(out, indent + 1);
    out.push_str(&format!("\"page_index\": {},\n", cap.page_index));

    push_indent(out, indent + 1);
    out.push_str("\"rects_norm\": [");
    for (i, r) in cap.rects_norm.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        out.push_str(&format!("[{:.5}, {:.5}, {:.5}, {:.5}]", r[0], r[1], r[2], r[3]));
    }
    out.push_str("],\n");

    push_indent(out, indent + 1);
    out.push_str(&format!("\"sample_text\": {},\n", json_escape(&cap.sample_text)));
    push_indent(out, indent + 1);
    out.push_str(&format!("\"prefix\": {},\n", json_escape(&cap.prefix)));
    push_indent(out, indent + 1);
    out.push_str(&format!("\"suffix\": {},\n", json_escape(&cap.suffix)));
    push_indent(out, indent + 1);
    out.push_str(&format!(
        "\"match_mode\": {},\n",
        json_escape(cap.match_mode.as_str())
    ));
    push_indent(out, indent + 1);
    out.push_str(&format!(
        "\"search_scope\": {},\n",
        json_escape(cap.search_scope.as_str())
    ));

    push_indent(out, indent + 1);
    if let Some(ref th) = cap.table_hint {
        out.push_str("\"table_hint\": {\n");
        push_indent(out, indent + 2);
        out.push_str(&format!("\"table_index\": {},\n", th.table_index));
        push_indent(out, indent + 2);
        out.push_str(&format!(
            "\"table_anchor\": {},\n",
            json_escape(&th.table_anchor)
        ));
        push_indent(out, indent + 2);
        out.push_str(&format!("\"row_index\": {},\n", th.row_index));
        push_indent(out, indent + 2);
        out.push_str(&format!("\"col_index\": {},\n", th.col_index));
        push_indent(out, indent + 2);
        out.push_str(&format!(
            "\"row_header\": {},\n",
            json_escape(&th.row_header)
        ));
        push_indent(out, indent + 2);
        out.push_str(&format!(
            "\"col_header\": {},\n",
            json_escape(&th.col_header)
        ));
        push_indent(out, indent + 2);
        match th.word_start {
            Some(ws) => out.push_str(&format!("\"word_start\": {ws},\n")),
            None => out.push_str("\"word_start\": null,\n"),
        }
        push_indent(out, indent + 2);
        match th.word_count {
            Some(wc) => out.push_str(&format!("\"word_count\": {wc},\n")),
            None => out.push_str("\"word_count\": null,\n"),
        }
        push_indent(out, indent + 2);
        out.push_str(&format!(
            "\"strip_prefix\": {},\n",
            json_escape(&th.strip_prefix)
        ));
        push_indent(out, indent + 2);
        out.push_str(&format!(
            "\"strip_suffix\": {}\n",
            json_escape(&th.strip_suffix)
        ));
        push_indent(out, indent + 1);
        out.push_str("}\n");
    } else {
        out.push_str("\"table_hint\": null\n");
    }
    push_indent(out, indent);
    out.push('}');
}

fn write_composite_field_json(out: &mut String, field: &CompositeField, indent: usize) {
    out.push_str("{\n");
    push_indent(out, indent + 1);
    out.push_str(&format!(
        "\"separator\": {},\n",
        json_escape(&field.separator)
    ));
    push_indent(out, indent + 1);
    if let Some(ref st) = field.static_text {
        out.push_str(&format!("\"static_text\": {},\n", json_escape(st)));
    } else {
        out.push_str("\"static_text\": null,\n");
    }
    push_indent(out, indent + 1);
    out.push_str("\"parts\": [");
    if !field.parts.is_empty() {
        out.push('\n');
        for (i, p) in field.parts.iter().enumerate() {
            push_indent(out, indent + 2);
            write_field_capture_json(out, p, indent + 2);
            if i + 1 < field.parts.len() {
                out.push(',');
            }
            out.push('\n');
        }
        push_indent(out, indent + 1);
    }
    out.push_str("]\n");
    push_indent(out, indent);
    out.push('}');
}

pub fn recipe_book_to_json(book: &RecipeBook) -> String {
    let mut out = String::with_capacity(1024);
    out.push_str("{\n");
    out.push_str(&format!("  \"name\": {},\n", json_escape(&book.name)));
    out.push_str(&format!("  \"version\": {},\n", book.version));
    out.push_str(&format!(
        "  \"default_layout\": {},\n",
        json_escape(book.default_layout.as_str())
    ));
    out.push_str("  \"recipes\": [");
    if !book.recipes.is_empty() {
        out.push('\n');
        for (ri, rec) in book.recipes.iter().enumerate() {
            out.push_str("    {\n");
            out.push_str(&format!("      \"name\": {},\n", json_escape(&rec.name)));
            out.push_str(&format!(
                "      \"kind\": {},\n",
                json_escape(rec.kind.as_str())
            ));
            if let Some(ref nf) = rec.name_field {
                out.push_str("      \"name_field\": ");
                write_composite_field_json(&mut out, nf, 3);
                out.push_str(",\n");
            } else {
                out.push_str("      \"name_field\": null,\n");
            }
            if let Some(lo) = rec.layout_override {
                out.push_str(&format!(
                    "      \"layout_override\": {},\n",
                    json_escape(lo.as_str())
                ));
            } else {
                out.push_str("      \"layout_override\": null,\n");
            }
            if let Some(ref wt) = rec.whole_table {
                out.push_str("      \"whole_table\": {\n");
                out.push_str(&format!("        \"page_index\": {},\n", wt.page_index));
                out.push_str(&format!("        \"table_index\": {},\n", wt.table_index));
                out.push_str(&format!(
                    "        \"table_anchor\": {},\n",
                    json_escape(&wt.table_anchor)
                ));
                out.push_str(&format!(
                    "        \"bbox_norm\": [{:.5}, {:.5}, {:.5}, {:.5}],\n",
                    wt.bbox_norm[0], wt.bbox_norm[1], wt.bbox_norm[2], wt.bbox_norm[3]
                ));
                out.push_str(&format!("        \"sample_rows\": {},\n", wt.sample_rows));
                out.push_str(&format!("        \"sample_cols\": {},\n", wt.sample_cols));
                out.push_str(&format!(
                    "        \"search_scope\": {}\n",
                    json_escape(wt.search_scope.as_str())
                ));
                out.push_str("      },\n");
            } else {
                out.push_str("      \"whole_table\": null,\n");
            }
            out.push_str("      \"attributes\": [");
            if !rec.attributes.is_empty() {
                out.push('\n');
                for (ai, attr) in rec.attributes.iter().enumerate() {
                    out.push_str("        {\n");
                    out.push_str("          \"name_field\": ");
                    write_composite_field_json(&mut out, &attr.name_field, 5);
                    out.push_str(",\n");
                    out.push_str("          \"value_field\": ");
                    write_composite_field_json(&mut out, &attr.value_field, 5);
                    out.push('\n');
                    out.push_str("        }");
                    if ai + 1 < rec.attributes.len() {
                        out.push(',');
                    }
                    out.push('\n');
                }
                out.push_str("      ");
            }
            out.push_str("]\n");
            out.push_str("    }");
            if ri + 1 < book.recipes.len() {
                out.push(',');
            }
            out.push('\n');
        }
        out.push_str("  ");
    }
    out.push_str("]\n}\n");
    out
}

// ---- Zero-Dependency Recursive-Descent JSON Parser ----

#[derive(Debug)]
enum JsonVal {
    Null,
    Bool,
    Num(f64),
    Str(String),
    Arr(Vec<JsonVal>),
    Obj(Vec<(String, JsonVal)>),
}

impl JsonVal {
    fn as_obj(&self) -> Option<&[(String, JsonVal)]> {
        match self {
            Self::Obj(v) => Some(v),
            _ => None,
        }
    }
    fn get(&self, key: &str) -> Option<&JsonVal> {
        self.as_obj()?
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }
    fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s),
            _ => None,
        }
    }
    fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Num(n) => Some(*n),
            _ => None,
        }
    }
    fn as_arr(&self) -> Option<&[JsonVal]> {
        match self {
            Self::Arr(a) => Some(a),
            _ => None,
        }
    }
}

const MAX_JSON_DEPTH: usize = 64;

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
    depth: usize,
}

impl<'a> JsonParser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            bytes: src.as_bytes(),
            pos: 0,
            depth: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b' ' | b'\n' | b'\r' | b'\t')
        {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    fn parse_val(&mut self) -> Result<JsonVal> {
        if self.depth >= MAX_JSON_DEPTH {
            return Err(anyhow!("JSON nesting depth exceeded {MAX_JSON_DEPTH}"));
        }
        match self.peek() {
            Some(b'{') => self.parse_obj(),
            Some(b'[') => self.parse_arr(),
            Some(b'"') => Ok(JsonVal::Str(self.parse_str()?)),
            Some(b't') => {
                self.expect_lit(b"true")?;
                Ok(JsonVal::Bool)
            }
            Some(b'f') => {
                self.expect_lit(b"false")?;
                Ok(JsonVal::Bool)
            }
            Some(b'n') => {
                self.expect_lit(b"null")?;
                Ok(JsonVal::Null)
            }
            Some(b'-' | b'0'..=b'9') => self.parse_num(),
            other => Err(anyhow!("unexpected JSON byte: {other:?} at {}", self.pos)),
        }
    }

    fn expect_lit(&mut self, lit: &[u8]) -> Result<()> {
        self.skip_ws();
        if self.bytes[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            Ok(())
        } else {
            Err(anyhow!("expected JSON literal at {}", self.pos))
        }
    }

    fn parse_str(&mut self) -> Result<String> {
        self.skip_ws();
        if self.bytes.get(self.pos) != Some(&b'"') {
            return Err(anyhow!("expected '\"' at {}", self.pos));
        }
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            self.pos += 1;
            if b == b'"' {
                return Ok(out);
            }
            if b == b'\\' {
                let esc = *self
                    .bytes
                    .get(self.pos)
                    .ok_or_else(|| anyhow!("unterminated escape"))?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000C}'),
                    b'u' => {
                        if self.pos + 4 > self.bytes.len() {
                            return Err(anyhow!("short \\u escape"));
                        }
                        let hex = std::str::from_utf8(&self.bytes[self.pos..self.pos + 4])?;
                        let code = u32::from_str_radix(hex, 16)?;
                        self.pos += 4;
                        if let Some(ch) = char::from_u32(code) {
                            out.push(ch);
                        }
                    }
                    _ => out.push(esc as char),
                }
            } else {
                // Handle multi-byte UTF-8 safely
                let start = self.pos - 1;
                let char_len = if b < 0x80 {
                    1
                } else if (b & 0xE0) == 0xC0 {
                    2
                } else if (b & 0xF0) == 0xE0 {
                    3
                } else {
                    4
                };
                let end = (start + char_len).min(self.bytes.len());
                self.pos = end;
                let s = std::str::from_utf8(&self.bytes[start..end])?;
                out.push_str(s);
            }
        }
        Err(anyhow!("unterminated JSON string"))
    }

    fn parse_num(&mut self) -> Result<JsonVal> {
        self.skip_ws();
        let start = self.pos;
        while self.pos < self.bytes.len()
            && matches!(
                self.bytes[self.pos],
                b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9'
            )
        {
            self.pos += 1;
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos])?;
        let n: f64 = s.parse().with_context(|| format!("invalid number '{s}'"))?;
        Ok(JsonVal::Num(n))
    }

    fn parse_arr(&mut self) -> Result<JsonVal> {
        self.skip_ws();
        self.pos += 1; // '['
        self.depth += 1;
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(JsonVal::Arr(items));
        }
        loop {
            items.push(self.parse_val()?);
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    break;
                }
                other => return Err(anyhow!("expected ',' or ']' in array, got {other:?}")),
            }
        }
        self.depth -= 1;
        Ok(JsonVal::Arr(items))
    }

    fn parse_obj(&mut self) -> Result<JsonVal> {
        self.skip_ws();
        self.pos += 1; // '{'
        self.depth += 1;
        let mut entries = Vec::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(JsonVal::Obj(entries));
        }
        loop {
            let k = self.parse_str()?;
            if self.peek() != Some(b':') {
                return Err(anyhow!("expected ':' after key '{k}'"));
            }
            self.pos += 1;
            let v = self.parse_val()?;
            entries.push((k, v));
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                other => return Err(anyhow!("expected ',' or '}}' in object, got {other:?}")),
            }
        }
        self.depth -= 1;
        Ok(JsonVal::Obj(entries))
    }
}

fn parse_field_capture_val(v: &JsonVal) -> Result<FieldCapture> {
    let page_index = v
        .get("page_index")
        .and_then(JsonVal::as_f64)
        .unwrap_or(0.0)
        .max(0.0) as u16;
    let mut rects_norm = Vec::new();
    if let Some(arr) = v.get("rects_norm").and_then(JsonVal::as_arr) {
        for item in arr {
            if let Some(r) = item.as_arr() {
                if r.len() >= 4 {
                    rects_norm.push([
                        r[0].as_f64().unwrap_or(0.0) as f32,
                        r[1].as_f64().unwrap_or(0.0) as f32,
                        r[2].as_f64().unwrap_or(0.0) as f32,
                        r[3].as_f64().unwrap_or(0.0) as f32,
                    ]);
                }
            }
        }
    }
    let sample_text = v
        .get("sample_text")
        .and_then(JsonVal::as_str)
        .unwrap_or("")
        .to_string();
    let prefix = v
        .get("prefix")
        .and_then(JsonVal::as_str)
        .unwrap_or("")
        .to_string();
    let suffix = v
        .get("suffix")
        .and_then(JsonVal::as_str)
        .unwrap_or("")
        .to_string();
    let match_mode = v
        .get("match_mode")
        .and_then(JsonVal::as_str)
        .map(MatchMode::from_str)
        .unwrap_or_default();
    let search_scope = v
        .get("search_scope")
        .and_then(JsonVal::as_str)
        .map(PageScope::from_str)
        .unwrap_or_default();
    let table_hint = v.get("table_hint").and_then(|th| {
        if matches!(th, JsonVal::Null) {
            return None;
        }
        Some(TableCellHint {
            table_index: th.get("table_index").and_then(JsonVal::as_f64).unwrap_or(0.0) as usize,
            table_anchor: th
                .get("table_anchor")
                .and_then(JsonVal::as_str)
                .unwrap_or("")
                .to_string(),
            row_index: th.get("row_index").and_then(JsonVal::as_f64).unwrap_or(0.0) as usize,
            col_index: th.get("col_index").and_then(JsonVal::as_f64).unwrap_or(0.0) as usize,
            row_header: th
                .get("row_header")
                .and_then(JsonVal::as_str)
                .unwrap_or("")
                .to_string(),
            col_header: th
                .get("col_header")
                .and_then(JsonVal::as_str)
                .unwrap_or("")
                .to_string(),
            word_start: th
                .get("word_start")
                .and_then(JsonVal::as_f64)
                .map(|n| n.max(0.0) as usize),
            word_count: th
                .get("word_count")
                .and_then(JsonVal::as_f64)
                .map(|n| n.max(0.0) as usize),
            strip_prefix: th
                .get("strip_prefix")
                .and_then(JsonVal::as_str)
                .unwrap_or("")
                .to_string(),
            strip_suffix: th
                .get("strip_suffix")
                .and_then(JsonVal::as_str)
                .unwrap_or("")
                .to_string(),
        })
    });

    Ok(FieldCapture {
        page_index,
        rects_norm,
        sample_text,
        prefix,
        suffix,
        match_mode,
        search_scope,
        table_hint,
    })
}

fn parse_composite_field_val(v: &JsonVal) -> Result<CompositeField> {
    let separator = v
        .get("separator")
        .and_then(JsonVal::as_str)
        .unwrap_or("-")
        .to_string();
    let static_text = v
        .get("static_text")
        .and_then(JsonVal::as_str)
        .map(ToString::to_string);
    let mut parts = Vec::new();
    if let Some(arr) = v.get("parts").and_then(JsonVal::as_arr) {
        for item in arr {
            parts.push(parse_field_capture_val(item)?);
        }
    }
    Ok(CompositeField {
        parts,
        separator,
        static_text,
    })
}

pub fn recipe_book_from_json(json: &str) -> Result<RecipeBook> {
    let mut parser = JsonParser::new(json);
    let root = parser.parse_val()?;
    let name = root
        .get("name")
        .and_then(JsonVal::as_str)
        .unwrap_or("Untitled Recipe Book")
        .to_string();
    let version = root
        .get("version")
        .and_then(JsonVal::as_f64)
        .unwrap_or(1.0)
        .max(1.0) as u32;
    let default_layout = root
        .get("default_layout")
        .and_then(JsonVal::as_str)
        .map(ScrapeTableLayout::from_str)
        .unwrap_or_default();

    let mut recipes = Vec::new();
    if let Some(arr) = root.get("recipes").and_then(JsonVal::as_arr) {
        for r_val in arr {
            let r_name = r_val
                .get("name")
                .and_then(JsonVal::as_str)
                .unwrap_or("Recipe")
                .to_string();
            let kind = r_val
                .get("kind")
                .and_then(JsonVal::as_str)
                .map(ScrapeRecipeKind::from_str)
                .unwrap_or_default();
            let name_field = match r_val.get("name_field") {
                Some(nf) if !matches!(nf, JsonVal::Null) => Some(parse_composite_field_val(nf)?),
                _ => None,
            };
            let layout_override = r_val
                .get("layout_override")
                .and_then(JsonVal::as_str)
                .map(ScrapeTableLayout::from_str);
            let whole_table = r_val.get("whole_table").and_then(|wt| {
                if matches!(wt, JsonVal::Null) {
                    return None;
                }
                let bbox_norm = wt
                    .get("bbox_norm")
                    .and_then(JsonVal::as_arr)
                    .filter(|a| a.len() >= 4)
                    .map(|a| {
                        [
                            a[0].as_f64().unwrap_or(0.0) as f32,
                            a[1].as_f64().unwrap_or(0.0) as f32,
                            a[2].as_f64().unwrap_or(1.0) as f32,
                            a[3].as_f64().unwrap_or(1.0) as f32,
                        ]
                    })
                    .unwrap_or([0.0, 0.0, 1.0, 1.0]);
                Some(WholeTableCapture {
                    page_index: wt
                        .get("page_index")
                        .and_then(JsonVal::as_f64)
                        .unwrap_or(0.0)
                        .max(0.0) as u16,
                    table_index: wt
                        .get("table_index")
                        .and_then(JsonVal::as_f64)
                        .unwrap_or(0.0)
                        .max(0.0) as usize,
                    table_anchor: wt
                        .get("table_anchor")
                        .and_then(JsonVal::as_str)
                        .unwrap_or("")
                        .to_string(),
                    bbox_norm,
                    sample_rows: wt
                        .get("sample_rows")
                        .and_then(JsonVal::as_f64)
                        .unwrap_or(0.0)
                        .max(0.0) as usize,
                    sample_cols: wt
                        .get("sample_cols")
                        .and_then(JsonVal::as_f64)
                        .unwrap_or(0.0)
                        .max(0.0) as usize,
                    search_scope: wt
                        .get("search_scope")
                        .and_then(JsonVal::as_str)
                        .map(PageScope::from_str)
                        .unwrap_or_default(),
                })
            });
            let mut attributes = Vec::new();
            if let Some(a_arr) = r_val.get("attributes").and_then(JsonVal::as_arr) {
                for a_val in a_arr {
                    let nf = a_val
                        .get("name_field")
                        .map(parse_composite_field_val)
                        .transpose()?
                        .unwrap_or_default();
                    let vf = a_val
                        .get("value_field")
                        .map(parse_composite_field_val)
                        .transpose()?
                        .unwrap_or_default();
                    attributes.push(AttributeRule {
                        name_field: nf,
                        value_field: vf,
                    });
                }
            }
            recipes.push(ScrapeRecipe {
                name: r_name,
                kind,
                name_field,
                layout_override,
                attributes,
                whole_table,
            });
        }
    }

    Ok(RecipeBook {
        name,
        version,
        default_layout,
        recipes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_word(text: &str, left: f32, right: f32, bottom: f32, top: f32) -> WordBox {
        WordBox {
            text: text.to_string(),
            left,
            right,
            bottom,
            top,
        }
    }

    #[test]
    fn test_recipe_book_json_roundtrip_and_dir_storage() -> Result<()> {
        let mut book = RecipeBook::new("Monthly Utility Report");
        book.default_layout = ScrapeTableLayout::Vertical;

        let mut rec = ScrapeRecipe::new("Meter Summary", 2);
        rec.name_field = Some(CompositeField::from_capture(FieldCapture {
            page_index: 0,
            rects_norm: vec![[0.1, 0.8, 0.4, 0.85]],
            sample_text: "Utility Statement".to_string(),
            prefix: "Report:".to_string(),
            suffix: "2026".to_string(),
            match_mode: MatchMode::AutoAnchor,
            search_scope: PageScope::AnyPage,
            table_hint: None,
        }));
        // Multi-part attribute: "September" + "-" + "2026"
        rec.attributes[0].name_field = CompositeField {
            parts: vec![
                FieldCapture {
                    page_index: 1,
                    rects_norm: vec![[0.5, 0.7, 0.65, 0.73]],
                    sample_text: "September".to_string(),
                    prefix: "August".to_string(),
                    suffix: "October".to_string(),
                    match_mode: MatchMode::TableRowColIndex,
                    search_scope: PageScope::AnyPage,
                    table_hint: Some(TableCellHint {
                        table_index: 0,
                        table_anchor: "Metric | August | September".to_string(),
                        row_index: 0,
                        col_index: 2,
                        row_header: "Metric".to_string(),
                        col_header: "September".to_string(),
                        word_start: None,
                        word_count: None,
                        strip_prefix: String::new(),
                        strip_suffix: String::new(),
                    }),
                },
                FieldCapture {
                    page_index: 1,
                    rects_norm: vec![[0.2, 0.85, 0.3, 0.88]],
                    sample_text: "2026".to_string(),
                    prefix: "Year".to_string(),
                    suffix: "".to_string(),
                    match_mode: MatchMode::AutoAnchor,
                    search_scope: PageScope::AnyPage,
                    table_hint: None,
                },
            ],
            separator: "-".to_string(),
            static_text: None,
        };
        rec.attributes[0].value_field = CompositeField::from_capture(FieldCapture {
            page_index: 1,
            rects_norm: vec![[0.5, 0.6, 0.65, 0.63]],
            sample_text: "1,420.50".to_string(),
            prefix: "Usage".to_string(),
            suffix: "kWh".to_string(),
            match_mode: MatchMode::TableRowColIndex,
            search_scope: PageScope::AnyPage,
            table_hint: Some(TableCellHint {
                table_index: 0,
                table_anchor: "Metric | August | September".to_string(),
                row_index: 2,
                col_index: 2,
                row_header: "Usage".to_string(),
                col_header: "September".to_string(),
                word_start: None,
                word_count: None,
                strip_prefix: String::new(),
                strip_suffix: String::new(),
            }),
        });
        book.recipes.push(rec);

        let json = recipe_book_to_json(&book);
        let parsed = recipe_book_from_json(&json)?;
        assert_eq!(parsed.name, book.name);
        assert_eq!(parsed.default_layout, ScrapeTableLayout::Vertical);
        assert_eq!(parsed.recipes.len(), 1);
        assert_eq!(parsed.recipes[0].attributes[0].name_field.parts.len(), 2);
        assert_eq!(
            parsed.recipes[0].attributes[0].name_field.sample_display(),
            "September-2026"
        );

        let tmp = std::env::temp_dir().join(format!("micropdf_scrape_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let saved_path = save_recipe_book_to_dir(&tmp, &book)?;
        let listed = list_saved_recipe_books(&tmp);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].1, "Monthly Utility Report");
        let loaded = load_recipe_book_from_file(&saved_path)?;
        assert_eq!(loaded.name, "Monthly Utility Report");
        delete_recipe_book_file(&saved_path)?;
        assert!(list_saved_recipe_books(&tmp).is_empty());
        let _ = std::fs::remove_dir_all(&tmp);
        Ok(())
    }

    #[test]
    fn test_scrape_sentence_table_multipart_batch_and_xlsx_export() -> Result<()> {
        // Teach on PDF #1 (2 pages: sentence on page 0, table on page 1)
        let p0_teach = ScrapePageData::from_words_and_tables(
            0,
            600.0,
            800.0,
            vec![
                mk_word("Account", 50.0, 100.0, 700.0, 714.0),
                mk_word("Name:", 105.0, 145.0, 700.0, 714.0),
                mk_word("Acme", 150.0, 190.0, 700.0, 714.0),
                mk_word("Corp", 195.0, 230.0, 700.0, 714.0),
                mk_word("Status:", 240.0, 290.0, 700.0, 714.0),
                mk_word("Active", 295.0, 340.0, 700.0, 714.0),
            ],
            Vec::new(),
        );
        let table_teach = ExcelTableGrid {
            rows: vec![
                vec!["Item".into(), "July".into(), "August".into(), "September".into()],
                vec!["Power".into(), "100".into(), "110".into(), "125.50".into()],
                vec!["Water".into(), "40".into(), "42".into(), "48.25".into()],
            ],
            merges: Vec::new(),
            page_num: 2,
            is_lattice: true,
            bbox: (50.0, 550.0, 500.0, 650.0),
            col_bounds: Vec::new(),
            row_bounds: Vec::new(),
        };
        let p1_teach = ScrapePageData::from_words_and_tables(
            1,
            600.0,
            800.0,
            vec![
                mk_word("Fiscal", 50.0, 90.0, 700.0, 714.0),
                mk_word("Year", 95.0, 130.0, 700.0, 714.0),
                mk_word("2026", 135.0, 170.0, 700.0, 714.0),
                mk_word("Summary", 175.0, 230.0, 700.0, 714.0),
            ],
            vec![table_teach],
        );

        // Build captures using the live selection builder
        let cap_company = build_field_capture_from_selection(
            &p0_teach,
            &[[148.0, 698.0, 232.0, 716.0]],
            "Acme Corp",
        );
        let cap_month = build_field_capture_from_selection(
            &p1_teach,
            &[[440.0, 610.0, 540.0, 645.0]],
            "September",
        );
        let cap_year = build_field_capture_from_selection(
            &p1_teach,
            &[[133.0, 698.0, 172.0, 716.0]],
            "2026",
        );
        let cap_water_val = build_field_capture_from_selection(
            &p1_teach,
            &[[440.0, 505.0, 540.0, 545.0]],
            "48.25",
        );
        assert_eq!(cap_water_val.match_mode, MatchMode::TableRowColIndex);
        assert_eq!(cap_water_val.table_hint.as_ref().map(|h| (h.row_index, h.col_index)), Some((2, 3)));

        let mut book = RecipeBook::new("Monthly Utilities");
        let mut rec = ScrapeRecipe::new("Billing", 2);
        rec.attributes[0].name_field = CompositeField::from_static("Company");
        rec.attributes[0].value_field = CompositeField::from_capture(cap_company);
        rec.attributes[1].name_field = CompositeField {
            parts: vec![cap_month, cap_year],
            separator: "-".to_string(),
            static_text: None,
        };
        rec.attributes[1].value_field = CompositeField::from_capture(cap_water_val);
        book.recipes.push(rec);

        // Run on PDF #2 where the month changed to "October", year is "2027", company is "Beta Labs",
        // and the sentence shifted to a different Y position!
        let p0_new = ScrapePageData::from_words_and_tables(
            0,
            600.0,
            800.0,
            vec![
                mk_word("Account", 50.0, 100.0, 620.0, 634.0),
                mk_word("Name:", 105.0, 145.0, 620.0, 634.0),
                mk_word("Beta", 150.0, 185.0, 620.0, 634.0),
                mk_word("Labs", 190.0, 225.0, 620.0, 634.0),
                mk_word("Status:", 235.0, 285.0, 620.0, 634.0),
                mk_word("Active", 290.0, 335.0, 620.0, 634.0),
            ],
            Vec::new(),
        );
        let table_new = ExcelTableGrid {
            rows: vec![
                vec!["Item".into(), "August".into(), "September".into(), "October".into()],
                vec!["Power".into(), "110".into(), "125.50".into(), "131.00".into()],
                vec!["Water".into(), "42".into(), "48.25".into(), "53.75".into()],
            ],
            merges: Vec::new(),
            page_num: 2,
            is_lattice: true,
            bbox: (50.0, 550.0, 480.0, 630.0),
            col_bounds: Vec::new(),
            row_bounds: Vec::new(),
        };
        let p1_new = ScrapePageData::from_words_and_tables(
            1,
            600.0,
            800.0,
            vec![
                mk_word("Fiscal", 50.0, 90.0, 680.0, 694.0),
                mk_word("Year", 95.0, 130.0, 680.0, 694.0),
                mk_word("2027", 135.0, 170.0, 680.0, 694.0),
                mk_word("Summary", 175.0, 230.0, 680.0, 694.0),
            ],
            vec![table_new],
        );

        let run1 = run_recipe_book_on_pages(&book, "sep_2026.pdf", &[p0_teach, p1_teach]);
        let run2 = run_recipe_book_on_pages(&book, "oct_2027.pdf", &[p0_new, p1_new]);

        assert_eq!(run1.recipes[0].rows[0].attributes[0].value.text, "Acme Corp");
        assert_eq!(run1.recipes[0].rows[0].attributes[1].name.text, "September-2026");
        assert_eq!(run1.recipes[0].rows[0].attributes[1].value.text, "48.25");

        assert_eq!(run2.recipes[0].rows[0].attributes[0].value.text, "Beta Labs");
        assert_eq!(run2.recipes[0].rows[0].attributes[1].name.text, "October-2027");
        assert_eq!(run2.recipes[0].rows[0].attributes[1].value.text, "53.75");

        // Merge into batch run and export both Horizontal and Vertical .xlsx
        let mut merged = merge_scrape_run_results(&book.name, vec![run1, run2]);
        let xlsx_h = export_scrape_result_to_xlsx(&merged)?;
        assert!(xlsx_h.starts_with(b"PK\x03\x04"), "Horizontal XLSX must be valid ZIP");

        merged.recipes[0].layout = ScrapeTableLayout::Vertical;
        let xlsx_v = export_scrape_result_to_xlsx(&merged)?;
        assert!(xlsx_v.starts_with(b"PK\x03\x04"), "Vertical XLSX must be valid ZIP");
        Ok(())
    }

    #[test]
    fn test_json_parser_deep_nesting_guard() {
        let deep = format!("{}{}", "[".repeat(128), "]".repeat(128));
        let res = recipe_book_from_json(&deep);
        assert!(res.is_err(), "deeply nested JSON should return Err cleanly");
    }

    #[test]
    fn test_scrape_page_data_staggered_y_does_not_panic_driftsort() {
        // Staggered baselines (2.5pt steps with reversed X) previously violated strict weak
        // ordering in `words.sort_by` and triggered Rust 1.81+ driftsort panics on real PDFs.
        let mut words = Vec::new();
        for i in 0..60 {
            let y = 700.0 - (i as f32) * 2.5;
            let x = 500.0 - ((i * 37) % 450) as f32;
            words.push(mk_word(&format!("W{i}"), x, x + 28.0, y, y + 12.0));
        }
        // Also include a NaN-safe / degenerate word box
        words.push(mk_word("Top", 40.0, 70.0, 750.0, 762.0));
        let page = ScrapePageData::from_words_and_tables(0, 600.0, 800.0, words, Vec::new());
        assert_eq!(page.words.len(), 61);
        assert_eq!(page.words[0].text, "Top");
        assert!(page.full_text.starts_with("Top"));
    }

    #[test]
    fn test_scrape_table_unequal_cols_subcell_and_footnote_stripping() -> Result<()> {
        // Mirrors real financial tables with a wide label column + narrow date columns
        // containing superscript footnote letters (`P`/`R`), a column-number row (`1..7`),
        // and parenthesized percentage values like `(+4.09)`.
        let col_bounds = vec![
            (40.0, 190.0),  // col 0: Particulars (wide)
            (190.0, 250.0), // col 1: June 2025R
            (250.0, 310.0), // col 2: September 2025R
            (310.0, 370.0), // col 3: June 2026P
            (370.0, 430.0), // col 4: September 2026P
            (430.0, 500.0), // col 5: July-September FY26R
            (500.0, 570.0), // col 6: July-September FY27P
        ];
        let row_bounds = vec![
            (690.0, 730.0), // row 0: headers
            (670.0, 690.0), // row 1: column numbers 1..7
            (640.0, 670.0), // row 2: Private Sector growth
        ];
        let table_oct = ExcelTableGrid {
            rows: vec![
                vec![
                    "Particulars".into(),
                    "June 2025R".into(),
                    "September 2025R".into(),
                    "June 2026P".into(),
                    "September 2026P".into(),
                    "July-September FY26R".into(),
                    "July-September FY27P".into(),
                ],
                vec![
                    "1".into(),
                    "2".into(),
                    "3".into(),
                    "4".into(),
                    "5".into(),
                    "6=3-2".into(),
                    "7=5-4".into(),
                ],
                vec![
                    "Private Sector".into(),
                    "(+6.49)".into(),
                    "(+6.29)".into(),
                    "(+4.48)".into(),
                    "(+4.09)".into(),
                    "8402".into(),
                    "1979".into(),
                ],
            ],
            merges: Vec::new(),
            page_num: 1,
            is_lattice: true,
            bbox: (40.0, 570.0, 640.0, 730.0),
            col_bounds: col_bounds.clone(),
            row_bounds: row_bounds.clone(),
        };
        let p_oct = ScrapePageData::from_words_and_tables(0, 600.0, 800.0, Vec::new(), vec![table_oct]);

        // Highlight "September" + "2026" inside col 4 ("September 2026P") and "+4.09" inside "(+4.09)"
        let a1_1 = build_field_capture_from_selection(&p_oct, &[[375.0, 712.0, 420.0, 725.0]], "September");
        let a1_2 = build_field_capture_from_selection(&p_oct, &[[385.0, 695.0, 412.0, 708.0]], "2026");
        let v1 = build_field_capture_from_selection(&p_oct, &[[382.0, 648.0, 415.0, 662.0]], "+4.09");

        // Highlight "September" + "2025" inside col 2 ("September 2025R") — must NOT collide with row 1 "5"!
        let a3_1 = build_field_capture_from_selection(&p_oct, &[[255.0, 712.0, 305.0, 725.0]], "September");
        let a3_2 = build_field_capture_from_selection(&p_oct, &[[265.0, 695.0, 295.0, 708.0]], "2025");
        let v3 = build_field_capture_from_selection(&p_oct, &[[262.0, 648.0, 295.0, 662.0]], "+6.29");

        let mut book = RecipeBook::new("BB Indicators");
        let mut rec = ScrapeRecipe::new("Private Sector Credit Growth", 2);
        rec.attributes[0].name_field = CompositeField {
            parts: vec![a1_1, a1_2],
            separator: "-".to_string(),
            static_text: None,
        };
        rec.attributes[0].value_field = CompositeField::from_capture(v1);
        rec.attributes[1].name_field = CompositeField {
            parts: vec![a3_1, a3_2],
            separator: "-".to_string(),
            static_text: None,
        };
        rec.attributes[1].value_field = CompositeField::from_capture(v3);
        book.recipes.push(rec);

        // Verify JSON round-trip preserves sub-cell slice fields
        let json = recipe_book_to_json(&book);
        let book = recipe_book_from_json(&json)?;

        let run_oct = run_recipe_book_on_pages(&book, "10.Oct2026.pdf", &[p_oct]);
        assert_eq!(run_oct.recipes[0].rows[0].attributes[0].name.text, "September-2026");
        assert_eq!(run_oct.recipes[0].rows[0].attributes[0].value.text, "+4.09");
        assert_eq!(run_oct.recipes[0].rows[0].attributes[1].name.text, "September-2025");
        assert_eq!(run_oct.recipes[0].rows[0].attributes[1].value.text, "+6.29");

        // Next month's PDF: col 4 changes from "September 2026P" -> "October 2026R" and "(+4.09)" -> "(+5.12)"
        let table_nov = ExcelTableGrid {
            rows: vec![
                vec![
                    "Particulars".into(),
                    "June 2025R".into(),
                    "October 2025R".into(),
                    "June 2026P".into(),
                    "October 2026R".into(),
                    "July-October FY26R".into(),
                    "July-October FY27P".into(),
                ],
                vec!["1".into(), "2".into(), "3".into(), "4".into(), "5".into(), "6=3-2".into(), "7=5-4".into()],
                vec!["Private Sector".into(), "(+6.49)".into(), "(+6.10)".into(), "(+4.48)".into(), "(+5.12)".into(), "9000".into(), "2100".into()],
            ],
            merges: Vec::new(),
            page_num: 1,
            is_lattice: true,
            bbox: (40.0, 570.0, 640.0, 730.0),
            col_bounds,
            row_bounds,
        };
        let p_nov = ScrapePageData::from_words_and_tables(0, 600.0, 800.0, Vec::new(), vec![table_nov]);
        let run_nov = run_recipe_book_on_pages(&book, "11.Nov2026.pdf", &[p_nov]);
        assert_eq!(run_nov.recipes[0].rows[0].attributes[0].name.text, "October-2026");
        assert_eq!(run_nov.recipes[0].rows[0].attributes[0].value.text, "+5.12");
        assert_eq!(run_nov.recipes[0].rows[0].attributes[1].name.text, "October-2025");
        assert_eq!(run_nov.recipes[0].rows[0].attributes[1].value.text, "+6.10");
        Ok(())
    }

    #[test]
    fn test_whole_table_recipe_and_combined_field_sheets_xlsx() -> Result<()> {
        let table1 = ExcelTableGrid {
            rows: vec![
                vec!["Particulars".into(), "June 2025".into(), "Sep 2026".into()],
                vec!["Private Sector".into(), "(+6.49)".into(), "(+4.09)".into()],
                vec!["Broad Money".into(), "(+6.95)".into(), "(+12.97)".into()],
            ],
            merges: Vec::new(),
            page_num: 1,
            is_lattice: true,
            bbox: (40.0, 540.0, 500.0, 700.0),
            col_bounds: vec![(40.0, 240.0), (240.0, 390.0), (390.0, 540.0)],
            row_bounds: vec![(640.0, 700.0), (570.0, 640.0), (500.0, 570.0)],
        };
        let p_oct = ScrapePageData::from_words_and_tables(0, 600.0, 800.0, Vec::new(), vec![table1]);

        let wt = build_whole_table_capture_from_selection(&p_oct, &[[260.0, 580.0, 360.0, 620.0]])
            .expect("must detect whole table");
        assert_eq!(wt.sample_rows, 3);
        assert_eq!(wt.sample_cols, 3);

        // Book with 2 Normal Field Recipes + 1 Whole-Table Recipe
        let mut book = RecipeBook::new("Indicators");
        let mut f1 = ScrapeRecipe::new("Broad Money Growth", 1);
        f1.attributes[0].name_field = CompositeField::from_static("Sep 2026");
        f1.attributes[0].value_field = CompositeField::from_static("+12.97");
        let mut f2 = ScrapeRecipe::new("Private Sector Credit Growth", 1);
        f2.attributes[0].name_field = CompositeField::from_static("Sep 2026");
        f2.attributes[0].value_field = CompositeField::from_static("+4.09");
        let mut t1 = ScrapeRecipe::new_table_recipe("Money and Credit");
        t1.whole_table = Some(wt);
        book.recipes.push(f1);
        book.recipes.push(f2);
        book.recipes.push(t1);

        // JSON round-trip preserves kind == Table and whole_table
        let json = recipe_book_to_json(&book);
        let parsed = recipe_book_from_json(&json)?;
        assert_eq!(parsed.recipes.len(), 3);
        assert_eq!(parsed.recipes[2].kind, ScrapeRecipeKind::Table);
        assert!(parsed.recipes[2].whole_table.is_some());

        // Run on a new month's PDF where the table shifted to page 1 (page 2 visually)
        let table_nov = ExcelTableGrid {
            rows: vec![
                vec!["Particulars".into(), "June 2025".into(), "Oct 2026".into()],
                vec!["Private Sector".into(), "(+6.49)".into(), "(+5.12)".into()],
                vec!["Broad Money".into(), "(+6.95)".into(), "(+13.40)".into()],
            ],
            merges: Vec::new(),
            page_num: 2,
            is_lattice: true,
            bbox: (40.0, 540.0, 480.0, 680.0),
            col_bounds: vec![(40.0, 240.0), (240.0, 390.0), (390.0, 540.0)],
            row_bounds: vec![(620.0, 680.0), (550.0, 620.0), (480.0, 550.0)],
        };
        let p_empty = ScrapePageData::from_words_and_tables(0, 600.0, 800.0, Vec::new(), Vec::new());
        let p_nov = ScrapePageData::from_words_and_tables(1, 600.0, 800.0, Vec::new(), vec![table_nov]);
        let run = run_recipe_book_on_pages(&parsed, "11.Nov2026.pdf", &[p_empty, p_nov]);
        assert_eq!(run.recipes[2].tables.len(), 1);
        assert_eq!(run.recipes[2].tables[0].matched_page, Some(1));
        assert_eq!(run.recipes[2].tables[0].rows[1][2], "(+5.12)");

        // Export Excel: 2 Field Recipes share Sheet 1 ("Indicators"), Table Recipe gets Sheet 2 ("Money and Credit")
        let xlsx = export_scrape_result_to_xlsx(&run)?;
        let tmp_xlsx = std::env::temp_dir().join(format!(
            "micropdf_table_recipe_test_{}.xlsx",
            std::process::id()
        ));
        std::fs::write(&tmp_xlsx, &xlsx)?;
        let mut reader = crate::zip_mini::ZipFileReader::open(&tmp_xlsx)?;
        let wb_xml = String::from_utf8(reader.read_entry("xl/workbook.xml")?)?;
        assert!(wb_xml.contains("name=\"Indicators\""), "Field recipes must share combined sheet");
        assert!(wb_xml.contains("name=\"Money and Credit\""), "Table recipe must get its own sheet");
        assert!(!wb_xml.contains("name=\"Broad Money Growth\""), "Normal field recipes must not create separate sheets");
        let s1_xml = String::from_utf8(reader.read_entry("xl/worksheets/sheet1.xml")?)?;
        let shared_xml = String::from_utf8(reader.read_entry("xl/sharedStrings.xml")?)?;
        assert!(shared_xml.contains("Broad Money Growth"));
        assert!(shared_xml.contains("Private Sector Credit Growth"));
        assert!(shared_xml.contains("Oct 2026"));
        assert!(!s1_xml.is_empty());
        let _ = std::fs::remove_file(&tmp_xlsx);
        Ok(())
    }

    #[test]
    fn test_page_shift_with_decoy_table_on_hint_page() {
        // Template PDF: Monetary Survey table is on page 5 (0-based index 4).
        let target_template = ExcelTableGrid {
            rows: vec![
                vec!["Particulars".into(), "Sep 2026".into(), "Aug 2026".into()],
                vec!["Broad Money (M2)".into(), "215000".into(), "210000".into()],
                vec!["Reserve Money".into(), "38500".into(), "37900".into()],
            ],
            merges: Vec::new(),
            page_num: 5,
            is_lattice: true,
            bbox: (40.0, 540.0, 480.0, 680.0),
            col_bounds: vec![(40.0, 240.0), (240.0, 390.0), (390.0, 540.0)],
            row_bounds: vec![(620.0, 680.0), (550.0, 620.0), (480.0, 550.0)],
        };
        let p4_tpl = ScrapePageData::from_words_and_tables(4, 600.0, 800.0, Vec::new(), vec![target_template]);
        let whole_cap = build_whole_table_capture_from_selection(&p4_tpl, &[[260.0, 560.0, 360.0, 610.0]]).unwrap();
        let mut book = RecipeBook::new("Monthly Report");
        book.recipes.clear();
        let mut t_rec = ScrapeRecipe::new_table_recipe("Monetary Survey");
        t_rec.whole_table = Some(whole_cap);
        book.recipes.push(t_rec);

        // New PDF: Page 5 (idx 4) now holds a DECOY table with similar date headers,
        // while the real Monetary Survey table shifted to Page 6 (idx 5)!
        let decoy_p5 = ExcelTableGrid {
            rows: vec![
                vec!["Particulars".into(), "Oct 2026".into(), "Sep 2026".into()],
                vec!["Export Receipts".into(), "4200".into(), "4100".into()],
                vec!["Import Payments".into(), "5300".into(), "5150".into()],
            ],
            merges: Vec::new(),
            page_num: 5,
            is_lattice: true,
            bbox: (40.0, 540.0, 480.0, 680.0),
            col_bounds: vec![(40.0, 240.0), (240.0, 390.0), (390.0, 540.0)],
            row_bounds: vec![(620.0, 680.0), (550.0, 620.0), (480.0, 550.0)],
        };
        let target_shifted_p6 = ExcelTableGrid {
            rows: vec![
                vec!["Particulars".into(), "Oct 2026".into(), "Sep 2026".into()],
                vec!["Broad Money (M2)".into(), "221500".into(), "215000".into()],
                vec!["Reserve Money".into(), "39400".into(), "38500".into()],
            ],
            merges: Vec::new(),
            page_num: 6,
            is_lattice: true,
            bbox: (40.0, 540.0, 480.0, 680.0),
            col_bounds: vec![(40.0, 240.0), (240.0, 390.0), (390.0, 540.0)],
            row_bounds: vec![(620.0, 680.0), (550.0, 620.0), (480.0, 550.0)],
        };
        let p4_decoy = ScrapePageData::from_words_and_tables(4, 600.0, 800.0, Vec::new(), vec![decoy_p5.clone()]);
        let p5_real = ScrapePageData::from_words_and_tables(5, 600.0, 800.0, Vec::new(), vec![target_shifted_p6.clone()]);
        let run_p6 = run_recipe_book_on_pages(&book, "10.Oct2026.pdf", &[p4_decoy, p5_real]);
        assert_eq!(run_p6.recipes[0].tables[0].matched_page, Some(5), "Must match shifted table on page 6 over decoy on page 5");
        assert_eq!(run_p6.recipes[0].tables[0].rows[1][1], "221500");

        // Also test shifting backward to Page 4 (idx 3) while decoy sits on Page 5 (idx 4)
        let p3_real = ScrapePageData::from_words_and_tables(3, 600.0, 800.0, Vec::new(), vec![target_shifted_p6]);
        let p4_decoy2 = ScrapePageData::from_words_and_tables(4, 600.0, 800.0, Vec::new(), vec![decoy_p5]);
        let run_p4 = run_recipe_book_on_pages(&book, "10.Oct2026_short.pdf", &[p3_real, p4_decoy2]);
        assert_eq!(run_p4.recipes[0].tables[0].matched_page, Some(3), "Must match shifted table on page 4 over decoy on page 5");
        assert_eq!(run_p4.recipes[0].tables[0].rows[1][1], "221500");
    }

    #[test]
    fn test_field_recipe_page_shift_sentence_and_table_parts() {
        // 1. Sentence-based Field Recipe captured on page 5 (idx 4) where surrounding month changes
        //    from "September 2026" to "October 2026" AND the sentence moves to page 6 (idx 5).
        let mut book = RecipeBook::new("Field Shift Book");
        book.recipes.clear();
        let mut rec = ScrapeRecipe::new("Inflation", 2);
        rec.attributes[0].name_field = CompositeField::from_static("Headline CPI");
        rec.attributes[0].value_field = CompositeField {
            parts: vec![FieldCapture {
                page_index: 4,
                rects_norm: vec![[0.4, 0.2, 0.5, 0.25]],
                sample_text: "9.92".into(),
                prefix: "headline inflation stood at".into(),
                suffix: "percent in September 2026".into(),
                match_mode: MatchMode::AutoAnchor,
                search_scope: PageScope::AnyPage,
                table_hint: None,
            }],
            separator: " ".into(),
            static_text: None,
        };
        // 2. Co-located FixedRegion attribute on the same page 5 (idx 4) that should follow
        //    page 5 -> page 6 automatically once the sentence on page 5 is detected on page 6.
        rec.attributes[1].name_field = CompositeField::from_static("Period");
        rec.attributes[1].value_field = CompositeField {
            parts: vec![FieldCapture {
                page_index: 4,
                rects_norm: vec![[0.1, 0.85, 0.35, 0.92]],
                sample_text: "Sep 2026".into(),
                prefix: String::new(),
                suffix: String::new(),
                match_mode: MatchMode::FixedRegion,
                search_scope: PageScope::AnyPage,
                table_hint: None,
            }],
            separator: " ".into(),
            static_text: None,
        };
        book.recipes.push(rec);

        let p4_other = ScrapePageData::from_words_and_tables(
            4,
            600.0,
            800.0,
            vec![
                WordBox { text: "Unrelated".into(), left: 65.0, right: 140.0, bottom: 690.0, top: 710.0 },
                WordBox { text: "text".into(), left: 145.0, right: 185.0, bottom: 690.0, top: 710.0 },
                WordBox { text: "here".into(), left: 190.0, right: 230.0, bottom: 690.0, top: 710.0 },
            ],
            Vec::new(),
        );
        let p5_shifted = ScrapePageData::from_words_and_tables(
            5,
            600.0,
            800.0,
            vec![
                WordBox { text: "Oct".into(), left: 70.0, right: 100.0, bottom: 690.0, top: 710.0 },
                WordBox { text: "2026".into(), left: 105.0, right: 145.0, bottom: 690.0, top: 710.0 },
                WordBox { text: "Headline".into(), left: 50.0, right: 110.0, bottom: 400.0, top: 414.0 },
                WordBox { text: "inflation".into(), left: 115.0, right: 170.0, bottom: 400.0, top: 414.0 },
                WordBox { text: "stood".into(), left: 175.0, right: 210.0, bottom: 400.0, top: 414.0 },
                WordBox { text: "at".into(), left: 215.0, right: 230.0, bottom: 400.0, top: 414.0 },
                WordBox { text: "10.87".into(), left: 235.0, right: 275.0, bottom: 400.0, top: 414.0 },
                WordBox { text: "percent".into(), left: 280.0, right: 330.0, bottom: 400.0, top: 414.0 },
                WordBox { text: "in".into(), left: 335.0, right: 350.0, bottom: 400.0, top: 414.0 },
                WordBox { text: "October".into(), left: 355.0, right: 410.0, bottom: 400.0, top: 414.0 },
                WordBox { text: "2026".into(), left: 415.0, right: 455.0, bottom: 400.0, top: 414.0 },
            ],
            Vec::new(),
        );

        let run = run_recipe_book_on_pages(&book, "10.Oct2026.pdf", &[p4_other, p5_shifted]);
        assert_eq!(run.recipes[0].rows[0].attributes[0].value.matched_page, Some(5));
        assert_eq!(run.recipes[0].rows[0].attributes[0].value.text, "10.87");
        assert_eq!(run.recipes[0].rows[0].attributes[1].value.matched_page, Some(5));
        assert_eq!(run.recipes[0].rows[0].attributes[1].value.text, "Oct 2026");
    }
}


