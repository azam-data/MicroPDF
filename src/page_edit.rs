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
#[allow(dead_code)]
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

/// Captured visual style of an existing `PdfPageTextObject`.
#[derive(Clone, Debug)]
pub struct TextObjectStyle {
    pub text: String,
    pub font_size_pt: f32,
    pub color_rgb: (u8, u8, u8),
    pub left: f32,
    pub bottom: f32,
}

/// Reads the text string, scaled font size, fill color, and baseline origin of `obj_idx`.
pub fn inspect_text_object(
    doc: &PdfDocument,
    page_idx: u16,
    obj_idx: usize,
) -> Result<TextObjectStyle> {
    let page = doc
        .pages()
        .get(page_idx)
        .context("Page index out of bounds for text inspection")?;
    let obj = page
        .objects()
        .get(obj_idx)
        .context("Object index out of bounds for text inspection")?;
    let bounds = obj.bounds().context("Could not read text object bounds")?;
    let text = obj
        .as_text_object()
        .map(|t| t.text())
        .unwrap_or_default();
    let font_size_pt = obj
        .as_text_object()
        .map(|t| t.scaled_font_size().value)
        .filter(|v| v.is_finite() && *v >= 4.0)
        .unwrap_or_else(|| (bounds.height().value * 0.85).clamp(6.0, 144.0));
    let color_rgb = obj
        .fill_color()
        .map(|c| (c.red(), c.green(), c.blue()))
        .unwrap_or((0, 0, 0));
    Ok(TextObjectStyle {
        text,
        font_size_pt,
        color_rgb,
        left: bounds.left().value,
        bottom: bounds.bottom().value,
    })
}

/// Replaces an existing text object with a fresh full-font text object, allowing explicit
/// font family, font size, and RGB color overrides.
#[allow(clippy::too_many_arguments)]
pub fn replace_text_object_styled(
    doc: &mut PdfDocument,
    page_idx: u16,
    obj_idx: usize,
    new_text: &str,
    font_name: &str,
    font_size_pt: Option<f32>,
    color_rgb: Option<(u8, u8, u8)>,
) -> Result<usize> {
    let cur = inspect_text_object(doc, page_idx, obj_idx)?;
    let fsz = font_size_pt.unwrap_or(cur.font_size_pt).clamp(4.0, 240.0);
    let col = color_rgb.unwrap_or(cur.color_rgb);
    delete_page_object(doc, page_idx, obj_idx)?;
    insert_text_object(doc, page_idx, new_text, cur.left, cur.bottom, fsz, col, font_name)
}

/// Lightweight in-memory clipboard payload for Copy / Paste / Duplicate page objects.
#[derive(Clone, Debug)]
pub enum CopiedPageObject {
    Text {
        text: String,
        font_name: String,
        font_size_pt: f32,
        color_rgb: (u8, u8, u8),
        left: f32,
        bottom: f32,
    },
    Image {
        png_bytes: Vec<u8>,
        bounds: (f32, f32, f32, f32),
    },
    PathRect {
        bounds: (f32, f32, f32, f32),
        stroke_rgba: Option<(u8, u8, u8, u8)>,
        stroke_width: f32,
        fill_rgba: Option<(u8, u8, u8, u8)>,
    },
}

/// Captures a copyable snapshot of `obj_idx` on `page_idx` (Text, Image, or Path).
pub fn copy_page_object(
    doc: &PdfDocument,
    page_idx: u16,
    obj_idx: usize,
) -> Result<CopiedPageObject> {
    let page = doc
        .pages()
        .get(page_idx)
        .context("Page index out of bounds for object copy")?;
    let obj = page
        .objects()
        .get(obj_idx)
        .context("Object index out of bounds for object copy")?;
    let b = obj.bounds().context("Could not read object bounds")?;
    let bounds = (
        b.left().value,
        b.bottom().value,
        b.right().value,
        b.top().value,
    );
    match obj.object_type() {
        PdfPageObjectType::Text => {
            let text = obj.as_text_object().map(|t| t.text()).unwrap_or_default();
            let font_size_pt = obj
                .as_text_object()
                .map(|t| t.scaled_font_size().value)
                .filter(|v| v.is_finite() && *v >= 4.0)
                .unwrap_or_else(|| (b.height().value * 0.85).clamp(6.0, 144.0));
            let color_rgb = obj
                .fill_color()
                .map(|c| (c.red(), c.green(), c.blue()))
                .unwrap_or((0, 0, 0));
            Ok(CopiedPageObject::Text {
                text,
                font_name: "Helvetica (Built-in)".to_string(),
                font_size_pt,
                color_rgb,
                left: bounds.0,
                bottom: bounds.1,
            })
        }
        PdfPageObjectType::Image => {
            let img_obj = obj
                .as_image_object()
                .context("Expected image page object")?;
            let dyn_img = img_obj
                .get_raw_image()
                .or_else(|_| img_obj.get_processed_image(doc))
                .context("Failed to extract image pixels for copy")?;
            let mut png_bytes = Vec::new();
            dyn_img
                .write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)
                .context("Failed to encode copied image to PNG")?;
            Ok(CopiedPageObject::Image { png_bytes, bounds })
        }
        _ => {
            let stroke_rgba = obj
                .stroke_color()
                .ok()
                .map(|c| (c.red(), c.green(), c.blue(), c.alpha()));
            let fill_rgba = obj
                .fill_color()
                .ok()
                .map(|c| (c.red(), c.green(), c.blue(), c.alpha()));
            let stroke_width = obj
                .stroke_width()
                .ok()
                .map(|w| w.value)
                .filter(|v| v.is_finite() && *v > 0.1)
                .unwrap_or(1.5);
            Ok(CopiedPageObject::PathRect {
                bounds,
                stroke_rgba,
                stroke_width,
                fill_rgba,
            })
        }
    }
}

/// Pastes `copied` onto `page_idx` shifted by `(offset_x, offset_y)` in PDF points.
/// Returns the new object index.
pub fn paste_page_object(
    doc: &mut PdfDocument,
    page_idx: u16,
    copied: &CopiedPageObject,
    offset_x: f32,
    offset_y: f32,
) -> Result<usize> {
    match copied {
        CopiedPageObject::Text {
            text,
            font_name,
            font_size_pt,
            color_rgb,
            left,
            bottom,
        } => insert_text_object(
            doc,
            page_idx,
            text,
            *left + offset_x,
            *bottom + offset_y,
            *font_size_pt,
            *color_rgb,
            font_name,
        ),
        CopiedPageObject::Image { png_bytes, bounds } => {
            let dyn_img = image::load_from_memory(png_bytes)
                .context("Failed to decode clipboard image")?;
            let (l, b, r, t) = *bounds;
            let draw_w = (r - l).abs().max(8.0);
            let draw_h = (t - b).abs().max(8.0);
            let mut img_obj = PdfPageImageObject::new_with_size(
                doc,
                &dyn_img,
                PdfPoints::new(draw_w),
                PdfPoints::new(draw_h),
            )
            .context("Failed to create pasted PdfPageImageObject")?;
            img_obj
                .translate(PdfPoints::new(l + offset_x), PdfPoints::new(b + offset_y))
                .context("Failed to position pasted image")?;
            let mut page = doc
                .pages_mut()
                .get(page_idx)
                .context("Page index out of bounds for image paste")?;
            let prev = page.content_regeneration_strategy();
            page.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
            page.objects_mut()
                .add_image_object(img_obj)
                .context("Failed to add pasted image to page")?;
            let new_idx = page.objects().len().saturating_sub(1);
            let regen = page.regenerate_content();
            page.set_content_regeneration_strategy(prev);
            regen.context("Failed to regenerate content after image paste")?;
            Ok(new_idx)
        }
        CopiedPageObject::PathRect {
            bounds,
            stroke_rgba,
            stroke_width,
            fill_rgba,
        } => {
            let (l, b, r, t) = *bounds;
            let rect = PdfRect::new_from_values(
                b + offset_y,
                l + offset_x,
                t + offset_y,
                r + offset_x,
            );
            let stroke = stroke_rgba.map(|(r, g, b, a)| PdfColor::new(r, g, b, a));
            let fill = fill_rgba.map(|(r, g, b, a)| PdfColor::new(r, g, b, a));
            let path = PdfPagePathObject::new_rect(
                doc,
                rect,
                stroke,
                Some(PdfPoints::new(*stroke_width)),
                fill,
            )
            .context("Failed to create pasted path rect")?;
            let mut page = doc
                .pages_mut()
                .get(page_idx)
                .context("Page index out of bounds for path paste")?;
            let prev = page.content_regeneration_strategy();
            page.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
            page.objects_mut()
                .add_path_object(path)
                .context("Failed to add pasted path to page")?;
            let new_idx = page.objects().len().saturating_sub(1);
            let regen = page.regenerate_content();
            page.set_content_regeneration_strategy(prev);
            regen.context("Failed to regenerate content after path paste")?;
            Ok(new_idx)
        }
    }
}

/// Applies `mat` to multiple objects on `page_idx` with a single `regenerate_content()` pass.
pub fn transform_page_objects_batch(
    doc: &mut PdfDocument,
    page_idx: u16,
    obj_indices: &[usize],
    mat: AffineMatrix,
) -> Result<()> {
    if obj_indices.is_empty() {
        return Ok(());
    }
    let mut page = doc
        .pages_mut()
        .get(page_idx)
        .context("Page index out of bounds for batch transform")?;
    let prev = page.content_regeneration_strategy();
    page.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
    let mut apply_err: Option<anyhow::Error> = None;
    for &idx in obj_indices {
        match page.objects_mut().get(idx) {
            Ok(mut obj) => {
                if let Err(e) = obj.transform(mat[0], mat[1], mat[2], mat[3], mat[4], mat[5]) {
                    apply_err = Some(anyhow::anyhow!("Transform failed on object #{idx}: {e}"));
                    break;
                }
            }
            Err(e) => {
                apply_err = Some(anyhow::anyhow!("Object #{idx} out of bounds: {e}"));
                break;
            }
        }
    }
    let regen = page.regenerate_content();
    page.set_content_regeneration_strategy(prev);
    if let Some(e) = apply_err {
        return Err(e);
    }
    regen.context("Failed to regenerate content after batch transform")?;
    Ok(())
}

/// Deletes multiple objects on `page_idx` (sorted descending so indices stay valid).
pub fn delete_page_objects_batch(
    doc: &mut PdfDocument,
    page_idx: u16,
    obj_indices: &[usize],
) -> Result<usize> {
    if obj_indices.is_empty() {
        return Ok(0);
    }
    let mut sorted: Vec<usize> = obj_indices.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    sorted.reverse();

    let mut page = doc
        .pages_mut()
        .get(page_idx)
        .context("Page index out of bounds for batch delete")?;
    let prev = page.content_regeneration_strategy();
    page.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
    let mut deleted = 0usize;
    for idx in sorted {
        if let Ok(removed) = page.objects_mut().remove_object_at_index(idx) {
            std::mem::forget(removed);
            deleted += 1;
        }
    }
    let regen = page.regenerate_content();
    page.set_content_regeneration_strategy(prev);
    regen.context("Failed to regenerate content after batch delete")?;
    Ok(deleted)
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AlignKind {
    Left,
    CenterH,
    Right,
    Top,
    MiddleV,
    Bottom,
}

/// Aligns `obj_indices` relative to their combined bounding box on `page_idx`.
pub fn align_page_objects(
    doc: &mut PdfDocument,
    page_idx: u16,
    obj_indices: &[usize],
    align: AlignKind,
) -> Result<usize> {
    if obj_indices.len() < 2 {
        return Ok(0);
    }
    let mut boxes: Vec<(usize, f32, f32, f32, f32)> = Vec::with_capacity(obj_indices.len());
    {
        let page = doc
            .pages()
            .get(page_idx)
            .context("Page index out of bounds for alignment")?;
        for &idx in obj_indices {
            if let Ok(obj) = page.objects().get(idx) {
                if let Ok(b) = obj.bounds() {
                    boxes.push((
                        idx,
                        b.left().value,
                        b.bottom().value,
                        b.right().value,
                        b.top().value,
                    ));
                }
            }
        }
    }
    if boxes.len() < 2 {
        return Ok(0);
    }
    let min_l = boxes.iter().map(|b| b.1).fold(f32::INFINITY, f32::min);
    let min_b = boxes.iter().map(|b| b.2).fold(f32::INFINITY, f32::min);
    let max_r = boxes.iter().map(|b| b.3).fold(f32::NEG_INFINITY, f32::max);
    let max_t = boxes.iter().map(|b| b.4).fold(f32::NEG_INFINITY, f32::max);
    let mid_x = (min_l + max_r) * 0.5;
    let mid_y = (min_b + max_t) * 0.5;

    let mut page = doc
        .pages_mut()
        .get(page_idx)
        .context("Page index out of bounds for alignment")?;
    let prev = page.content_regeneration_strategy();
    page.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
    let mut moved = 0usize;
    for &(idx, l, b, r, t) in &boxes {
        let (dx, dy) = match align {
            AlignKind::Left => (min_l - l, 0.0),
            AlignKind::CenterH => (mid_x - (l + r) * 0.5, 0.0),
            AlignKind::Right => (max_r - r, 0.0),
            AlignKind::Top => (0.0, max_t - t),
            AlignKind::MiddleV => (0.0, mid_y - (b + t) * 0.5),
            AlignKind::Bottom => (0.0, min_b - b),
        };
        if dx.abs() > 0.05 || dy.abs() > 0.05 {
            if let Ok(mut obj) = page.objects_mut().get(idx) {
                let _ = obj.translate(PdfPoints::new(dx), PdfPoints::new(dy));
                moved += 1;
            }
        }
    }
    let regen = page.regenerate_content();
    page.set_content_regeneration_strategy(prev);
    regen.context("Failed to regenerate content after alignment")?;
    Ok(moved)
}

/// Brings `obj_idx` to the topmost z-order on `page_idx` by re-inserting a fresh copy at the end
/// of the page's object list and removing the original. Returns the new top index.
pub fn bring_object_to_front(
    doc: &mut PdfDocument,
    page_idx: u16,
    obj_idx: usize,
) -> Result<usize> {
    let copied = copy_page_object(doc, page_idx, obj_idx)?;
    delete_page_object(doc, page_idx, obj_idx)?;
    paste_page_object(doc, page_idx, &copied, 0.0, 0.0)
}

/// Target for an interactive PDF `/Link` annotation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkTarget {
    /// External URL hyperlink (`/A << /S /URI /URI (...) >>`).
    Uri(String),
    /// Internal 0-based destination page (`/Dest [page_ref /Fit]`).
    Page(u16),
}

/// Adds a standard clickable PDF `/Link` annotation onto `page_idx` inside `pdf_bytes`.
pub fn add_link_annotation_bytes(
    pdf_bytes: &[u8],
    page_idx: u16,
    pdf_rect: (f32, f32, f32, f32),
    target: &LinkTarget,
) -> Result<Vec<u8>> {
    use lopdf::{Dictionary, Object, StringFormat};

    let mut ldoc = lopdf::Document::load_mem(pdf_bytes)
        .context("Failed to parse PDF for adding link annotation")?;
    let pages = ldoc.get_pages();
    let page_num = (page_idx as u32) + 1;
    let page_id = *pages
        .get(&page_num)
        .with_context(|| format!("Page {} not found for link annotation", page_num))?;

    let (l, b, r, t) = pdf_rect;
    let rect = vec![
        Object::Real(l.min(r) as f64),
        Object::Real(b.min(t) as f64),
        Object::Real(l.max(r) as f64),
        Object::Real(b.max(t) as f64),
    ];

    let mut annot = Dictionary::new();
    annot.set("Type", Object::Name(b"Annot".to_vec()));
    annot.set("Subtype", Object::Name(b"Link".to_vec()));
    annot.set("Rect", Object::Array(rect));
    annot.set(
        "Border",
        Object::Array(vec![Object::Integer(0), Object::Integer(0), Object::Integer(0)]),
    );
    annot.set("F", Object::Integer(4)); // PRINT flag

    match target {
        LinkTarget::Uri(url) => {
            let trimmed = url.trim();
            if trimmed.is_empty() {
                anyhow::bail!("Link URL cannot be empty");
            }
            let mut action = Dictionary::new();
            action.set("Type", Object::Name(b"Action".to_vec()));
            action.set("S", Object::Name(b"URI".to_vec()));
            action.set(
                "URI",
                Object::String(trimmed.as_bytes().to_vec(), StringFormat::Literal),
            );
            annot.set("A", Object::Dictionary(action));
        }
        LinkTarget::Page(dest_page_idx) => {
            let dest_num = (*dest_page_idx as u32) + 1;
            let dest_id = *pages.get(&dest_num).with_context(|| {
                format!("Destination page {} out of bounds (1..={})", dest_num, pages.len())
            })?;
            annot.set(
                "Dest",
                Object::Array(vec![
                    Object::Reference(dest_id),
                    Object::Name(b"Fit".to_vec()),
                ]),
            );
        }
    }

    let annot_id = ldoc.add_object(Object::Dictionary(annot));

    // Append annot_id to the page's /Annots array (handling both direct and indirect arrays)
    let annots_ref = ldoc
        .get_object(page_id)
        .ok()
        .and_then(|o| o.as_dict().ok())
        .and_then(|d| d.get(b"Annots").ok())
        .and_then(|a| a.as_reference().ok());

    if let Some(arr_id) = annots_ref {
        if let Ok(Object::Array(arr)) = ldoc.get_object_mut(arr_id) {
            arr.push(Object::Reference(annot_id));
        }
    } else if let Ok(Object::Dictionary(pdict)) = ldoc.get_object_mut(page_id) {
        if let Ok(Object::Array(arr)) = pdict.get_mut(b"Annots") {
            arr.push(Object::Reference(annot_id));
        } else {
            pdict.set("Annots", Object::Array(vec![Object::Reference(annot_id)]));
        }
    }

    let mut out = Vec::with_capacity(pdf_bytes.len() + 512);
    ldoc.save_to(&mut out)
        .context("Failed to serialize PDF with new link annotation")?;
    Ok(out)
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

    #[test]
    fn test_milestone_c_styled_text_copy_paste_align_zorder_and_links() {
        let Ok(engine) = PdfEngine::new() else {
            return;
        };
        let Ok(pdfium) = engine.pdfium() else {
            return;
        };
        let mut doc = pdfium.create_new_pdf().unwrap();
        doc.pages_mut()
            .create_page_at_end(PdfPagePaperSize::a4())
            .unwrap();
        doc.pages_mut()
            .create_page_at_end(PdfPagePaperSize::a4())
            .unwrap();

        let i0 = insert_text_object(&mut doc, 0, "Alpha", 100.0, 600.0, 14.0, (10, 20, 30), "Helvetica (Built-in)").unwrap();
        let i1 = insert_text_object(&mut doc, 0, "Beta", 220.0, 540.0, 14.0, (0, 0, 0), "Helvetica (Built-in)").unwrap();
        assert_eq!(i0, 0);
        assert_eq!(i1, 1);

        let styled_idx = replace_text_object_styled(
            &mut doc,
            0,
            0,
            "Alpha Styled",
            "Times-Roman (Built-in)",
            Some(22.0),
            Some((200, 30, 40)),
        )
        .unwrap();
        let inspected = inspect_text_object(&doc, 0, styled_idx).unwrap();
        assert_eq!(inspected.text, "Alpha Styled");
        assert!((inspected.font_size_pt - 22.0).abs() < 1.5);
        assert_eq!(inspected.color_rgb, (200, 30, 40));

        let copied = copy_page_object(&doc, 0, styled_idx).unwrap();
        let pasted_p2 = paste_page_object(&mut doc, 1, &copied, 12.0, -12.0).unwrap();
        assert_eq!(pasted_p2, 0);
        let p2_text = doc.pages().get(1).unwrap().text().unwrap().all();
        assert!(p2_text.contains("Alpha Styled"));

        let moved = align_page_objects(&mut doc, 0, &[0, 1], AlignKind::Left).unwrap();
        assert!(moved >= 1);
        let entries = index_page_objects(&doc, 0).unwrap();
        assert_eq!(entries.len(), 2);
        assert!(
            (entries[0].bounds.0 - entries[1].bounds.0).abs() < 1.0,
            "Expected aligned left edges, got {} vs {}",
            entries[0].bounds.0,
            entries[1].bounds.0
        );

        let new_top = bring_object_to_front(&mut doc, 0, 0).unwrap();
        assert_eq!(new_top, 1);

        let bytes = doc.save_to_bytes().unwrap();
        let with_uri = add_link_annotation_bytes(
            &bytes,
            0,
            (80.0, 500.0, 200.0, 525.0),
            &LinkTarget::Uri("https://example.com".to_string()),
        )
        .unwrap();
        let with_both = add_link_annotation_bytes(
            &with_uri,
            0,
            (80.0, 460.0, 200.0, 485.0),
            &LinkTarget::Page(1),
        )
        .unwrap();
        let mut reloaded = engine.load_pdf_from_bytes_safe(with_both).unwrap();
        let p0 = reloaded.pages().get(0).unwrap();
        assert_eq!(p0.links().len(), 2, "Expected 2 clickable links on page 0");
        drop(p0);

        let del = delete_page_objects_batch(&mut reloaded, 0, &[0, 1]).unwrap();
        assert_eq!(del, 2);
        assert_eq!(index_page_objects(&reloaded, 0).unwrap().len(), 0);
    }
}
