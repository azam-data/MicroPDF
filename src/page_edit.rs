//! Tier 2 Direct Page-Object Editing engine built directly on PDFium (`pdfium-render`).
//!
//! Provides:
//! - Fast per-page bounding-box indexing & reverse z-order hit testing
//! - Center-pivoted Move / Resize / Rotate affine transforms with exact `M⁻¹` inverse for O(1) Undo/Redo
//! - Crash-safe object deletion (working around `pdfium-render 0.8.37`'s removed-object Drop bug)
//! - Safe text replacement (spawns a fresh text object with a full font to avoid subsetted-font tofu)
//! - Lossless JPEG & PNG/WebP image insertion

use anyhow::{Context, Result};
use pdfium_render::prelude::*;
use std::io::Cursor;
use std::path::Path;

/// 2D affine matrix `[a, b, c, d, e, f]` matching PDF / PDFium convention:
/// `x' = a*x + c*y + e`, `y' = b*x + d*y + f`.
pub type AffineMatrix = [f32; 6];

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PageObjKind {
    Text,
    Image,
    Path,
    Form,
    Shading,
    Other,
}

impl PageObjKind {
    pub fn short_label(self) -> &'static str {
        match self {
            PageObjKind::Text => "Text",
            PageObjKind::Image => "Image",
            PageObjKind::Path => "Path",
            PageObjKind::Form => "Group/Form",
            PageObjKind::Shading => "Shading",
            PageObjKind::Other => "Object",
        }
    }
}

/// Cached bounding box & metadata for a single top-level PDF page object.
#[derive(Clone, Debug)]
pub struct PageObjectEntry {
    pub index: usize,
    pub kind: PageObjKind,
    /// PDF user-space bounds `(left, bottom, right, top)` in points.
    pub bounds: (f32, f32, f32, f32),
    /// Human-readable preview label (first ~28 chars for text, or dimensions for images).
    pub label: String,
    /// Original full text string when `kind == PageObjKind::Text`.
    pub text_content: Option<String>,
}

/// Builds a lightweight per-page object bounding-box index for `page_idx`.
pub fn index_page_objects(doc: &PdfDocument, page_idx: u16) -> Result<Vec<PageObjectEntry>> {
    let page = doc
        .pages()
        .get(page_idx)
        .context("Page index out of bounds for object indexing")?;
    let objs = page.objects();
    let count = objs.len();
    let mut out = Vec::with_capacity(count);

    for i in 0..count {
        let Ok(obj) = objs.get(i) else { continue };
        let Ok(b) = obj.bounds() else { continue };
        let (l, bot, r, top) = (
            b.left().value,
            b.bottom().value,
            b.right().value,
            b.top().value,
        );
        if !l.is_finite() || !bot.is_finite() || !r.is_finite() || !top.is_finite() {
            continue;
        }
        let w = (r - l).abs();
        let h = (top - bot).abs();
        if w < 0.25 && h < 0.25 {
            continue;
        }
        let (kind, label, text_content) = match obj.object_type() {
            PdfPageObjectType::Text => {
                let raw = obj
                    .as_text_object()
                    .map(|t| t.text())
                    .unwrap_or_default();
                let trimmed = raw.trim();
                let preview = if trimmed.chars().count() > 28 {
                    let s: String = trimmed.chars().take(27).collect();
                    format!("{s}…")
                } else if trimmed.is_empty() {
                    "Text".to_string()
                } else {
                    trimmed.to_string()
                };
                (PageObjKind::Text, preview, Some(raw))
            }
            PdfPageObjectType::Image => {
                let dims = obj
                    .as_image_object()
                    .and_then(|io| Some((io.width().ok()?, io.height().ok()?)));
                let lbl = match dims {
                    Some((iw, ih)) => format!("Image {iw}×{ih}"),
                    None => "Image".to_string(),
                };
                (PageObjKind::Image, lbl, None)
            }
            PdfPageObjectType::Path => (PageObjKind::Path, "Path / Shape".to_string(), None),
            PdfPageObjectType::XObjectForm => (PageObjKind::Form, "Group / Form".to_string(), None),
            PdfPageObjectType::Shading => (PageObjKind::Shading, "Shading".to_string(), None),
            _ => (PageObjKind::Other, "Object".to_string(), None),
        };

        out.push(PageObjectEntry {
            index: i,
            kind,
            bounds: (l.min(r), bot.min(top), l.max(r), bot.max(top)),
            label,
            text_content,
        });
    }
    Ok(out)
}

/// Hit-tests `entries` in reverse z-order (topmost object first) with a small point tolerance
/// so thin lines and small text runs remain easy to click.
pub fn hit_test_page_objects(
    entries: &[PageObjectEntry],
    pdf_x: f32,
    pdf_y: f32,
    tol_pt: f32,
) -> Option<usize> {
    for (pos, e) in entries.iter().enumerate().rev() {
        let (l, b, r, t) = e.bounds;
        if pdf_x >= l - tol_pt
            && pdf_x <= r + tol_pt
            && pdf_y >= b - tol_pt
            && pdf_y <= t + tol_pt
        {
            return Some(pos);
        }
    }
    None
}

/// Multiplies two 2D affine matrices: `out = m2 * m1` (applies `m1` first, then `m2`).
#[inline]
pub fn mul_affine(m2: AffineMatrix, m1: AffineMatrix) -> AffineMatrix {
    [
        m2[0] * m1[0] + m2[2] * m1[1],
        m2[1] * m1[0] + m2[3] * m1[1],
        m2[0] * m1[2] + m2[2] * m1[3],
        m2[1] * m1[2] + m2[3] * m1[3],
        m2[0] * m1[4] + m2[2] * m1[5] + m2[4],
        m2[1] * m1[4] + m2[3] * m1[5] + m2[5],
    ]
}

/// Composes a center-pivoted transform:
/// `Translate(-cx, -cy) -> Scale(sx, sy) -> Rotate(angle_rad) -> Translate(cx + dx, cy + dy)`.
pub fn compose_centered_transform(
    cx: f32,
    cy: f32,
    dx: f32,
    dy: f32,
    sx: f32,
    sy: f32,
    angle_rad: f32,
) -> AffineMatrix {
    let t0 = [1.0, 0.0, 0.0, 1.0, -cx, -cy];
    let sc = [sx, 0.0, 0.0, sy, 0.0, 0.0];
    let (sin_a, cos_a) = angle_rad.sin_cos();
    let rot = [cos_a, sin_a, -sin_a, cos_a, 0.0, 0.0];
    let t1 = [1.0, 0.0, 0.0, 1.0, cx + dx, cy + dy];
    mul_affine(t1, mul_affine(rot, mul_affine(sc, t0)))
}

/// Computes the exact inverse of a 2D affine matrix (`None` if singular).
pub fn invert_affine(m: AffineMatrix) -> Option<AffineMatrix> {
    let det = m[0] * m[3] - m[1] * m[2];
    if det.abs() < 1e-8 {
        return None;
    }
    let inv_det = 1.0 / det;
    let a = m[3] * inv_det;
    let b = -m[1] * inv_det;
    let c = -m[2] * inv_det;
    let d = m[0] * inv_det;
    let e = -(a * m[4] + c * m[5]);
    let f = -(b * m[4] + d * m[5]);
    Some([a, b, c, d, e, f])
}

/// Applies `mat` to page object `obj_idx` on `page_idx` and regenerates the page content stream.
/// Returns the exact inverse matrix so the caller can push a zero-RAM command-pattern Undo diff.
pub fn transform_page_object(
    doc: &mut PdfDocument,
    page_idx: u16,
    obj_idx: usize,
    mat: AffineMatrix,
) -> Result<AffineMatrix> {
    let inv = invert_affine(mat).context("Singular transform matrix")?;
    let mut page = doc
        .pages_mut()
        .get(page_idx)
        .context("Page index out of bounds for object transform")?;
    let prev = page.content_regeneration_strategy();
    page.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);

    {
        let mut obj = page
            .objects_mut()
            .get(obj_idx)
            .context("Object index out of bounds for transform")?;
        obj.apply_matrix(PdfMatrix::new(mat[0], mat[1], mat[2], mat[3], mat[4], mat[5]))
            .context("Failed to apply affine transform to page object")?;
    }

    let regen = page.regenerate_content();
    page.set_content_regeneration_strategy(prev);
    regen.context("Failed to regenerate page content after transforming object")?;
    Ok(inv)
}

/// Safely removes `obj_idx` from `page_idx` and regenerates the page content stream.
///
/// NOTE: Intentionally uses `std::mem::forget` on the removed `PdfPageObject` wrapper to
/// avoid a known double-free segfault in `pdfium-render 0.8.37` (same workaround used in
/// MicroPDF's redaction and image optimizer passes).
pub fn delete_page_object(doc: &mut PdfDocument, page_idx: u16, obj_idx: usize) -> Result<()> {
    let mut page = doc
        .pages_mut()
        .get(page_idx)
        .context("Page index out of bounds for object deletion")?;
    let prev = page.content_regeneration_strategy();
    page.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);

    match page.objects_mut().remove_object_at_index(obj_idx) {
        Ok(removed) => {
            std::mem::forget(removed);
        }
        Err(e) => {
            page.set_content_regeneration_strategy(prev);
            return Err(anyhow::anyhow!("Failed to remove page object {obj_idx}: {e:?}"));
        }
    }

    let regen = page.regenerate_content();
    page.set_content_regeneration_strategy(prev);
    regen.context("Failed to regenerate page content after deleting object")?;
    Ok(())
}

/// Inserts a new text object at `(pdf_x, pdf_y)` on `page_idx` using MicroPDF's font loader
/// and returns its new object index.
#[allow(clippy::too_many_arguments)]
pub fn insert_text_object(
    doc: &mut PdfDocument,
    page_idx: u16,
    text: &str,
    pdf_x: f32,
    pdf_y: f32,
    font_size_pt: f32,
    color_rgb: (u8, u8, u8),
    font_name: &str,
) -> Result<usize> {
    let font = crate::fonts::load_pdf_font_by_name(doc, font_name);
    let mut tobj = PdfPageTextObject::new(
        doc,
        text,
        font,
        PdfPoints::new(font_size_pt.clamp(4.0, 240.0)),
    )
    .context("Failed to create PdfPageTextObject")?;
    let _ = tobj.set_fill_color(PdfColor::new(color_rgb.0, color_rgb.1, color_rgb.2, 255));
    tobj.translate(PdfPoints::new(pdf_x), PdfPoints::new(pdf_y))
        .context("Failed to position new text object")?;

    let mut page = doc
        .pages_mut()
        .get(page_idx)
        .context("Page index out of bounds for text insertion")?;
    let prev = page.content_regeneration_strategy();
    page.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);

    page.objects_mut()
        .add_text_object(tobj)
        .context("Failed to add text object to page")?;
    let new_idx = page.objects().len().saturating_sub(1);

    let regen = page.regenerate_content();
    page.set_content_regeneration_strategy(prev);
    regen.context("Failed to regenerate page content after inserting text")?;
    Ok(new_idx)
}

/// Safely replaces an existing text object's string by capturing its position, scaled font size,
/// and fill color, removing the old object (avoiding subsetted-font missing-glyph boxes), and
/// inserting a fresh text object with a full font at the same baseline.
pub fn replace_text_object(
    doc: &mut PdfDocument,
    page_idx: u16,
    obj_idx: usize,
    new_text: &str,
    font_name: &str,
) -> Result<usize> {
    let (left, bottom, font_size, color_rgb) = {
        let page = doc
            .pages()
            .get(page_idx)
            .context("Page index out of bounds for text replacement")?;
        let obj = page
            .objects()
            .get(obj_idx)
            .context("Object index out of bounds for text replacement")?;
        let bounds = obj.bounds().context("Could not read text object bounds")?;
        let fsz = obj
            .as_text_object()
            .map(|t| t.scaled_font_size().value)
            .filter(|v| v.is_finite() && *v >= 4.0)
            .unwrap_or_else(|| (bounds.height().value * 0.85).clamp(6.0, 144.0));
        let col = obj
            .fill_color()
            .map(|c| (c.red(), c.green(), c.blue()))
            .unwrap_or((0, 0, 0));
        (bounds.left().value, bounds.bottom().value, fsz, col)
    };

    delete_page_object(doc, page_idx, obj_idx)?;
    insert_text_object(doc, page_idx, new_text, left, bottom, font_size, color_rgb, font_name)
}

/// Inserts an image from disk (JPEG embedded directly without recompression; PNG/WebP/BMP
/// decoded via `image`) scaled to fit inside `target_rect = (left, bottom, right, top)` while
/// preserving its aspect ratio. Returns the new object index.
pub fn insert_image_object(
    doc: &mut PdfDocument,
    page_idx: u16,
    image_path: &Path,
    target_rect: (f32, f32, f32, f32),
) -> Result<usize> {
    let raw_bytes = std::fs::read(image_path)
        .with_context(|| format!("Failed to read image file '{}'", image_path.display()))?;
    let is_jpeg = raw_bytes.len() >= 3 && raw_bytes[0] == 0xFF && raw_bytes[1] == 0xD8;

    let (l, b, r, t) = target_rect;
    let box_w = (r - l).abs().max(16.0);
    let box_h = (t - b).abs().max(16.0);

    let (img_w_px, img_h_px, mut img_obj) = if is_jpeg {
        let dims = image::ImageReader::new(Cursor::new(&raw_bytes))
            .with_guessed_format()
            .ok()
            .and_then(|rd| rd.into_dimensions().ok())
            .unwrap_or((1000, 1000));
        let obj = PdfPageImageObject::new_from_jpeg_reader(doc, Cursor::new(raw_bytes))
            .context("Failed to embed JPEG image into PDF")?;
        (dims.0.max(1) as f32, dims.1.max(1) as f32, obj)
    } else {
        let dyn_img = image::load_from_memory(&raw_bytes)
            .with_context(|| format!("Unsupported image format: '{}'", image_path.display()))?;
        let (iw, ih) = (dyn_img.width().max(1) as f32, dyn_img.height().max(1) as f32);
        let scale = (box_w / iw).min(box_h / ih);
        let draw_w = (iw * scale).max(8.0);
        let draw_h = (ih * scale).max(8.0);
        let obj = PdfPageImageObject::new_with_size(
            doc,
            &dyn_img,
            PdfPoints::new(draw_w),
            PdfPoints::new(draw_h),
        )
        .context("Failed to create PdfPageImageObject from decoded image")?;
        (iw, ih, obj)
    };

    let scale = (box_w / img_w_px).min(box_h / img_h_px);
    let draw_w = (img_w_px * scale).max(8.0);
    let draw_h = (img_h_px * scale).max(8.0);
    if is_jpeg {
        // `new_from_jpeg_reader` starts as a 1×1 pt unit square; scale to target draw size.
        img_obj
            .scale(draw_w, draw_h)
            .context("Failed to scale JPEG image object")?;
    }
    let cx = l.min(r) + (box_w - draw_w) * 0.5;
    let cy = b.min(t) + (box_h - draw_h) * 0.5;
    img_obj
        .translate(PdfPoints::new(cx), PdfPoints::new(cy))
        .context("Failed to position inserted image")?;

    let mut page = doc
        .pages_mut()
        .get(page_idx)
        .context("Page index out of bounds for image insertion")?;
    let prev = page.content_regeneration_strategy();
    page.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);

    page.objects_mut()
        .add_image_object(img_obj)
        .context("Failed to insert image object onto page")?;
    let new_idx = page.objects().len().saturating_sub(1);

    let regen = page.regenerate_content();
    page.set_content_regeneration_strategy(prev);
    regen.context("Failed to regenerate page content after inserting image")?;
    Ok(new_idx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::PdfEngine;

    #[test]
    fn test_affine_centered_transform_and_exact_inverse() {
        let m = compose_centered_transform(150.0, 220.0, 35.0, -18.0, 1.4, 0.75, 0.52);
        let inv = invert_affine(m).expect("non-singular matrix must invert");
        let id = mul_affine(inv, m);
        assert!((id[0] - 1.0).abs() < 1e-4);
        assert!(id[1].abs() < 1e-4);
        assert!(id[2].abs() < 1e-4);
        assert!((id[3] - 1.0).abs() < 1e-4);
        assert!(id[4].abs() < 1e-3);
        assert!(id[5].abs() < 1e-3);
    }

    #[test]
    fn test_page_object_index_hit_test_transform_delete_and_insert() -> Result<()> {
        let engine = PdfEngine::new()?;
        let mut doc = engine.pdfium()?.create_new_pdf()?;
        doc.pages_mut().create_page_at_start(PdfPagePaperSize::a4())?;

        // 1. Insert a rectangle (z=0) and a text object overlapping it (z=1)
        {
            let rect = PdfPagePathObject::new_rect(
                &doc,
                PdfRect::new_from_values(100.0, 100.0, 260.0, 240.0),
                None,
                None,
                Some(PdfColor::new(220, 235, 255, 255)),
            )?;
            let mut page = doc.pages_mut().get(0)?;
            page.objects_mut().add_path_object(rect)?;
            page.regenerate_content()?;
        }
        let text_idx = insert_text_object(
            &mut doc,
            0,
            "Hello MicroPDF",
            120.0,
            160.0,
            18.0,
            (10, 20, 30),
            "Helvetica (Built-in)",
        )?;
        assert_eq!(text_idx, 1);

        // 2. Index and verify reverse z-order hit testing picks the topmost Text object
        let entries = index_page_objects(&doc, 0)?;
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].kind, PageObjKind::Path);
        assert_eq!(entries[1].kind, PageObjKind::Text);
        let (tl, tb, tr, tt) = entries[1].bounds;
        let hit = hit_test_page_objects(&entries, (tl + tr) * 0.5, (tb + tt) * 0.5, 2.0);
        assert_eq!(hit, Some(1), "topmost text object must win hit-test");

        // 3. Move + scale + rotate text object, verify bounds shifted, then undo via exact M⁻¹
        let cx = (tl + tr) * 0.5;
        let cy = (tb + tt) * 0.5;
        let mat = compose_centered_transform(cx, cy, 80.0, 45.0, 1.25, 1.25, 0.0);
        let inv = transform_page_object(&mut doc, 0, entries[1].index, mat)?;
        let entries_after = index_page_objects(&doc, 0)?;
        let (nl, nb, nr, nt) = entries_after[1].bounds;
        let ncx = (nl + nr) * 0.5;
        let ncy = (nb + nt) * 0.5;
        assert!((ncx - (cx + 80.0)).abs() < 1.5, "expected center x shift +80");
        assert!((ncy - (cy + 45.0)).abs() < 1.5, "expected center y shift +45");

        let _ = transform_page_object(&mut doc, 0, entries[1].index, inv)?;
        let entries_undone = index_page_objects(&doc, 0)?;
        let (ul, ub, ur, ut) = entries_undone[1].bounds;
        assert!((ul - tl).abs() < 1.0 && (ub - tb).abs() < 1.0 && (ur - tr).abs() < 1.0 && (ut - tt).abs() < 1.0);

        // 4. Replace text safely (no missing glyphs) and verify PDFium text extraction
        let replaced_idx = replace_text_object(&mut doc, 0, entries_undone[1].index, "Updated Tier 2 Text", "Helvetica (Built-in)")?;
        let page_txt = doc.pages().get(0)?.text()?.all();
        assert!(page_txt.contains("Updated Tier 2 Text"), "replaced text must persist: {page_txt}");

        // 5. Delete text object safely (no pdfium-render 0.8.37 segfault!)
        delete_page_object(&mut doc, 0, replaced_idx)?;
        assert_eq!(index_page_objects(&doc, 0)?.len(), 1);

        // 6. Insert a PNG image and verify object count & bounds
        let tmp_png = std::env::temp_dir().join("micropdf_tier2_insert_test.png");
        let img = image::RgbImage::from_pixel(120, 60, image::Rgb([40, 120, 220]));
        img.save(&tmp_png)?;
        let img_idx = insert_image_object(&mut doc, 0, &tmp_png, (300.0, 400.0, 500.0, 560.0))?;
        let _ = std::fs::remove_file(&tmp_png);
        let final_entries = index_page_objects(&doc, 0)?;
        assert_eq!(final_entries.len(), 2);
        assert_eq!(final_entries[img_idx].kind, PageObjKind::Image);
        Ok(())
    }
}
