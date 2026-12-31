//! Pure-Rust OpenType font metrics, kerning, and analytical anti-aliased glyph rasterizer
//! powered by `skrifa` + `read-fonts` (Google's `fontations` stack, shared with `harfrust`).
//!
//! Zero GPU, zero C/C++ dependencies, zero extra rasterizer crates.

use read_fonts::TableProvider;
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{FontRef, GlyphId, MetadataProvider};
use std::collections::HashMap;

/// Rasterized alpha-only glyph bitmap positioned in screen space relative to `(pen_x, y_top)`.
pub struct RasterizedGlyph {
    pub width: u32,
    pub height: u32,
    pub left: i32,
    pub top: i32,
    pub alpha: Vec<u8>,
}

/// Owned TrueType / OpenType font backed by `skrifa` + `read-fonts`.
pub struct SkrifaFont {
    data: Vec<u8>,
    index: u32,
    units_per_em: f32,
    ascender: f32,
    descender: f32,
    /// Unscaled horizontal kerning pairs `(left_gid, right_gid) -> value_funit` from TrueType `kern` Format 0.
    kern_pairs: HashMap<(u16, u16), i16>,
}

impl SkrifaFont {
    pub fn try_from_vec(data: Vec<u8>) -> Option<Self> {
        Self::try_from_vec_and_index(data, 0)
    }

    pub fn try_from_vec_and_index(data: Vec<u8>, index: u32) -> Option<Self> {
        let font = FontRef::from_index(&data, index).ok()?;
        let metrics = font.metrics(Size::unscaled(), LocationRef::default());
        let units_per_em = (metrics.units_per_em as f32).max(1.0);
        let ascender = metrics.ascent;
        let descender = metrics.descent;
        let kern_pairs = parse_kern_format0(&font);
        Some(Self {
            data,
            index,
            units_per_em,
            ascender,
            descender,
            kern_pairs,
        })
    }

    #[inline]
    pub fn font_ref(&self) -> Option<FontRef<'_>> {
        FontRef::from_index(&self.data, self.index).ok()
    }

    /// Unscaled vertical height (`ascender - descender`), matching `ab_glyph::Font::height_unscaled`.
    #[inline]
    pub fn height_unscaled(&self) -> f32 {
        (self.ascender - self.descender).max(1.0)
    }

    /// Converts a UI pixel height (where `ascent - descent == height_px`, matching `ab_glyph::PxScale`)
    /// into OpenType `ppem` for `skrifa::instance::Size::new(ppem)`.
    #[inline]
    pub fn ppem_for_height(&self, height_px: f32) -> f32 {
        height_px * (self.units_per_em / self.height_unscaled())
    }

    #[inline]
    pub fn ascent_for_height(&self, height_px: f32) -> f32 {
        self.ascender * (height_px / self.height_unscaled())
    }

    #[inline]
    pub fn glyph_id(&self, ch: char) -> u16 {
        let Some(font) = self.font_ref() else {
            return 0;
        };
        font.charmap()
            .map(ch)
            .map(|gid| gid.to_u32() as u16)
            .unwrap_or(0)
    }

    #[inline]
    pub fn h_advance_for_ppem(&self, gid: u16, ppem: f32) -> f32 {
        let Some(font) = self.font_ref() else {
            return 0.0;
        };
        font.glyph_metrics(Size::new(ppem), LocationRef::default())
            .advance_width(GlyphId::from(gid))
            .unwrap_or(0.0)
    }

    #[inline]
    pub fn h_advance_for_height(&self, gid: u16, height_px: f32) -> f32 {
        self.h_advance_for_ppem(gid, self.ppem_for_height(height_px))
    }

    #[inline]
    pub fn kern_for_ppem(&self, g1: u16, g2: u16, ppem: f32) -> f32 {
        if self.kern_pairs.is_empty() {
            return 0.0;
        }
        self.kern_pairs
            .get(&(g1, g2))
            .map(|&v| (v as f32) * (ppem / self.units_per_em))
            .unwrap_or(0.0)
    }

    #[inline]
    pub fn kern_for_height(&self, g1: u16, g2: u16, height_px: f32) -> f32 {
        self.kern_for_ppem(g1, g2, self.ppem_for_height(height_px))
    }

    /// Rasterizes `gid` at `ppem` with baseline at `baseline_y` (Y-down screen space) using
    /// exact analytical non-zero winding coverage anti-aliasing.
    pub fn rasterize_glyph(
        &self,
        gid: u16,
        ppem: f32,
        baseline_y: f32,
        small_stem_boost: bool,
    ) -> Option<RasterizedGlyph> {
        let font = self.font_ref()?;
        rasterize_glyph_from_ref(&font, gid, ppem, baseline_y, small_stem_boost)
    }
}

/// Rasterizes a glyph directly from a borrowed `skrifa::FontRef` (used by `bidi_shaper`
/// without duplicating embedded font bytes).
pub fn rasterize_glyph_from_ref(
    font: &FontRef<'_>,
    gid: u16,
    ppem: f32,
    baseline_y: f32,
    small_stem_boost: bool,
) -> Option<RasterizedGlyph> {
    let outlines = font.outline_glyphs();
    let outline = outlines.get(GlyphId::from(gid))?;
    let mut pen = SegmentCollectorPen::new(baseline_y);
    let settings = DrawSettings::unhinted(Size::new(ppem), LocationRef::default());
    if outline.draw(settings, &mut pen).is_err() {
        return None;
    }
    pen.finish_contour();
    pen.rasterize(small_stem_boost)
}

/// Parses horizontal Format 0 kerning pairs from the TrueType `kern` table (if present).
fn parse_kern_format0(font: &FontRef<'_>) -> HashMap<(u16, u16), i16> {
    let mut pairs = HashMap::new();
    let Ok(kern) = font.kern() else {
        return pairs;
    };
    for subtable in kern.subtables().flatten() {
        if !subtable.is_horizontal() || subtable.is_cross_stream() {
            continue;
        }
        if let Ok(read_fonts::tables::kern::SubtableKind::Format0(f0)) = subtable.kind() {
            for pair in f0.pairs() {
                let l = pair.left().to_u16();
                let r = pair.right().to_u16();
                let v = pair.value();
                if v != 0 {
                    pairs.insert((l, r), v);
                }
            }
        }
    }
    pairs
}

// =============================================================================
// Analytical Anti-Aliased Coverage Scanline Rasterizer (`OutlinePen`)
// =============================================================================

struct SegmentCollectorPen {
    baseline_y: f32,
    segs: Vec<(f32, f32, f32, f32)>,
    cur: (f32, f32),
    contour_start: (f32, f32),
    in_contour: bool,
}

impl SegmentCollectorPen {
    fn new(baseline_y: f32) -> Self {
        Self {
            baseline_y,
            segs: Vec::with_capacity(64),
            cur: (0.0, 0.0),
            contour_start: (0.0, 0.0),
            in_contour: false,
        }
    }

    #[inline]
    fn to_screen(&self, x: f32, y: f32) -> (f32, f32) {
        (x, self.baseline_y - y)
    }

    fn finish_contour(&mut self) {
        if self.in_contour {
            if (self.cur.0 - self.contour_start.0).abs() > 1e-4
                || (self.cur.1 - self.contour_start.1).abs() > 1e-4
            {
                self.segs
                    .push((self.cur.0, self.cur.1, self.contour_start.0, self.contour_start.1));
            }
            self.in_contour = false;
        }
    }

    fn flatten_quad(&mut self, p0: (f32, f32), p1: (f32, f32), p2: (f32, f32), depth: u8) {
        // Midpoint deviation from chord p0->p2
        let mx = 0.5 * (p0.0 + p2.0) - p1.0;
        let my = 0.5 * (p0.1 + p2.1) - p1.1;
        if depth >= 8 || (mx * mx + my * my) <= 0.04 {
            self.segs.push((p0.0, p0.1, p2.0, p2.1));
            return;
        }
        let q0 = (0.5 * (p0.0 + p1.0), 0.5 * (p0.1 + p1.1));
        let q1 = (0.5 * (p1.0 + p2.0), 0.5 * (p1.1 + p2.1));
        let mid = (0.5 * (q0.0 + q1.0), 0.5 * (q0.1 + q1.1));
        self.flatten_quad(p0, q0, mid, depth + 1);
        self.flatten_quad(mid, q1, p2, depth + 1);
    }

    fn flatten_cubic(
        &mut self,
        p0: (f32, f32),
        p1: (f32, f32),
        p2: (f32, f32),
        p3: (f32, f32),
        depth: u8,
    ) {
        let dx = p3.0 - p0.0;
        let dy = p3.1 - p0.1;
        let d2 = ((p1.0 - p3.0) * dy - (p1.1 - p3.1) * dx).abs();
        let d3 = ((p2.0 - p3.0) * dy - (p2.1 - p3.1) * dx).abs();
        let len_sq = dx * dx + dy * dy;
        let flat = if len_sq < 1e-6 {
            let d1 = (p1.0 - p0.0).hypot(p1.1 - p0.1);
            let d2b = (p2.0 - p0.0).hypot(p2.1 - p0.1);
            d1.max(d2b) <= 0.1
        } else {
            (d2 + d3) * (d2 + d3) <= 0.04 * len_sq
        };
        if depth >= 8 || flat {
            self.segs.push((p0.0, p0.1, p3.0, p3.1));
            return;
        }
        let p01 = (0.5 * (p0.0 + p1.0), 0.5 * (p0.1 + p1.1));
        let p12 = (0.5 * (p1.0 + p2.0), 0.5 * (p1.1 + p2.1));
        let p23 = (0.5 * (p2.0 + p3.0), 0.5 * (p2.1 + p3.1));
        let p012 = (0.5 * (p01.0 + p12.0), 0.5 * (p01.1 + p12.1));
        let p123 = (0.5 * (p12.0 + p23.0), 0.5 * (p12.1 + p23.1));
        let mid = (0.5 * (p012.0 + p123.0), 0.5 * (p012.1 + p123.1));
        self.flatten_cubic(p0, p01, p012, mid, depth + 1);
        self.flatten_cubic(mid, p123, p23, p3, depth + 1);
    }

    fn rasterize(self, small_stem_boost: bool) -> Option<RasterizedGlyph> {
        if self.segs.is_empty() {
            return None;
        }
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for &(x0, y0, x1, y1) in &self.segs {
            min_x = min_x.min(x0).min(x1);
            min_y = min_y.min(y0).min(y1);
            max_x = max_x.max(x0).max(x1);
            max_y = max_y.max(y0).max(y1);
        }
        if !min_x.is_finite() || !min_y.is_finite() || !max_x.is_finite() || !max_y.is_finite() {
            return None;
        }
        let left = min_x.floor() as i32;
        let top = min_y.floor() as i32;
        let right = max_x.ceil() as i32;
        let bottom = max_y.ceil() as i32;
        let w = (right - left).max(0) as usize;
        let h = (bottom - top).max(0) as usize;
        if w == 0 || h == 0 || w > 4096 || h > 4096 {
            return None;
        }

        let stride = w + 1;
        let mut accum = vec![0.0f32; stride * h];
        let ox = left as f32;
        let oy = top as f32;

        for &(sx0, sy0, sx1, sy1) in &self.segs {
            let x0 = sx0 - ox;
            let y0 = sy0 - oy;
            let x1 = sx1 - ox;
            let y1 = sy1 - oy;
            if (y1 - y0).abs() < 1e-6 {
                continue;
            }
            let (dir, x_top, y_top, x_bot, y_bot) = if y1 > y0 {
                (1.0f32, x0, y0, x1, y1)
            } else {
                (-1.0f32, x1, y1, x0, y0)
            };
            let dx_dy = (x_bot - x_top) / (y_bot - y_top);
            let row_start = (y_top.floor() as i32).max(0);
            let row_end = (y_bot.ceil() as i32 - 1).min(h as i32 - 1);

            for row in row_start..=row_end {
                let ry0 = y_top.max(row as f32);
                let ry1 = y_bot.min((row + 1) as f32);
                let dy = ry1 - ry0;
                if dy <= 1e-6 {
                    continue;
                }
                let rx0 = x_top + (ry0 - y_top) * dx_dy;
                let rx1 = x_top + (ry1 - y_top) * dx_dy;
                let (lx, rx) = if rx0 <= rx1 { (rx0, rx1) } else { (rx1, rx0) };
                let c0 = lx.floor() as i32;
                let c1 = rx.floor() as i32;
                let row_off = (row as usize) * stride;

                if c0 == c1 {
                    let d = dir * dy;
                    let mid_frac = (0.5 * (lx + rx) - c0 as f32).clamp(0.0, 1.0);
                    let area = d * (1.0 - mid_frac);
                    add_accum(&mut accum, row_off, w, c0, area, d - area);
                } else {
                    let inv_span = 1.0 / (rx - lx).max(1e-6);
                    for col in c0..=c1 {
                        let cx0 = lx.max(col as f32);
                        let cx1 = rx.min((col + 1) as f32);
                        let sub_dx = cx1 - cx0;
                        if sub_dx <= 0.0 {
                            continue;
                        }
                        let sub_d = dir * dy * (sub_dx * inv_span);
                        let mid_frac = (0.5 * (cx0 + cx1) - col as f32).clamp(0.0, 1.0);
                        let area = sub_d * (1.0 - mid_frac);
                        add_accum(&mut accum, row_off, w, col, area, sub_d - area);
                    }
                }
            }
        }

        let mut alpha = vec![0u8; w * h];
        for row in 0..h {
            let mut running = 0.0f32;
            let row_off = row * stride;
            let dst_off = row * w;
            for col in 0..w {
                running += accum[row_off + col];
                let c = running.abs().min(1.0);
                let adj = if small_stem_boost && c > 0.0 {
                    c.powf(0.78)
                } else {
                    c
                };
                alpha[dst_off + col] = (adj * 255.0).round() as u8;
            }
        }

        Some(RasterizedGlyph {
            width: w as u32,
            height: h as u32,
            left,
            top,
            alpha,
        })
    }
}

#[inline]
fn add_accum(accum: &mut [f32], row_off: usize, w: usize, col: i32, area: f32, carry: f32) {
    if col < 0 {
        accum[row_off] += area + carry;
    } else {
        let cu = col as usize;
        if cu < w {
            accum[row_off + cu] += area;
            accum[row_off + cu + 1] += carry;
        }
    }
}

impl OutlinePen for SegmentCollectorPen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.finish_contour();
        let pt = self.to_screen(x, y);
        self.cur = pt;
        self.contour_start = pt;
        self.in_contour = true;
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let pt = self.to_screen(x, y);
        self.segs.push((self.cur.0, self.cur.1, pt.0, pt.1));
        self.cur = pt;
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let c = self.to_screen(cx0, cy0);
        let p = self.to_screen(x, y);
        self.flatten_quad(self.cur, c, p, 0);
        self.cur = p;
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let c0 = self.to_screen(cx0, cy0);
        let c1 = self.to_screen(cx1, cy1);
        let p = self.to_screen(x, y);
        self.flatten_cubic(self.cur, c0, c1, p, 0);
        self.cur = p;
    }

    fn close(&mut self) {
        self.finish_contour();
    }
}
