//! v1.2.1: native PDF optimizer and scan cleanup.
//!
//! Ports the ideas from the earlier `compress_pdfs.py` (Ghostscript) and `clean_scans.py`
//! (levels + sharpen) scripts into Rust, with no external tools:
//! * downsample images to a target DPI and re-encode them as JPEG;
//! * on scanned pages, push off-white paper to pure white and dark ink to black ("levels"),
//!   then apply mild sharpening, keeping ink colour (blue signatures stay blue);
//! * optional gray or 1-bit black-and-white output;
//! * drop orphaned objects and compress remaining streams.
//!
//! The optimizer edits image streams in place with lopdf: page content, stacking order and
//! images shared across pages are untouched, and nothing is left orphaned. Images are
//! processed one at a time (`OptimizeJob::step`), so peak RAM is the parsed document plus
//! one decoded image (about 26 MB for a 300-dpi A4 colour scan), and the UI can run one
//! step per frame instead of freezing.

use crate::engine::PdfEngine;
use crate::optimize_ccitt::{best_bitonal_encoding, find_jbig2_binary, BitonalEncoded};
use crate::optimize_fonts::strip_truetype_hinting_in_doc;
use crate::optimize_mrc::{compute_ged_p95, pearson_corr_f32, try_mrc_convert, MrcResult};
pub use crate::optimize_mrc::ScanOptimizeMode;
use anyhow::{Context, Result};
use pdfium_render::prelude::*;
use std::io::Cursor;
use std::path::{Path, PathBuf};

/// `BlackWhite` is selectable in the Optimize dialog.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorMode {
    /// Keep colour (blue-ink signatures stay blue).
    Color,
    /// 8-bit grayscale JPEG.
    Gray,
    /// 1-bit black and white. Smallest for text scans; signatures become jagged.
    BlackWhite,
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OptimizePreset {
    /// 150 dpi, JPEG quality 60.
    Smaller,
    /// 200 dpi, JPEG quality 70 (default).
    Balanced,
    /// 300 dpi, JPEG quality 80.
    Print,
}

#[derive(Clone, Debug)]
pub struct OptimizeOptions {
    pub target_dpi: f32,
    pub jpeg_quality: u8,
    pub mode: ColorMode,
    /// Apply levels + sharpening to images that cover most of a page (scans).
    pub clean_scans: bool,
    /// Channel values at or above this become pure white (default 200).
    pub white_point: u8,
    /// Channel values at or below this become pure black (default 40).
    pub black_point: u8,
    pub sharpen: bool,
    /// Full-page scan handling: Smart MRC (sharp 300 DPI text + color stamps), Pure B&W, or Off.
    pub scan_mode: ScanOptimizeMode,
    /// Dust/grain despeckle strength for Smart MRC / B&W scans (`0` = Off, `1` = Light, `2` = Med, `3` = Strong).
    pub grain_despeckle: u8,
    /// Gradient Energy Detection (GED): automatically boost JPEG quality to 85 on text/diagram images.
    pub ged_adaptive_jpeg: bool,
    /// Only downsample images whose effective DPI exceeds `target_dpi * downsample_factor` (default `1.4`).
    pub downsample_factor: f32,
    /// Strip TrueType (`FontFile2`) hinting bytecode & unused layout/DSIG tables while preserving all GIDs.
    pub strip_font_hinting: bool,
    /// Skip digitally signed PDFs (`/SigFlags` / `/Sig`) to avoid invalidating signatures.
    pub skip_signed: bool,
    /// Run fast PDFium visual verification (40 DPI MAE / MRC correlation) before accepting output.
    pub verify_pages: bool,
}

impl OptimizeOptions {
    pub fn preset(preset: OptimizePreset) -> Self {
        let (target_dpi, jpeg_quality, scan_mode) = match preset {
            OptimizePreset::Smaller => (150.0, 58, ScanOptimizeMode::AutoMrc),
            OptimizePreset::Balanced => (200.0, 72, ScanOptimizeMode::AutoMrc),
            OptimizePreset::Print => (300.0, 82, ScanOptimizeMode::Off),
        };
        Self {
            target_dpi,
            jpeg_quality,
            mode: ColorMode::Color,
            clean_scans: true,
            white_point: 200,
            black_point: 40,
            sharpen: true,
            scan_mode,
            grain_despeckle: 2,
            ged_adaptive_jpeg: true,
            downsample_factor: 1.4,
            strip_font_hinting: true,
            skip_signed: true,
            verify_pages: true,
        }
    }
}

impl Default for OptimizeOptions {
    fn default() -> Self {
        Self::preset(OptimizePreset::Balanced)
    }
}

/// Result of `PdfEngine::optimize_doc` or `OptimizeJob::finish`.
pub struct OptimizeReport {
    /// Optimized PDF. Empty when `kept_original` is true.
    pub bytes: Vec<u8>,
    pub original_len: usize,
    pub images_seen: usize,
    pub images_rewritten: usize,
    /// Images left untouched (transparency, rotation/flip, already-efficient bilevel, or no gain).
    pub images_skipped: usize,
    /// Duplicate embedded streams merged into a single shared object.
    pub deduped_streams: usize,
    /// Full-page scans converted with Smart MRC or 1-bit CCITT G4 / JBIG2.
    pub mrc_converted: usize,
    /// Embedded TrueType fonts stripped of hinting bytecode / unused tables.
    pub fonts_stripped: usize,
    /// 0-based page indices where MRC was applied (used for verification thresholds).
    pub mrc_pages: Vec<u16>,
    /// Optional human-readable reason when the file was intentionally skipped (e.g. digitally signed).
    pub skipped_reason: Option<String>,
    /// True when the optimized file would not have been smaller; nothing should be written.
    pub kept_original: bool,
}

/// Images below this pixel count (128×128) are left alone in colour mode (tiny icons/bullets).
const MIN_PIXELS_COLOR_MODE: f32 = 16_384.0;
/// An image covering at least this share of the page is treated as a scanned page for levels/sharpen.
const SCAN_AREA_SHARE: f32 = 0.85;
/// An image covering at least 70% of the page area is eligible for Smart MRC scan conversion.
const MRC_AREA_SHARE: f32 = 0.70;
/// Minimum gain (10%) required to re-encode an already-JPEG image that wasn't downsampled.
const JPEG_REENCODE_MIN_GAIN: f64 = 0.90;

struct PageImageStats {
    seen: usize,
    rewritten: usize,
    skipped: usize,
}

enum Replacement {
    Jpeg(Vec<u8>),
    Raw(image::DynamicImage),
}

impl PdfEngine {
    /// Optimizes a copy of `doc` in one go; `doc` itself is not modified.
    /// For large files prefer `OptimizeJob` and call `step()` once per frame.
    /// The app itself only uses `OptimizeJob`; this one-shot form is kept for tests and tools.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn optimize_doc(&self, doc: &PdfDocument, opts: &OptimizeOptions) -> Result<OptimizeReport> {
        let bytes = doc
            .save_to_bytes()
            .context("Failed to serialize document for optimizing")?;
        let mut job = OptimizeJob::new(bytes, opts.clone())?;
        while !job.is_done() {
            job.step();
        }
        job.finish()
    }

    /// Converts text, vector paths, annotations AND images on one page to grayscale.
    ///
    /// v1.2.1 fix: v1.0–1.2 converted images only when they were uncompressed or
    /// Flate-compressed `/DeviceRGB`, so JPEG photos and ICC-profiled images (most colour
    /// pictures) were silently skipped and the button appeared to do nothing.
    pub fn convert_page_to_bw(&self, doc_bytes: &[u8], page_index: u16) -> Result<Vec<u8>> {
        let mut doc = self.load_pdf_from_bytes_safe(doc_bytes.to_vec())?;
        let to_gray = |c: PdfColor| -> PdfColor {
            let y = (0.299 * (c.red() as f32) + 0.587 * (c.green() as f32) + 0.114 * (c.blue() as f32))
                .round()
                .clamp(0.0, 255.0) as u8;
            PdfColor::new(y, y, y, c.alpha())
        };

        {
            let mut page = doc
                .pages_mut()
                .get(page_index)
                .context("Page index out of bounds for BW conversion")?;
            let prev_strategy = page.content_regeneration_strategy();
            page.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
            for i in 0..page.objects().len() {
                if let Ok(mut obj) = page.objects_mut().get(i) {
                    if let Ok(fc) = obj.fill_color() {
                        let _ = obj.set_fill_color(to_gray(fc));
                    }
                    if let Ok(sc) = obj.stroke_color() {
                        let _ = obj.set_stroke_color(to_gray(sc));
                    }
                }
            }
            for a_idx in 0..page.annotations().len() {
                if let Ok(mut annot) = page.annotations_mut().get(a_idx) {
                    if let Ok(fc) = annot.fill_color() {
                        let _ = annot.set_fill_color(to_gray(fc));
                    }
                    if let Ok(sc) = annot.stroke_color() {
                        let _ = annot.set_stroke_color(to_gray(sc));
                    }
                }
            }
            page.regenerate_content()
                .context("Failed to regenerate page after recolouring")?;
            page.set_content_regeneration_strategy(prev_strategy);
        }

        let gray = OptimizeOptions {
            target_dpi: f32::MAX, // never downsample
            jpeg_quality: 85,
            mode: ColorMode::Gray,
            clean_scans: false,
            white_point: 255,
            black_point: 0,
            sharpen: false,
            scan_mode: ScanOptimizeMode::Off,
            grain_despeckle: 0,
            ged_adaptive_jpeg: false,
            downsample_factor: 1.4,
            strip_font_hinting: false,
            skip_signed: false,
            verify_pages: false,
        };
        Self::process_page_images(&mut doc, page_index, &gray, true)?;

        let raw = doc
            .save_to_bytes()
            .context("Failed to serialize PDF after BW conversion")?;
        Self::finish_streams(&raw, false)
    }

    /// Rewrites the images on one page according to `opts`.
    /// `force` processes every image (used by the B/W button), not only those worth shrinking.
    fn process_page_images(
        doc: &mut PdfDocument,
        page_index: u16,
        opts: &OptimizeOptions,
        force: bool,
    ) -> Result<PageImageStats> {
        let mut stats = PageImageStats { seen: 0, rewritten: 0, skipped: 0 };
        // (object index, replacement, original matrix)
        let mut jobs: Vec<(PdfPageObjectIndex, Replacement, PdfMatrix)> = Vec::new();

        // Phase 1: read-only pass. Decode and re-encode one image at a time.
        {
            let page = doc.pages().get(page_index)?;
            let page_area = (page.width().value * page.height().value).max(1.0);
            for i in 0..page.objects().len() {
                let Ok(obj) = page.objects().get(i) else { continue };
                let Some(io) = obj.as_image_object() else { continue };
                stats.seen += 1;
                match Self::plan_image(doc, io, page_area, opts, force) {
                    Ok(Some((replacement, matrix))) => jobs.push((i, replacement, matrix)),
                    _ => stats.skipped += 1,
                }
            }
        }

        if jobs.is_empty() {
            return Ok(stats);
        }

        // Phase 2: build the new image objects, then swap them in at the same z-order index.
        let mut built = Vec::with_capacity(jobs.len());
        for (idx, replacement, matrix) in jobs {
            let new_obj = match replacement {
                Replacement::Jpeg(bytes) => {
                    PdfPageImageObject::new_from_jpeg_reader(doc, Cursor::new(bytes))
                }
                Replacement::Raw(img) => PdfPageImageObject::new(doc, &img),
            };
            match new_obj.and_then(|mut o| o.apply_matrix(matrix).map(|_| o)) {
                Ok(o) => built.push((idx, o)),
                Err(_) => stats.skipped += 1,
            }
        }

        if built.is_empty() {
            return Ok(stats);
        }

        let mut page = doc.pages_mut().get(page_index)?;
        let prev_strategy = page.content_regeneration_strategy();
        page.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);

        // pdfium-render 0.8.37 only exposes insert-at-index behind a PDFium version feature, so
        // to keep the original stacking order we detach every object from the first replaced
        // image onward and re-append them in order, swapping in the new images as we go.
        let first_idx = built[0].0;
        let mut tail = Vec::new();
        while page.objects().len() > first_idx {
            match page.objects_mut().remove_object_at_index(first_idx) {
                Ok(o) => tail.push(o),
                Err(e) => {
                    page.set_content_regeneration_strategy(prev_strategy);
                    return Err(anyhow::anyhow!("Failed to detach page object: {e:?}"));
                }
            }
        }
        let mut replacements = built.into_iter().peekable();
        for (offset, old_obj) in tail.into_iter().enumerate() {
            let orig_idx = first_idx + offset;
            let to_add = if replacements.peek().map(|(i, _)| *i) == Some(orig_idx) {
                let (_, new_obj) = replacements.next().unwrap();
                // Dropping removed objects segfaults with pdfium-render 0.8.37 (see redaction).
                std::mem::forget(old_obj);
                stats.rewritten += 1;
                PdfPageObject::from(new_obj)
            } else {
                old_obj
            };
            if let Err(e) = page.objects_mut().add_object(to_add) {
                page.set_content_regeneration_strategy(prev_strategy);
                return Err(anyhow::anyhow!("Failed to re-attach page object: {e:?}"));
            }
        }
        let regen = page.regenerate_content();
        page.set_content_regeneration_strategy(prev_strategy);
        regen.context("Failed to regenerate page content after rewriting images")?;
        Ok(stats)
    }

    /// Decides what to do with one image. Returns `None` to leave it untouched.
    fn plan_image(
        doc: &PdfDocument,
        io: &PdfPageImageObject,
        page_area: f32,
        opts: &OptimizeOptions,
        force: bool,
    ) -> Result<Option<(Replacement, PdfMatrix)>> {
        let m = io.matrix()?;
        // Rotated, skewed or mirrored placements are skipped: re-rendering them upright and
        // reusing the matrix would change their orientation.
        if m.b().abs() > 1e-3 || m.c().abs() > 1e-3 || m.a() <= 0.0 || m.d() <= 0.0 {
            return Ok(None);
        }
        let (w, h) = (io.width()? as f32, io.height()? as f32);
        if w < 1.0 || h < 1.0 {
            return Ok(None);
        }

        let filters = io.filters();
        let filter_names: Vec<String> = (0..filters.len())
            .filter_map(|k| filters.get(k).ok().map(|f| f.name().to_string()))
            .collect();
        let has = |name: &str| filter_names.iter().any(|f| f == name);
        // Already efficient bilevel encodings; recompressing would only make them bigger.
        if has("JBIG2Decode") || has("CCITTFaxDecode") {
            return Ok(None);
        }

        let (placed_w, placed_h) = (m.a(), m.d());
        let is_scan = placed_w * placed_h >= SCAN_AREA_SHARE * page_area;
        let target_w = (placed_w / 72.0 * opts.target_dpi).min(w);
        let target_h = (placed_h / 72.0 * opts.target_dpi).min(h);
        let ds_factor = opts.downsample_factor.max(1.05);
        let downsample = w > target_w * ds_factor && h > target_h * ds_factor;
        let clean = opts.clean_scans && is_scan;
        let recolor = opts.mode != ColorMode::Color;
        let is_jpeg = has("DCTDecode");
        let small = w * h < MIN_PIXELS_COLOR_MODE;

        if !force {
            if small && !recolor {
                return Ok(None);
            }
            if !(downsample || clean || recolor || !is_jpeg) {
                return Ok(None);
            }
        }

        let (out_w, out_h) = if downsample {
            (target_w.round().max(1.0) as Pixels, target_h.round().max(1.0) as Pixels)
        } else {
            (w as Pixels, h as Pixels)
        };
        // Decoded with filters, /Decode arrays, colour spaces and masks applied by PDFium,
        // scaled by PDFium to the output size.
        let rendered = io
            .get_processed_image_with_size(doc, out_w, out_h)
            .context("PDFium could not decode the image")?
            .to_rgba8();
        // JPEG has no alpha channel: leave transparent images alone.
        if rendered.pixels().any(|p| p[3] < 250) {
            return Ok(None);
        }
        let mut rgb = image::DynamicImage::ImageRgba8(rendered).to_rgb8();

        if clean {
            let lut = levels_lut(opts.black_point, opts.white_point);
            for p in rgb.pixels_mut() {
                p[0] = lut[p[0] as usize];
                p[1] = lut[p[1] as usize];
                p[2] = lut[p[2] as usize];
            }
            if opts.sharpen {
                rgb = image::imageops::unsharpen(&rgb, 0.8, 3);
            }
        }

        let replacement = match opts.mode {
            ColorMode::Color => Replacement::Jpeg(encode_jpeg(
                image::DynamicImage::ImageRgb8(rgb),
                opts.jpeg_quality,
            )?),
            ColorMode::Gray => Replacement::Jpeg(encode_jpeg(
                image::DynamicImage::ImageLuma8(image::DynamicImage::ImageRgb8(rgb).to_luma8()),
                opts.jpeg_quality,
            )?),
            ColorMode::BlackWhite => {
                // Stored raw here; `finish_streams` repacks pure black/white images to 1 bit.
                let mut luma = image::DynamicImage::ImageRgb8(rgb).to_luma8();
                for p in luma.pixels_mut() {
                    p[0] = if p[0] < 128 { 0 } else { 255 };
                }
                Replacement::Raw(image::DynamicImage::ImageLuma8(luma))
            }
        };
        Ok(Some((replacement, m)))
    }

    /// Final lopdf pass: repack pure black/white images to 1 bit (optional), drop orphaned
    /// objects (the replaced originals), and Flate-compress uncompressed streams.
    fn finish_streams(pdf: &[u8], repack_bilevel: bool) -> Result<Vec<u8>> {
        let mut ldoc = lopdf::Document::load_mem(pdf).context("lopdf could not parse the output")?;
        if ldoc.is_encrypted() {
            return Ok(pdf.to_vec());
        }
        drop_opaque_smasks(&mut ldoc);
        if repack_bilevel {
            for obj in ldoc.objects.values_mut() {
                if let lopdf::Object::Stream(stream) = obj {
                    repack_to_one_bit(stream);
                }
            }
        }
        ldoc.prune_objects();
        ldoc.compress();
        let mut out = Vec::with_capacity(pdf.len() / 2);
        ldoc.save_to(&mut out).context("lopdf could not write the output")?;
        Ok(out)
    }

    /// Fast 40 DPI grayscale visual verification comparing `orig_doc` against `opt_bytes`.
    /// Normal pages must satisfy `MAE <= 12.0`; MRC-converted pages must satisfy
    /// Pearson correlation `>= 0.75` (when the original page has non-flat ink variance).
    /// Returns `Ok(true)` if all sampled pages pass, `Ok(false)` if any page degrades.
    pub fn verify_optimized_pdf(
        &self,
        orig_doc: &PdfDocument,
        opt_bytes: &[u8],
        mrc_pages: &[u16],
    ) -> Result<bool> {
        let opt_doc = self.load_pdf_from_bytes_safe(opt_bytes.to_vec())?;
        let n_orig = orig_doc.pages().len();
        let n_opt = opt_doc.pages().len();
        if n_orig != n_opt {
            return Ok(false);
        }
        if n_orig == 0 {
            return Ok(true);
        }

        // Check up to 24 evenly spaced pages (always including every MRC page up to 32).
        let mut pages_to_check: Vec<u16> = if n_orig <= 24 {
            (0..n_orig).collect()
        } else {
            let mut set: std::collections::BTreeSet<u16> = std::collections::BTreeSet::new();
            for i in 0..24u16 {
                let p = ((i as u32 * (n_orig as u32 - 1)) / 23) as u16;
                set.insert(p);
            }
            for &mp in mrc_pages.iter().take(16) {
                if mp < n_orig {
                    set.insert(mp);
                }
            }
            set.into_iter().collect()
        };
        pages_to_check.sort_unstable();

        for page_idx in pages_to_check {
            let Ok(p_orig) = orig_doc.pages().get(page_idx) else { return Ok(false) };
            let Ok(p_opt) = opt_doc.pages().get(page_idx) else { return Ok(false) };

            let w_pt = p_orig.width().value.max(72.0);
            let render_w = ((w_pt / 72.0) * 40.0).round().clamp(48.0, 512.0) as i32;
            let cfg = PdfRenderConfig::new().set_target_width(render_w);
            let Ok(bmp_orig) = p_orig.render_with_config(&cfg) else { return Ok(false) };
            let Ok(bmp_opt) = p_opt.render_with_config(&cfg) else { return Ok(false) };

            let img_orig = bmp_orig.as_image().to_luma8();
            let img_opt = bmp_opt.as_image().to_luma8();
            if img_orig.dimensions() != img_opt.dimensions() {
                return Ok(false);
            }
            let a = img_orig.as_raw();
            let b = img_opt.as_raw();
            if a.is_empty() {
                continue;
            }

            let is_mrc = mrc_pages.contains(&page_idx);
            if is_mrc {
                let af: Vec<f32> = a.iter().map(|&v| v as f32).collect();
                let bf: Vec<f32> = b.iter().map(|&v| v as f32).collect();
                let mean_a = af.iter().sum::<f32>() / af.len() as f32;
                let var_a = af.iter().map(|&v| (v - mean_a) * (v - mean_a)).sum::<f32>() / af.len() as f32;
                if var_a > 4.0 {
                    let corr = pearson_corr_f32(&af, &bf);
                    if corr < 0.75 {
                        return Ok(false);
                    }
                }
            } else {
                let mae: f64 = a
                    .iter()
                    .zip(b.iter())
                    .map(|(&x, &y)| (x as i32 - y as i32).abs() as f64)
                    .sum::<f64>()
                    / (a.len() as f64);
                if mae > 12.0 {
                    return Ok(false);
                }
            }
        }

        Ok(true)
    }
}

/// Detects digitally signed PDFs (`/AcroForm /SigFlags > 0`, `/Type /Sig`, or `/FT /Sig`)
/// so the optimizer never invalidates cryptographic signatures.
pub fn is_pdf_signed(ldoc: &lopdf::Document) -> bool {
    if let Ok(cat) = ldoc.catalog() {
        if let Ok(af_obj) = cat.get(b"AcroForm") {
            let af_dict = match af_obj {
                lopdf::Object::Reference(r) => ldoc.get_dictionary(*r).ok(),
                lopdf::Object::Dictionary(d) => Some(d),
                _ => None,
            };
            if let Some(af) = af_dict {
                if let Ok(flags) = af.get(b"SigFlags").and_then(|v| v.as_i64()) {
                    if flags > 0 {
                        return true;
                    }
                }
            }
        }
    }
    for obj in ldoc.objects.values() {
        let dict = match obj {
            lopdf::Object::Dictionary(d) => Some(d),
            lopdf::Object::Stream(s) => Some(&s.dict),
            _ => None,
        };
        if let Some(d) = dict {
            if d.get(b"Type").and_then(|v| v.as_name()).ok() == Some(b"Sig".as_slice())
                || d.get(b"FT").and_then(|v| v.as_name()).ok() == Some(b"Sig".as_slice())
            {
                return true;
            }
        }
    }
    false
}

/// Incremental optimizer. `new` parses the PDF and plans the work, `step` rewrites one
/// image, `finish` writes the result. Each step takes roughly 0.1-0.5 s for a 300-dpi page.
pub struct OptimizeJob {
    ldoc: lopdf::Document,
    queue: Vec<ImagePlan>,
    next: usize,
    opts: OptimizeOptions,
    original_len: usize,
    rewritten: usize,
    skipped: usize,
    mrc_converted: usize,
    mrc_pages: std::collections::BTreeSet<u16>,
    jbig2_bin: Option<PathBuf>,
    skipped_reason: Option<String>,
}

#[derive(Clone)]
enum ImageColorKind {
    Gray,
    Rgb,
    Cmyk,
    Indexed(Vec<[u8; 3]>),
}

#[derive(Clone)]
struct ImagePlan {
    id: lopdf::ObjectId,
    /// Colour space resolved at planning time (ICC profiles & palettes live in other objects).
    color_kind: Option<ImageColorKind>,
    /// Largest size (in points) at which the image is drawn anywhere in the document.
    placed_w: f32,
    placed_h: f32,
    /// Maximum fraction of a page's area covered by this image (`0.0..=1.0+`).
    max_cover: f32,
    is_scan: bool,
    /// 0-based page indices where this image is drawn.
    page_indices: Vec<u16>,
}

enum RewriteOutcome {
    Unchanged,
    Rewritten,
    MrcBitonal,
    MrcColorWithMask {
        color_jpeg: Vec<u8>,
        cw: u32,
        ch: u32,
        mask: BitonalEncoded,
        mw: u32,
        mh: u32,
    },
}

impl OptimizeJob {
    pub fn new(pdf: Vec<u8>, opts: OptimizeOptions) -> Result<Self> {
        let original_len = pdf.len();
        let mut ldoc =
            lopdf::Document::load_mem(&pdf).context("Could not parse the PDF for optimizing")?;
        drop(pdf);
        if ldoc.is_encrypted() {
            // Try empty user password for owner-restricted PDFs; refuse still-encrypted PDFs so streams aren't corrupted
            let _ = ldoc.decrypt("");
            if ldoc.is_encrypted() {
                anyhow::bail!("Cannot optimize an encrypted PDF — unlock/flatten it first");
            }
            ldoc.trailer.remove(b"Encrypt");
        }
        if opts.skip_signed && is_pdf_signed(&ldoc) {
            return Ok(Self {
                ldoc,
                queue: Vec::new(),
                next: 0,
                opts,
                original_len,
                rewritten: 0,
                skipped: 0,
                mrc_converted: 0,
                mrc_pages: std::collections::BTreeSet::new(),
                jbig2_bin: None,
                skipped_reason: Some("Skipped: digitally signed PDF".to_string()),
            });
        }
        // Strip fully-opaque PDFium SMasks before planning so those images can also optimize in Gray/B&W
        drop_opaque_smasks(&mut ldoc);
        let queue = plan_images(&ldoc);
        let jbig2_bin = find_jbig2_binary();
        Ok(Self {
            ldoc,
            queue,
            next: 0,
            opts,
            original_len,
            rewritten: 0,
            skipped: 0,
            mrc_converted: 0,
            mrc_pages: std::collections::BTreeSet::new(),
            jbig2_bin,
            skipped_reason: None,
        })
    }

    /// Number of images found on pages (including inside Form XObjects).
    #[allow(dead_code)]
    pub fn total(&self) -> usize {
        self.queue.len()
    }

    /// Images processed so far (for a progress display).
    #[allow(dead_code)]
    pub fn processed(&self) -> usize {
        self.next
    }

    pub fn is_done(&self) -> bool {
        self.next >= self.queue.len()
    }

    /// Rewrites the next image. Failures on one image only skip that image.
    pub fn step(&mut self) {
        let Some(plan) = self.queue.get(self.next).cloned() else { return };
        self.next += 1;

        let outcome = match self.ldoc.get_object_mut(plan.id) {
            Ok(lopdf::Object::Stream(stream)) => match plan.color_kind {
                Some(ref kind) => rewrite_image_stream(
                    stream,
                    plan.placed_w,
                    plan.placed_h,
                    plan.max_cover,
                    plan.is_scan,
                    kind,
                    &self.opts,
                    self.jbig2_bin.as_deref(),
                )
                .unwrap_or(RewriteOutcome::Unchanged),
                None => RewriteOutcome::Unchanged,
            },
            _ => RewriteOutcome::Unchanged,
        };

        match outcome {
            RewriteOutcome::Unchanged => {
                self.skipped += 1;
            }
            RewriteOutcome::Rewritten => {
                self.rewritten += 1;
                if (self.opts.clean_scans && plan.is_scan)
                    || self.opts.mode == ColorMode::BlackWhite
                {
                    for &p in &plan.page_indices {
                        self.mrc_pages.insert(p);
                    }
                }
            }
            RewriteOutcome::MrcBitonal => {
                self.rewritten += 1;
                self.mrc_converted += 1;
                for &p in &plan.page_indices {
                    self.mrc_pages.insert(p);
                }
            }
            RewriteOutcome::MrcColorWithMask {
                color_jpeg,
                cw,
                ch,
                mask,
                mw,
                mh,
            } => {
                // Build the 1-bit `/ImageMask true` stream object and link it via `/Mask`.
                let mut mask_dict = lopdf::Dictionary::new();
                mask_dict.set("Type", lopdf::Object::Name(b"XObject".to_vec()));
                mask_dict.set("Subtype", lopdf::Object::Name(b"Image".to_vec()));
                mask_dict.set("Width", mw as i64);
                mask_dict.set("Height", mh as i64);
                mask_dict.set("BitsPerComponent", 1i64);
                mask_dict.set("ImageMask", true);
                mask_dict.set("Filter", lopdf::Object::Name(mask.filter.as_bytes().to_vec()));
                if let Some(dp) = mask.decode_parms {
                    mask_dict.set("DecodeParms", lopdf::Object::Dictionary(dp));
                }
                let mask_stream = lopdf::Stream::new(mask_dict, mask.data).with_compression(false);
                let mask_id = self.ldoc.add_object(lopdf::Object::Stream(mask_stream));

                if let Ok(lopdf::Object::Stream(stream)) = self.ldoc.get_object_mut(plan.id) {
                    let mut new_stream = lopdf::Stream::new(stream.dict.clone(), color_jpeg);
                    for k in [
                        b"Filter".as_slice(),
                        b"DecodeParms",
                        b"Width",
                        b"Height",
                        b"ColorSpace",
                        b"BitsPerComponent",
                        b"Mask",
                        b"SMask",
                    ] {
                        new_stream.dict.remove(k);
                    }
                    new_stream.dict.set("Width", cw as i64);
                    new_stream.dict.set("Height", ch as i64);
                    new_stream.dict.set("ColorSpace", lopdf::Object::Name(b"DeviceRGB".to_vec()));
                    new_stream.dict.set("BitsPerComponent", 8i64);
                    new_stream.dict.set("Filter", lopdf::Object::Name(b"DCTDecode".to_vec()));
                    new_stream.dict.set("Mask", lopdf::Object::Reference(mask_id));
                    *stream = new_stream.with_compression(false);
                    self.rewritten += 1;
                    self.mrc_converted += 1;
                    for &p in &plan.page_indices {
                        self.mrc_pages.insert(p);
                    }
                } else {
                    self.skipped += 1;
                }
            }
        }
    }

    pub fn finish(mut self) -> Result<OptimizeReport> {
        if let Some(reason) = self.skipped_reason.take() {
            return Ok(OptimizeReport {
                bytes: Vec::new(),
                original_len: self.original_len,
                images_seen: 0,
                images_rewritten: 0,
                images_skipped: 0,
                deduped_streams: 0,
                mrc_converted: 0,
                fonts_stripped: 0,
                mrc_pages: Vec::new(),
                skipped_reason: Some(reason),
                kept_original: true,
            });
        }
        let images_seen = self.queue.len();
        drop_opaque_smasks(&mut self.ldoc);
        strip_bloat_metadata_and_thumbs(&mut self.ldoc);
        let fonts_stripped = if self.opts.strip_font_hinting {
            strip_truetype_hinting_in_doc(&mut self.ldoc).fonts_stripped
        } else {
            0
        };
        let deduped_streams = deduplicate_streams(&mut self.ldoc);
        self.ldoc.prune_objects();
        self.ldoc.compress();
        recompress_flate_streams_best(&mut self.ldoc);
        let mut out = Vec::with_capacity(self.original_len / 2);
        self.ldoc
            .save_to(&mut out)
            .context("Could not write the optimized PDF")?;
        let kept_original = out.len() >= self.original_len;
        Ok(OptimizeReport {
            bytes: if kept_original { Vec::new() } else { out },
            original_len: self.original_len,
            images_seen,
            images_rewritten: self.rewritten,
            images_skipped: self.skipped,
            deduped_streams,
            mrc_converted: self.mrc_converted,
            fonts_stripped,
            mrc_pages: self.mrc_pages.into_iter().collect(),
            skipped_reason: None,
            kept_original,
        })
    }
}

fn mul_ctm(v: [f32; 6], ctm: [f32; 6]) -> [f32; 6] {
    [
        v[0] * ctm[0] + v[1] * ctm[2],
        v[0] * ctm[1] + v[1] * ctm[3],
        v[2] * ctm[0] + v[3] * ctm[2],
        v[2] * ctm[1] + v[3] * ctm[3],
        v[4] * ctm[0] + v[5] * ctm[2] + ctm[4],
        v[4] * ctm[1] + v[5] * ctm[3] + ctm[5],
    ]
}

fn extract_xobjects_from_res_dict(
    ldoc: &lopdf::Document,
    res: &lopdf::Dictionary,
) -> std::collections::HashMap<Vec<u8>, lopdf::ObjectId> {
    let mut map = std::collections::HashMap::new();
    let xo = match res.get(b"XObject") {
        Ok(lopdf::Object::Reference(r)) => ldoc.get_dictionary(*r).ok(),
        Ok(lopdf::Object::Dictionary(d)) => Some(d),
        _ => None,
    };
    if let Some(xo) = xo {
        for (name, val) in xo.iter() {
            if let Ok(id) = val.as_reference() {
                map.insert(name.clone(), id);
            }
        }
    }
    map
}

fn walk_content_for_images(
    ldoc: &lopdf::Document,
    content: &[u8],
    xobjects: &std::collections::HashMap<Vec<u8>, lopdf::ObjectId>,
    base_ctm: [f32; 6],
    page_area: f32,
    page_idx: u16,
    plans: &mut std::collections::BTreeMap<lopdf::ObjectId, ImagePlan>,
    visited_forms: &mut std::collections::HashSet<lopdf::ObjectId>,
    depth: usize,
) {
    if depth > 12 || xobjects.is_empty() {
        return;
    }
    let Ok(ops) = lopdf::content::Content::decode(content) else { return };
    let mut ctm = base_ctm;
    let mut stack: Vec<[f32; 6]> = Vec::new();
    for op in ops.operations {
        match op.operator.as_str() {
            "q" => stack.push(ctm),
            "Q" => ctm = stack.pop().unwrap_or(base_ctm),
            "cm" if op.operands.len() == 6 => {
                let mut v = [0.0f32; 6];
                for (i, o) in op.operands.iter().take(6).enumerate() {
                    v[i] = o.as_float().unwrap_or(0.0);
                }
                ctm = mul_ctm(v, ctm);
            }
            "Do" => {
                let Some(name) = op.operands.first().and_then(|o| o.as_name().ok()) else { continue };
                let Some(&id) = xobjects.get(name) else { continue };
                let Ok(stream) = ldoc.get_object(id).and_then(|o| o.as_stream()) else { continue };
                let subtype = stream.dict.get(b"Subtype").and_then(|v| v.as_name()).ok();
                if subtype == Some(b"Image".as_slice()) {
                    let w = (ctm[0] * ctm[0] + ctm[1] * ctm[1]).sqrt();
                    let h = (ctm[2] * ctm[2] + ctm[3] * ctm[3]).sqrt();
                    let cover = (w * h) / page_area;
                    let entry = plans.entry(id).or_insert_with(|| ImagePlan {
                        id,
                        color_kind: resolve_image_color_kind(ldoc, &stream.dict),
                        placed_w: 0.0,
                        placed_h: 0.0,
                        max_cover: 0.0,
                        is_scan: false,
                        page_indices: Vec::new(),
                    });
                    entry.placed_w = entry.placed_w.max(w);
                    entry.placed_h = entry.placed_h.max(h);
                    entry.max_cover = entry.max_cover.max(cover);
                    entry.is_scan |= cover >= SCAN_AREA_SHARE;
                    if !entry.page_indices.contains(&page_idx) {
                        entry.page_indices.push(page_idx);
                    }
                } else if subtype == Some(b"Form".as_slice()) && visited_forms.insert(id) {
                    // Recursively traverse Form XObjects (Word, PowerPoint, Chrome, Canva, LaTeX PDFs!)
                    let form_mat = stream
                        .dict
                        .get(b"Matrix")
                        .and_then(|o| o.as_array())
                        .ok()
                        .filter(|a| a.len() == 6)
                        .map(|a| {
                            [
                                a[0].as_float().unwrap_or(1.0),
                                a[1].as_float().unwrap_or(0.0),
                                a[2].as_float().unwrap_or(0.0),
                                a[3].as_float().unwrap_or(1.0),
                                a[4].as_float().unwrap_or(0.0),
                                a[5].as_float().unwrap_or(0.0),
                            ]
                        })
                        .unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
                    let next_ctm = mul_ctm(form_mat, ctm);
                    let form_res_xobj = match stream.dict.get(b"Resources") {
                        Ok(lopdf::Object::Reference(r)) => ldoc
                            .get_dictionary(*r)
                            .ok()
                            .map(|d| extract_xobjects_from_res_dict(ldoc, d)),
                        Ok(lopdf::Object::Dictionary(d)) => Some(extract_xobjects_from_res_dict(ldoc, d)),
                        _ => None,
                    };
                    let mut child_xobjs = xobjects.clone();
                    if let Some(fm) = form_res_xobj {
                        for (k, v) in fm {
                            child_xobjs.insert(k, v);
                        }
                    }
                    if let Some(form_bytes) = stream_data(stream) {
                        walk_content_for_images(
                            ldoc,
                            &form_bytes,
                            &child_xobjs,
                            next_ctm,
                            page_area,
                            page_idx,
                            plans,
                            visited_forms,
                            depth + 1,
                        );
                    }
                    visited_forms.remove(&id);
                }
            }
            _ => {}
        }
    }
}

/// Finds every image XObject drawn by any page — including inside nested Form XObjects —
/// and records the largest size (in points) it is placed at across the document.
fn plan_images(ldoc: &lopdf::Document) -> Vec<ImagePlan> {
    use std::collections::{BTreeMap, HashSet};
    let mut plans: BTreeMap<lopdf::ObjectId, ImagePlan> = BTreeMap::new();
    for (num, page_id) in ldoc.get_pages() {
        let page_idx = num.saturating_sub(1) as u16;
        let (pw, ph) = page_size(ldoc, page_id);
        let page_area = (pw * ph).max(1.0);
        let xobjects = page_xobjects(ldoc, page_id);
        if xobjects.is_empty() {
            continue;
        }
        let content = ldoc.get_page_content(page_id);
        if content.is_empty() {
            continue;
        }
        let mut visited = HashSet::new();
        walk_content_for_images(
            ldoc,
            &content,
            &xobjects,
            [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            page_area,
            page_idx,
            &mut plans,
            &mut visited,
            0,
        );
    }
    plans.into_values().collect()
}

/// Page width and height in points from the (possibly inherited) /MediaBox; A4 if missing.
fn page_size(ldoc: &lopdf::Document, page_id: lopdf::ObjectId) -> (f32, f32) {
    let mut node = ldoc.get_dictionary(page_id).ok();
    for _ in 0..32 {
        let Some(dict) = node else { break };
        if let Ok(mb) = dict.get(b"MediaBox") {
            let arr = match mb {
                lopdf::Object::Reference(r) => ldoc.get_object(*r).and_then(|o| o.as_array()).ok(),
                lopdf::Object::Array(a) => Some(a),
                _ => None,
            };
            if let Some(a) = arr.filter(|a| a.len() == 4) {
                let v: Vec<f32> = a.iter().map(|o| o.as_float().unwrap_or(0.0)).collect();
                return ((v[2] - v[0]).abs(), (v[3] - v[1]).abs());
            }
        }
        node = dict
            .get(b"Parent")
            .and_then(|p| p.as_reference())
            .ok()
            .and_then(|id| ldoc.get_dictionary(id).ok());
    }
    (595.0, 842.0)
}

/// XObject name -> object id for a page, including resources inherited from parents.
fn page_xobjects(ldoc: &lopdf::Document, page_id: lopdf::ObjectId) -> std::collections::HashMap<Vec<u8>, lopdf::ObjectId> {
    let mut map = std::collections::HashMap::new();
    let Ok((direct, inherited)) = ldoc.get_page_resources(page_id) else { return map };
    let mut dicts: Vec<&lopdf::Dictionary> = Vec::new();
    if let Some(d) = direct {
        dicts.push(d);
    }
    for id in inherited {
        if let Ok(d) = ldoc.get_dictionary(id) {
            dicts.push(d);
        }
    }
    // Earlier (more specific) dictionaries win.
    for res in dicts.into_iter().rev() {
        for (k, v) in extract_xobjects_from_res_dict(ldoc, res) {
            map.insert(k, v);
        }
    }
    map
}

/// Decodes, cleans, resizes and re-encodes one image stream in place.
/// Decodes, cleans, resizes and re-encodes one image stream in place (or returns an MRC
/// color+mask pair so the caller can insert the `/ImageMask true` stream object).
fn rewrite_image_stream(
    stream: &mut lopdf::Stream,
    placed_w: f32,
    placed_h: f32,
    max_cover: f32,
    is_scan: bool,
    color_kind: &ImageColorKind,
    opts: &OptimizeOptions,
    jbig2_bin: Option<&Path>,
) -> Result<RewriteOutcome> {
    let d = &stream.dict;
    let int = |k: &[u8]| d.get(k).and_then(|v| v.as_i64()).ok();
    // Leave stencil masks, explicit masks, genuinely semi-transparent /SMask images
    // (opaque PDFium SMasks are already stripped earlier), Decode arrays, and non-8-bit images
    // untouched so alpha/Matte premultiplication and component counts stay intact.
    let bpc_in = int(b"BitsPerComponent");
    if d.get(b"ImageMask").and_then(|v| v.as_bool()).unwrap_or(false)
        || d.has(b"Mask")
        || d.has(b"SMask")
        || d.has(b"Decode")
        || !matches!(bpc_in, Some(1) | Some(8))
    {
        return Ok(RewriteOutcome::Unchanged);
    }
    let (Some(w), Some(h)) = (int(b"Width"), int(b"Height")) else {
        return Ok(RewriteOutcome::Unchanged);
    };
    if w <= 0 || h <= 0 || placed_w < 1.0 || placed_h < 1.0 {
        return Ok(RewriteOutcome::Unchanged);
    }
    let (w, h) = (w as u32, h as u32);
    let filters: Vec<Vec<u8>> = match d.get(b"Filter") {
        Err(_) => Vec::new(),
        Ok(lopdf::Object::Name(n)) => vec![n.clone()],
        Ok(lopdf::Object::Array(a)) => a
            .iter()
            .filter_map(|o| o.as_name().ok().map(|n| n.to_vec()))
            .collect(),
        _ => return Ok(RewriteOutcome::Unchanged),
    };
    let is_jpeg = filters.len() == 1 && filters[0] == b"DCTDecode";
    let is_flate_or_raw = filters.is_empty() || (filters.len() == 1 && filters[0] == b"FlateDecode");
    if !is_jpeg && !is_flate_or_raw {
        return Ok(RewriteOutcome::Unchanged); // JPX, JBIG2, CCITT, LZW, ...
    }

    // 0. Existing 1-bit Flate/uncompressed grayscale scans: re-encode losslessly via
    // JBIG2 / CCITT Group 4 whenever strictly smaller (zero quality loss).
    if bpc_in == Some(1) {
        if !is_flate_or_raw || !matches!(color_kind, ImageColorKind::Gray) || d.has(b"DecodeParms") {
            return Ok(RewriteOutcome::Unchanged);
        }
        let Some(raw) = stream_data(stream) else {
            return Ok(RewriteOutcome::Unchanged);
        };
        let row_bytes = (w as usize).div_ceil(8);
        let expected = row_bytes.saturating_mul(h as usize);
        if raw.len() != expected || expected == 0 {
            return Ok(RewriteOutcome::Unchanged);
        }
        let mut ink = vec![false; (w as usize) * (h as usize)];
        for y in 0..(h as usize) {
            let src_row = &raw[y * row_bytes..(y + 1) * row_bytes];
            let dst_row = &mut ink[y * (w as usize)..(y + 1) * (w as usize)];
            for (x, slot) in dst_row.iter_mut().enumerate() {
                // PDF DeviceGray 1-bit default Decode [0 1]: 0 = black ink, 1 = white paper
                *slot = (src_row[x / 8] & (0x80 >> (x % 8))) == 0;
            }
        }
        let encoded = best_bitonal_encoding(&ink, w as usize, h as usize, jbig2_bin);
        if encoded.data.len() >= stream.content.len() {
            return Ok(RewriteOutcome::Unchanged);
        }
        let mut st = lopdf::Stream::new(stream.dict.clone(), encoded.data);
        for k in [
            b"Filter".as_slice(),
            b"DecodeParms",
            b"Width",
            b"Height",
            b"ColorSpace",
            b"BitsPerComponent",
        ] {
            st.dict.remove(k);
        }
        st.dict.set("Width", w as i64);
        st.dict.set("Height", h as i64);
        st.dict
            .set("ColorSpace", lopdf::Object::Name(b"DeviceGray".to_vec()));
        st.dict.set("BitsPerComponent", 1i64);
        st.dict.set(
            "Filter",
            lopdf::Object::Name(encoded.filter.as_bytes().to_vec()),
        );
        if let Some(dp) = encoded.decode_parms {
            st.dict.set("DecodeParms", lopdf::Object::Dictionary(dp));
        }
        *stream = st.with_compression(false);
        return Ok(RewriteOutcome::Rewritten);
    }

    // Check DecodeParms for TIFF Predictor 2 (unsupported by lopdf) or DCT /ColorTransform 0.
    // Conservatively skip indirect DecodeParms references rather than bypassing these guards.
    if let Ok(dp) = d.get(b"DecodeParms") {
        let dp_dict = match dp {
            lopdf::Object::Dictionary(dict) => Some(dict),
            lopdf::Object::Array(arr) => match arr.first() {
                Some(lopdf::Object::Dictionary(dict)) => Some(dict),
                Some(lopdf::Object::Reference(_)) => return Ok(RewriteOutcome::Unchanged),
                _ => None,
            },
            lopdf::Object::Reference(_) => return Ok(RewriteOutcome::Unchanged),
            _ => None,
        };
        if let Some(dp_dict) = dp_dict {
            if is_flate_or_raw
                && dp_dict
                    .get(b"Predictor")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(1)
                    == 2
            {
                return Ok(RewriteOutcome::Unchanged);
            }
            if is_jpeg
                && dp_dict
                    .get(b"ColorTransform")
                    .and_then(|v| v.as_i64())
                    .ok()
                    == Some(0)
            {
                return Ok(RewriteOutcome::Unchanged);
            }
        }
    }
    // Avoid CMYK JPEG decoding inversion (zune-jpeg assumes Adobe-inverted CMYK)
    if is_jpeg && matches!(color_kind, ImageColorKind::Cmyk) {
        return Ok(RewriteOutcome::Unchanged);
    }

    let (wf, hf) = (w as f32, h as f32);
    let eff_dpi = (wf / (placed_w / 72.0)).max(hf / (placed_h / 72.0));
    let target_w = (placed_w / 72.0 * opts.target_dpi).min(wf);
    let target_h = (placed_h / 72.0 * opts.target_dpi).min(hf);
    let ds_factor = opts.downsample_factor.max(1.05);
    let downsample = wf > target_w * ds_factor && hf > target_h * ds_factor;
    let clean = opts.clean_scans && is_scan;
    let is_gray = matches!(color_kind, ImageColorKind::Gray);
    let recolor = opts.mode != ColorMode::Color
        && !(opts.mode == ColorMode::Gray && is_gray && is_jpeg && !downsample && !clean);
    let small = wf * hf < MIN_PIXELS_COLOR_MODE;
    if small && !recolor && is_jpeg {
        return Ok(RewriteOutcome::Unchanged);
    }

    // Decode into a DynamicImage.
    let img = if is_jpeg {
        match image::load_from_memory_with_format(&stream.content, image::ImageFormat::Jpeg) {
            Ok(i) => i,
            Err(_) => return Ok(RewriteOutcome::Unchanged),
        }
    } else {
        let Some(raw) = stream_data(stream) else {
            return Ok(RewriteOutcome::Unchanged);
        };
        let px_count = (w as usize).saturating_mul(h as usize);
        match color_kind {
            ImageColorKind::Gray => {
                if raw.len() != px_count {
                    return Ok(RewriteOutcome::Unchanged);
                }
                match image::GrayImage::from_raw(w, h, raw) {
                    Some(g) => image::DynamicImage::ImageLuma8(g),
                    None => return Ok(RewriteOutcome::Unchanged),
                }
            }
            ImageColorKind::Rgb => {
                if raw.len() != px_count.saturating_mul(3) {
                    return Ok(RewriteOutcome::Unchanged);
                }
                match image::RgbImage::from_raw(w, h, raw) {
                    Some(rgb) => image::DynamicImage::ImageRgb8(rgb),
                    None => return Ok(RewriteOutcome::Unchanged),
                }
            }
            ImageColorKind::Cmyk => {
                if raw.len() != px_count.saturating_mul(4) {
                    return Ok(RewriteOutcome::Unchanged);
                }
                let mut rgb_bytes = Vec::with_capacity(px_count * 3);
                for chunk in raw.chunks_exact(4) {
                    let (c, m, y, k) = (
                        chunk[0] as u32,
                        chunk[1] as u32,
                        chunk[2] as u32,
                        chunk[3] as u32,
                    );
                    let inv_k = 255 - k;
                    rgb_bytes.push((((255 - c) * inv_k) / 255) as u8);
                    rgb_bytes.push((((255 - m) * inv_k) / 255) as u8);
                    rgb_bytes.push((((255 - y) * inv_k) / 255) as u8);
                }
                match image::RgbImage::from_raw(w, h, rgb_bytes) {
                    Some(rgb) => image::DynamicImage::ImageRgb8(rgb),
                    None => return Ok(RewriteOutcome::Unchanged),
                }
            }
            ImageColorKind::Indexed(palette) => {
                if raw.len() != px_count || palette.is_empty() {
                    return Ok(RewriteOutcome::Unchanged);
                }
                let mut rgb_bytes = Vec::with_capacity(px_count * 3);
                for &idx in &raw {
                    let c = palette.get(idx as usize).copied().unwrap_or([255, 255, 255]);
                    rgb_bytes.extend_from_slice(&c);
                }
                match image::RgbImage::from_raw(w, h, rgb_bytes) {
                    Some(rgb) => image::DynamicImage::ImageRgb8(rgb),
                    None => return Ok(RewriteOutcome::Unchanged),
                }
            }
        }
    };
    if img.width() != w || img.height() != h {
        return Ok(RewriteOutcome::Unchanged);
    }

    // 1. Smart MRC Scan Mode for full-page scans (>= 70% page coverage, >= 150 DPI).
    // Runs on the full-resolution decoded image so 1-bit text stays razor sharp at 300 DPI.
    let eff_scan_mode = match opts.mode {
        ColorMode::Gray => ScanOptimizeMode::Off,
        ColorMode::BlackWhite if opts.scan_mode != ScanOptimizeMode::Off => {
            ScanOptimizeMode::BlackWhiteOnly
        }
        _ => opts.scan_mode,
    };
    if eff_scan_mode != ScanOptimizeMode::Off && max_cover >= MRC_AREA_SHARE && eff_dpi >= 150.0 {
        let full_rgb = img.to_rgb8();
        if let Some(mrc) = try_mrc_convert(
            &full_rgb,
            eff_dpi,
            !is_gray,
            eff_scan_mode,
            opts.grain_despeckle,
            jbig2_bin,
        ) {
            let old_len = stream.content.len();
            match mrc {
                MrcResult::BitonalOnly { encoded, w: bw, h: bh } => {
                    if encoded.data.len() < old_len {
                        let mut new_stream = lopdf::Stream::new(stream.dict.clone(), encoded.data);
                        for k in [
                            b"Filter".as_slice(),
                            b"DecodeParms",
                            b"Width",
                            b"Height",
                            b"ColorSpace",
                            b"BitsPerComponent",
                        ] {
                            new_stream.dict.remove(k);
                        }
                        new_stream.dict.set("Width", bw as i64);
                        new_stream.dict.set("Height", bh as i64);
                        new_stream
                            .dict
                            .set("ColorSpace", lopdf::Object::Name(b"DeviceGray".to_vec()));
                        new_stream.dict.set("BitsPerComponent", 1i64);
                        new_stream.dict.set(
                            "Filter",
                            lopdf::Object::Name(encoded.filter.as_bytes().to_vec()),
                        );
                        if let Some(dp) = encoded.decode_parms {
                            new_stream.dict.set("DecodeParms", lopdf::Object::Dictionary(dp));
                        }
                        *stream = new_stream.with_compression(false);
                        return Ok(RewriteOutcome::MrcBitonal);
                    }
                }
                MrcResult::ColorWithMask {
                    color_jpeg,
                    cw,
                    ch,
                    mask,
                    mw,
                    mh,
                } => {
                    if color_jpeg.len() + mask.data.len() < old_len {
                        return Ok(RewriteOutcome::MrcColorWithMask {
                            color_jpeg,
                            cw,
                            ch,
                            mask,
                            mw,
                            mh,
                        });
                    }
                }
            }
        }
    }

    // 2. Standard contone / grayscale / 1-bit pipeline with GED adaptive JPEG quality.
    let img = if downsample {
        img.thumbnail_exact(
            target_w.round().max(1.0) as u32,
            target_h.round().max(1.0) as u32,
        )
    } else {
        img
    };
    let mut rgb = img.to_rgb8();
    drop(img);
    // Only apply scan levels whitening when the image actually looks like a paper document
    // scan (neutral bright background + low mid-tone photo share), so full-page photographs
    // never get their highlights clipped to pure white.
    if clean && looks_like_paper_scan(&rgb) {
        let lut = levels_lut(opts.black_point, opts.white_point);
        for p in rgb.pixels_mut() {
            p[0] = lut[p[0] as usize];
            p[1] = lut[p[1] as usize];
            p[2] = lut[p[2] as usize];
        }
        if opts.sharpen {
            rgb = sharpen_rgb(&rgb);
        }
    }
    let (ow, oh) = rgb.dimensions();

    // Gradient Energy Detection (GED): protect crisp text, charts, and diagrams inside
    // raster images by boosting JPEG quality to >= 85 when p95 block gradient >= 12.0.
    let eff_jpeg_q = if opts.ged_adaptive_jpeg && opts.mode != ColorMode::BlackWhite {
        if compute_ged_p95(&rgb) >= 12.0 {
            opts.jpeg_quality.max(85)
        } else {
            opts.jpeg_quality
        }
    } else {
        opts.jpeg_quality
    };

    let new_stream = match opts.mode {
        ColorMode::Color if !is_gray => {
            let data = encode_jpeg(image::DynamicImage::ImageRgb8(rgb), eff_jpeg_q)?;
            let mut st = lopdf::Stream::new(stream.dict.clone(), data);
            for k in [
                b"Filter".as_slice(),
                b"DecodeParms",
                b"Width",
                b"Height",
                b"ColorSpace",
                b"BitsPerComponent",
            ] {
                st.dict.remove(k);
            }
            st.dict.set("Width", ow as i64);
            st.dict.set("Height", oh as i64);
            st.dict
                .set("ColorSpace", lopdf::Object::Name(b"DeviceRGB".to_vec()));
            st.dict.set("BitsPerComponent", 8i64);
            st.dict
                .set("Filter", lopdf::Object::Name(b"DCTDecode".to_vec()));
            st.with_compression(false)
        }
        ColorMode::Color | ColorMode::Gray => {
            let data = encode_jpeg(
                image::DynamicImage::ImageLuma8(image::DynamicImage::ImageRgb8(rgb).to_luma8()),
                eff_jpeg_q,
            )?;
            let mut st = lopdf::Stream::new(stream.dict.clone(), data);
            for k in [
                b"Filter".as_slice(),
                b"DecodeParms",
                b"Width",
                b"Height",
                b"ColorSpace",
                b"BitsPerComponent",
            ] {
                st.dict.remove(k);
            }
            st.dict.set("Width", ow as i64);
            st.dict.set("Height", oh as i64);
            st.dict
                .set("ColorSpace", lopdf::Object::Name(b"DeviceGray".to_vec()));
            st.dict.set("BitsPerComponent", 8i64);
            st.dict
                .set("Filter", lopdf::Object::Name(b"DCTDecode".to_vec()));
            st.with_compression(false)
        }
        ColorMode::BlackWhite => {
            let luma = image::DynamicImage::ImageRgb8(rgb).to_luma8();
            let ink: Vec<bool> = luma.as_raw().iter().map(|&v| v < 128).collect();
            let encoded = best_bitonal_encoding(&ink, ow as usize, oh as usize, jbig2_bin);
            let mut st = lopdf::Stream::new(stream.dict.clone(), encoded.data);
            for k in [
                b"Filter".as_slice(),
                b"DecodeParms",
                b"Width",
                b"Height",
                b"ColorSpace",
                b"BitsPerComponent",
            ] {
                st.dict.remove(k);
            }
            st.dict.set("Width", ow as i64);
            st.dict.set("Height", oh as i64);
            st.dict
                .set("ColorSpace", lopdf::Object::Name(b"DeviceGray".to_vec()));
            st.dict.set("BitsPerComponent", 1i64);
            st.dict.set(
                "Filter",
                lopdf::Object::Name(encoded.filter.as_bytes().to_vec()),
            );
            if let Some(dp) = encoded.decode_parms {
                st.dict.set("DecodeParms", lopdf::Object::Dictionary(dp));
            }
            st.with_compression(false)
        }
    };

    // Keep the original if the new encoding is not smaller (and require >= 10% gain
    // before spending a re-compression generation on an already-JPEG non-resized image).
    let max_allowed = if is_jpeg && !downsample && !clean && !recolor {
        (stream.content.len() as f64 * JPEG_REENCODE_MIN_GAIN) as usize
    } else {
        stream.content.len()
    };
    if new_stream.content.len() >= max_allowed {
        return Ok(RewriteOutcome::Unchanged);
    }
    *stream = new_stream;
    Ok(RewriteOutcome::Rewritten)
}

/// Resolves DeviceGray/RGB/CMYK, CalGray/RGB, ICCBased (1/3/4), and Indexed RGB palettes.
fn resolve_image_color_kind(ldoc: &lopdf::Document, d: &lopdf::Dictionary) -> Option<ImageColorKind> {
    let cs = match d.get(b"ColorSpace").ok()? {
        lopdf::Object::Reference(r) => ldoc.get_object(*r).ok()?,
        other => other,
    };
    match cs {
        lopdf::Object::Name(n) => match n.as_slice() {
            b"DeviceGray" | b"CalGray" => Some(ImageColorKind::Gray),
            b"DeviceRGB" | b"CalRGB" => Some(ImageColorKind::Rgb),
            b"DeviceCMYK" => Some(ImageColorKind::Cmyk),
            _ => None,
        },
        lopdf::Object::Array(a) => match a.first()?.as_name().ok()? {
            b"CalGray" => Some(ImageColorKind::Gray),
            b"CalRGB" => Some(ImageColorKind::Rgb),
            b"ICCBased" => {
                let profile = match a.get(1)? {
                    lopdf::Object::Reference(r) => ldoc.get_object(*r).ok()?.as_stream().ok()?,
                    lopdf::Object::Stream(st) => st,
                    _ => return None,
                };
                match profile.dict.get(b"N").and_then(|v| v.as_i64()).ok()? {
                    1 => Some(ImageColorKind::Gray),
                    3 => Some(ImageColorKind::Rgb),
                    4 => Some(ImageColorKind::Cmyk),
                    _ => None,
                }
            }
            b"Indexed" if a.len() >= 4 => {
                // Support Indexed over RGB or ICCBased(3)
                let base_ok = match a.get(1)? {
                    lopdf::Object::Name(n) => n == b"DeviceRGB" || n == b"CalRGB",
                    lopdf::Object::Reference(r) => ldoc
                        .get_object(*r)
                        .ok()
                        .and_then(|o| o.as_array().ok())
                        .and_then(|arr| arr.get(1))
                        .and_then(|p| match p {
                            lopdf::Object::Reference(pr) => ldoc.get_object(*pr).ok()?.as_stream().ok(),
                            lopdf::Object::Stream(st) => Some(st),
                            _ => None,
                        })
                        .and_then(|st| st.dict.get(b"N").and_then(|v| v.as_i64()).ok())
                        == Some(3),
                    lopdf::Object::Array(arr) => {
                        arr.first().and_then(|x| x.as_name().ok()) == Some(b"CalRGB".as_slice())
                            || (arr.first().and_then(|x| x.as_name().ok()) == Some(b"ICCBased".as_slice())
                                && arr.get(1).and_then(|p| match p {
                                    lopdf::Object::Reference(pr) => ldoc.get_object(*pr).ok()?.as_stream().ok(),
                                    lopdf::Object::Stream(st) => Some(st),
                                    _ => None,
                                }).and_then(|st| st.dict.get(b"N").and_then(|v| v.as_i64()).ok()) == Some(3))
                    }
                    _ => false,
                };
                if !base_ok {
                    return None;
                }
                let lookup_bytes: Vec<u8> = match a.get(3)? {
                    lopdf::Object::String(bytes, _) => bytes.clone(),
                    lopdf::Object::Reference(r) => match ldoc.get_object(*r).ok()? {
                        lopdf::Object::String(bytes, _) => bytes.clone(),
                        lopdf::Object::Stream(st) => stream_data(st)?,
                        _ => return None,
                    },
                    lopdf::Object::Stream(st) => stream_data(st)?,
                    _ => return None,
                };
                let palette: Vec<[u8; 3]> = lookup_bytes
                    .chunks_exact(3)
                    .map(|c| [c[0], c[1], c[2]])
                    .collect();
                if palette.is_empty() {
                    None
                } else {
                    Some(ImageColorKind::Indexed(palette))
                }
            }
            _ => None,
        },
        _ => None,
    }
}

/// Strips page `/Thumb` preview images and bloated XMP `/Metadata` streams from catalog and pages.
fn strip_bloat_metadata_and_thumbs(ldoc: &mut lopdf::Document) {
    let page_ids: Vec<lopdf::ObjectId> = ldoc.get_pages().into_values().collect();
    for pid in page_ids {
        if let Ok(dict) = ldoc.get_dictionary_mut(pid) {
            dict.remove(b"Thumb");
            dict.remove(b"Metadata");
        }
    }
    if let Ok(cat) = ldoc.catalog_mut() {
        cat.remove(b"Metadata");
        cat.remove(b"PieceInfo");
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn replace_object_refs(obj: &mut lopdf::Object, remap: &std::collections::HashMap<lopdf::ObjectId, lopdf::ObjectId>) {
    match obj {
        lopdf::Object::Reference(id) => {
            if let Some(&canon) = remap.get(id) {
                *id = canon;
            }
        }
        lopdf::Object::Array(arr) => {
            for item in arr {
                replace_object_refs(item, remap);
            }
        }
        lopdf::Object::Dictionary(dict) => {
            for (_, val) in dict.iter_mut() {
                replace_object_refs(val, remap);
            }
        }
        lopdf::Object::Stream(st) => {
            for (_, val) in st.dict.iter_mut() {
                replace_object_refs(val, remap);
            }
        }
        _ => {}
    }
}

/// Deduplicates identical streams (common in merged PDFs and multi-page exports with repeated logos/fonts).
fn deduplicate_streams(ldoc: &mut lopdf::Document) -> usize {
    use std::collections::HashMap;
    // Key: (len, hash, subtype_name, width, height, bpc, filter_name)
    type BucketKey = (usize, u64, Vec<u8>, i64, i64, i64, Vec<u8>);
    let mut buckets: HashMap<BucketKey, Vec<lopdf::ObjectId>> = HashMap::new();
    let mut remap: HashMap<lopdf::ObjectId, lopdf::ObjectId> = HashMap::new();

    let mut ids: Vec<lopdf::ObjectId> = ldoc.objects.keys().copied().collect();
    ids.sort();

    for id in ids {
        let Some(lopdf::Object::Stream(st)) = ldoc.objects.get(&id) else { continue };
        if st.content.len() < 256 {
            continue;
        }
        let ty = st.dict.get(b"Type").and_then(|v| v.as_name()).ok();
        if matches!(ty, Some(b"XRef") | Some(b"ObjStm") | Some(b"Page") | Some(b"Pages") | Some(b"Catalog")) {
            continue;
        }
        let subtype = st.dict.get(b"Subtype").and_then(|v| v.as_name()).unwrap_or(b"").to_vec();
        let w = st.dict.get(b"Width").and_then(|v| v.as_i64()).unwrap_or(0);
        let h = st.dict.get(b"Height").and_then(|v| v.as_i64()).unwrap_or(0);
        let bpc = st.dict.get(b"BitsPerComponent").and_then(|v| v.as_i64()).unwrap_or(0);
        let filter = match st.dict.get(b"Filter") {
            Ok(lopdf::Object::Name(n)) => n.clone(),
            _ => Vec::new(),
        };
        let key = (st.content.len(), fnv1a_64(&st.content), subtype, w, h, bpc, filter);
        let bucket = buckets.entry(key).or_default();
        let mut matched: Option<lopdf::ObjectId> = None;
        for &cand_id in bucket.iter() {
            if let Some(lopdf::Object::Stream(cand)) = ldoc.objects.get(&cand_id) {
                if cand.content == st.content && cand.dict == st.dict {
                    matched = Some(cand_id);
                    break;
                }
            }
        }
        if let Some(canon) = matched {
            remap.insert(id, canon);
        } else {
            bucket.push(id);
        }
    }

    if remap.is_empty() {
        return 0;
    }
    let count = remap.len();
    for obj in ldoc.objects.values_mut() {
        replace_object_refs(obj, &remap);
    }
    for (_, val) in ldoc.trailer.iter_mut() {
        replace_object_refs(val, &remap);
    }
    for dup_id in remap.keys() {
        ldoc.objects.remove(dup_id);
    }
    count
}

/// Re-compresses single-filter FlateDecode streams using `flate2::Compression::best()` (level 9),
/// keeping the new bytes only when strictly smaller. Uses strict `flate2::read::ZlibDecoder`
/// directly (never `lopdf`'s error-swallowing `decompressed_content`) so damaged or non-standard
/// streams are never overwritten with empty data.
fn recompress_flate_streams_best(ldoc: &mut lopdf::Document) {
    use flate2::read::ZlibDecoder;
    use flate2::write::ZlibEncoder;
    use flate2::Compression;
    use std::io::{Read, Write};

    if ldoc.is_encrypted() {
        return;
    }

    for obj in ldoc.objects.values_mut() {
        let lopdf::Object::Stream(st) = obj else { continue };
        let is_single_flate = match st.dict.get(b"Filter") {
            Ok(lopdf::Object::Name(n)) => n == b"FlateDecode",
            _ => false,
        };
        if !is_single_flate || st.dict.has(b"DecodeParms") || st.content.len() < 128 {
            continue;
        }
        let mut raw = Vec::new();
        let mut dec = ZlibDecoder::new(st.content.as_slice());
        if dec.read_to_end(&mut raw).is_err() || raw.is_empty() {
            continue;
        }
        let mut enc = ZlibEncoder::new(Vec::with_capacity(st.content.len()), Compression::best());
        if enc.write_all(&raw).is_err() {
            continue;
        }
        if let Ok(better) = enc.finish() {
            if !better.is_empty() && better.len() < st.content.len() {
                st.content = better;
                st.dict.set("Length", st.content.len() as i64);
            }
        }
    }
}

/// Mild integer sharpen: out = (9*centre - up - down - left - right) / 5, i.e. the kernel
/// [0 -0.2 0; -0.2 1.8 -0.2; 0 -0.2 0]. About 20x faster than `imageops::filter3x3`.
fn sharpen_rgb(src: &image::RgbImage) -> image::RgbImage {
    let (w, h) = src.dimensions();
    let mut out = src.clone();
    if w < 3 || h < 3 {
        return out;
    }
    let stride = w as usize * 3;
    let s = src.as_raw();
    let o: &mut [u8] = &mut out;
    for y in 1..(h as usize - 1) {
        let row = y * stride;
        for i in (row + 3)..(row + stride - 3) {
            let v = 9 * s[i] as i32 - s[i - 3] as i32 - s[i + 3] as i32 - s[i - stride] as i32
                - s[i + stride] as i32;
            o[i] = (v / 5).clamp(0, 255) as u8;
        }
    }
    out
}

/// Lookup table for a levels adjustment: `<= black` -> 0, `>= white` -> 255, linear between.
fn levels_lut(black: u8, white: u8) -> [u8; 256] {
    let (b, w) = (black as f32, (white.max(black.saturating_add(1))) as f32);
    let mut lut = [0u8; 256];
    for (v, slot) in lut.iter_mut().enumerate() {
        *slot = (((v as f32) - b) * 255.0 / (w - b)).round().clamp(0.0, 255.0) as u8;
    }
    lut
}

/// Returns `true` when `rgb` looks like a scanned paper document (mostly neutral bright
/// paper background with low continuous mid-tone share), and `false` for full-page
/// photographs/brochures so `Clean Scans` never blows out photo highlights.
fn looks_like_paper_scan(rgb: &image::RgbImage) -> bool {
    let raw = rgb.as_raw();
    let n_px = raw.len() / 3;
    if n_px < 64 {
        return false;
    }
    let step = (n_px / 16_384).max(1);
    let mut sampled = 0usize;
    let mut paper_like = 0usize;
    let mut midtone = 0usize;
    for i in (0..n_px).step_by(step) {
        let p = i * 3;
        let (r, g, b) = (raw[p], raw[p + 1], raw[p + 2]);
        let lum = ((77u32 * r as u32 + 150u32 * g as u32 + 29u32 * b as u32) >> 8) as u8;
        let chroma = r.max(g).max(b) - r.min(g).min(b);
        sampled += 1;
        if lum >= 175 && chroma <= 35 {
            paper_like += 1;
        } else if (55..=174).contains(&lum) {
            midtone += 1;
        }
    }
    if sampled == 0 {
        return false;
    }
    let paper_share = paper_like as f32 / sampled as f32;
    let mid_share = midtone as f32 / sampled as f32;
    paper_share >= 0.50 && mid_share < 0.35
}

fn encode_jpeg(img: image::DynamicImage, quality: u8) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100))
        .encode_image(&img)
        .context("JPEG encoding failed")?;
    Ok(out)
}

/// Decompresses a stream's data. lopdf 0.34's `decompressed_content()` refuses every
/// `/Subtype /Image` stream (returns `Error::Type`), which is also why the v1.0 B/W image
/// conversion never ran, so the check is bypassed on a copy of the dictionary.
fn stream_data(stream: &lopdf::Stream) -> Option<Vec<u8>> {
    if !stream.dict.has(b"Filter") {
        return Some(stream.content.clone());
    }
    let mut dict = stream.dict.clone();
    dict.remove(b"Subtype");
    let probe = lopdf::Stream::new(dict, stream.content.clone());
    probe.decompressed_content().ok()
}

/// PDFium attaches an `/SMask` to every image it creates from a bitmap, even when the bitmap
/// is fully opaque. Removing masks whose every value is 255 is lossless and lets those
/// images be repacked and stored without a second stream. Only inspects objects actually
/// referenced by an `/SMask` key (never decompresses unrelated grayscale page scans).
fn drop_opaque_smasks(ldoc: &mut lopdf::Document) {
    let mut smask_targets = std::collections::HashSet::new();
    for obj in ldoc.objects.values() {
        if let lopdf::Object::Stream(s) = obj {
            if let Ok(target_id) = s.dict.get(b"SMask").and_then(|v| v.as_reference()) {
                smask_targets.insert(target_id);
            }
        }
    }
    if smask_targets.is_empty() {
        return;
    }

    let mut opaque = std::collections::HashSet::new();
    for id in smask_targets {
        let Some(lopdf::Object::Stream(s)) = ldoc.objects.get(&id) else { continue };
        let gray8 = s.dict.get(b"ColorSpace").and_then(|c| c.as_name()).ok() == Some(b"DeviceGray".as_slice())
            && s.dict.get(b"BitsPerComponent").and_then(|b| b.as_i64()).ok() == Some(8)
            && s.dict.get(b"Subtype").and_then(|v| v.as_name()).ok() == Some(b"Image".as_slice());
        if !gray8 || s.dict.has(b"Decode") {
            continue;
        }
        let Some(data) = stream_data(s) else { continue };
        if !data.is_empty() && data.iter().all(|&v| v == 255) {
            opaque.insert(id);
        }
    }
    if opaque.is_empty() {
        return;
    }
    for obj in ldoc.objects.values_mut() {
        if let lopdf::Object::Stream(s) = obj {
            let target = s.dict.get(b"SMask").and_then(|v| v.as_reference()).ok();
            if target.is_some_and(|r| opaque.contains(&r)) {
                s.dict.remove(b"SMask");
            }
        }
    }
}

/// If `stream` is an 8-bit Gray or RGB image whose pixels are all pure black or pure white,
/// rewrite it as a 1-bit DeviceGray image. Lossless; leaves anything else untouched.
fn repack_to_one_bit(stream: &mut lopdf::Stream) {
    let d = &stream.dict;
    let is_image = d
        .get(b"Subtype")
        .and_then(|s| s.as_name())
        .map(|n| n == b"Image")
        .unwrap_or(false);
    if !is_image || d.has(b"SMask") || d.has(b"Mask") || d.has(b"Decode") {
        return;
    }
    let channels = match d.get(b"ColorSpace").and_then(|c| c.as_name()) {
        Ok(b"DeviceGray") => 1usize,
        Ok(b"DeviceRGB") => 3usize,
        _ => return,
    };
    if d.get(b"BitsPerComponent").and_then(|b| b.as_i64()).unwrap_or(0) != 8 {
        return;
    }
    let (Ok(width), Ok(height)) = (
        d.get(b"Width").and_then(|v| v.as_i64()),
        d.get(b"Height").and_then(|v| v.as_i64()),
    ) else {
        return;
    };
    if width <= 0 || height <= 0 {
        return;
    }
    let (width, height) = (width as usize, height as usize);
    let Some(expected_len) = width.checked_mul(height).and_then(|p| p.checked_mul(channels)) else {
        return;
    };
    let row_bytes = width.div_ceil(8);
    let Some(packed_len) = row_bytes.checked_mul(height) else {
        return;
    };
    if expected_len == 0 || expected_len > 128 * 1024 * 1024 || packed_len > 32 * 1024 * 1024 {
        return;
    }
    let filter_ok = match d.get(b"Filter") {
        Err(_) => true,
        Ok(lopdf::Object::Name(n)) => n == b"FlateDecode",
        Ok(lopdf::Object::Array(a)) => {
            a.len() == 1 && matches!(&a[0], lopdf::Object::Name(n) if n == b"FlateDecode")
        }
        _ => false,
    };
    if !filter_ok {
        return;
    }
    let Some(data) = stream_data(stream) else { return };
    if data.len() != expected_len {
        return;
    }
    let mut packed = vec![0u8; packed_len];
    for y in 0..height {
        for x in 0..width {
            let px = &data[(y * width + x) * channels..(y * width + x + 1) * channels];
            let v = px[0];
            if (v != 0 && v != 255) || px.iter().any(|&c| c != v) {
                return; // not a pure bilevel image
            }
            if v == 255 {
                packed[y * row_bytes + x / 8] |= 0x80 >> (x % 8);
            }
        }
    }
    stream.dict.remove(b"Filter");
    stream.dict.remove(b"DecodeParms");
    stream.dict.set("ColorSpace", lopdf::Object::Name(b"DeviceGray".to_vec()));
    stream.dict.set("BitsPerComponent", 1);
    stream.set_plain_content(packed);
    let _ = stream.compress();
}

/// One row written to `optimize_report.csv` during a Batch Optimize Folder run.
#[derive(Clone, Debug)]
pub struct BatchOptimizeRow {
    pub rel_path: String,
    pub status: String,
    pub original_bytes: u64,
    pub output_bytes: u64,
    pub mrc_pages: usize,
    pub fonts_stripped: usize,
}

struct ActiveBatchFile {
    rel_path: String,
    src_path: PathBuf,
    dst_path: PathBuf,
    orig_bytes: Vec<u8>,
    job: OptimizeJob,
}

/// Incremental folder batch optimizer. Steps one image per frame via `step_one()` so the
/// UI stays responsive and `Esc` cancels cleanly between steps.
pub struct BatchOptimizeRunner {
    pub output_dir: PathBuf,
    pub opts: OptimizeOptions,
    pub skip_existing: bool,
    pub write_csv: bool,
    queue: Vec<(String, PathBuf, PathBuf, bool)>, // (rel_path, src, dst, is_pdf)
    next_idx: usize,
    active: Option<ActiveBatchFile>,
    pub rows: Vec<BatchOptimizeRow>,
    pub optimized_count: usize,
    pub kept_original_count: usize,
    pub copied_other_count: usize,
    pub skipped_count: usize,
    pub failed_count: usize,
    pub total_orig_bytes: u64,
    pub total_out_bytes: u64,
    pub current_file: String,
    csv_written: bool,
}

impl BatchOptimizeRunner {
    pub fn new(
        input_dir: PathBuf,
        output_dir: PathBuf,
        opts: OptimizeOptions,
        skip_existing: bool,
        write_csv: bool,
    ) -> Result<Self> {
        if !input_dir.is_dir() {
            anyhow::bail!("Input folder does not exist: {}", input_dir.display());
        }
        std::fs::create_dir_all(&output_dir)
            .with_context(|| format!("Could not create output folder: {}", output_dir.display()))?;
        let canon_in = std::fs::canonicalize(&input_dir).unwrap_or_else(|_| input_dir.clone());
        let canon_out = std::fs::canonicalize(&output_dir).unwrap_or_else(|_| output_dir.clone());
        if canon_in == canon_out {
            anyhow::bail!("Output folder must be different from Input folder so originals stay safe");
        }

        let mut queue = Vec::new();
        collect_batch_files(&canon_in, &canon_in, &canon_out, &mut queue)?;
        queue.sort_by(|a, b| a.0.cmp(&b.0));

        Ok(Self {
            output_dir: canon_out,
            opts,
            skip_existing,
            write_csv,
            queue,
            next_idx: 0,
            active: None,
            rows: Vec::new(),
            optimized_count: 0,
            kept_original_count: 0,
            copied_other_count: 0,
            skipped_count: 0,
            failed_count: 0,
            total_orig_bytes: 0,
            total_out_bytes: 0,
            current_file: String::new(),
            csv_written: false,
        })
    }

    pub fn total_files(&self) -> usize {
        self.queue.len()
    }

    pub fn completed_files(&self) -> usize {
        if self.active.is_some() {
            self.next_idx.saturating_sub(1)
        } else {
            self.next_idx
        }
    }

    pub fn is_done(&self) -> bool {
        self.active.is_none() && self.next_idx >= self.queue.len()
    }

    /// Advances the batch run by one image step (or processes one non-PDF / skipped file).
    pub fn step_one(&mut self, engine: Option<&PdfEngine>) {
        // 1. If a PDF OptimizeJob is active, step it or finalize it.
        if let Some(mut act) = self.active.take() {
            if !act.job.is_done() {
                act.job.step();
                self.active = Some(act);
                return;
            }
            // Finalize this PDF
            let orig_len = act.orig_bytes.len() as u64;
            self.total_orig_bytes += orig_len;
            if let Some(parent) = act.dst_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            match act.job.finish() {
                Ok(mut rep) => {
                    // Optional PDFium 40 DPI visual verification before accepting output
                    let mut verify_failed = false;
                    if !rep.kept_original && !rep.bytes.is_empty() && self.opts.verify_pages {
                        if let Some(eng) = engine {
                            if let Ok(orig_doc) = eng.load_pdf_from_bytes_safe(act.orig_bytes.clone()) {
                                if matches!(eng.verify_optimized_pdf(&orig_doc, &rep.bytes, &rep.mrc_pages), Ok(false)) {
                                    verify_failed = true;
                                    rep.kept_original = true;
                                    rep.bytes.clear();
                                    rep.skipped_reason = Some("Reverted: visual verification".to_string());
                                }
                            }
                        }
                    }

                    let (out_bytes_ref, status, out_len) = if !rep.kept_original && !rep.bytes.is_empty() {
                        self.optimized_count += 1;
                        (rep.bytes.as_slice(), "optimized".to_string(), rep.bytes.len() as u64)
                    } else if let Some(reason) = rep.skipped_reason.clone() {
                        if verify_failed {
                            self.kept_original_count += 1;
                        } else {
                            self.skipped_count += 1;
                        }
                        (act.orig_bytes.as_slice(), reason, orig_len)
                    } else {
                        self.kept_original_count += 1;
                        (act.orig_bytes.as_slice(), "kept_original".to_string(), orig_len)
                    };

                    if std::fs::write(&act.dst_path, out_bytes_ref).is_ok() {
                        self.total_out_bytes += out_len;
                        self.rows.push(BatchOptimizeRow {
                            rel_path: act.rel_path,
                            status,
                            original_bytes: orig_len,
                            output_bytes: out_len,
                            mrc_pages: rep.mrc_converted,
                            fonts_stripped: rep.fonts_stripped,
                        });
                    } else {
                        self.failed_count += 1;
                        self.total_out_bytes += orig_len;
                        self.rows.push(BatchOptimizeRow {
                            rel_path: act.rel_path,
                            status: "write_error".to_string(),
                            original_bytes: orig_len,
                            output_bytes: 0,
                            mrc_pages: 0,
                            fonts_stripped: 0,
                        });
                    }
                }
                Err(_) => {
                    // On error, copy original safely so the output folder stays complete.
                    let _ = std::fs::copy(&act.src_path, &act.dst_path);
                    self.failed_count += 1;
                    self.total_out_bytes += orig_len;
                    self.rows.push(BatchOptimizeRow {
                        rel_path: act.rel_path,
                        status: "copied_on_error".to_string(),
                        original_bytes: orig_len,
                        output_bytes: orig_len,
                        mrc_pages: 0,
                        fonts_stripped: 0,
                    });
                }
            }
            if self.is_done() {
                self.finalize_csv();
            }
            return;
        }

        // 2. Otherwise pull the next queued file.
        let Some((rel_path, src_path, dst_path, is_pdf)) = self.queue.get(self.next_idx).cloned() else {
            self.finalize_csv();
            return;
        };
        self.next_idx += 1;
        self.current_file = rel_path.clone();

        if self.skip_existing && dst_path.exists() {
            self.skipped_count += 1;
            let sz = std::fs::metadata(&src_path).map(|m| m.len()).unwrap_or(0);
            self.rows.push(BatchOptimizeRow {
                rel_path,
                status: "skipped_existing".to_string(),
                original_bytes: sz,
                output_bytes: std::fs::metadata(&dst_path).map(|m| m.len()).unwrap_or(sz),
                mrc_pages: 0,
                fonts_stripped: 0,
            });
            if self.is_done() {
                self.finalize_csv();
            }
            return;
        }

        if let Some(parent) = dst_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }

        if !is_pdf {
            let sz = std::fs::metadata(&src_path).map(|m| m.len()).unwrap_or(0);
            if std::fs::copy(&src_path, &dst_path).is_ok() {
                self.copied_other_count += 1;
                self.total_orig_bytes += sz;
                self.total_out_bytes += sz;
                self.rows.push(BatchOptimizeRow {
                    rel_path,
                    status: "copied_non_pdf".to_string(),
                    original_bytes: sz,
                    output_bytes: sz,
                    mrc_pages: 0,
                    fonts_stripped: 0,
                });
            } else {
                self.failed_count += 1;
                self.rows.push(BatchOptimizeRow {
                    rel_path,
                    status: "copy_error".to_string(),
                    original_bytes: sz,
                    output_bytes: 0,
                    mrc_pages: 0,
                    fonts_stripped: 0,
                });
            }
            if self.is_done() {
                self.finalize_csv();
            }
            return;
        }

        match std::fs::read(&src_path) {
            Ok(orig_bytes) => match OptimizeJob::new(orig_bytes.clone(), self.opts.clone()) {
                Ok(job) => {
                    self.active = Some(ActiveBatchFile {
                        rel_path,
                        src_path,
                        dst_path,
                        orig_bytes,
                        job,
                    });
                }
                Err(_) => {
                    let sz = orig_bytes.len() as u64;
                    let _ = std::fs::write(&dst_path, &orig_bytes);
                    self.skipped_count += 1;
                    self.total_orig_bytes += sz;
                    self.total_out_bytes += sz;
                    self.rows.push(BatchOptimizeRow {
                        rel_path,
                        status: "copied_unreadable_or_encrypted".to_string(),
                        original_bytes: sz,
                        output_bytes: sz,
                        mrc_pages: 0,
                        fonts_stripped: 0,
                    });
                    if self.is_done() {
                        self.finalize_csv();
                    }
                }
            },
            Err(_) => {
                self.failed_count += 1;
                self.rows.push(BatchOptimizeRow {
                    rel_path,
                    status: "read_error".to_string(),
                    original_bytes: 0,
                    output_bytes: 0,
                    mrc_pages: 0,
                    fonts_stripped: 0,
                });
                if self.is_done() {
                    self.finalize_csv();
                }
            }
        }
    }

    fn finalize_csv(&mut self) {
        if self.csv_written || !self.write_csv {
            return;
        }
        self.csv_written = true;
        let csv_path = self.output_dir.join("optimize_report.csv");
        let mut out = String::from("file,status,original_bytes,output_bytes,saved_pct,mrc_pages,fonts_stripped\n");
        for r in &self.rows {
            let saved_pct = if r.original_bytes > 0 && r.output_bytes <= r.original_bytes {
                (1.0 - (r.output_bytes as f64 / r.original_bytes as f64)) * 100.0
            } else {
                0.0
            };
            let esc = |s: &str| {
                if s.contains(',') || s.contains('"') || s.contains('\n') {
                    format!("\"{}\"", s.replace('"', "\"\""))
                } else {
                    s.to_string()
                }
            };
            out.push_str(&format!(
                "{},{},{},{},{:.1},{},{}\n",
                esc(&r.rel_path),
                esc(&r.status),
                r.original_bytes,
                r.output_bytes,
                saved_pct,
                r.mrc_pages,
                r.fonts_stripped,
            ));
        }
        let _ = std::fs::write(csv_path, out);
    }
}

fn collect_batch_files(
    root_in: &Path,
    cur_dir: &Path,
    root_out: &Path,
    out_list: &mut Vec<(String, PathBuf, PathBuf, bool)>,
) -> Result<()> {
    for entry in std::fs::read_dir(cur_dir)? {
        let entry = entry?;
        let path = entry.path();
        if path == root_out || path.starts_with(root_out) {
            continue;
        }
        let ft = entry.file_type()?;
        if ft.is_dir() {
            collect_batch_files(root_in, &path, root_out, out_list)?;
        } else if ft.is_file() {
            let Ok(rel) = path.strip_prefix(root_in) else { continue };
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            let dst = root_out.join(rel);
            let is_pdf = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("pdf"))
                .unwrap_or(false);
            out_list.push((rel_str, path, dst, is_pdf));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::dictionary;

    /// A 300-dpi A4 "scan": noisy off-white paper, dark text blocks, a blue signature at the
    /// bottom right and a red marker at the top left (to catch orientation errors). Real text
    /// is drawn ON TOP of the scan in a blank area to catch stacking-order errors.
    fn make_scan_pdf(engine: &PdfEngine) -> Result<Vec<u8>> {
        let (w, h) = (2480u32, 3508u32);
        let mut seed: u32 = 7;
        let mut rnd = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed >> 16
        };
        let mut img = image::RgbImage::new(w, h);
        for p in img.pixels_mut() {
            let n = (rnd() % 13) as u8;
            *p = image::Rgb([232 + n, 229 + n, 222 + n]);
        }
        for row in (400..2600).step_by(70) {
            let mut x = 250;
            while x < w - 400 {
                let word = 60 + rnd() % 180;
                for yy in row..row + 36 {
                    for xx in x..(x + word).min(w - 250) {
                        if rnd() % 3 != 0 {
                            img.put_pixel(xx, yy, image::Rgb([38, 38, 44]));
                        }
                    }
                }
                x += word + 40;
            }
        }
        for yy in 3000..3200 {
            for xx in 1600..2200 {
                img.put_pixel(xx, yy, image::Rgb([35, 70, 190])); // blue signature
            }
        }
        for yy in 100..250 {
            for xx in 100..500 {
                img.put_pixel(xx, yy, image::Rgb([200, 30, 30])); // red top-left marker
            }
        }
        let jpg = encode_jpeg(image::DynamicImage::ImageRgb8(img), 90)?;

        let mut doc = engine.pdfium()?.create_new_pdf()?;
        let font = doc.fonts_mut().helvetica();
        let mut page = doc.pages_mut().create_page_at_end(PdfPagePaperSize::a4())?;
        let mut io = PdfPageImageObject::new_from_jpeg_reader(&doc, Cursor::new(jpg))?;
        io.scale(595.0, 842.0)?;
        page.objects_mut().add_image_object(io)?;
        // Blank paper area of the scan: x 300..550 pt, y 70..110 pt (from bottom).
        let mut t = PdfPageTextObject::new(&doc, "OVERLAY", font, PdfPoints::new(28.0))?;
        t.translate(PdfPoints::new(320.0), PdfPoints::new(80.0))?;
        page.objects_mut().add_text_object(t)?;
        Ok(doc.save_to_bytes()?)
    }

    fn only_image(page: &PdfPage) -> image::RgbaImage {
        let imgs: Vec<_> = page.objects().iter().filter(|o| o.as_image_object().is_some()).collect();
        assert_eq!(imgs.len(), 1, "expected exactly one image object");
        imgs[0].as_image_object().unwrap().get_raw_image().unwrap().to_rgba8()
    }

    #[test]
    fn optimize_scan_whitens_keeps_signature_orientation_and_text_on_top() -> Result<()> {
        let engine = PdfEngine::new()?;
        let src = make_scan_pdf(&engine)?;
        let doc = engine.load_pdf_from_bytes_safe(src)?;
        let report = engine.optimize_doc(&doc, &OptimizeOptions::default())?;
        eprintln!(
            "scan: {:.2} MB -> {:.2} MB, rewritten {}/{}",
            report.original_len as f64 / 1048576.0,
            report.bytes.len() as f64 / 1048576.0,
            report.images_rewritten,
            report.images_seen
        );
        assert!(!report.kept_original);
        assert_eq!(report.images_rewritten, 1);
        assert_eq!(report.mrc_converted, 1, "default Balanced preset should engage Smart MRC on 300dpi scan");
        assert!(report.bytes.len() * 10 < report.original_len * 6, "expected >= 40% smaller");
        assert!(
            engine.verify_optimized_pdf(&doc, &report.bytes, &report.mrc_pages)?,
            "40 DPI PDFium visual verification must pass on Smart MRC scan"
        );

        let out = engine.load_pdf_from_bytes_safe(report.bytes)?;
        let page = out.pages().get(0)?;
        let img = only_image(&page);
        // Smart MRC stores the color layer at 150 dpi (1240 px) masked by the 300 dpi text mask.
        assert!(
            (img.width() as i32 - 1240).abs() <= 4 || (img.width() as i32 - 1653).abs() <= 4,
            "unexpected width {}",
            img.width()
        );

        assert!(page.text()?.all().contains("OVERLAY"), "text object lost");
        // Render the composited page (color layer + /ImageMask true + text overlay) and verify
        // pure white paper, preserved blue signature, orientation marker, and text on top.
        let bmp = page.render_with_config(&PdfRenderConfig::new().set_target_width(1190))?;
        let r = bmp.as_image().to_rgba8();
        let (rw, rh) = (r.width() as f32, r.height() as f32);
        let at = |fx: f32, fy: f32| *r.get_pixel((fx * rw) as u32, (fy * rh) as u32);
        let paper = at(0.05, 0.92);
        assert!(paper[0] >= 250 && paper[1] >= 250 && paper[2] >= 250, "paper not white: {paper:?}");
        let sig = at(1900.0 / 2480.0, 3100.0 / 3508.0);
        assert!(sig[2] as i32 > sig[0] as i32 + 60, "signature lost its blue: {sig:?}");
        let marker = at(300.0 / 2480.0, 175.0 / 3508.0);
        assert!(marker[0] > 150 && marker[1] < 90, "orientation changed: {marker:?}");

        let scale = r.width() as f32 / 595.0;
        let (x0, x1) = ((320.0 * scale) as u32, (480.0 * scale) as u32);
        let (y0, y1) = (((842.0 - 110.0) * scale) as u32, ((842.0 - 78.0) * scale) as u32);
        let dark = (y0..y1)
            .flat_map(|y| (x0..x1).map(move |x| (x, y)))
            .filter(|&(x, y)| r.get_pixel(x, y)[0] < 80)
            .count();
        assert!(dark > 200, "text hidden under the image (dark px: {dark})");
        Ok(())
    }

    #[test]
    fn optimize_black_white_mode_writes_one_bit_image() -> Result<()> {
        let engine = PdfEngine::new()?;
        let doc = engine.load_pdf_from_bytes_safe(make_scan_pdf(&engine)?)?;
        let opts = OptimizeOptions { mode: ColorMode::BlackWhite, ..Default::default() };
        let report = engine.optimize_doc(&doc, &opts)?;
        assert!(!report.kept_original);
        let ldoc = lopdf::Document::load_mem(&report.bytes)?;
        let one_bit = ldoc.objects.values().any(|o| match o {
            lopdf::Object::Stream(s) => {
                s.dict.get(b"Subtype").and_then(|v| v.as_name()).ok() == Some(b"Image".as_slice())
                    && s.dict.get(b"BitsPerComponent").and_then(|v| v.as_i64()).ok() == Some(1)
            }
            _ => false,
        });
        assert!(one_bit, "no 1-bit image in B/W output");
        eprintln!("bw: {} -> {} bytes", report.original_len, report.bytes.len());
        Ok(())
    }

    #[test]
    fn optimize_leaves_text_only_pdf_images_alone() -> Result<()> {
        let engine = PdfEngine::new()?;
        let mut doc = engine.pdfium()?.create_new_pdf()?;
        let font = doc.fonts_mut().helvetica();
        let mut page = doc.pages_mut().create_page_at_end(PdfPagePaperSize::a4())?;
        page.objects_mut().add_text_object(PdfPageTextObject::new(&doc, "Hello", font, PdfPoints::new(12.0))?)?;
        drop(page);
        let report = engine.optimize_doc(&doc, &OptimizeOptions::default())?;
        assert_eq!(report.images_seen, 0);
        assert_eq!(report.images_rewritten, 0);
        Ok(())
    }

    #[test]
    fn bw_button_converts_jpeg_color_photo() -> Result<()> {
        let engine = PdfEngine::new()?;
        let mut photo = image::RgbImage::new(600, 400);
        for (x, _y, p) in photo.enumerate_pixels_mut() {
            *p = match x / 200 {
                0 => image::Rgb([220, 30, 30]),
                1 => image::Rgb([30, 200, 40]),
                _ => image::Rgb([30, 60, 220]),
            };
        }
        let jpg = encode_jpeg(image::DynamicImage::ImageRgb8(photo), 90)?;
        let mut doc = engine.pdfium()?.create_new_pdf()?;
        let mut page = doc.pages_mut().create_page_at_end(PdfPagePaperSize::a4())?;
        let mut io = PdfPageImageObject::new_from_jpeg_reader(&doc, Cursor::new(jpg))?;
        io.scale(300.0, 200.0)?;
        io.translate(PdfPoints::new(100.0), PdfPoints::new(500.0))?;
        page.objects_mut().add_image_object(io)?;
        drop(page);
        let src = doc.save_to_bytes()?;

        let out_bytes = engine.convert_page_to_bw(&src, 0)?;
        let out = engine.load_pdf_from_bytes_safe(out_bytes)?;
        let img = only_image(&out.pages().get(0)?);
        let colored = img
            .pixels()
            .filter(|p| (p[0] as i32 - p[1] as i32).abs() > 6 || (p[1] as i32 - p[2] as i32).abs() > 6)
            .count();
        assert_eq!(colored, 0, "{colored} coloured pixels survived B/W");
        Ok(())
    }

    #[test]
    fn one_bit_repack_is_lossless_and_rejects_gray() {
        let mut s = lopdf::Stream::new(
            dictionary! {
                "Subtype" => "Image", "ColorSpace" => "DeviceGray",
                "BitsPerComponent" => 8, "Width" => 10, "Height" => 2,
            },
            vec![0, 255, 255, 0, 0, 0, 255, 255, 255, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0],
        );
        repack_to_one_bit(&mut s);
        assert_eq!(s.dict.get(b"BitsPerComponent").unwrap().as_i64().unwrap(), 1);
        let data = stream_data(&s).unwrap();
        assert_eq!(data, vec![0b0110_0011, 0b1000_0000, 0b1111_1111, 0b1000_0000]);

        let mut g = lopdf::Stream::new(
            dictionary! {
                "Subtype" => "Image", "ColorSpace" => "DeviceGray",
                "BitsPerComponent" => 8, "Width" => 2, "Height" => 1,
            },
            vec![0, 128],
        );
        repack_to_one_bit(&mut g);
        assert_eq!(g.dict.get(b"BitsPerComponent").unwrap().as_i64().unwrap(), 8);
    }

    #[test]
    fn optimize_form_xobject_jpeg_and_deduplicates_streams() -> Result<()> {
        // Build a synthetic PDF with a Q98 JPEG wrapped inside a Form XObject (like Word/Chrome/Canva exports)
        // plus two identical 2KB payload streams to verify Form traversal, JPEG recompression, and dedup.
        let mut photo = image::RgbImage::new(400, 300);
        for (x, y, p) in photo.enumerate_pixels_mut() {
            *p = image::Rgb([
                ((x * 3 + y) % 256) as u8,
                ((x + y * 5) % 256) as u8,
                (((x ^ y) * 7) % 256) as u8,
            ]);
        }
        let jpg_q98 = encode_jpeg(image::DynamicImage::ImageRgb8(photo), 98)?;

        let mut doc = lopdf::Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let img_id = doc.add_object(lopdf::Stream::new(
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => 400,
                "Height" => 300,
                "ColorSpace" => "DeviceRGB",
                "BitsPerComponent" => 8,
                "Filter" => "DCTDecode",
            },
            jpg_q98,
        ));
        let form_res = dictionary! {
            "XObject" => dictionary! { "Im1" => img_id },
        };
        let form_id = doc.add_object(lopdf::Stream::new(
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Form",
                "BBox" => vec![0.into(), 0.into(), 200.into(), 150.into()],
                "Resources" => form_res,
            },
            b"q 200 0 0 150 0 0 cm /Im1 Do Q".to_vec(),
        ));
        let dup_payload = vec![b'A'; 4096];
        let dup1 = doc.add_object(lopdf::Stream::new(dictionary! {}, dup_payload.clone()));
        let dup2 = doc.add_object(lopdf::Stream::new(dictionary! {}, dup_payload));
        let content_id = doc.add_object(lopdf::Stream::new(
            dictionary! {},
            b"q 1 0 0 1 50 50 cm /Fm1 Do Q".to_vec(),
        ));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => dictionary! {
                "XObject" => dictionary! { "Fm1" => form_id },
                "Properties" => dictionary! { "P1" => dup1, "P2" => dup2 },
            },
            "Contents" => content_id,
        });
        doc.objects.insert(
            pages_id,
            lopdf::Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Kids" => vec![page_id.into()],
                "Count" => 1,
            }),
        );
        let cat_id = doc.add_object(dictionary! {
            "Type" => "Catalog",
            "Pages" => pages_id,
        });
        doc.trailer.set("Root", cat_id);

        let mut src = Vec::new();
        doc.save_to(&mut src)?;

        let mut job = OptimizeJob::new(src.clone(), OptimizeOptions::preset(OptimizePreset::Smaller))?;
        assert_eq!(job.total(), 1, "must discover image nested inside Form XObject");
        while !job.is_done() {
            job.step();
        }
        let report = job.finish()?;
        assert!(!report.kept_original, "optimized PDF should be significantly smaller");
        assert_eq!(report.images_rewritten, 1);
        assert!(report.deduped_streams >= 1, "expected duplicate streams to be merged");
        assert!(
            report.bytes.len() * 2 < report.original_len,
            "expected >50% reduction on Q98 JPEG + duplicate streams: {} -> {}",
            report.original_len,
            report.bytes.len()
        );
        Ok(())
    }

    /// Helper: wraps a single RGB image (as Q92 JPEG or Flate RGB) onto an A4 PDF page (595×842 pt).
    fn make_single_image_pdf(rgb: &image::RgbImage, as_jpeg: bool, jpeg_q: u8) -> Result<Vec<u8>> {
        let (w, h) = rgb.dimensions();
        let mut doc = lopdf::Document::with_version("1.7");
        let pages_id = doc.new_object_id();
        let img_stream = if as_jpeg {
            let jpg = encode_jpeg(image::DynamicImage::ImageRgb8(rgb.clone()), jpeg_q)?;
            lopdf::Stream::new(
                dictionary! {
                    "Type" => "XObject",
                    "Subtype" => "Image",
                    "Width" => w as i64,
                    "Height" => h as i64,
                    "ColorSpace" => "DeviceRGB",
                    "BitsPerComponent" => 8,
                    "Filter" => "DCTDecode",
                },
                jpg,
            )
            .with_compression(false)
        } else {
            let mut st = lopdf::Stream::new(
                dictionary! {
                    "Type" => "XObject",
                    "Subtype" => "Image",
                    "Width" => w as i64,
                    "Height" => h as i64,
                    "ColorSpace" => "DeviceRGB",
                    "BitsPerComponent" => 8,
                },
                rgb.as_raw().clone(),
            );
            let _ = st.compress();
            st
        };
        let img_id = doc.add_object(img_stream);
        let content_id = doc.add_object(lopdf::Stream::new(
            dictionary! {},
            b"q 595 0 0 842 0 0 cm /Im0 Do Q".to_vec(),
        ));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
            "Resources" => dictionary! { "XObject" => dictionary! { "Im0" => img_id } },
            "Contents" => content_id,
        });
        doc.objects.insert(
            pages_id,
            lopdf::Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Kids" => vec![page_id.into()],
                "Count" => 1,
            }),
        );
        let cat_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set("Root", cat_id);
        let mut out = Vec::new();
        doc.save_to(&mut out)?;
        Ok(out)
    }

    /// Helper: builds a 300 DPI (2480×3508) realistic document scan with varied text-like strokes,
    /// optional blue signature + red stamp, and optional embedded colorful logo/photo patch.
    fn build_synthetic_scan_rgb(with_color_ink: bool, with_logo: bool) -> image::RgbImage {
        let (w, h) = (2480u32, 3508u32);
        let mut seed: u32 = 1337;
        let mut rnd = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed >> 16
        };
        let mut img = image::RgbImage::new(w, h);
        for p in img.pixels_mut() {
            let n = (rnd() % 11) as u8;
            *p = image::Rgb([236 + n, 234 + n, 226 + n]);
        }
        // Dense varied text-like paragraphs across the page
        for row in (320..2780).step_by(62) {
            let mut x = 220u32;
            while x < w - 340 {
                let word_len = 50 + (rnd() % 170);
                // Break words into character-like strokes so it's realistic for CCITT/JBIG2
                let mut cx = x;
                while cx + 16 < (x + word_len).min(w - 220) {
                    let kind = rnd() % 4;
                    for dy in 0..32u32 {
                        let yy = row + dy;
                        match kind {
                            0 => {
                                img.put_pixel(cx, yy, image::Rgb([24, 24, 26]));
                                img.put_pixel(cx + 1, yy, image::Rgb([24, 24, 26]));
                                img.put_pixel(cx + 2, yy, image::Rgb([24, 24, 26]));
                                if dy == 14 || dy == 15 {
                                    for dx in 0..12 {
                                        img.put_pixel(cx + dx, yy, image::Rgb([24, 24, 26]));
                                    }
                                }
                            }
                            1 => {
                                if dy < 4 || dy >= 28 {
                                    for dx in 1..12 {
                                        img.put_pixel(cx + dx, yy, image::Rgb([22, 22, 24]));
                                    }
                                } else {
                                    for dx in [0, 1, 2, 10, 11, 12] {
                                        img.put_pixel(cx + dx, yy, image::Rgb([22, 22, 24]));
                                    }
                                }
                            }
                            _ => {
                                for dx in [0, 1, 2, 3] {
                                    img.put_pixel(cx + dx, yy, image::Rgb([26, 26, 28]));
                                }
                                if dy < 4 {
                                    for dx in 0..11 {
                                        img.put_pixel(cx + dx, yy, image::Rgb([26, 26, 28]));
                                    }
                                }
                            }
                        }
                    }
                    cx += 18 + (rnd() % 6);
                }
                x += word_len + 26;
            }
        }
        // Scatter isolated 2x2 scanner dust specks
        for _ in 0..250 {
            let sx = 40 + (rnd() % (w - 80));
            let sy = 40 + (rnd() % (h - 80));
            img.put_pixel(sx, sy, image::Rgb([60, 60, 60]));
            img.put_pixel(sx + 1, sy, image::Rgb([60, 60, 60]));
        }
        if with_color_ink {
            // Bold blue handwritten signature at bottom-right
            for y in 2950..3120 {
                for x in 1650..2150 {
                    let wave = ((x as f32 * 0.04).sin() * 28.0) as i32;
                    if ((y as i32) - (3030 + wave)).abs() < 12 {
                        img.put_pixel(x, y, image::Rgb([18, 52, 215]));
                    }
                }
            }
            // Red rectangular official stamp at bottom-left
            for y in 2920..3140 {
                for x in 260..660 {
                    if y < 2936 || y > 3124 || x < 276 || x > 644 || (y > 3015 && y < 3045 && x > 310 && x < 610) {
                        img.put_pixel(x, y, image::Rgb([205, 24, 24]));
                    }
                }
            }
        }
        if with_logo {
            // Continuous mid-tone colorful letterhead logo/photo patch (~500×240 px at top-right)
            for y in 50..290 {
                for x in 1750..2250 {
                    let r = (80 + ((x - 1750) * 140 / 500)) as u8;
                    let g = (110 + ((y - 50) * 90 / 240)) as u8;
                    let b = (175 - ((x - 1750) * 80 / 500)) as u8;
                    img.put_pixel(x, y, image::Rgb([r, g, b]));
                }
            }
        }
        img
    }

    #[test]
    fn comprehensive_synthetic_pdf_benchmark_and_audit() -> Result<()> {
        let engine = PdfEngine::new()?;
        let has_jbig2 = find_jbig2_binary().is_some();
        eprintln!("\n================ MicroPDF Optimizer Synthetic Benchmark (jbig2={has_jbig2}) ================");

        let run_case = |label: &str, src: &[u8], opts: OptimizeOptions| -> Result<OptimizeReport> {
            let mut job = OptimizeJob::new(src.to_vec(), opts.clone())?;
            while !job.is_done() {
                job.step();
            }
            let rep = job.finish()?;
            let out_len = if rep.kept_original { rep.original_len } else { rep.bytes.len() };
            let pct = (1.0 - (out_len as f64 / rep.original_len.max(1) as f64)) * 100.0;
            let verified = if !rep.kept_original && !rep.bytes.is_empty() {
                let orig_doc = engine.load_pdf_from_bytes_safe(src.to_vec())?;
                engine.verify_optimized_pdf(&orig_doc, &rep.bytes, &rep.mrc_pages)?
            } else {
                true
            };
            eprintln!(
                "  {:38} | {:7.1} KB -> {:7.1} KB | {:5.1}% saved | mrc={} fonts={} dedup={} | verified={} | note={}",
                label,
                rep.original_len as f64 / 1024.0,
                out_len as f64 / 1024.0,
                pct,
                rep.mrc_converted,
                rep.fonts_stripped,
                rep.deduped_streams,
                verified,
                rep.skipped_reason.as_deref().unwrap_or(if rep.kept_original { "kept_original" } else { "ok" })
            );
            assert!(verified, "Visual verification failed for case: {label}");
            Ok(rep)
        };

        // 1. B&W 300 DPI Text Scan (JPEG Q92 input, like a real scanner PDF)
        let bw_scan_rgb = build_synthetic_scan_rgb(false, false);
        let bw_scan_jpg_pdf = make_single_image_pdf(&bw_scan_rgb, true, 92)?;
        let rep1 = run_case("1a. B&W Text Scan (JPEG Q92, Balanced)", &bw_scan_jpg_pdf, OptimizeOptions::preset(OptimizePreset::Balanced))?;
        assert!(!rep1.kept_original && rep1.mrc_converted == 1);
        // CRITICAL: Render optimized PDF with PDFium and verify paper is WHITE and text is BLACK (catches any JBIG2/CCITT polarity bug!)
        {
            let opt_doc = engine.load_pdf_from_bytes_safe(rep1.bytes.clone())?;
            let page = opt_doc.pages().get(0)?;
            let bmp = page.render_with_config(&PdfRenderConfig::new().set_target_width(1240))?;
            let r = bmp.as_image().to_luma8();
            let paper_px = r.get_pixel(30, 30)[0];
            assert!(paper_px >= 245, "B&W scan polarity inverted! paper pixel={paper_px}");
            let mut dark_cnt = 0usize;
            for y in 180..1200 {
                for x in 110..1000 {
                    if r.get_pixel(x, y)[0] < 80 {
                        dark_cnt += 1;
                    }
                }
            }
            assert!(dark_cnt > 5000, "B&W scan text missing or inverted! dark_cnt={dark_cnt}");
        }

        // 1b. Same B&W Text Scan stored as uncompressed/Flate RGB (like PDFium/Scan-to-PDF)
        let bw_scan_flate_pdf = make_single_image_pdf(&bw_scan_rgb, false, 92)?;
        let rep1b = run_case("1b. B&W Text Scan (Flate RGB, Bal.)", &bw_scan_flate_pdf, OptimizeOptions::preset(OptimizePreset::Balanced))?;
        assert!(!rep1b.kept_original && rep1b.mrc_converted == 1);

        // 2. Color 300 DPI Signed Contract Scan (Blue Signature + Red Stamp)
        let color_scan_rgb = build_synthetic_scan_rgb(true, false);
        let color_scan_pdf = make_single_image_pdf(&color_scan_rgb, true, 92)?;
        let rep2 = run_case("2. Color Signed Contract (MRC, Bal.)", &color_scan_pdf, OptimizeOptions::preset(OptimizePreset::Balanced))?;
        assert!(!rep2.kept_original && rep2.mrc_converted == 1);
        {
            let opt_doc = engine.load_pdf_from_bytes_safe(rep2.bytes.clone())?;
            let page = opt_doc.pages().get(0)?;
            let bmp = page.render_with_config(&PdfRenderConfig::new().set_target_width(1240))?;
            let r = bmp.as_image().to_rgba8();
            let paper = r.get_pixel(30, 30);
            assert!(paper[0] >= 245 && paper[1] >= 245 && paper[2] >= 245, "MRC paper not white: {paper:?}");
            let mut blue_cnt = 0usize;
            for y in 1460..1570 {
                for x in 820..1080 {
                    let p = *r.get_pixel(x, y);
                    if p[2] as i32 > p[0] as i32 + 60 {
                        blue_cnt += 1;
                    }
                }
            }
            let mut red_cnt = 0usize;
            for y in 1450..1580 {
                for x in 125..335 {
                    let p = *r.get_pixel(x, y);
                    if p[0] as i32 > p[2] as i32 + 60 {
                        red_cnt += 1;
                    }
                }
            }
            assert!(blue_cnt > 200, "MRC lost blue signature! blue_cnt={blue_cnt}");
            assert!(red_cnt > 200, "MRC lost red stamp! red_cnt={red_cnt}");
            let mut black_text_cnt = 0usize;
            for y in 180..1000 {
                for x in 110..1000 {
                    let p = *r.get_pixel(x, y);
                    if p[0] < 60 && p[1] < 60 && p[2] < 60 {
                        black_text_cnt += 1;
                    }
                }
            }
            assert!(black_text_cnt > 5000, "MRC lost black text! black_text_cnt={black_text_cnt}");
        }

        // 3. Letterhead Scan with Embedded Color Logo Patch (~12% area)
        let logo_scan_rgb = build_synthetic_scan_rgb(true, true);
        let logo_scan_pdf = make_single_image_pdf(&logo_scan_rgb, true, 92)?;
        let rep3 = run_case("3. Letterhead Scan + Color Logo", &logo_scan_pdf, OptimizeOptions::preset(OptimizePreset::Balanced))?;
        assert!(!rep3.kept_original && rep3.mrc_converted == 1);

        // 4. Full-Page Color Photograph (Magazine Cover / Brochure, 300 DPI)
        let mut photo_rgb = image::RgbImage::new(2480, 3508);
        for (x, y, p) in photo_rgb.enumerate_pixels_mut() {
            // Smooth sky gradient (top half: 195..238) + landscape midtones (bottom half: 40..170)
            if y < 1750 {
                let r = (195 + (y * 35 / 1750)) as u8;
                let g = (205 + (y * 30 / 1750)) as u8;
                let b = (225 + (x * 15 / 2480)) as u8;
                *p = image::Rgb([r, g, b]);
            } else {
                let dy = y - 1750;
                let r = (65 + (dy * 95 / 1758)) as u8;
                let g = (95 + ((x * 70 / 2480) as u32)) as u8;
                let b = (55 + (dy * 55 / 1758)) as u8;
                *p = image::Rgb([r, g, b]);
            }
        }
        let photo_pdf = make_single_image_pdf(&photo_rgb, true, 95)?;
        let rep4 = run_case("4. Full-Page Photo (Q95, Balanced)", &photo_pdf, OptimizeOptions::preset(OptimizePreset::Balanced))?;
        assert_eq!(rep4.mrc_converted, 0, "Smart MRC must NOT convert a full-page photograph!");
        // Check whether sky highlight (originally RGB ~205, 215, 232) was blown out to pure white 255!
        if !rep4.kept_original {
            let opt_doc = engine.load_pdf_from_bytes_safe(rep4.bytes.clone())?;
            let page = opt_doc.pages().get(0)?;
            let bmp = page.render_with_config(&PdfRenderConfig::new().set_target_width(600))?;
            let r = bmp.as_image().to_rgba8();
            let sky = *r.get_pixel(300, 100);
            eprintln!("     -> Photo sky pixel after Balanced optimize: {sky:?} (orig ~[200, 210, 232])");
            assert!(
                sky[0] < 245 && sky[2] > sky[0] + 10,
                "BUG: Clean Scans blew out full-page photo sky highlights to white! sky={sky:?}"
            );
        }

        // 5. High-Res Screenshot / Chart Diagram (Sharp thin lines on white -> GED should boost JPEG Q>=85)
        let mut chart_rgb = image::RgbImage::from_pixel(1600, 1200, image::Rgb([255, 255, 255]));
        for y in (100..1100).step_by(80) {
            for x in 100..1500 {
                chart_rgb.put_pixel(x, y, image::Rgb([180, 180, 185]));
            }
        }
        for x in (100..1500).step_by(120) {
            for y in 100..1100 {
                chart_rgb.put_pixel(x, y, image::Rgb([40, 40, 45]));
                chart_rgb.put_pixel(x + 1, y, image::Rgb([40, 40, 45]));
            }
        }
        let ged = crate::optimize_mrc::compute_ged_p95(&chart_rgb);
        assert!(ged >= 12.0, "Chart GED p95 should trigger quality boost, got {ged}");
        let chart_pdf = make_single_image_pdf(&chart_rgb, false, 95)?;
        let _rep5 = run_case("5. Raster Chart/Diagram (Flate, GED)", &chart_pdf, OptimizeOptions::preset(OptimizePreset::Smaller))?;

        // 6. Existing 1-Bit Flate-Encoded 300 DPI Scan (BitsPerComponent 1)
        let bw_ink: Vec<bool> = bw_scan_rgb
            .pixels()
            .map(|p| (0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32) < 140.0)
            .collect();
        let packed_1bit = crate::optimize_ccitt::pack_bitonal_msb(&bw_ink, 2480, 3508);
        let bitonal_flate_pdf = {
            let mut doc = lopdf::Document::with_version("1.7");
            let pages_id = doc.new_object_id();
            let mut st = lopdf::Stream::new(
                dictionary! {
                    "Type" => "XObject",
                    "Subtype" => "Image",
                    "Width" => 2480i64,
                    "Height" => 3508i64,
                    "ColorSpace" => "DeviceGray",
                    "BitsPerComponent" => 1i64,
                },
                packed_1bit,
            );
            let _ = st.compress();
            let img_id = doc.add_object(st);
            let content_id = doc.add_object(lopdf::Stream::new(dictionary! {}, b"q 595 0 0 842 0 0 cm /Im0 Do Q".to_vec()));
            let page_id = doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => dictionary! { "XObject" => dictionary! { "Im0" => img_id } },
                "Contents" => content_id,
            });
            doc.objects.insert(pages_id, lopdf::Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1 }));
            let cat_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
            doc.trailer.set("Root", cat_id);
            let mut out = Vec::new();
            doc.save_to(&mut out)?;
            out
        };
        let rep6 = run_case("6. Existing 1-Bit Flate 300dpi Scan", &bitonal_flate_pdf, OptimizeOptions::preset(OptimizePreset::Balanced))?;
        eprintln!("     -> 1-Bit Flate scan rewritten={} kept_original={}", rep6.images_rewritten, rep6.kept_original);

        // 7. Digitally Signed PDF (must be skipped!)
        let signed_pdf = {
            let mut ldoc = lopdf::Document::load_mem(&bw_scan_jpg_pdf)?;
            let sig_id = ldoc.add_object(dictionary! { "Type" => "Sig", "Filter" => "Adobe.PPKLite" });
            let af_id = ldoc.add_object(dictionary! { "SigFlags" => 3i64, "Fields" => vec![sig_id.into()] });
            if let Ok(cat) = ldoc.catalog_mut() {
                cat.set("AcroForm", af_id);
            }
            let mut out = Vec::new();
            ldoc.save_to(&mut out)?;
            out
        };
        let rep7 = run_case("7. Digitally Signed Scan PDF", &signed_pdf, OptimizeOptions::preset(OptimizePreset::Balanced))?;
        assert!(rep7.kept_original && rep7.skipped_reason.as_deref() == Some("Skipped: digitally signed PDF"));

        // 8. Batch Optimize Folder end-to-end test (nested dirs, non-PDF copy, CSV report, skip_existing)
        let batch_root = std::env::temp_dir().join("micropdf_batch_audit_test");
        let _ = std::fs::remove_dir_all(&batch_root);
        let in_dir = batch_root.join("in");
        let out_dir = batch_root.join("out");
        std::fs::create_dir_all(in_dir.join("sub"))?;
        std::fs::write(in_dir.join("contract.pdf"), &color_scan_pdf)?;
        std::fs::write(in_dir.join("sub/signed.pdf"), &signed_pdf)?;
        std::fs::write(in_dir.join("sub/readme.txt"), b"keep me unchanged")?;

        let mut runner = BatchOptimizeRunner::new(
            in_dir.clone(),
            out_dir.clone(),
            OptimizeOptions::preset(OptimizePreset::Balanced),
            false,
            true,
        )?;
        while !runner.is_done() {
            runner.step_one(Some(&engine));
        }
        assert_eq!(runner.optimized_count, 1);
        assert_eq!(runner.skipped_count, 1); // signed PDF
        assert_eq!(runner.copied_other_count, 1); // readme.txt
        assert_eq!(std::fs::read(out_dir.join("sub/readme.txt"))?, b"keep me unchanged");
        let csv = std::fs::read_to_string(out_dir.join("optimize_report.csv"))?;
        assert!(csv.contains("contract.pdf,optimized"));
        assert!(csv.contains("sub/signed.pdf,Skipped: digitally signed PDF"));
        assert!(csv.contains("sub/readme.txt,copied_non_pdf"));

        // Second run with skip_existing = true must skip all 3 files
        let mut runner2 = BatchOptimizeRunner::new(
            in_dir,
            out_dir,
            OptimizeOptions::preset(OptimizePreset::Balanced),
            true,
            true,
        )?;
        while !runner2.is_done() {
            runner2.step_one(Some(&engine));
        }
        assert_eq!(runner2.skipped_count, 3);
        let _ = std::fs::remove_dir_all(&batch_root);

        eprintln!("=========================================================================================\n");
        Ok(())
    }
}
