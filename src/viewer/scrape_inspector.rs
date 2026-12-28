//! Data Scrape (Recipe Book) Live Canvas Highlighting & Right Inspector UI.
//!
//! - Zero idle RAM: `ScrapeInspectorState` lives inside `InspectorPanel::Scrape(Box<...>)`
//!   and is completely dropped when the inspector is closed or the user switches tabs.
//! - Live Canvas: draws distinct per-attribute translucent highlights + compact corner badges
//!   (`DN`, `A1`, `A1.2`, `V1`, `A2`, `V2`, ...) directly on the active PDF pages.
//! - Guided Capture: drag-selecting text (or double-clicking a word) on any page immediately
//!   captures the active Attribute Name, Attribute Part (`+ Part`), Value, or Data Name,
//!   auto-detecting table cells and advancing to the next step.

use std::path::{Path, PathBuf};

use pdfium_render::prelude::PdfRenderConfig;
use winit::keyboard::{Key, NamedKey};

use crate::scrape::{
    attr_highlight_color, build_field_capture_from_selection,
    build_whole_table_capture_from_selection, default_recipes_dir, delete_recipe_book_file,
    export_scrape_result_to_xlsx, extract_scrape_page_data, list_saved_recipe_books,
    load_recipe_book_from_file, merge_scrape_run_results, recipe_book_to_json,
    run_recipe_book_on_pages, save_recipe_book_to_dir, AttributeRule, CompositeField,
    MatchConfidence, PageScope, RecipeBook, ScrapePageData, ScrapeRecipe, ScrapeRecipeKind,
    ScrapeRunResult, ScrapeTableLayout, DATA_NAME_HIGHLIGHT, TABLE_RECIPE_HIGHLIGHT,
};

use super::inspector::{InspBox, InspDrawMetrics, InspLayoutMetrics, InspectorHit, InspectorPanel};
use super::render::{blend_rect_rgba, draw_rect_border};
use super::state::{MouseMode, PdfViewerApp, PendingDialog};
use super::theme::UiTheme;
use super::ui_draw::*;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum ScrapeScreen {
    BookHome,
    RecipeEditor { recipe_idx: usize },
    RunPreview,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum ScrapeCaptureTarget {
    None,
    DataName { append_part: bool },
    AttrName { attr_idx: usize, append_part: bool },
    AttrValue { attr_idx: usize, append_part: bool },
    WholeTable,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum ScrapeTextFocus {
    None,
    BookName,
    RecipeName(usize),
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum ScrapeHit {
    // Library & BookHome
    ToggleBookDropdown,
    SelectSavedBook(usize),
    NewBook,
    SaveBook,
    DeleteSavedBook,
    ImportBook,
    ExportBook,
    FocusBookName,
    BookLayout(ScrapeTableLayout),
    NewRecipe,
    NewTableRecipe,
    EditRecipe(usize),
    DeleteRecipe(usize),
    RunCurrentPdf,
    RunBatchPdfs,
    // RecipeEditor
    BackToBook,
    FocusRecipeName(usize),
    PickDataName,
    AddDataNamePart,
    ClearDataNameField,
    CycleRecipeLayout,
    CancelCapture,
    AddAttribute,
    RemoveAttribute(usize),
    PickAttrName(usize),
    AddAttrNamePart(usize),
    CycleAttrSeparator(usize),
    PickAttrValue(usize),
    AddAttrValuePart(usize),
    CycleValueMode(usize),
    JumpToAttrPage(usize),
    // Whole-Table RecipeEditor
    PickWholeTable,
    CycleWholeTableScope,
    JumpToWholeTablePage,
    // RunPreview
    SelectPreviewRecipe(usize),
    PreviewLayout(ScrapeTableLayout),
    JumpPreviewMatch(usize, usize),
    JumpPreviewTable(usize),
    ExportXlsx,
}

#[derive(Clone, Debug)]
pub(super) struct ScrapeInspectorState {
    pub(super) screen: ScrapeScreen,
    pub(super) recipes_dir: PathBuf,
    pub(super) saved_books: Vec<(PathBuf, String)>,
    pub(super) active_book_path: Option<PathBuf>,
    pub(super) book_dropdown_open: bool,
    pub(super) book: RecipeBook,
    pub(super) capture_target: ScrapeCaptureTarget,
    pub(super) text_focus: ScrapeTextFocus,
    pub(super) last_run: Option<ScrapeRunResult>,
    pub(super) preview_recipe_idx: usize,
    pub(super) status_msg: Option<String>,
}

impl ScrapeInspectorState {
    pub(super) fn open_with_dir(recipes_dir: PathBuf, default_book_name: String) -> Self {
        let saved_books = list_saved_recipe_books(&recipes_dir);
        let (active_book_path, book) = if let Some((path, _)) = saved_books.first() {
            match load_recipe_book_from_file(path) {
                Ok(b) => (Some(path.clone()), b),
                Err(_) => (None, RecipeBook::new(default_book_name)),
            }
        } else {
            (None, RecipeBook::new(default_book_name))
        };
        Self {
            screen: ScrapeScreen::BookHome,
            recipes_dir,
            saved_books,
            active_book_path,
            book_dropdown_open: false,
            book,
            capture_target: ScrapeCaptureTarget::None,
            text_focus: ScrapeTextFocus::None,
            last_run: None,
            preview_recipe_idx: 0,
            status_msg: None,
        }
    }

    pub(super) fn refresh_library(&mut self) {
        self.saved_books = list_saved_recipe_books(&self.recipes_dir);
    }

    pub(super) fn active_recipe_idx(&self) -> Option<usize> {
        match self.screen {
            ScrapeScreen::RecipeEditor { recipe_idx } if recipe_idx < self.book.recipes.len() => {
                Some(recipe_idx)
            }
            _ => None,
        }
    }
}

fn rgba_u32_to_tuple(c: u32) -> (u32, u32, u32, u32) {
    let a = (c >> 24) & 0xFF;
    let r = (c >> 16) & 0xFF;
    let g = (c >> 8) & 0xFF;
    let b = c & 0xFF;
    (r, g, b, a)
}

fn cycle_separator(sep: &str) -> String {
    match sep {
        "-" => " ".to_string(),
        " " => " / ".to_string(),
        " / " => "_".to_string(),
        _ => "-".to_string(),
    }
}

fn draw_insp_btn(
    buffer: &mut [u32],
    buf_w: u32,
    buf_h: u32,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    rad: f32,
    label: &str,
    font_sz: f32,
    active: bool,
    primary: bool,
    hovered: bool,
    theme: &UiTheme,
) {
    let bg = if primary {
        if hovered { theme.accent_hover } else { theme.accent }
    } else if active {
        theme.accent_soft_bg
    } else if hovered {
        theme.hover_bg
    } else {
        theme.surface_elevated
    };
    let bd = if primary || active { theme.accent } else { theme.border_subtle };
    let fg = if primary {
        theme.text_on_accent
    } else if active {
        theme.accent_soft_fg
    } else {
        theme.text_primary
    };
    fill_rounded_rect(buffer, buf_w, buf_h, x, y, w, h, rad, bg);
    stroke_rounded_rect(buffer, buf_w, buf_h, x, y, w, h, rad, bd);
    let max_w = (w as f32 - 8.0).max(12.0);
    let trunc = truncate_ellipsis(label, max_w, font_sz, active || primary);
    let tw = measure_text(&trunc, font_sz, active || primary);
    let tx = x + ((w as f32 - tw) * 0.5).round().max(4.0) as i32;
    draw_text_vcenter(buffer, buf_w, buf_h, tx, y, h, x + w as i32 - 2, &trunc, font_sz, fg, active || primary);
}

impl<'a> PdfViewerApp<'a> {
    pub(super) fn open_scrape_inspector(&mut self) {
        if self.doc.is_none() {
            self.status_notice = Some("Open a PDF first to use Data Scrape".to_string());
            self.request_redraw();
            return;
        }
        let default_name = self
            .tabs
            .get(self.active_tab)
            .and_then(|t| t.file_path.file_stem())
            .and_then(|s| s.to_str())
            .map(|s| format!("{s} Recipes"))
            .unwrap_or_else(|| "My Recipe Book".to_string());
        let st = ScrapeInspectorState::open_with_dir(default_recipes_dir(), default_name);
        self.open_inspector_panel(InspectorPanel::Scrape(Box::new(st)));
    }

    pub(super) fn scrape_capture_is_active(&self) -> bool {
        matches!(
            &self.inspector_panel,
            InspectorPanel::Scrape(st) if st.capture_target != ScrapeCaptureTarget::None
        )
    }

    /// Returns the active attribute highlight color `(fill_rgba_tuple, border_rgb)` while dragging
    /// a selection in Data Scrape capture mode.
    pub(super) fn active_scrape_capture_color(&self) -> Option<((u32, u32, u32, u32), u32)> {
        let InspectorPanel::Scrape(st) = &self.inspector_panel else {
            return None;
        };
        match st.capture_target {
            ScrapeCaptureTarget::None => None,
            ScrapeCaptureTarget::DataName { .. } => {
                Some((rgba_u32_to_tuple(DATA_NAME_HIGHLIGHT.0), DATA_NAME_HIGHLIGHT.1))
            }
            ScrapeCaptureTarget::AttrName { attr_idx, .. }
            | ScrapeCaptureTarget::AttrValue { attr_idx, .. } => {
                let (fill, border, _) = attr_highlight_color(attr_idx);
                Some((rgba_u32_to_tuple(fill), border))
            }
            ScrapeCaptureTarget::WholeTable => {
                Some((rgba_u32_to_tuple(TABLE_RECIPE_HIGHLIGHT.0), TABLE_RECIPE_HIGHLIGHT.1))
            }
        }
    }

    /// Draws all color-coded Data Scrape highlight quads + corner tags (`DN`, `A1`, `V1`, ...)
    /// on `page_idx` while the Data Scrape inspector is open.
    #[inline(never)]
    pub(super) fn draw_scrape_highlights_on_page(
        &self,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        top_bars_h: u32,
        status_bar_h: u32,
        page_idx: u16,
        draw_rect: (i32, i32, u32, u32),
        sf: f64,
    ) {
        let InspectorPanel::Scrape(st) = &self.inspector_panel else {
            return;
        };
        let recipe = match st.screen {
            ScrapeScreen::RecipeEditor { recipe_idx } => st.book.recipes.get(recipe_idx),
            ScrapeScreen::RunPreview => st.book.recipes.get(st.preview_recipe_idx),
            ScrapeScreen::BookHome => st.book.recipes.first(),
        };
        let Some(recipe) = recipe else { return };
        let Some(doc) = self.doc.as_ref() else { return };
        let Ok(page) = doc.pages().get(page_idx) else { return };
        let (draw_x, draw_y, bmp_w, bmp_h) = draw_rect;
        if bmp_w == 0 || bmp_h == 0 {
            return;
        }
        let page_w = page.width().value.max(1.0);
        let page_h = page.height().value.max(1.0);
        let config = PdfRenderConfig::new()
            .set_fixed_width(bmp_w as i32)
            .set_fixed_height(bmp_h as i32);
        let min_y_bound = top_bars_h as i32;
        let max_y_bound = (buf_h.saturating_sub(status_bar_h)) as i32;
        if max_y_bound <= min_y_bound {
            return;
        }
        let s = sf as f32;
        let tag_sz = (8.8 * s).clamp(8.0, 15.0);

        let draw_cap = |buffer: &mut [u32],
                        cap: &crate::scrape::FieldCapture,
                        fill_u32: u32,
                        border_rgb: u32,
                        fg_rgb: u32,
                        tag: &str| {
            if cap.page_index != page_idx || cap.rects_norm.is_empty() {
                return;
            }
            let fill = rgba_u32_to_tuple(fill_u32);
            let mut first_corner: Option<(i32, i32)> = None;
            for r in &cap.rects_norm {
                let x0_pt = r[0] * page_w;
                let y0_pt = r[1] * page_h;
                let x1_pt = r[2] * page_w;
                let y1_pt = r[3] * page_h;
                let (bx1, by1, bx2, by2) = match (
                    page.points_to_pixels(
                        pdfium_render::prelude::PdfPoints::new(x0_pt),
                        pdfium_render::prelude::PdfPoints::new(y1_pt),
                        &config,
                    ),
                    page.points_to_pixels(
                        pdfium_render::prelude::PdfPoints::new(x1_pt),
                        pdfium_render::prelude::PdfPoints::new(y0_pt),
                        &config,
                    ),
                ) {
                    (Ok((px1, py1)), Ok((px2, py2))) => (px1, py1, px2, py2),
                    _ => (
                        (r[0] * bmp_w as f32).round() as i32,
                        ((1.0 - r[3]) * bmp_h as f32).round() as i32,
                        (r[2] * bmp_w as f32).round() as i32,
                        ((1.0 - r[1]) * bmp_h as f32).round() as i32,
                    ),
                };
                let sx1 = (draw_x + bx1.min(bx2) - 1).clamp(0, buf_w as i32) as u32;
                let sx2 = (draw_x + bx1.max(bx2) + 1).clamp(0, buf_w as i32) as u32;
                let sy1 = (draw_y + by1.min(by2) - 1).clamp(min_y_bound, max_y_bound) as u32;
                let sy2 = (draw_y + by1.max(by2) + 1).clamp(min_y_bound, max_y_bound) as u32;
                if sx2 > sx1 && sy2 > sy1 {
                    blend_rect_rgba(buffer, buf_w, buf_h, sx1, sy1, sx2 - sx1, sy2 - sy1, fill);
                    draw_rect_border(buffer, buf_w, buf_h, sx1, sy1, sx2 - sx1, sy2 - sy1, border_rgb);
                    if first_corner.is_none() {
                        first_corner = Some((sx1 as i32, sy1 as i32));
                    }
                }
            }
            if let Some((cx, cy)) = first_corner {
                let tw = measure_text(tag, tag_sz, true).ceil() as u32 + (8.0 * s).round() as u32;
                let th = (14.0 * s).round().max(12.0) as u32;
                let ty = (cy - th as i32).max(min_y_bound);
                fill_rounded_rect(buffer, buf_w, buf_h, cx, ty, tw, th, 3.0 * s, border_rgb);
                draw_text_vcenter(buffer, buf_w, buf_h, cx + (4.0 * s).round() as i32, ty, th, cx + tw as i32, tag, tag_sz, fg_rgb, true);
            }
        };

        if let Some(ref nf) = recipe.name_field {
            for (pi, part) in nf.parts.iter().enumerate() {
                let tag = if nf.parts.len() > 1 {
                    format!("DN.{}", pi + 1)
                } else {
                    "DN".to_string()
                };
                draw_cap(buffer, part, DATA_NAME_HIGHLIGHT.0, DATA_NAME_HIGHLIGHT.1, DATA_NAME_HIGHLIGHT.2, &tag);
            }
        }
        if let Some(ref wt) = recipe.whole_table {
            if wt.page_index == page_idx {
                let dummy = crate::scrape::FieldCapture {
                    page_index: wt.page_index,
                    rects_norm: vec![wt.bbox_norm],
                    sample_text: String::new(),
                    prefix: String::new(),
                    suffix: String::new(),
                    match_mode: crate::scrape::MatchMode::TableRowColIndex,
                    search_scope: wt.search_scope,
                    table_hint: None,
                };
                let tag = format!("TABLE {}×{}", wt.sample_rows, wt.sample_cols);
                draw_cap(
                    buffer,
                    &dummy,
                    TABLE_RECIPE_HIGHLIGHT.0,
                    TABLE_RECIPE_HIGHLIGHT.1,
                    TABLE_RECIPE_HIGHLIGHT.2,
                    &tag,
                );
            }
        }
        for (ai, rule) in recipe.attributes.iter().enumerate() {
            let (fill, border, fg) = attr_highlight_color(ai);
            for (pi, part) in rule.name_field.parts.iter().enumerate() {
                let tag = if rule.name_field.parts.len() > 1 {
                    format!("A{}.{}", ai + 1, pi + 1)
                } else {
                    format!("A{}", ai + 1)
                };
                draw_cap(buffer, part, fill, border, fg, &tag);
            }
            for (pi, part) in rule.value_field.parts.iter().enumerate() {
                let tag = if rule.value_field.parts.len() > 1 {
                    format!("V{}.{}", ai + 1, pi + 1)
                } else {
                    format!("V{}", ai + 1)
                };
                draw_cap(buffer, part, fill, border, fg, &tag);
            }
        }
    }

    /// Captures the current PDF text selection (or fallback drag box) into the active Data Scrape step
    /// and automatically advances the guided workflow to the next step.
    pub(super) fn capture_scrape_selection(
        &mut self,
        page_idx: u16,
        fallback_pdf_box: Option<[f32; 4]>,
    ) -> bool {
        let (recipe_idx, target) = match &self.inspector_panel {
            InspectorPanel::Scrape(st) => {
                if st.capture_target == ScrapeCaptureTarget::None {
                    return false;
                }
                let Some(ri) = st.active_recipe_idx() else {
                    return false;
                };
                (ri, st.capture_target)
            }
            _ => return false,
        };

        let sel_rects_pdf: Vec<[f32; 4]> = if self.selected_text_page == Some(page_idx)
            && !self.selected_text_rects.is_empty()
        {
            self.selected_text_rects
                .iter()
                .map(|r| [r.left().value, r.bottom().value, r.right().value, r.top().value])
                .collect()
        } else if let Some(b) = fallback_pdf_box {
            vec![b]
        } else {
            return false;
        };

        let page_data = {
            let Some(doc) = self.doc.as_ref() else {
                return false;
            };
            let Ok(page) = doc.pages().get(page_idx) else {
                return false;
            };
            extract_scrape_page_data(&page, page_idx)
        };

        // Whole-Table Recipe capture path
        if target == ScrapeCaptureTarget::WholeTable {
            let notice = if let Some(wt) =
                build_whole_table_capture_from_selection(&page_data, &sel_rects_pdf)
            {
                let rows = wt.sample_rows;
                let cols = wt.sample_cols;
                let pg = wt.page_index + 1;
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    if let Some(rec) = st.book.recipes.get_mut(recipe_idx) {
                        rec.kind = ScrapeRecipeKind::Table;
                        rec.whole_table = Some(wt);
                    }
                    st.capture_target = ScrapeCaptureTarget::None;
                }
                Some(format!(
                    "Captured Whole Table ({rows} rows × {cols} cols) on Page {pg} — ready to run!"
                ))
            } else {
                Some("No table detected there — drag anywhere inside a table on the PDF".to_string())
            };
            if let Some(msg) = notice {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    st.status_msg = Some(msg.clone());
                }
                self.status_notice = Some(msg);
            }
            self.clear_text_selection();
            self.request_redraw();
            return true;
        }

        let capture = build_field_capture_from_selection(
            &page_data,
            &sel_rects_pdf,
            &self.selected_text,
        );
        if capture.is_empty() {
            return false;
        }
        let sample_preview = capture.sample_text.clone();
        let table_note = capture
            .table_hint
            .as_ref()
            .map(|t| format!(" (Table R{}·C{})", t.row_index + 1, t.col_index + 1))
            .unwrap_or_default();

        let notice = if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
            if let Some(rec) = st.book.recipes.get_mut(recipe_idx) {
                match target {
                    ScrapeCaptureTarget::None | ScrapeCaptureTarget::WholeTable => None,
                    ScrapeCaptureTarget::DataName { append_part } => {
                        if append_part {
                            let nf = rec.name_field.get_or_insert_with(CompositeField::default);
                            nf.static_text = None;
                            nf.parts.push(capture);
                        } else {
                            rec.name_field = Some(CompositeField::from_capture(capture));
                        }
                        if rec.name.trim().is_empty() || rec.name.starts_with("Recipe ") {
                            let disp = rec
                                .name_field
                                .as_ref()
                                .map(CompositeField::sample_display)
                                .unwrap_or_default();
                            if !disp.is_empty() {
                                rec.name = disp;
                            }
                        }
                        st.capture_target = if !rec.attributes.is_empty()
                            && !rec.attributes[0].name_field.is_configured()
                        {
                            ScrapeCaptureTarget::AttrName { attr_idx: 0, append_part: false }
                        } else {
                            ScrapeCaptureTarget::None
                        };
                        Some(format!("Captured Data Name \"{sample_preview}\"{table_note}"))
                    }
                    ScrapeCaptureTarget::AttrName { attr_idx, append_part } => {
                        if let Some(attr) = rec.attributes.get_mut(attr_idx) {
                            attr.name_field.static_text = None;
                            if append_part {
                                attr.name_field.parts.push(capture);
                            } else {
                                attr.name_field.parts = vec![capture];
                            }
                            let full_lbl = attr.name_field.sample_display();
                            // Advance straight to picking this attribute's Value!
                            st.capture_target = ScrapeCaptureTarget::AttrValue {
                                attr_idx,
                                append_part: false,
                            };
                            Some(format!(
                                "Attr {} set to \"{full_lbl}\"{table_note} — now highlight its Value (or click + Part)",
                                attr_idx + 1
                            ))
                        } else {
                            st.capture_target = ScrapeCaptureTarget::None;
                            None
                        }
                    }
                    ScrapeCaptureTarget::AttrValue { attr_idx, append_part } => {
                        if let Some(attr) = rec.attributes.get_mut(attr_idx) {
                            attr.value_field.static_text = None;
                            if append_part {
                                attr.value_field.parts.push(capture);
                            } else {
                                attr.value_field.parts = vec![capture];
                            }
                            let next_idx = attr_idx + 1;
                            if next_idx < rec.attributes.len()
                                && !rec.attributes[next_idx].name_field.is_configured()
                            {
                                st.capture_target = ScrapeCaptureTarget::AttrName {
                                    attr_idx: next_idx,
                                    append_part: false,
                                };
                                Some(format!(
                                    "Value {} captured (\"{sample_preview}\"{table_note}) — now highlight Attr {}",
                                    attr_idx + 1,
                                    next_idx + 1
                                ))
                            } else {
                                st.capture_target = ScrapeCaptureTarget::None;
                                Some(format!(
                                    "Value {} captured (\"{sample_preview}\"{table_note}) — Recipe ready!",
                                    attr_idx + 1
                                ))
                            }
                        } else {
                            st.capture_target = ScrapeCaptureTarget::None;
                            None
                        }
                    }
                }
            } else {
                None
            }
        } else {
            None
        };

        if let Some(msg) = notice {
            if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                st.status_msg = Some(msg.clone());
            }
            self.status_notice = Some(msg);
        }
        self.clear_text_selection();
        self.request_redraw();
        true
    }

    // -------------------------------------------------------------------------
    // Inspector Layout, Draw, Footer, Hit Execution & Keyboard Input
    // -------------------------------------------------------------------------

    #[inline(never)]
    pub(super) fn layout_inspector_scrape(
        &self,
        st: &ScrapeInspectorState,
        m: InspLayoutMetrics,
        y_out: &mut i32,
        hits: &mut Vec<InspBox>,
    ) {
        let InspLayoutMetrics { s, ix, iw, gap, btn_h, sm_h, lbl_h, fy_btn } = m;
        let mut y = *y_out;

        match st.screen {
            ScrapeScreen::BookHome => {
                // 1. Saved Recipe Book Library dropdown
                y += lbl_h + (2.0 * s).round() as i32;
                hits.push(InspBox { x: ix, y, w: iw, h: sm_h, hit: InspectorHit::Scrape(ScrapeHit::ToggleBookDropdown), in_body: true });
                y += sm_h as i32 + (3.0 * s).round() as i32;
                if st.book_dropdown_open {
                    if st.saved_books.is_empty() {
                        y += sm_h as i32 + (2.0 * s).round() as i32;
                    } else {
                        for (bi, _) in st.saved_books.iter().enumerate() {
                            hits.push(InspBox {
                                x: ix,
                                y,
                                w: iw,
                                h: sm_h,
                                hit: InspectorHit::Scrape(ScrapeHit::SelectSavedBook(bi)),
                                in_body: true,
                            });
                            y += sm_h as i32 + (2.0 * s).round() as i32;
                        }
                    }
                }
                y += gap;

                // 2. Book library actions: + New | Save | Import | Export
                let bw4 = (iw.saturating_sub((gap * 3) as u32)) / 4;
                let actions = [
                    ScrapeHit::NewBook,
                    ScrapeHit::SaveBook,
                    ScrapeHit::ImportBook,
                    ScrapeHit::ExportBook,
                ];
                for (i, h) in actions.into_iter().enumerate() {
                    let w = if i == 3 { iw.saturating_sub(bw4 * 3 + (gap * 3) as u32) } else { bw4 };
                    hits.push(InspBox { x: ix + (i as i32) * (bw4 as i32 + gap), y, w, h: sm_h, hit: InspectorHit::Scrape(h), in_body: true });
                }
                y += sm_h as i32 + gap + (2.0 * s).round() as i32;

                // 3. Book Name input + Delete button
                y += lbl_h + (2.0 * s).round() as i32;
                let del_w = if st.active_book_path.is_some() { (26.0 * s).round() as u32 } else { 0 };
                let name_w = if del_w > 0 { iw.saturating_sub(del_w + gap as u32) } else { iw };
                hits.push(InspBox { x: ix, y, w: name_w, h: sm_h, hit: InspectorHit::Scrape(ScrapeHit::FocusBookName), in_body: true });
                if del_w > 0 {
                    hits.push(InspBox { x: ix + name_w as i32 + gap, y, w: del_w, h: sm_h, hit: InspectorHit::Scrape(ScrapeHit::DeleteSavedBook), in_body: true });
                }
                y += sm_h as i32 + gap + (2.0 * s).round() as i32;

                // 4. Default Excel Layout (Horizontal | Vertical)
                y += lbl_h + (2.0 * s).round() as i32;
                let hw = (iw.saturating_sub(gap as u32)) / 2;
                hits.push(InspBox { x: ix, y, w: hw, h: sm_h, hit: InspectorHit::Scrape(ScrapeHit::BookLayout(ScrapeTableLayout::Horizontal)), in_body: true });
                hits.push(InspBox { x: ix + hw as i32 + gap, y, w: iw.saturating_sub(hw + gap as u32), h: sm_h, hit: InspectorHit::Scrape(ScrapeHit::BookLayout(ScrapeTableLayout::Vertical)), in_body: true });
                y += sm_h as i32 + gap + (6.0 * s).round() as i32;

                // 5. Recipes list header + "+ Field Recipe" | "+ Table Recipe"
                y += lbl_h + (3.0 * s).round() as i32;
                let hw_add = (iw.saturating_sub(gap as u32)) / 2;
                hits.push(InspBox { x: ix, y, w: hw_add, h: sm_h, hit: InspectorHit::Scrape(ScrapeHit::NewRecipe), in_body: true });
                hits.push(InspBox { x: ix + hw_add as i32 + gap, y, w: iw.saturating_sub(hw_add + gap as u32), h: sm_h, hit: InspectorHit::Scrape(ScrapeHit::NewTableRecipe), in_body: true });
                y += sm_h as i32 + gap;

                let card_h = (42.0 * s).round().max(36.0) as u32;
                let act_w = (44.0 * s).round() as u32;
                let rm_w = (22.0 * s).round() as u32;
                if st.book.recipes.is_empty() {
                    y += (44.0 * s).round() as i32;
                } else {
                    for ri in 0..st.book.recipes.len() {
                        let rm_x = ix + iw as i32 - rm_w as i32 - (4.0 * s).round() as i32;
                        let ed_x = rm_x - act_w as i32 - (4.0 * s).round() as i32;
                        let btn_y = y + ((card_h.saturating_sub(sm_h)) / 2) as i32;
                        hits.push(InspBox { x: ed_x, y: btn_y, w: act_w, h: sm_h, hit: InspectorHit::Scrape(ScrapeHit::EditRecipe(ri)), in_body: true });
                        hits.push(InspBox { x: rm_x, y: btn_y, w: rm_w, h: sm_h, hit: InspectorHit::Scrape(ScrapeHit::DeleteRecipe(ri)), in_body: true });
                        y += card_h as i32 + gap;
                    }
                }

                // Footer: Run Current PDF | Batch PDFs...
                let run_w = (iw * 56 / 100).saturating_sub(gap as u32 / 2);
                let batch_w = iw.saturating_sub(run_w + gap as u32);
                hits.push(InspBox { x: ix, y: fy_btn, w: run_w, h: btn_h, hit: InspectorHit::Scrape(ScrapeHit::RunCurrentPdf), in_body: false });
                hits.push(InspBox { x: ix + run_w as i32 + gap, y: fy_btn, w: batch_w, h: btn_h, hit: InspectorHit::Scrape(ScrapeHit::RunBatchPdfs), in_body: false });
            }
            ScrapeScreen::RecipeEditor { recipe_idx } => {
                let is_table = st
                    .book
                    .recipes
                    .get(recipe_idx)
                    .is_some_and(ScrapeRecipe::is_table_recipe);

                // Top bar: ← Book | Layout override (Fields) OR Scope toggle (Table)
                let back_w = (76.0 * s).round() as u32;
                let lay_w = iw.saturating_sub(back_w + gap as u32);
                hits.push(InspBox { x: ix, y, w: back_w, h: sm_h, hit: InspectorHit::Scrape(ScrapeHit::BackToBook), in_body: true });
                hits.push(InspBox {
                    x: ix + back_w as i32 + gap,
                    y,
                    w: lay_w,
                    h: sm_h,
                    hit: InspectorHit::Scrape(if is_table {
                        ScrapeHit::CycleWholeTableScope
                    } else {
                        ScrapeHit::CycleRecipeLayout
                    }),
                    in_body: true,
                });
                y += sm_h as i32 + gap + (2.0 * s).round() as i32;

                // Data / Worksheet Name input + Pick PDF + (+Part / Clear)
                y += lbl_h + (2.0 * s).round() as i32;
                hits.push(InspBox { x: ix, y, w: iw, h: sm_h, hit: InspectorHit::Scrape(ScrapeHit::FocusRecipeName(recipe_idx)), in_body: true });
                y += sm_h as i32 + (4.0 * s).round() as i32;
                let has_nf = st.book.recipes.get(recipe_idx).and_then(|r| r.name_field.as_ref()).is_some();
                if has_nf {
                    let w3 = (iw.saturating_sub((gap * 2) as u32)) / 3;
                    hits.push(InspBox { x: ix, y, w: w3, h: sm_h, hit: InspectorHit::Scrape(ScrapeHit::PickDataName), in_body: true });
                    hits.push(InspBox { x: ix + w3 as i32 + gap, y, w: w3, h: sm_h, hit: InspectorHit::Scrape(ScrapeHit::AddDataNamePart), in_body: true });
                    hits.push(InspBox { x: ix + (w3 as i32 + gap) * 2, y, w: iw.saturating_sub(w3 * 2 + (gap * 2) as u32), h: sm_h, hit: InspectorHit::Scrape(ScrapeHit::ClearDataNameField), in_body: true });
                } else {
                    hits.push(InspBox { x: ix, y, w: iw, h: sm_h, hit: InspectorHit::Scrape(ScrapeHit::PickDataName), in_body: true });
                }
                y += sm_h as i32 + gap + (2.0 * s).round() as i32;

                // Active capture banner (if capturing)
                if st.capture_target != ScrapeCaptureTarget::None {
                    let ban_h = (36.0 * s).round() as u32;
                    let can_w = (48.0 * s).round() as u32;
                    hits.push(InspBox {
                        x: ix + iw as i32 - can_w as i32 - (4.0 * s).round() as i32,
                        y: y + ((ban_h.saturating_sub(sm_h)) / 2) as i32,
                        w: can_w,
                        h: sm_h,
                        hit: InspectorHit::Scrape(ScrapeHit::CancelCapture),
                        in_body: true,
                    });
                    y += ban_h as i32 + gap;
                }

                if is_table {
                    // Whole-Table capture card
                    y += lbl_h + (2.0 * s).round() as i32;
                    let has_wt = st
                        .book
                        .recipes
                        .get(recipe_idx)
                        .and_then(|r| r.whole_table.as_ref())
                        .is_some();
                    if has_wt {
                        let info_h = (52.0 * s).round().max(44.0) as u32;
                        y += info_h as i32 + (4.0 * s).round() as i32;
                        let hw = (iw.saturating_sub(gap as u32)) / 2;
                        hits.push(InspBox { x: ix, y, w: hw, h: sm_h, hit: InspectorHit::Scrape(ScrapeHit::PickWholeTable), in_body: true });
                        hits.push(InspBox { x: ix + hw as i32 + gap, y, w: iw.saturating_sub(hw + gap as u32), h: sm_h, hit: InspectorHit::Scrape(ScrapeHit::JumpToWholeTablePage), in_body: true });
                        y += sm_h as i32 + gap;
                    } else {
                        hits.push(InspBox { x: ix, y, w: iw, h: btn_h, hit: InspectorHit::Scrape(ScrapeHit::PickWholeTable), in_body: true });
                        y += btn_h as i32 + (22.0 * s).round() as i32;
                    }
                } else {
                    // Attributes header + "+ Add Attr"
                    let add_aw = (86.0 * s).round() as u32;
                    hits.push(InspBox { x: ix + iw as i32 - add_aw as i32, y: y - (2.0 * s).round() as i32, w: add_aw, h: sm_h, hit: InspectorHit::Scrape(ScrapeHit::AddAttribute), in_body: true });
                    y += sm_h as i32 + gap;

                    // Attribute cards (2 compact rows per attribute: Attr Name row + Value row)
                    let attr_count = st.book.recipes.get(recipe_idx).map(|r| r.attributes.len()).unwrap_or(0);
                    let pad_c = (6.0 * s).round() as i32;
                    let card_h = (pad_c * 2 + sm_h as i32 * 2 + (4.0 * s).round() as i32) as u32;
                    for ai in 0..attr_count {
                        let row1_y = y + pad_c;
                        let row2_y = row1_y + sm_h as i32 + (4.0 * s).round() as i32;
                        let inner_x = ix + pad_c;
                        let inner_w = iw.saturating_sub((pad_c * 2) as u32);
                        let rm_w = (20.0 * s).round() as u32;
                        let sep_w = (36.0 * s).round() as u32;
                        let part_w = (42.0 * s).round() as u32;
                        let name_w = inner_w.saturating_sub(rm_w + sep_w + part_w + (gap as u32) * 3).max(40);

                        hits.push(InspBox { x: inner_x, y: row1_y, w: name_w, h: sm_h, hit: InspectorHit::Scrape(ScrapeHit::PickAttrName(ai)), in_body: true });
                        hits.push(InspBox { x: inner_x + name_w as i32 + gap, y: row1_y, w: part_w, h: sm_h, hit: InspectorHit::Scrape(ScrapeHit::AddAttrNamePart(ai)), in_body: true });
                        hits.push(InspBox { x: inner_x + (name_w + part_w) as i32 + gap * 2, y: row1_y, w: sep_w, h: sm_h, hit: InspectorHit::Scrape(ScrapeHit::CycleAttrSeparator(ai)), in_body: true });
                        hits.push(InspBox { x: inner_x + inner_w as i32 - rm_w as i32, y: row1_y, w: rm_w, h: sm_h, hit: InspectorHit::Scrape(ScrapeHit::RemoveAttribute(ai)), in_body: true });

                        let mode_w = (70.0 * s).round() as u32;
                        let pg_w = (30.0 * s).round() as u32;
                        let val_w = inner_w.saturating_sub(part_w + mode_w + pg_w + (gap as u32) * 3).max(40);
                        hits.push(InspBox { x: inner_x, y: row2_y, w: val_w, h: sm_h, hit: InspectorHit::Scrape(ScrapeHit::PickAttrValue(ai)), in_body: true });
                        hits.push(InspBox { x: inner_x + val_w as i32 + gap, y: row2_y, w: part_w, h: sm_h, hit: InspectorHit::Scrape(ScrapeHit::AddAttrValuePart(ai)), in_body: true });
                        hits.push(InspBox { x: inner_x + (val_w + part_w) as i32 + gap * 2, y: row2_y, w: mode_w, h: sm_h, hit: InspectorHit::Scrape(ScrapeHit::CycleValueMode(ai)), in_body: true });
                        hits.push(InspBox { x: inner_x + inner_w as i32 - pg_w as i32, y: row2_y, w: pg_w, h: sm_h, hit: InspectorHit::Scrape(ScrapeHit::JumpToAttrPage(ai)), in_body: true });

                        y += card_h as i32 + gap;
                    }
                }

                // Footer: Save Book | Run Preview
                let hw = (iw.saturating_sub(gap as u32)) / 2;
                hits.push(InspBox { x: ix, y: fy_btn, w: hw, h: btn_h, hit: InspectorHit::Scrape(ScrapeHit::SaveBook), in_body: false });
                hits.push(InspBox { x: ix + hw as i32 + gap, y: fy_btn, w: iw.saturating_sub(hw + gap as u32), h: btn_h, hit: InspectorHit::Scrape(ScrapeHit::RunCurrentPdf), in_body: false });
            }
            ScrapeScreen::RunPreview => {
                let is_table_preview = st
                    .last_run
                    .as_ref()
                    .and_then(|r| r.recipes.get(st.preview_recipe_idx))
                    .is_some_and(|r| r.kind == ScrapeRecipeKind::Table);
                let back_w = (76.0 * s).round() as u32;
                let lay_w = iw.saturating_sub(back_w + gap as u32);
                hits.push(InspBox { x: ix, y, w: back_w, h: sm_h, hit: InspectorHit::Scrape(ScrapeHit::BackToBook), in_body: true });
                if !is_table_preview {
                    let hw = (lay_w.saturating_sub(gap as u32)) / 2;
                    hits.push(InspBox { x: ix + back_w as i32 + gap, y, w: hw, h: sm_h, hit: InspectorHit::Scrape(ScrapeHit::PreviewLayout(ScrapeTableLayout::Horizontal)), in_body: true });
                    hits.push(InspBox { x: ix + back_w as i32 + gap * 2 + hw as i32, y, w: lay_w.saturating_sub(hw + gap as u32), h: sm_h, hit: InspectorHit::Scrape(ScrapeHit::PreviewLayout(ScrapeTableLayout::Vertical)), in_body: true });
                }
                y += sm_h as i32 + gap;

                if let Some(ref res) = st.last_run {
                    // Worksheet/recipe selector tabs if > 1 recipe
                    if res.recipes.len() > 1 {
                        let cols = res.recipes.len().min(3);
                        let tw = (iw.saturating_sub((gap as u32) * (cols as u32 - 1))) / cols as u32;
                        for (i, _) in res.recipes.iter().enumerate() {
                            let c = (i % cols) as i32;
                            let r = (i / cols) as i32;
                            hits.push(InspBox {
                                x: ix + c * (tw as i32 + gap),
                                y: y + r * (sm_h as i32 + gap),
                                w: tw,
                                h: sm_h,
                                hit: InspectorHit::Scrape(ScrapeHit::SelectPreviewRecipe(i)),
                                in_body: true,
                            });
                        }
                        let tab_rows = (res.recipes.len() + cols - 1) / cols;
                        y += (tab_rows as i32) * (sm_h as i32 + gap) + (2.0 * s).round() as i32;
                    }

                    // Active preview recipe body
                    if let Some(rec_res) = res.recipes.get(st.preview_recipe_idx) {
                        y += lbl_h + (4.0 * s).round() as i32;
                        if rec_res.kind == ScrapeRecipeKind::Table {
                            let row_h = (22.0 * s).round().max(18.0) as u32;
                            for (ti, tbl) in rec_res.tables.iter().enumerate() {
                                let hdr_h = (28.0 * s).round().max(22.0) as u32;
                                hits.push(InspBox {
                                    x: ix,
                                    y,
                                    w: iw,
                                    h: hdr_h,
                                    hit: InspectorHit::Scrape(ScrapeHit::JumpPreviewTable(ti)),
                                    in_body: true,
                                });
                                y += hdr_h as i32 + (3.0 * s).round() as i32;
                                let shown = tbl.rows.len().min(6);
                                y += (shown as i32) * (row_h as i32 + (2.0 * s).round() as i32);
                                if tbl.rows.len() > 6 {
                                    y += lbl_h + (2.0 * s).round() as i32;
                                }
                                y += gap;
                            }
                        } else {
                            let row_h = (28.0 * s).round().max(22.0) as u32;
                            for (row_i, row) in rec_res.rows.iter().enumerate() {
                                if rec_res.rows.len() > 1 {
                                    y += lbl_h + (2.0 * s).round() as i32;
                                }
                                for (ai, _) in row.attributes.iter().enumerate() {
                                    hits.push(InspBox {
                                        x: ix,
                                        y,
                                        w: iw,
                                        h: row_h,
                                        hit: InspectorHit::Scrape(ScrapeHit::JumpPreviewMatch(row_i, ai)),
                                        in_body: true,
                                    });
                                    y += row_h as i32 + (3.0 * s).round() as i32;
                                }
                                y += gap;
                            }
                        }
                    }
                }

                // Footer: Export Excel (.xlsx) | Re-Run
                let exp_w = (iw * 66 / 100).saturating_sub(gap as u32 / 2);
                let re_w = iw.saturating_sub(exp_w + gap as u32);
                hits.push(InspBox { x: ix, y: fy_btn, w: exp_w, h: btn_h, hit: InspectorHit::Scrape(ScrapeHit::ExportXlsx), in_body: false });
                hits.push(InspBox { x: ix + exp_w as i32 + gap, y: fy_btn, w: re_w, h: btn_h, hit: InspectorHit::Scrape(ScrapeHit::RunCurrentPdf), in_body: false });
            }
        }

        *y_out = y;
    }

    #[inline(never)]
    pub(super) fn draw_inspector_scrape(
        &self,
        st: &ScrapeInspectorState,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        theme: &UiTheme,
        m: InspDrawMetrics,
        mut y: i32,
    ) {
        let InspDrawMetrics { s, ix, iw, gap, rad, sec_sz, body_sz, hint_sz, btn_h, sm_h, lbl_h, ct, cb, .. } = m;
        let in_vis = |yy: i32, hh: u32| yy + hh as i32 > ct && yy < cb;
        let hov = |h: ScrapeHit| self.hovered_widget == Some(super::state::UiHit::Inspector(InspectorHit::Scrape(h)));

        match st.screen {
            ScrapeScreen::BookHome => {
                // 1. Saved Recipe Book Library dropdown
                if in_vis(y, lbl_h as u32) {
                    let lib_lbl = format!("Saved Recipe Books ({})", st.saved_books.len());
                    draw_text(buffer, buf_w, buf_h, ix, y, &lib_lbl, sec_sz, theme.text_muted, true);
                }
                y += lbl_h + (2.0 * s).round() as i32;
                if in_vis(y, sm_h) {
                    let is_h = hov(ScrapeHit::ToggleBookDropdown);
                    let bg = if st.book_dropdown_open {
                        theme.accent_soft_bg
                    } else if is_h {
                        theme.hover_bg
                    } else {
                        theme.surface_bg
                    };
                    let bd = if st.book_dropdown_open { theme.accent } else { theme.border_subtle };
                    fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, sm_h, rad, bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, sm_h, rad, bd);
                    let cur_lbl = if st.active_book_path.is_some() {
                        st.book.name.as_str()
                    } else if st.saved_books.is_empty() {
                        "Unsaved (New Book)"
                    } else {
                        "Select a Saved Book..."
                    };
                    let chev = if st.book_dropdown_open { "▴" } else { "▾" };
                    let chev_w = (18.0 * s).round() as i32;
                    let trunc = truncate_ellipsis(cur_lbl, (iw as f32 - chev_w as f32 - 14.0).max(20.0), body_sz, false);
                    draw_text_vcenter(buffer, buf_w, buf_h, ix + (7.0 * s).round() as i32, y, sm_h, ix + iw as i32 - chev_w, &trunc, body_sz, theme.text_primary, false);
                    draw_text_vcenter(buffer, buf_w, buf_h, ix + iw as i32 - chev_w, y, sm_h, ix + iw as i32 - 2, chev, body_sz, theme.text_muted, true);
                }
                y += sm_h as i32 + (3.0 * s).round() as i32;
                if st.book_dropdown_open {
                    if st.saved_books.is_empty() {
                        if in_vis(y, sm_h) {
                            fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, sm_h, rad, theme.surface_elevated);
                            stroke_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, sm_h, rad, theme.border_subtle);
                            draw_text_vcenter(buffer, buf_w, buf_h, ix + (8.0 * s).round() as i32, y, sm_h, ix + iw as i32 - 4, "No saved books yet — click Save", hint_sz, theme.text_muted, false);
                        }
                        y += sm_h as i32 + (2.0 * s).round() as i32;
                    } else {
                        for (bi, (path, label)) in st.saved_books.iter().enumerate() {
                            if in_vis(y, sm_h) {
                                let is_cur = st.active_book_path.as_ref() == Some(path);
                                let is_h = hov(ScrapeHit::SelectSavedBook(bi));
                                let bg = if is_cur {
                                    theme.accent_soft_bg
                                } else if is_h {
                                    theme.hover_bg
                                } else {
                                    theme.surface_elevated
                                };
                                fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, sm_h, rad, bg);
                                stroke_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, sm_h, rad, if is_cur { theme.accent } else { theme.border_subtle });
                                let item_lbl = if is_cur { format!("✓ {label}") } else { label.clone() };
                                let trunc = truncate_ellipsis(&item_lbl, (iw as f32 - 14.0).max(20.0), hint_sz, is_cur);
                                draw_text_vcenter(buffer, buf_w, buf_h, ix + (7.0 * s).round() as i32, y, sm_h, ix + iw as i32 - 4, &trunc, hint_sz, if is_cur { theme.accent_soft_fg } else { theme.text_primary }, is_cur);
                            }
                            y += sm_h as i32 + (2.0 * s).round() as i32;
                        }
                    }
                }
                y += gap;

                // 2. + New | Save | Import | Export
                if in_vis(y, sm_h) {
                    let bw4 = (iw.saturating_sub((gap * 3) as u32)) / 4;
                    let items = [
                        ("+ New", ScrapeHit::NewBook),
                        ("Save", ScrapeHit::SaveBook),
                        ("Import", ScrapeHit::ImportBook),
                        ("Export", ScrapeHit::ExportBook),
                    ];
                    for (i, (lbl, h)) in items.into_iter().enumerate() {
                        let w = if i == 3 { iw.saturating_sub(bw4 * 3 + (gap * 3) as u32) } else { bw4 };
                        draw_insp_btn(buffer, buf_w, buf_h, ix + (i as i32) * (bw4 as i32 + gap), y, w, sm_h, rad, lbl, hint_sz, false, false, hov(h), theme);
                    }
                }
                y += sm_h as i32 + gap + (2.0 * s).round() as i32;

                // 3. Book Name input + Delete
                if in_vis(y, lbl_h as u32) {
                    draw_text(buffer, buf_w, buf_h, ix, y, "Recipe Book Name", sec_sz, theme.text_muted, true);
                }
                y += lbl_h + (2.0 * s).round() as i32;
                if in_vis(y, sm_h) {
                    let del_w = if st.active_book_path.is_some() { (26.0 * s).round() as u32 } else { 0 };
                    let name_w = if del_w > 0 { iw.saturating_sub(del_w + gap as u32) } else { iw };
                    let focused = st.text_focus == ScrapeTextFocus::BookName;
                    fill_rounded_rect(buffer, buf_w, buf_h, ix, y, name_w, sm_h, rad, theme.surface_bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, ix, y, name_w, sm_h, rad, if focused { theme.accent } else { theme.input_border });
                    let disp = if focused { format!("{}|", st.book.name) } else { st.book.name.clone() };
                    let trunc = truncate_ellipsis(&disp, (name_w as f32 - 12.0).max(20.0), body_sz, false);
                    draw_text_vcenter(buffer, buf_w, buf_h, ix + (6.0 * s).round() as i32, y, sm_h, ix + name_w as i32 - 4, &trunc, body_sz, theme.text_primary, false);
                    if del_w > 0 {
                        draw_insp_btn(buffer, buf_w, buf_h, ix + name_w as i32 + gap, y, del_w, sm_h, rad, "×", body_sz, false, false, hov(ScrapeHit::DeleteSavedBook), theme);
                    }
                }
                y += sm_h as i32 + gap + (2.0 * s).round() as i32;

                // 4. Default Layout
                if in_vis(y, lbl_h as u32) {
                    draw_text(buffer, buf_w, buf_h, ix, y, "Excel Worksheet Layout", sec_sz, theme.text_muted, true);
                }
                y += lbl_h + (2.0 * s).round() as i32;
                if in_vis(y, sm_h) {
                    let hw = (iw.saturating_sub(gap as u32)) / 2;
                    draw_insp_btn(buffer, buf_w, buf_h, ix, y, hw, sm_h, rad, "Horizontal", body_sz, st.book.default_layout == ScrapeTableLayout::Horizontal, false, hov(ScrapeHit::BookLayout(ScrapeTableLayout::Horizontal)), theme);
                    draw_insp_btn(buffer, buf_w, buf_h, ix + hw as i32 + gap, y, iw.saturating_sub(hw + gap as u32), sm_h, rad, "Vertical", body_sz, st.book.default_layout == ScrapeTableLayout::Vertical, false, hov(ScrapeHit::BookLayout(ScrapeTableLayout::Vertical)), theme);
                }
                y += sm_h as i32 + gap + (6.0 * s).round() as i32;

                // 5. Recipes header + "+ Field Recipe" | "+ Table Recipe"
                if in_vis(y, lbl_h as u32) {
                    let rec_hdr = format!("Recipes ({})", st.book.recipes.len());
                    draw_text(buffer, buf_w, buf_h, ix, y, &rec_hdr, sec_sz, theme.text_muted, true);
                }
                y += lbl_h + (3.0 * s).round() as i32;
                if in_vis(y, sm_h) {
                    let hw_add = (iw.saturating_sub(gap as u32)) / 2;
                    draw_insp_btn(buffer, buf_w, buf_h, ix, y, hw_add, sm_h, rad, "+ Field Recipe", hint_sz, true, false, hov(ScrapeHit::NewRecipe), theme);
                    draw_insp_btn(buffer, buf_w, buf_h, ix + hw_add as i32 + gap, y, iw.saturating_sub(hw_add + gap as u32), sm_h, rad, "+ Table Recipe", hint_sz, true, false, hov(ScrapeHit::NewTableRecipe), theme);
                }
                y += sm_h as i32 + gap;

                let card_h = (42.0 * s).round().max(36.0) as u32;
                let act_w = (44.0 * s).round() as u32;
                let rm_w = (22.0 * s).round() as u32;
                if st.book.recipes.is_empty() {
                    if in_vis(y, (44.0 * s).round() as u32) {
                        fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, (42.0 * s).round() as u32, rad, theme.surface_bg);
                        stroke_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, (42.0 * s).round() as u32, rad, theme.border_subtle);
                        draw_text_vcenter(buffer, buf_w, buf_h, ix + (8.0 * s).round() as i32, y, (42.0 * s).round() as u32, ix + iw as i32 - 6, "Add a Field Recipe or Whole-Table Recipe.", hint_sz, theme.text_muted, false);
                    }
                } else {
                    for (ri, rec) in st.book.recipes.iter().enumerate() {
                        if in_vis(y, card_h) {
                            fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, card_h, rad, theme.surface_bg);
                            stroke_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, card_h, rad, theme.border_subtle);
                            if rec.is_table_recipe() {
                                fill_rounded_rect(buffer, buf_w, buf_h, ix + 1, y + 2, (3.0 * s).round().max(3.0) as u32, card_h.saturating_sub(4), 1.5, TABLE_RECIPE_HIGHLIGHT.1);
                            }
                            let rm_x = ix + iw as i32 - rm_w as i32 - (4.0 * s).round() as i32;
                            let ed_x = rm_x - act_w as i32 - (4.0 * s).round() as i32;
                            let max_tw = (ed_x - ix - (12.0 * s).round() as i32).max(24) as f32;
                            let t_trunc = truncate_ellipsis(&rec.name, max_tw, body_sz, true);
                            draw_text(buffer, buf_w, buf_h, ix + (8.0 * s).round() as i32, y + (6.0 * s).round() as i32, &t_trunc, body_sz, theme.text_primary, true);
                            let sub = if rec.is_table_recipe() {
                                if let Some(ref wt) = rec.whole_table {
                                    format!("Table Sheet · {}×{} · p.{}", wt.sample_rows, wt.sample_cols, wt.page_index + 1)
                                } else {
                                    "Table Sheet · Not picked yet".to_string()
                                }
                            } else {
                                format!("{} attrs · {}", rec.attributes.len(), rec.effective_layout(st.book.default_layout).label())
                            };
                            draw_text(buffer, buf_w, buf_h, ix + (8.0 * s).round() as i32, y + (22.0 * s).round() as i32, &sub, hint_sz, theme.text_muted, false);
                            let btn_y = y + ((card_h.saturating_sub(sm_h)) / 2) as i32;
                            draw_insp_btn(buffer, buf_w, buf_h, ed_x, btn_y, act_w, sm_h, rad, "Edit", hint_sz, false, false, hov(ScrapeHit::EditRecipe(ri)), theme);
                            draw_insp_btn(buffer, buf_w, buf_h, rm_x, btn_y, rm_w, sm_h, rad, "×", body_sz, false, false, hov(ScrapeHit::DeleteRecipe(ri)), theme);
                        }
                        y += card_h as i32 + gap;
                    }
                }
            }
            ScrapeScreen::RecipeEditor { recipe_idx } => {
                let Some(rec) = st.book.recipes.get(recipe_idx) else { return };
                let is_table = rec.is_table_recipe();
                if in_vis(y, sm_h) {
                    let back_w = (76.0 * s).round() as u32;
                    let lay_w = iw.saturating_sub(back_w + gap as u32);
                    draw_insp_btn(buffer, buf_w, buf_h, ix, y, back_w, sm_h, rad, "← Book", hint_sz, false, false, hov(ScrapeHit::BackToBook), theme);
                    if is_table {
                        let scope_lbl = match rec.whole_table.as_ref().map(|w| w.search_scope).unwrap_or(PageScope::AnyPage) {
                            PageScope::AnyPage => "Scope: Any Page",
                            PageScope::ExactPage => "Scope: Exact Page",
                        };
                        draw_insp_btn(buffer, buf_w, buf_h, ix + back_w as i32 + gap, y, lay_w, sm_h, rad, scope_lbl, hint_sz, false, false, hov(ScrapeHit::CycleWholeTableScope), theme);
                    } else {
                        let lay_lbl = match rec.layout_override {
                            None => format!("Layout: Auto ({})", st.book.default_layout.label()),
                            Some(l) => format!("Layout: {}", l.label()),
                        };
                        draw_insp_btn(buffer, buf_w, buf_h, ix + back_w as i32 + gap, y, lay_w, sm_h, rad, &lay_lbl, hint_sz, rec.layout_override.is_some(), false, hov(ScrapeHit::CycleRecipeLayout), theme);
                    }
                }
                y += sm_h as i32 + gap + (2.0 * s).round() as i32;

                // Data / Worksheet Name
                if in_vis(y, lbl_h as u32) {
                    let hdr = if is_table { "Worksheet / Table Name" } else { "Data / Section Name" };
                    draw_text(buffer, buf_w, buf_h, ix, y, hdr, sec_sz, theme.text_muted, true);
                }
                y += lbl_h + (2.0 * s).round() as i32;
                if in_vis(y, sm_h) {
                    let focused = st.text_focus == ScrapeTextFocus::RecipeName(recipe_idx);
                    fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, sm_h, rad, theme.surface_bg);
                    stroke_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, sm_h, rad, if focused { theme.accent } else { theme.input_border });
                    let disp = if focused { format!("{}|", rec.name) } else { rec.name.clone() };
                    let trunc = truncate_ellipsis(&disp, (iw as f32 - 12.0).max(20.0), body_sz, false);
                    draw_text_vcenter(buffer, buf_w, buf_h, ix + (6.0 * s).round() as i32, y, sm_h, ix + iw as i32 - 4, &trunc, body_sz, theme.text_primary, false);
                }
                y += sm_h as i32 + (4.0 * s).round() as i32;
                if in_vis(y, sm_h) {
                    let dn_active = matches!(st.capture_target, ScrapeCaptureTarget::DataName { .. });
                    if let Some(ref nf) = rec.name_field {
                        let w3 = (iw.saturating_sub((gap * 2) as u32)) / 3;
                        let dn_lbl = format!("PDF: {}", nf.sample_display());
                        draw_insp_btn(buffer, buf_w, buf_h, ix, y, w3, sm_h, rad, &dn_lbl, hint_sz, dn_active, false, hov(ScrapeHit::PickDataName), theme);
                        draw_insp_btn(buffer, buf_w, buf_h, ix + w3 as i32 + gap, y, w3, sm_h, rad, "+ Part", hint_sz, false, false, hov(ScrapeHit::AddDataNamePart), theme);
                        draw_insp_btn(buffer, buf_w, buf_h, ix + (w3 as i32 + gap) * 2, y, iw.saturating_sub(w3 * 2 + (gap * 2) as u32), sm_h, rad, "Static", hint_sz, false, false, hov(ScrapeHit::ClearDataNameField), theme);
                    } else {
                        let lbl = if is_table { "Highlight Table Title on PDF" } else { "Highlight Data Name on PDF" };
                        draw_insp_btn(buffer, buf_w, buf_h, ix, y, iw, sm_h, rad, lbl, hint_sz, dn_active, false, hov(ScrapeHit::PickDataName), theme);
                    }
                }
                y += sm_h as i32 + gap + (2.0 * s).round() as i32;

                // Active capture prompt banner
                if st.capture_target != ScrapeCaptureTarget::None {
                    let ban_h = (36.0 * s).round() as u32;
                    if in_vis(y, ban_h) {
                        let (_, border_col, _) = match st.capture_target {
                            ScrapeCaptureTarget::DataName { .. } => DATA_NAME_HIGHLIGHT,
                            ScrapeCaptureTarget::AttrName { attr_idx, .. }
                            | ScrapeCaptureTarget::AttrValue { attr_idx, .. } => attr_highlight_color(attr_idx),
                            ScrapeCaptureTarget::WholeTable => TABLE_RECIPE_HIGHLIGHT,
                            ScrapeCaptureTarget::None => DATA_NAME_HIGHLIGHT,
                        };
                        fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, ban_h, rad, theme.accent_soft_bg);
                        stroke_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, ban_h, rad, border_col);
                        let dot_sz = (8.0 * s).round() as u32;
                        fill_rounded_rect(buffer, buf_w, buf_h, ix + (7.0 * s).round() as i32, y + ((ban_h.saturating_sub(dot_sz)) / 2) as i32, dot_sz, dot_sz, dot_sz as f32 * 0.5, border_col);
                        let prompt = match st.capture_target {
                            ScrapeCaptureTarget::DataName { append_part: false } => "Drag-select Data Name on PDF".to_string(),
                            ScrapeCaptureTarget::DataName { append_part: true } => "Drag-select next Data Name part".to_string(),
                            ScrapeCaptureTarget::AttrName { attr_idx, append_part: false } => format!("Drag-select Attr {} Name on PDF", attr_idx + 1),
                            ScrapeCaptureTarget::AttrName { attr_idx, append_part: true } => format!("Drag-select Attr {} extra Part", attr_idx + 1),
                            ScrapeCaptureTarget::AttrValue { attr_idx, append_part: false } => format!("Drag-select Attr {} Value on PDF", attr_idx + 1),
                            ScrapeCaptureTarget::AttrValue { attr_idx, append_part: true } => format!("Drag-select Attr {} Value Part", attr_idx + 1),
                            ScrapeCaptureTarget::WholeTable => "Drag anywhere inside target Table".to_string(),
                            ScrapeCaptureTarget::None => String::new(),
                        };
                        let can_w = (48.0 * s).round() as u32;
                        let max_pw = (iw as i32 - can_w as i32 - (26.0 * s).round() as i32).max(20) as f32;
                        let p_trunc = truncate_ellipsis(&prompt, max_pw, hint_sz, true);
                        draw_text_vcenter(buffer, buf_w, buf_h, ix + (20.0 * s).round() as i32, y, ban_h, ix + iw as i32 - can_w as i32 - 6, &p_trunc, hint_sz, theme.accent_soft_fg, true);
                        draw_insp_btn(buffer, buf_w, buf_h, ix + iw as i32 - can_w as i32 - (4.0 * s).round() as i32, y + ((ban_h.saturating_sub(sm_h)) / 2) as i32, can_w, sm_h, rad, "Stop", hint_sz, false, false, hov(ScrapeHit::CancelCapture), theme);
                    }
                    y += ban_h as i32 + gap;
                }

                if is_table {
                    if in_vis(y, lbl_h as u32) {
                        draw_text(buffer, buf_w, buf_h, ix, y, "Captured Whole Table", sec_sz, theme.text_muted, true);
                    }
                    y += lbl_h + (2.0 * s).round() as i32;
                    if let Some(ref wt) = rec.whole_table {
                        let info_h = (52.0 * s).round().max(44.0) as u32;
                        if in_vis(y, info_h) {
                            fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, info_h, rad, theme.surface_bg);
                            stroke_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, info_h, rad, TABLE_RECIPE_HIGHLIGHT.1);
                            fill_rounded_rect(buffer, buf_w, buf_h, ix + 1, y + 2, (3.0 * s).round().max(3.0) as u32, info_h.saturating_sub(4), 1.5, TABLE_RECIPE_HIGHLIGHT.1);
                            let line1 = format!("Page {} · Table #{} · {}×{}", wt.page_index + 1, wt.table_index + 1, wt.sample_rows, wt.sample_cols);
                            draw_text(buffer, buf_w, buf_h, ix + (10.0 * s).round() as i32, y + (7.0 * s).round() as i32, &line1, body_sz, theme.text_primary, true);
                            let anc = if wt.table_anchor.is_empty() {
                                "Matched by table index".to_string()
                            } else {
                                format!("Anchor: {}", wt.table_anchor)
                            };
                            let anc_t = truncate_ellipsis(&anc, (iw as f32 - 16.0).max(20.0), hint_sz, false);
                            draw_text(buffer, buf_w, buf_h, ix + (10.0 * s).round() as i32, y + (26.0 * s).round() as i32, &anc_t, hint_sz, theme.text_muted, false);
                        }
                        y += info_h as i32 + (4.0 * s).round() as i32;
                        if in_vis(y, sm_h) {
                            let hw = (iw.saturating_sub(gap as u32)) / 2;
                            let pg_lbl = format!("Go to p.{}", wt.page_index + 1);
                            draw_insp_btn(buffer, buf_w, buf_h, ix, y, hw, sm_h, rad, "Re-Pick Table", hint_sz, st.capture_target == ScrapeCaptureTarget::WholeTable, false, hov(ScrapeHit::PickWholeTable), theme);
                            draw_insp_btn(buffer, buf_w, buf_h, ix + hw as i32 + gap, y, iw.saturating_sub(hw + gap as u32), sm_h, rad, &pg_lbl, hint_sz, false, false, hov(ScrapeHit::JumpToWholeTablePage), theme);
                        }
                    } else {
                        if in_vis(y, btn_h) {
                            draw_insp_btn(buffer, buf_w, buf_h, ix, y, iw, btn_h, rad, "Pick Table on PDF", body_sz, st.capture_target == ScrapeCaptureTarget::WholeTable, true, hov(ScrapeHit::PickWholeTable), theme);
                        }
                        y += btn_h as i32 + (4.0 * s).round() as i32;
                        if in_vis(y, lbl_h as u32) {
                            draw_text(buffer, buf_w, buf_h, ix, y, "Drag across any cell in the target table.", hint_sz, theme.text_muted, false);
                        }
                    }
                } else {
                    // Attributes header + "+ Add Attr"
                    if in_vis(y, sm_h) {
                        let hdr = format!("Attributes ({})", rec.attributes.len());
                        draw_text_vcenter(buffer, buf_w, buf_h, ix, y - (2.0 * s).round() as i32, sm_h, ix + iw as i32 - (88.0 * s).round() as i32, &hdr, sec_sz, theme.text_muted, true);
                        let add_aw = (86.0 * s).round() as u32;
                        draw_insp_btn(buffer, buf_w, buf_h, ix + iw as i32 - add_aw as i32, y - (2.0 * s).round() as i32, add_aw, sm_h, rad, "+ Add Attr", hint_sz, false, false, hov(ScrapeHit::AddAttribute), theme);
                    }
                    y += sm_h as i32 + gap;

                    let pad_c = (6.0 * s).round() as i32;
                    let card_h = (pad_c * 2 + sm_h as i32 * 2 + (4.0 * s).round() as i32) as u32;
                    for (ai, rule) in rec.attributes.iter().enumerate() {
                        if in_vis(y, card_h) {
                            let (_, border_col, _) = attr_highlight_color(ai);
                            fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, card_h, rad, theme.surface_bg);
                            stroke_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, card_h, rad, theme.border_subtle);
                            // Left attribute color accent stripe
                            fill_rounded_rect(buffer, buf_w, buf_h, ix + 1, y + 2, (3.0 * s).round().max(3.0) as u32, card_h.saturating_sub(4), 1.5, border_col);

                            let row1_y = y + pad_c;
                            let row2_y = row1_y + sm_h as i32 + (4.0 * s).round() as i32;
                            let inner_x = ix + pad_c;
                            let inner_w = iw.saturating_sub((pad_c * 2) as u32);
                            let rm_w = (20.0 * s).round() as u32;
                            let sep_w = (36.0 * s).round() as u32;
                            let part_w = (42.0 * s).round() as u32;
                            let name_w = inner_w.saturating_sub(rm_w + sep_w + part_w + (gap as u32) * 3).max(40);

                            let name_active = matches!(st.capture_target, ScrapeCaptureTarget::AttrName { attr_idx, .. } if attr_idx == ai);
                            let name_lbl = {
                                let s_disp = rule.name_field.sample_display();
                                if s_disp.is_empty() { format!("A{}: Pick Attr", ai + 1) } else { format!("A{}: {s_disp}", ai + 1) }
                            };
                            draw_insp_btn(buffer, buf_w, buf_h, inner_x, row1_y, name_w, sm_h, rad, &name_lbl, hint_sz, name_active, false, hov(ScrapeHit::PickAttrName(ai)), theme);
                            draw_insp_btn(buffer, buf_w, buf_h, inner_x + name_w as i32 + gap, row1_y, part_w, sm_h, rad, "+Part", hint_sz, false, false, hov(ScrapeHit::AddAttrNamePart(ai)), theme);
                            let sep_lbl = format!("\"{}\"", rule.name_field.separator);
                            draw_insp_btn(buffer, buf_w, buf_h, inner_x + (name_w + part_w) as i32 + gap * 2, row1_y, sep_w, sm_h, rad, &sep_lbl, hint_sz, false, false, hov(ScrapeHit::CycleAttrSeparator(ai)), theme);
                            draw_insp_btn(buffer, buf_w, buf_h, inner_x + inner_w as i32 - rm_w as i32, row1_y, rm_w, sm_h, rad, "×", hint_sz, false, false, hov(ScrapeHit::RemoveAttribute(ai)), theme);

                            let mode_w = (70.0 * s).round() as u32;
                            let pg_w = (30.0 * s).round() as u32;
                            let val_w = inner_w.saturating_sub(part_w + mode_w + pg_w + (gap as u32) * 3).max(40);
                            let val_active = matches!(st.capture_target, ScrapeCaptureTarget::AttrValue { attr_idx, .. } if attr_idx == ai);
                            let val_lbl = {
                                let s_disp = rule.value_field.sample_display();
                                if s_disp.is_empty() { format!("V{}: Pick Val", ai + 1) } else { format!("V{}: {s_disp}", ai + 1) }
                            };
                            let mode_lbl = rule
                                .value_field
                                .parts
                                .first()
                                .map(|p| {
                                    if let Some(ref th) = p.table_hint {
                                        if p.match_mode == crate::scrape::MatchMode::TableRowColIndex {
                                            return format!("R{}·C{}", th.row_index + 1, th.col_index + 1);
                                        }
                                    }
                                    p.match_mode.short_label().to_string()
                                })
                                .unwrap_or_else(|| "Auto".to_string());
                            let pg_lbl = rule
                                .value_field
                                .parts
                                .first()
                                .or_else(|| rule.name_field.parts.first())
                                .map(|p| format!("p.{}", p.page_index + 1))
                                .unwrap_or_else(|| "—".to_string());

                            draw_insp_btn(buffer, buf_w, buf_h, inner_x, row2_y, val_w, sm_h, rad, &val_lbl, hint_sz, val_active, false, hov(ScrapeHit::PickAttrValue(ai)), theme);
                            draw_insp_btn(buffer, buf_w, buf_h, inner_x + val_w as i32 + gap, row2_y, part_w, sm_h, rad, "+Part", hint_sz, false, false, hov(ScrapeHit::AddAttrValuePart(ai)), theme);
                            draw_insp_btn(buffer, buf_w, buf_h, inner_x + (val_w + part_w) as i32 + gap * 2, row2_y, mode_w, sm_h, rad, &mode_lbl, hint_sz, false, false, hov(ScrapeHit::CycleValueMode(ai)), theme);
                            draw_insp_btn(buffer, buf_w, buf_h, inner_x + inner_w as i32 - pg_w as i32, row2_y, pg_w, sm_h, rad, &pg_lbl, hint_sz, false, false, hov(ScrapeHit::JumpToAttrPage(ai)), theme);
                        }
                        y += card_h as i32 + gap;
                    }
                }
            }
            ScrapeScreen::RunPreview => {
                let is_table_preview = st
                    .last_run
                    .as_ref()
                    .and_then(|r| r.recipes.get(st.preview_recipe_idx))
                    .is_some_and(|r| r.kind == ScrapeRecipeKind::Table);
                let back_w = (76.0 * s).round() as u32;
                let lay_w = iw.saturating_sub(back_w + gap as u32);
                let hw = (lay_w.saturating_sub(gap as u32)) / 2;
                let cur_layout = st
                    .last_run
                    .as_ref()
                    .and_then(|r| r.recipes.get(st.preview_recipe_idx))
                    .map(|r| r.layout)
                    .unwrap_or(st.book.default_layout);
                if in_vis(y, sm_h) {
                    draw_insp_btn(buffer, buf_w, buf_h, ix, y, back_w, sm_h, rad, "← Book", hint_sz, false, false, hov(ScrapeHit::BackToBook), theme);
                    if is_table_preview {
                        fill_rounded_rect(buffer, buf_w, buf_h, ix + back_w as i32 + gap, y, lay_w, sm_h, rad, theme.surface_bg);
                        stroke_rounded_rect(buffer, buf_w, buf_h, ix + back_w as i32 + gap, y, lay_w, sm_h, rad, TABLE_RECIPE_HIGHLIGHT.1);
                        draw_text_vcenter(buffer, buf_w, buf_h, ix + back_w as i32 + gap + (8.0 * s).round() as i32, y, sm_h, ix + iw as i32 - 4, "Whole-Table Sheet", hint_sz, TABLE_RECIPE_HIGHLIGHT.1, true);
                    } else {
                        draw_insp_btn(buffer, buf_w, buf_h, ix + back_w as i32 + gap, y, hw, sm_h, rad, "Horiz", hint_sz, cur_layout == ScrapeTableLayout::Horizontal, false, hov(ScrapeHit::PreviewLayout(ScrapeTableLayout::Horizontal)), theme);
                        draw_insp_btn(buffer, buf_w, buf_h, ix + back_w as i32 + gap * 2 + hw as i32, y, lay_w.saturating_sub(hw + gap as u32), sm_h, rad, "Vert", hint_sz, cur_layout == ScrapeTableLayout::Vertical, false, hov(ScrapeHit::PreviewLayout(ScrapeTableLayout::Vertical)), theme);
                    }
                }
                y += sm_h as i32 + gap;

                if let Some(ref res) = st.last_run {
                    if res.recipes.len() > 1 {
                        let cols = res.recipes.len().min(3);
                        let tw = (iw.saturating_sub((gap as u32) * (cols as u32 - 1))) / cols as u32;
                        for (i, rec) in res.recipes.iter().enumerate() {
                            let c = (i % cols) as i32;
                            let r = (i / cols) as i32;
                            let ty = y + r * (sm_h as i32 + gap);
                            if in_vis(ty, sm_h) {
                                draw_insp_btn(buffer, buf_w, buf_h, ix + c * (tw as i32 + gap), ty, tw, sm_h, rad, &rec.recipe_name, hint_sz, i == st.preview_recipe_idx, false, hov(ScrapeHit::SelectPreviewRecipe(i)), theme);
                            }
                        }
                        let tab_rows = (res.recipes.len() + cols - 1) / cols;
                        y += (tab_rows as i32) * (sm_h as i32 + gap) + (2.0 * s).round() as i32;
                    }

                    if let Some(rec_res) = res.recipes.get(st.preview_recipe_idx) {
                        if rec_res.kind == ScrapeRecipeKind::Table {
                            if in_vis(y, lbl_h as u32) {
                                let hdr = format!("Table Sheet: {} ({} PDF{})", rec_res.recipe_name, rec_res.tables.len(), if rec_res.tables.len() == 1 { "" } else { "s" });
                                draw_text(buffer, buf_w, buf_h, ix, y, &hdr, sec_sz, theme.text_muted, true);
                            }
                            y += lbl_h + (4.0 * s).round() as i32;
                            let row_h = (22.0 * s).round().max(18.0) as u32;
                            for (ti, tbl) in rec_res.tables.iter().enumerate() {
                                let hdr_h = (28.0 * s).round().max(22.0) as u32;
                                if in_vis(y, hdr_h) {
                                    let is_h = hov(ScrapeHit::JumpPreviewTable(ti));
                                    fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, hdr_h, rad, if is_h { theme.hover_bg } else { theme.surface_bg });
                                    stroke_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, hdr_h, rad, TABLE_RECIPE_HIGHLIGHT.1);
                                    let dot_col = match tbl.confidence {
                                        MatchConfidence::Exact => 0x0010_B981,
                                        MatchConfidence::Fallback => 0x00F5_9E0B,
                                        MatchConfidence::Missing => 0x00EF_4444,
                                    };
                                    let dot_sz = (7.0 * s).round() as u32;
                                    fill_rounded_rect(buffer, buf_w, buf_h, ix + (6.0 * s).round() as i32, y + ((hdr_h.saturating_sub(dot_sz)) / 2) as i32, dot_sz, dot_sz, dot_sz as f32 * 0.5, dot_col);
                                    let ncols = tbl.rows.iter().map(|r| r.len()).max().unwrap_or(0);
                                    let pg_str = tbl.matched_page.map(|p| format!("p.{}", p + 1)).unwrap_or_else(|| "Missing".to_string());
                                    let sum = format!("{} · {}×{} · {pg_str}", tbl.source_file, tbl.rows.len(), ncols);
                                    let s_trunc = truncate_ellipsis(&sum, (iw as f32 - 24.0).max(20.0), hint_sz, true);
                                    draw_text_vcenter(buffer, buf_w, buf_h, ix + (17.0 * s).round() as i32, y, hdr_h, ix + iw as i32 - 4, &s_trunc, hint_sz, theme.text_primary, true);
                                }
                                y += hdr_h as i32 + (3.0 * s).round() as i32;
                                for (ri, r) in tbl.rows.iter().take(6).enumerate() {
                                    if in_vis(y, row_h) {
                                        fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, row_h, rad * 0.5, if ri == 0 { theme.accent_soft_bg } else { theme.surface_elevated });
                                        let preview_line = r.iter().take(5).map(|c| c.trim()).collect::<Vec<_>>().join(" | ");
                                        let trunc = truncate_ellipsis(&preview_line, (iw as f32 - 12.0).max(20.0), hint_sz, ri == 0);
                                        draw_text_vcenter(buffer, buf_w, buf_h, ix + (6.0 * s).round() as i32, y, row_h, ix + iw as i32 - 4, &trunc, hint_sz, if ri == 0 { theme.accent_soft_fg } else { theme.text_secondary }, ri == 0);
                                    }
                                    y += row_h as i32 + (2.0 * s).round() as i32;
                                }
                                if tbl.rows.len() > 6 {
                                    if in_vis(y, lbl_h as u32) {
                                        let more = format!("… +{} more rows (full table in Excel)", tbl.rows.len() - 6);
                                        draw_text(buffer, buf_w, buf_h, ix + (4.0 * s).round() as i32, y, &more, hint_sz, theme.text_muted, false);
                                    }
                                    y += lbl_h + (2.0 * s).round() as i32;
                                }
                                y += gap;
                            }
                        } else {
                            if in_vis(y, lbl_h as u32) {
                                let hdr = format!("Section: {} ({} PDF{})", rec_res.recipe_name, rec_res.rows.len(), if rec_res.rows.len() == 1 { "" } else { "s" });
                                draw_text(buffer, buf_w, buf_h, ix, y, &hdr, sec_sz, theme.text_muted, true);
                            }
                            y += lbl_h + (4.0 * s).round() as i32;
                            let row_h = (28.0 * s).round().max(22.0) as u32;
                            for (row_i, row) in rec_res.rows.iter().enumerate() {
                                if rec_res.rows.len() > 1 {
                                    if in_vis(y, lbl_h as u32) {
                                        let f_hdr = format!("{} · {}", row.source_file, row.data_name);
                                        let f_trunc = truncate_ellipsis(&f_hdr, iw as f32, hint_sz, true);
                                        draw_text(buffer, buf_w, buf_h, ix, y, &f_trunc, hint_sz, theme.accent, true);
                                    }
                                    y += lbl_h + (2.0 * s).round() as i32;
                                }
                                for (ai, attr) in row.attributes.iter().enumerate() {
                                    if in_vis(y, row_h) {
                                        let is_h = hov(ScrapeHit::JumpPreviewMatch(row_i, ai));
                                        fill_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, row_h, rad, if is_h { theme.hover_bg } else { theme.surface_bg });
                                        stroke_rounded_rect(buffer, buf_w, buf_h, ix, y, iw, row_h, rad, theme.border_subtle);
                                        let dot_col = match attr.value.confidence {
                                            MatchConfidence::Exact => 0x0010_B981,
                                            MatchConfidence::Fallback => 0x00F5_9E0B,
                                            MatchConfidence::Missing => 0x00EF_4444,
                                        };
                                        let dot_sz = (7.0 * s).round() as u32;
                                        fill_rounded_rect(buffer, buf_w, buf_h, ix + (6.0 * s).round() as i32, y + ((row_h.saturating_sub(dot_sz)) / 2) as i32, dot_sz, dot_sz, dot_sz as f32 * 0.5, dot_col);
                                        let mid_x = ix + (iw * 46 / 100) as i32;
                                        let n_trunc = truncate_ellipsis(&attr.name.text, (mid_x - ix - (18.0 * s).round() as i32).max(20) as f32, hint_sz, true);
                                        draw_text_vcenter(buffer, buf_w, buf_h, ix + (17.0 * s).round() as i32, y, row_h, mid_x - 2, &n_trunc, hint_sz, theme.text_secondary, true);
                                        let v_txt = if attr.value.text.is_empty() { "— (not found)" } else { attr.value.text.as_str() };
                                        let v_col = if attr.value.text.is_empty() { theme.text_muted } else { theme.text_primary };
                                        let v_trunc = truncate_ellipsis(v_txt, (ix + iw as i32 - mid_x - 8).max(20) as f32, hint_sz, false);
                                        draw_text_vcenter(buffer, buf_w, buf_h, mid_x + 2, y, row_h, ix + iw as i32 - 4, &v_trunc, hint_sz, v_col, false);
                                    }
                                    y += row_h as i32 + (3.0 * s).round() as i32;
                                }
                                y += gap;
                            }
                        }
                    }
                }
            }
        }
    }

    #[inline(never)]
    pub(super) fn draw_inspector_footer_scrape(
        &self,
        st: &ScrapeInspectorState,
        buffer: &mut [u32],
        buf_w: u32,
        buf_h: u32,
        theme: &UiTheme,
        m: InspDrawMetrics,
        fy_btn: i32,
    ) {
        let InspDrawMetrics { ix, iw, gap, rad, body_sz, btn_h, .. } = m;
        let hov = |h: ScrapeHit| self.hovered_widget == Some(super::state::UiHit::Inspector(InspectorHit::Scrape(h)));
        match st.screen {
            ScrapeScreen::BookHome => {
                let run_w = (iw * 56 / 100).saturating_sub(gap as u32 / 2);
                let batch_w = iw.saturating_sub(run_w + gap as u32);
                draw_insp_btn(buffer, buf_w, buf_h, ix, fy_btn, run_w, btn_h, rad, "Run Current PDF", body_sz, false, true, hov(ScrapeHit::RunCurrentPdf), theme);
                draw_insp_btn(buffer, buf_w, buf_h, ix + run_w as i32 + gap, fy_btn, batch_w, btn_h, rad, "Batch PDFs...", body_sz, false, false, hov(ScrapeHit::RunBatchPdfs), theme);
            }
            ScrapeScreen::RecipeEditor { .. } => {
                let hw = (iw.saturating_sub(gap as u32)) / 2;
                draw_insp_btn(buffer, buf_w, buf_h, ix, fy_btn, hw, btn_h, rad, "Save Book", body_sz, false, false, hov(ScrapeHit::SaveBook), theme);
                draw_insp_btn(buffer, buf_w, buf_h, ix + hw as i32 + gap, fy_btn, iw.saturating_sub(hw + gap as u32), btn_h, rad, "Run Preview", body_sz, false, true, hov(ScrapeHit::RunCurrentPdf), theme);
            }
            ScrapeScreen::RunPreview => {
                let exp_w = (iw * 66 / 100).saturating_sub(gap as u32 / 2);
                let re_w = iw.saturating_sub(exp_w + gap as u32);
                draw_insp_btn(buffer, buf_w, buf_h, ix, fy_btn, exp_w, btn_h, rad, "Export Excel (.xlsx)...", body_sz, false, true, hov(ScrapeHit::ExportXlsx), theme);
                draw_insp_btn(buffer, buf_w, buf_h, ix + exp_w as i32 + gap, fy_btn, re_w, btn_h, rad, "Re-Run", body_sz, false, false, hov(ScrapeHit::RunCurrentPdf), theme);
            }
        }
    }

    pub(super) fn execute_scrape_hit(&mut self, hit: ScrapeHit) {
        match hit {
            ScrapeHit::ToggleBookDropdown => {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    st.refresh_library();
                    st.book_dropdown_open = !st.book_dropdown_open;
                    st.text_focus = ScrapeTextFocus::None;
                }
            }
            ScrapeHit::SelectSavedBook(idx) => {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    st.book_dropdown_open = false;
                    if let Some((path, _)) = st.saved_books.get(idx).cloned() {
                        match load_recipe_book_from_file(&path) {
                            Ok(book) => {
                                self.status_notice = Some(format!("Loaded Recipe Book \"{}\"", book.name));
                                st.book = book;
                                st.active_book_path = Some(path);
                                st.screen = ScrapeScreen::BookHome;
                                st.capture_target = ScrapeCaptureTarget::None;
                                st.text_focus = ScrapeTextFocus::None;
                                st.last_run = None;
                            }
                            Err(e) => {
                                self.status_notice = Some(format!("Failed to load Recipe Book: {e}"));
                            }
                        }
                    }
                }
            }
            ScrapeHit::NewBook => {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    let n = st.saved_books.len() + 1;
                    st.book = RecipeBook::new(format!("Recipe Book {n}"));
                    st.active_book_path = None;
                    st.book_dropdown_open = false;
                    st.screen = ScrapeScreen::BookHome;
                    st.capture_target = ScrapeCaptureTarget::None;
                    st.text_focus = ScrapeTextFocus::BookName;
                    st.last_run = None;
                    self.status_notice = Some("Created new Recipe Book — add recipes and click Save".to_string());
                }
            }
            ScrapeHit::SaveBook => {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    let prev_path = st.active_book_path.clone();
                    match save_recipe_book_to_dir(&st.recipes_dir, &st.book) {
                        Ok(path) => {
                            if let Some(old) = prev_path {
                                if old != path {
                                    let _ = delete_recipe_book_file(&old);
                                }
                            }
                            st.active_book_path = Some(path.clone());
                            st.book_dropdown_open = false;
                            st.refresh_library();
                            self.status_notice = Some(format!("Saved Recipe Book \"{}\"", st.book.name));
                        }
                        Err(e) => {
                            self.status_notice = Some(format!("Could not save Recipe Book: {e}"));
                        }
                    }
                }
            }
            ScrapeHit::DeleteSavedBook => {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    if let Some(path) = st.active_book_path.take() {
                        let _ = delete_recipe_book_file(&path);
                        st.refresh_library();
                        st.book_dropdown_open = false;
                        st.book = RecipeBook::new("New Recipe Book");
                        st.screen = ScrapeScreen::BookHome;
                        self.status_notice = Some("Deleted saved Recipe Book".to_string());
                    }
                }
            }
            ScrapeHit::ImportBook => {
                self.pending_dialog = Some(PendingDialog::ImportScrapeBook);
            }
            ScrapeHit::ExportBook => {
                self.pending_dialog = Some(PendingDialog::ExportScrapeBook);
            }
            ScrapeHit::FocusBookName => {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    st.book_dropdown_open = false;
                    st.text_focus = ScrapeTextFocus::BookName;
                }
            }
            ScrapeHit::BookLayout(layout) => {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    st.book_dropdown_open = false;
                    st.book.default_layout = layout;
                }
            }
            ScrapeHit::NewRecipe => {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    let idx = st.book.recipes.len();
                    st.book.recipes.push(ScrapeRecipe::new(format!("Recipe {}", idx + 1), 3));
                    st.book_dropdown_open = false;
                    st.screen = ScrapeScreen::RecipeEditor { recipe_idx: idx };
                    st.capture_target = ScrapeCaptureTarget::AttrName { attr_idx: 0, append_part: false };
                    st.text_focus = ScrapeTextFocus::None;
                    self.inspector_scroll_y = 0.0;
                    self.mouse_mode = MouseMode::Select;
                    self.status_notice = Some("Drag-select Attribute 1 on the PDF (or edit Data Name first)".to_string());
                }
            }
            ScrapeHit::NewTableRecipe => {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    let idx = st.book.recipes.len();
                    let tbl_num = st.book.recipes.iter().filter(|r| r.is_table_recipe()).count() + 1;
                    st.book.recipes.push(ScrapeRecipe::new_table_recipe(format!("Table {tbl_num}")));
                    st.book_dropdown_open = false;
                    st.screen = ScrapeScreen::RecipeEditor { recipe_idx: idx };
                    st.capture_target = ScrapeCaptureTarget::WholeTable;
                    st.text_focus = ScrapeTextFocus::None;
                    self.inspector_scroll_y = 0.0;
                    self.mouse_mode = MouseMode::Select;
                    self.status_notice = Some("Drag anywhere inside the target Table on the PDF to capture it".to_string());
                }
            }
            ScrapeHit::EditRecipe(ri) => {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    if ri < st.book.recipes.len() {
                        st.book_dropdown_open = false;
                        st.screen = ScrapeScreen::RecipeEditor { recipe_idx: ri };
                        st.capture_target = ScrapeCaptureTarget::None;
                        st.text_focus = ScrapeTextFocus::None;
                        self.inspector_scroll_y = 0.0;
                    }
                }
            }
            ScrapeHit::DeleteRecipe(ri) => {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    if ri < st.book.recipes.len() {
                        st.book.recipes.remove(ri);
                        st.last_run = None;
                    }
                }
            }
            ScrapeHit::BackToBook => {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    st.screen = ScrapeScreen::BookHome;
                    st.capture_target = ScrapeCaptureTarget::None;
                    st.text_focus = ScrapeTextFocus::None;
                    self.inspector_scroll_y = 0.0;
                }
            }
            ScrapeHit::FocusRecipeName(ri) => {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    st.text_focus = ScrapeTextFocus::RecipeName(ri);
                }
            }
            ScrapeHit::PickDataName => {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    st.capture_target = ScrapeCaptureTarget::DataName { append_part: false };
                    st.text_focus = ScrapeTextFocus::None;
                    self.mouse_mode = MouseMode::Select;
                    self.status_notice = Some("Drag-select the Data Name on any PDF page".to_string());
                }
            }
            ScrapeHit::AddDataNamePart => {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    st.capture_target = ScrapeCaptureTarget::DataName { append_part: true };
                    st.text_focus = ScrapeTextFocus::None;
                    self.mouse_mode = MouseMode::Select;
                    self.status_notice = Some("Drag-select the next Data Name part on any PDF page".to_string());
                }
            }
            ScrapeHit::ClearDataNameField => {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    if let Some(ri) = st.active_recipe_idx() {
                        st.book.recipes[ri].name_field = None;
                    }
                }
            }
            ScrapeHit::CycleRecipeLayout => {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    if let Some(ri) = st.active_recipe_idx() {
                        let rec = &mut st.book.recipes[ri];
                        rec.layout_override = match rec.layout_override {
                            None => Some(ScrapeTableLayout::Horizontal),
                            Some(ScrapeTableLayout::Horizontal) => Some(ScrapeTableLayout::Vertical),
                            Some(ScrapeTableLayout::Vertical) => None,
                        };
                    }
                }
            }
            ScrapeHit::PickWholeTable => {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    st.capture_target = ScrapeCaptureTarget::WholeTable;
                    st.text_focus = ScrapeTextFocus::None;
                    self.mouse_mode = MouseMode::Select;
                    self.status_notice = Some("Drag anywhere inside the target Table on the PDF to capture it".to_string());
                }
            }
            ScrapeHit::CycleWholeTableScope => {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    if let Some(ri) = st.active_recipe_idx() {
                        if let Some(ref mut wt) = st.book.recipes[ri].whole_table {
                            wt.search_scope = match wt.search_scope {
                                PageScope::AnyPage => PageScope::ExactPage,
                                PageScope::ExactPage => PageScope::AnyPage,
                            };
                        }
                    }
                }
            }
            ScrapeHit::JumpToWholeTablePage => {
                let target_pg = match &self.inspector_panel {
                    InspectorPanel::Scrape(st) => st.active_recipe_idx().and_then(|ri| {
                        st.book.recipes.get(ri)?.whole_table.as_ref().map(|w| w.page_index)
                    }),
                    _ => None,
                };
                if let Some(pg) = target_pg {
                    self.navigate_to_page(pg);
                }
            }
            ScrapeHit::CancelCapture => {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    st.capture_target = ScrapeCaptureTarget::None;
                }
            }
            ScrapeHit::AddAttribute => {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    if let Some(ri) = st.active_recipe_idx() {
                        let ai = st.book.recipes[ri].attributes.len();
                        if ai < 32 {
                            st.book.recipes[ri].attributes.push(AttributeRule::default());
                            st.capture_target = ScrapeCaptureTarget::AttrName { attr_idx: ai, append_part: false };
                            self.mouse_mode = MouseMode::Select;
                        }
                    }
                }
            }
            ScrapeHit::RemoveAttribute(ai) => {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    if let Some(ri) = st.active_recipe_idx() {
                        let attrs = &mut st.book.recipes[ri].attributes;
                        if attrs.len() > 1 && ai < attrs.len() {
                            attrs.remove(ai);
                            st.capture_target = ScrapeCaptureTarget::None;
                        }
                    }
                }
            }
            ScrapeHit::PickAttrName(ai) => {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    st.capture_target = ScrapeCaptureTarget::AttrName { attr_idx: ai, append_part: false };
                    st.text_focus = ScrapeTextFocus::None;
                    self.mouse_mode = MouseMode::Select;
                    self.status_notice = Some(format!("Drag-select Attribute {} Name on any PDF page", ai + 1));
                }
            }
            ScrapeHit::AddAttrNamePart(ai) => {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    st.capture_target = ScrapeCaptureTarget::AttrName { attr_idx: ai, append_part: true };
                    st.text_focus = ScrapeTextFocus::None;
                    self.mouse_mode = MouseMode::Select;
                    self.status_notice = Some(format!("Drag-select extra Part for Attribute {} (e.g. year/subtitle)", ai + 1));
                }
            }
            ScrapeHit::CycleAttrSeparator(ai) => {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    if let Some(ri) = st.active_recipe_idx() {
                        if let Some(attr) = st.book.recipes[ri].attributes.get_mut(ai) {
                            attr.name_field.separator = cycle_separator(&attr.name_field.separator);
                        }
                    }
                }
            }
            ScrapeHit::PickAttrValue(ai) => {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    st.capture_target = ScrapeCaptureTarget::AttrValue { attr_idx: ai, append_part: false };
                    st.text_focus = ScrapeTextFocus::None;
                    self.mouse_mode = MouseMode::Select;
                    self.status_notice = Some(format!("Drag-select Value for Attribute {} on any PDF page", ai + 1));
                }
            }
            ScrapeHit::AddAttrValuePart(ai) => {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    st.capture_target = ScrapeCaptureTarget::AttrValue { attr_idx: ai, append_part: true };
                    st.text_focus = ScrapeTextFocus::None;
                    self.mouse_mode = MouseMode::Select;
                    self.status_notice = Some(format!("Drag-select extra Value Part for Attribute {}", ai + 1));
                }
            }
            ScrapeHit::CycleValueMode(ai) => {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    if let Some(ri) = st.active_recipe_idx() {
                        if let Some(attr) = st.book.recipes[ri].attributes.get_mut(ai) {
                            for p in &mut attr.value_field.parts {
                                p.match_mode = p.match_mode.cycle_next(p.table_hint.is_some());
                            }
                        }
                    }
                }
            }
            ScrapeHit::JumpToAttrPage(ai) => {
                let target_pg = match &self.inspector_panel {
                    InspectorPanel::Scrape(st) => st.active_recipe_idx().and_then(|ri| {
                        let a = st.book.recipes.get(ri)?.attributes.get(ai)?;
                        a.value_field
                            .parts
                            .first()
                            .or_else(|| a.name_field.parts.first())
                            .map(|p| p.page_index)
                    }),
                    _ => None,
                };
                if let Some(pg) = target_pg {
                    self.navigate_to_page(pg);
                }
            }
            ScrapeHit::RunCurrentPdf => {
                self.run_scrape_on_current_pdf();
            }
            ScrapeHit::RunBatchPdfs => {
                self.pending_dialog = Some(PendingDialog::ScrapeBatchPdfs);
            }
            ScrapeHit::SelectPreviewRecipe(ri) => {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    st.preview_recipe_idx = ri;
                    self.inspector_scroll_y = 0.0;
                }
            }
            ScrapeHit::PreviewLayout(lay) => {
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    if let Some(ref mut res) = st.last_run {
                        if let Some(rec) = res.recipes.get_mut(st.preview_recipe_idx) {
                            rec.layout = lay;
                        }
                    }
                }
            }
            ScrapeHit::JumpPreviewMatch(row_i, ai) => {
                let pg = match &self.inspector_panel {
                    InspectorPanel::Scrape(st) => st
                        .last_run
                        .as_ref()
                        .and_then(|r| r.recipes.get(st.preview_recipe_idx))
                        .and_then(|rec| rec.rows.get(row_i))
                        .and_then(|row| row.attributes.get(ai))
                        .and_then(|a| a.value.matched_page.or(a.name.matched_page)),
                    _ => None,
                };
                if let Some(p) = pg {
                    self.navigate_to_page(p);
                }
            }
            ScrapeHit::JumpPreviewTable(ti) => {
                let pg = match &self.inspector_panel {
                    InspectorPanel::Scrape(st) => st
                        .last_run
                        .as_ref()
                        .and_then(|r| r.recipes.get(st.preview_recipe_idx))
                        .and_then(|rec| rec.tables.get(ti))
                        .and_then(|t| t.matched_page),
                    _ => None,
                };
                if let Some(p) = pg {
                    self.navigate_to_page(p);
                }
            }
            ScrapeHit::ExportXlsx => {
                self.pending_dialog = Some(PendingDialog::ExportScrapeXlsx);
            }
        }
        self.request_redraw();
    }

    pub(super) fn handle_scrape_key(&mut self, key: &Key, text: Option<&str>) -> bool {
        let InspectorPanel::Scrape(ref mut st) = self.inspector_panel else {
            return false;
        };
        if st.text_focus == ScrapeTextFocus::None {
            return false;
        }
        let target_str: Option<&mut String> = match st.text_focus {
            ScrapeTextFocus::None => None,
            ScrapeTextFocus::BookName => Some(&mut st.book.name),
            ScrapeTextFocus::RecipeName(ri) => st.book.recipes.get_mut(ri).map(|r| &mut r.name),
        };
        let Some(buf) = target_str else {
            st.text_focus = ScrapeTextFocus::None;
            return false;
        };
        match key {
            Key::Named(NamedKey::Escape | NamedKey::Enter) => {
                st.text_focus = ScrapeTextFocus::None;
            }
            Key::Named(NamedKey::Backspace) => {
                buf.pop();
            }
            Key::Named(NamedKey::Delete) => {
                buf.clear();
            }
            Key::Character(c) if self.cmd_or_ctrl_pressed && c.eq_ignore_ascii_case("v") => {
                if let Ok(clip) = Self::read_text_from_os_clipboard() {
                    for ch in clip.chars() {
                        if !ch.is_control() && buf.chars().count() < 64 {
                            buf.push(ch);
                        }
                    }
                }
            }
            _ if !self.cmd_or_ctrl_pressed && !self.alt_pressed => {
                if let Some(t) = text {
                    for ch in t.chars() {
                        if !ch.is_control() && buf.chars().count() < 64 {
                            buf.push(ch);
                        }
                    }
                }
            }
            _ => return false,
        }
        self.request_redraw();
        true
    }

    // -------------------------------------------------------------------------
    // Execution Helpers: Single PDF, Multi-PDF Batch, Import/Export JSON & XLSX
    // -------------------------------------------------------------------------

    pub(super) fn run_scrape_on_current_pdf(&mut self) {
        let book = match &self.inspector_panel {
            InspectorPanel::Scrape(st) => st.book.clone(),
            _ => return,
        };
        if book.recipes.is_empty() {
            self.status_notice = Some("Add at least one Recipe before running".to_string());
            self.request_redraw();
            return;
        }
        let Some(doc) = self.doc.as_ref() else {
            self.status_notice = Some("Open a PDF first".to_string());
            self.request_redraw();
            return;
        };
        let total = doc.pages().len();
        let mut pages: Vec<ScrapePageData> = Vec::with_capacity(total as usize);
        for i in 0..total {
            if let Ok(page) = doc.pages().get(i) {
                pages.push(extract_scrape_page_data(&page, i));
            }
        }
        let source_file = self
            .tabs
            .get(self.active_tab)
            .and_then(|t| t.file_path.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or("current.pdf")
            .to_string();

        let result = run_recipe_book_on_pages(&book, &source_file, &pages);
        if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
            st.last_run = Some(result);
            st.preview_recipe_idx = 0;
            st.screen = ScrapeScreen::RunPreview;
            st.capture_target = ScrapeCaptureTarget::None;
            st.text_focus = ScrapeTextFocus::None;
            self.inspector_scroll_y = 0.0;
        }
        self.status_notice = Some(format!(
            "Scraped {} recipe(s) from {source_file} — review & export to Excel",
            book.recipes.len()
        ));
        self.request_redraw();
    }

    pub(super) fn run_scrape_on_batch_pdfs(&mut self, paths: Vec<PathBuf>) {
        let book = match &self.inspector_panel {
            InspectorPanel::Scrape(st) => st.book.clone(),
            _ => return,
        };
        if book.recipes.is_empty() || paths.is_empty() {
            return;
        }
        let mut runs = Vec::with_capacity(paths.len());
        let mut failed = 0usize;
        for path in &paths {
            match self.engine.load_pdf_safe(path) {
                Ok(doc) => {
                    let total = doc.pages().len();
                    let mut pages = Vec::with_capacity(total as usize);
                    for i in 0..total {
                        if let Ok(page) = doc.pages().get(i) {
                            pages.push(extract_scrape_page_data(&page, i));
                        }
                    }
                    let fname = path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("file.pdf");
                    runs.push(run_recipe_book_on_pages(&book, fname, &pages));
                }
                Err(_) => failed += 1,
            }
        }
        let count_ok = runs.len();
        let merged = merge_scrape_run_results(&book.name, runs);
        if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
            st.last_run = Some(merged);
            st.preview_recipe_idx = 0;
            st.screen = ScrapeScreen::RunPreview;
            st.capture_target = ScrapeCaptureTarget::None;
            st.text_focus = ScrapeTextFocus::None;
            self.inspector_scroll_y = 0.0;
        }
        self.status_notice = Some(if failed > 0 {
            format!("Batch scraped {count_ok} PDF(s) ({failed} failed) — click Export Excel (.xlsx)")
        } else {
            format!("Batch scraped {count_ok} PDF(s) — click Export Excel (.xlsx)")
        });
        self.request_redraw();
    }

    pub(super) fn export_scrape_xlsx_to_path(&mut self, path: &Path) {
        let result = match &self.inspector_panel {
            InspectorPanel::Scrape(st) => st.last_run.clone(),
            _ => None,
        };
        let Some(res) = result else {
            self.status_notice = Some("Run the Recipe Book first before exporting Excel".to_string());
            self.request_redraw();
            return;
        };
        match export_scrape_result_to_xlsx(&res).and_then(|bytes| {
            std::fs::write(path, bytes)?;
            Ok(())
        }) {
            Ok(()) => {
                self.status_notice = Some(format!(
                    "Exported {} worksheet(s) to {}",
                    res.recipes.len(),
                    path.file_name().and_then(|s| s.to_str()).unwrap_or("output.xlsx")
                ));
            }
            Err(e) => {
                self.status_notice = Some(format!("Excel export failed: {e}"));
            }
        }
        self.request_redraw();
    }

    pub(super) fn import_scrape_book_from_path(&mut self, path: &Path) {
        match load_recipe_book_from_file(path) {
            Ok(book) => {
                let name = book.name.clone();
                if let InspectorPanel::Scrape(ref mut st) = self.inspector_panel {
                    st.book = book;
                    st.active_book_path = save_recipe_book_to_dir(&st.recipes_dir, &st.book).ok();
                    st.refresh_library();
                    st.screen = ScrapeScreen::BookHome;
                    st.capture_target = ScrapeCaptureTarget::None;
                    st.last_run = None;
                }
                self.status_notice = Some(format!("Imported Recipe Book \"{name}\""));
            }
            Err(e) => {
                self.status_notice = Some(format!("Import failed: {e}"));
            }
        }
        self.request_redraw();
    }

    pub(super) fn export_scrape_book_to_path(&mut self, path: &Path) {
        let json = match &self.inspector_panel {
            InspectorPanel::Scrape(st) => Some(recipe_book_to_json(&st.book)),
            _ => None,
        };
        if let Some(j) = json {
            match std::fs::write(path, j) {
                Ok(()) => {
                    self.status_notice = Some(format!(
                        "Exported Recipe Book to {}",
                        path.file_name().and_then(|s| s.to_str()).unwrap_or("recipe.json")
                    ));
                }
                Err(e) => {
                    self.status_notice = Some(format!("Export failed: {e}"));
                }
            }
        }
        self.request_redraw();
    }
}
