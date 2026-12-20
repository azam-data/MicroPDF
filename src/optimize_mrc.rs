//! Pure-Rust Smart MRC Scan Mode & Gradient Energy Detection (GED) for MicroPDF.
//!
//! Rebuilds full-page document scans as:
//! - A razor-sharp 300 DPI 1-bit text mask (JBIG2 / CCITT G4 / Flate, smallest wins)
//! - Plus, ONLY when colored ink (blue signatures, red stamps) or logos/seals are detected,
//!   a tiny 100–150 DPI color-corrected JPEG layer masked by the 300 DPI `/ImageMask true`.
//! - Automatically bails out on full-page photos or failed legibility checks (`recall >= 97%`,
//!   `correlation >= 0.80`) so text quality never degrades.

use crate::optimize_ccitt::{best_bitonal_encoding, BitonalEncoded};
use image::imageops::FilterType;
use image::RgbImage;
use std::io::Cursor;
use std::path::Path;

/// Scan optimization mode for full-page document scans.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ScanOptimizeMode {
    /// Leave scans to the standard GED adaptive JPEG / grayscale pass.
    Off,
    /// Smart MRC: 300 DPI sharp 1-bit text + automatic low-res color layer for stamps, signatures & logos.
    AutoMrc,
    /// Pure 300 DPI 1-bit B&W text scan (smallest possible; strips ink colors).
    BlackWhiteOnly,
}

/// Output of `try_mrc_convert` when a full-page scan qualifies and passes all legibility guards.
pub enum MrcResult {
    /// Pure 1-bit B&W page (`/DeviceGray`, `BitsPerComponent 1`).
    BitonalOnly {
        encoded: BitonalEncoded,
        w: u32,
        h: u32,
    },
    /// MRC hybrid: low-res color JPEG (`/DeviceRGB`, `BitsPerComponent 8`) masked by a sharp
    /// 300 DPI 1-bit `/ImageMask true` stream (`mw × mh`).
    ColorWithMask {
        color_jpeg: Vec<u8>,
        cw: u32,
        ch: u32,
        mask: BitonalEncoded,
        mw: u32,
        mh: u32,
    },
}

/// Gradient Energy Detection (GED): computes the 95th percentile of 16×16 block gradient energy
/// on luminance. Values `>= 12.0` indicate text, diagrams, or sharp table lines where JPEG
/// quality should be boosted (e.g. `75 -> 85`).
pub fn compute_ged_p95(rgb: &RgbImage) -> f32 {
    let (w, h) = rgb.dimensions();
    let (w, h) = (w as usize, h as usize);
    if w < 17 || h < 17 {
        return 99.0; // tiny images -> preserve high quality
    }
    let raw = rgb.as_raw();
    let mut lum = vec![0.0f32; w * h];
    for i in 0..(w * h) {
        let p = i * 3;
        lum[i] = 0.299 * raw[p] as f32 + 0.587 * raw[p + 1] as f32 + 0.114 * raw[p + 2] as f32;
    }

    let bh = (h - 1) / 16;
    let bw = (w - 1) / 16;
    if bh == 0 || bw == 0 {
        return 99.0;
    }
    let mut blocks = Vec::with_capacity(bh * bw);
    for by in 0..bh {
        let y0 = by * 16;
        for bx in 0..bw {
            let x0 = bx * 16;
            let mut sum = 0.0f32;
            for dy in 0..16 {
                let row = (y0 + dy) * w + x0;
                let next_row = row + w;
                for dx in 0..16 {
                    let c = lum[row + dx];
                    sum += (lum[row + dx + 1] - c).abs() + (lum[next_row + dx] - c).abs();
                }
            }
            blocks.push(sum / 256.0);
        }
    }
    blocks.sort_by(|a, b| a.total_cmp(b));
    let idx = (((blocks.len() - 1) as f32) * 0.95).round() as usize;
    blocks[idx.min(blocks.len() - 1)]
}

fn percentile_f32(vals: &[f32], pct: f32) -> f32 {
    if vals.is_empty() {
        return 255.0;
    }
    // Sample up to ~65k values evenly for O(1) fast percentile on 300 DPI pages
    let step = (vals.len() / 65_536).max(1);
    let mut sample: Vec<f32> = vals.iter().step_by(step).copied().collect();
    sample.sort_by(|a, b| a.total_cmp(b));
    let idx = (((sample.len() - 1) as f32) * (pct / 100.0)).round() as usize;
    sample[idx.min(sample.len() - 1)]
}

/// Adaptive Sauvola thresholding using `f64` integral images (`O(w * h)` independent of window size).
fn sauvola_threshold(lum: &[f32], w: usize, h: usize, window: usize, k: f32) -> Vec<f32> {
    let r = window / 2;
    let pw = w + 2 * r;
    let ph = h + 2 * r;
    let stride = pw + 1;
    let mut i1 = vec![0.0f64; (ph + 1) * stride];
    let mut i2 = vec![0.0f64; (ph + 1) * stride];

    let reflect = |idx: isize, len: usize| -> usize {
        if idx < 0 {
            ((-idx) as usize).min(len - 1)
        } else if idx >= len as isize {
            let over = (idx as usize) - (len - 1);
            (len - 1).saturating_sub(over)
        } else {
            idx as usize
        }
    };

    for py in 0..ph {
        let sy = reflect(py as isize - r as isize, h);
        let mut row1 = 0.0f64;
        let mut row2 = 0.0f64;
        let cur_row = (py + 1) * stride;
        let prev_row = py * stride;
        for px in 0..pw {
            let sx = reflect(px as isize - r as isize, w);
            let v = lum[sy * w + sx] as f64;
            row1 += v;
            row2 += v * v;
            i1[cur_row + px + 1] = i1[prev_row + px + 1] + row1;
            i2[cur_row + px + 1] = i2[prev_row + px + 1] + row2;
        }
    }

    let n = (window * window) as f64;
    let kf = k as f64;
    let mut thresh = vec![0.0f32; w * h];
    for y in 0..h {
        let y0 = y * stride;
        let y1 = (y + window) * stride;
        for x in 0..w {
            let x1 = x + window;
            let s1 = i1[y1 + x1] - i1[y0 + x1] - i1[y1 + x] + i1[y0 + x];
            let s2 = i2[y1 + x1] - i2[y0 + x1] - i2[y1 + x] + i2[y0 + x];
            let mean = s1 / n;
            let var = (s2 / n - mean * mean).max(0.0);
            let t = mean * (1.0 + kf * (var.sqrt() / 128.0 - 1.0));
            thresh[y * w + x] = t as f32;
        }
    }
    thresh
}

fn count_8_neighbors(b: &[bool], w: usize, h: usize) -> Vec<u8> {
    let mut nb = vec![0u8; w * h];
    if w < 3 || h < 3 {
        return nb;
    }
    for y in 1..(h - 1) {
        let rm = (y - 1) * w;
        let r0 = y * w;
        let rp = (y + 1) * w;
        for x in 1..(w - 1) {
            let c = (b[rm + x - 1] as u8)
                + (b[rm + x] as u8)
                + (b[rm + x + 1] as u8)
                + (b[r0 + x - 1] as u8)
                + (b[r0 + x + 1] as u8)
                + (b[rp + x - 1] as u8)
                + (b[rp + x] as u8)
                + (b[rp + x + 1] as u8);
            nb[r0 + x] = c;
        }
    }
    nb
}

/// Removes small isolated dust specks over a `~2 mm` window using an integral image.
fn despeckle_ink(ink: &mut [bool], w: usize, h: usize, dpi: f32, level: u8) {
    let base_area: f32 = match level {
        0 => return,
        1 => 9.0,
        2 => 20.0,
        _ => 36.0,
    };
    let area = (base_area * (dpi / 300.0).powi(2)).round().max(1.0) as i32;
    let window = (((2.0 / 25.4) * dpi).round() as usize | 1).max(9);
    let r = window / 2;
    let pw = w + 2 * r;
    let ph = h + 2 * r;
    let stride = pw + 1;
    let mut integ = vec![0i32; (ph + 1) * stride];

    for y in 0..h {
        let mut rsum = 0i32;
        let cur = (y + r + 1) * stride;
        let prev = (y + r) * stride;
        for x in 0..w {
            rsum += ink[y * w + x] as i32;
            integ[cur + x + r + 1] = integ[prev + x + r + 1] + rsum;
        }
        for x in (w + r + 1)..=pw {
            integ[cur + x] = integ[prev + x] + rsum;
        }
    }
    for py in (h + r)..ph {
        let cur = (py + 1) * stride;
        let prev = py * stride;
        for x in 0..=pw {
            integ[cur + x] = integ[prev + x];
        }
    }

    for y in 0..h {
        let y0 = y * stride;
        let y1 = (y + window) * stride;
        for x in 0..w {
            if ink[y * w + x] {
                let x1 = x + window;
                let cnt = integ[y1 + x1] - integ[y0 + x1] - integ[y1 + x] + integ[y0 + x];
                if cnt <= area {
                    ink[y * w + x] = false;
                }
            }
        }
    }
}

fn downsample_box_f32(src: &[f32], w: usize, h: usize, nw: usize, nh: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; nw * nh];
    for ny in 0..nh {
        let y0 = ny * h / nh;
        let y1 = ((ny + 1) * h / nh).max(y0 + 1).min(h);
        for nx in 0..nw {
            let x0 = nx * w / nw;
            let x1 = ((nx + 1) * w / nw).max(x0 + 1).min(w);
            let mut s = 0.0f32;
            let mut n = 0u32;
            for y in y0..y1 {
                let row = y * w;
                for x in x0..x1 {
                    s += src[row + x];
                    n += 1;
                }
            }
            out[ny * nw + nx] = if n > 0 { s / n as f32 } else { 0.0 };
        }
    }
    out
}

pub fn pearson_corr_f32(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let n = a.len() as f64;
    let ma = a.iter().map(|&v| v as f64).sum::<f64>() / n;
    let mb = b.iter().map(|&v| v as f64).sum::<f64>() / n;
    let mut num = 0.0f64;
    let mut da = 0.0f64;
    let mut db = 0.0f64;
    for (&va, &vb) in a.iter().zip(b.iter()) {
        let xa = va as f64 - ma;
        let xb = vb as f64 - mb;
        num += xa * xb;
        da += xa * xa;
        db += xb * xb;
    }
    let denom = (da * db).sqrt();
    if denom > 1e-9 {
        (num / denom) as f32
    } else {
        0.0
    }
}

fn encode_rgb_jpeg(img: &RgbImage, quality: u8) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity((img.width() as usize * img.height() as usize) / 10);
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(Cursor::new(&mut out), quality);
    enc.encode_image(img).ok()?;
    Some(out)
}

/// Attempts Smart MRC conversion on a decoded full-page scan (`rgb`).
///
/// Returns `None` if the page looks like a photo, is blank, or fails dark-stroke recall /
/// legibility correlation checks — allowing the caller to fall back cleanly to normal GED JPEG.
pub fn try_mrc_convert(
    src: &RgbImage,
    eff_dpi: f32,
    is_rgb_source: bool,
    mode: ScanOptimizeMode,
    grain_despeckle: u8,
    jbig2_bin: Option<&Path>,
) -> Option<MrcResult> {
    if mode == ScanOptimizeMode::Off || eff_dpi < 150.0 {
        return None;
    }
    let (sw, sh) = src.dimensions();
    if sw < 64 || sh < 64 {
        return None;
    }

    // 1. Resample to ~300 DPI (capped at 3x scale)
    let target_dpi = 300.0f32;
    let scale = (target_dpi / eff_dpi).min(3.0);
    let work: RgbImage = if (scale - 1.0).abs() > 0.05 {
        let nw = (sw as f32 * scale).round().max(1.0) as u32;
        let nh = (sh as f32 * scale).round().max(1.0) as u32;
        image::imageops::resize(src, nw, nh, FilterType::Lanczos3)
    } else {
        src.clone()
    };
    let (w, h) = (work.width() as usize, work.height() as usize);
    let out_dpi = eff_dpi * (w as f32) / (sw as f32);
    let raw = work.as_raw();

    // 2. Luminance & Sauvola adaptive binarization
    let mut lum = vec![0.0f32; w * h];
    for i in 0..(w * h) {
        let p = i * 3;
        lum[i] = 0.299 * raw[p] as f32 + 0.587 * raw[p + 1] as f32 + 0.114 * raw[p + 2] as f32;
    }
    let paper = percentile_f32(&lum, 90.0).max(32.0);
    let window = (((4.5 / 25.4) * out_dpi).round() as usize | 1).max(15);
    let thresh = sauvola_threshold(&lum, w, h, window, 0.25);

    let mut ink = vec![false; w * h];
    let faint_lim = paper * 0.88;
    let dark_lim = paper * 0.35;
    for i in 0..(w * h) {
        let l = lum[i];
        ink[i] = (l < thresh[i] && l < faint_lim) || l < dark_lim;
    }

    // 3. 8-neighbor cleanup + grain despeckle
    let nb = count_8_neighbors(&ink, w, h);
    for i in 0..(w * h) {
        if ink[i] && nb[i] < 2 {
            ink[i] = false;
        } else if !ink[i] && nb[i] >= 7 {
            ink[i] = true;
        }
    }
    despeckle_ink(&mut ink, w, h, out_dpi, grain_despeckle);

    // 4. Photo / logo / seal mid-tone guard (~2.7 mm blocks)
    let bsz = ((out_dpi * 0.107).round() as usize).max(8);
    let bh = h / bsz;
    let bw = w / bsz;
    if bh == 0 || bw == 0 {
        return None;
    }
    let mid_lo = 0.25 * paper;
    let mid_hi = 0.75 * paper;
    let mut pic_blk = vec![false; bh * bw];
    let mut pic_blocks = 0usize;
    let barea = (bsz * bsz) as f32;
    for by in 0..bh {
        for bx in 0..bw {
            let mut mid_cnt = 0usize;
            for dy in 0..bsz {
                let row = (by * bsz + dy) * w + bx * bsz;
                for dx in 0..bsz {
                    let l = lum[row + dx];
                    if l > mid_lo && l < mid_hi {
                        mid_cnt += 1;
                    }
                }
            }
            if (mid_cnt as f32) / barea > 0.50 {
                pic_blk[by * bw + bx] = true;
                pic_blocks += 1;
            }
        }
    }

    let mut pic_mask: Option<Vec<bool>> = None;
    if pic_blocks >= 12 {
        let share = (pic_blocks as f32) / ((bh * bw) as f32);
        if share > 0.35 {
            return None; // Mostly photo/graphic -> leave to normal GED JPEG
        }
        // Dilate picture blocks by 2 blocks so logos/seals stay intact
        let mut g = pic_blk;
        for _ in 0..2 {
            let mut g2 = g.clone();
            for by in 0..bh {
                for bx in 0..bw {
                    if g[by * bw + bx] {
                        if by > 0 { g2[(by - 1) * bw + bx] = true; }
                        if by + 1 < bh { g2[(by + 1) * bw + bx] = true; }
                        if bx > 0 { g2[by * bw + bx - 1] = true; }
                        if bx + 1 < bw { g2[by * bw + bx + 1] = true; }
                    }
                }
            }
            g = g2;
        }
        let mut pm = vec![false; w * h];
        for by in 0..bh {
            for bx in 0..bw {
                if g[by * bw + bx] {
                    for dy in 0..bsz {
                        let row = (by * bsz + dy) * w + bx * bsz;
                        for dx in 0..bsz {
                            pm[row + dx] = true;
                        }
                    }
                }
            }
        }
        pic_mask = Some(pm);
    }

    let ink_cnt = ink.iter().filter(|&&v| v).count();
    let cover = (ink_cnt as f32) / ((w * h) as f32);
    if !(0.0005..=0.30).contains(&cover) {
        return None;
    }

    // 5. Legibility guard 1: dark-stroke recall >= 97%
    let dark_thresh = 0.60 * paper;
    let mut n_dark = 0usize;
    let mut n_kept = 0usize;
    for i in 0..(w * h) {
        if lum[i] < dark_thresh {
            n_dark += 1;
            let k = ink[i] || pic_mask.as_ref().is_some_and(|pm| pm[i]);
            if k {
                n_kept += 1;
            }
        }
    }
    let recall = if n_dark > 0 {
        (n_kept as f32) / (n_dark as f32)
    } else {
        1.0
    };
    if recall < 0.97 {
        return None;
    }

    // 6. Colored-ink detection (blue signatures, red stamps) in AutoMrc mode
    let mut use_color_layer = pic_mask.is_some();
    if mode == ScanOptimizeMode::AutoMrc && is_rgb_source && !use_color_layer {
        let nb2 = count_8_neighbors(&ink, w, h);
        let mut cblocks = 0usize;
        for by in 0..bh {
            for bx in 0..bw {
                let mut n = 0u32;
                let mut sr = 0.0f32;
                let mut sg = 0.0f32;
                let mut sb = 0.0f32;
                for dy in 0..bsz {
                    let row = (by * bsz + dy) * w + bx * bsz;
                    for dx in 0..bsz {
                        let idx = row + dx;
                        if ink[idx] && nb2[idx] == 8 {
                            let p = idx * 3;
                            sr += raw[p] as f32;
                            sg += raw[p + 1] as f32;
                            sb += raw[p + 2] as f32;
                            n += 1;
                        }
                    }
                }
                if n >= 20 {
                    let nf = n as f32;
                    let mr = sr / nf;
                    let mg = sg / nf;
                    let mb = sb / nf;
                    let chroma = mr.max(mg).max(mb) - mr.min(mg).min(mb);
                    if chroma > 70.0 {
                        cblocks += 1;
                    }
                }
            }
        }
        if cblocks >= 8 {
            use_color_layer = true;
        }
    }
    if mode == ScanOptimizeMode::BlackWhiteOnly {
        use_color_layer = false;
    }

    // Build final 1-bit mask (paint non-paper pixels inside logos/pictures)
    let mut final_mask = ink.clone();
    if let Some(ref mut pm) = pic_mask {
        let non_paper = 0.92 * paper;
        for i in 0..(w * h) {
            pm[i] = pm[i] && lum[i] < non_paper;
            if pm[i] {
                final_mask[i] = true;
            }
        }
    }

    let encoded_mask = best_bitonal_encoding(&final_mask, w, h, jbig2_bin);

    // Prepare ~100 DPI correlation baseline
    let f = (out_dpi / 100.0).round().max(1.0) as usize;
    let sw100 = (w / f).max(1);
    let sh100 = (h / f).max(1);
    let small_orig = downsample_box_f32(&lum, w, h, sw100, sh100);

    if !use_color_layer {
        let rec: Vec<f32> = final_mask.iter().map(|&m| if m { 0.0 } else { 255.0 }).collect();
        let small_rec = downsample_box_f32(&rec, w, h, sw100, sh100);
        if pearson_corr_f32(&small_orig, &small_rec) < 0.80 {
            return None;
        }
        return Some(MrcResult::BitonalOnly {
            encoded: encoded_mask,
            w: w as u32,
            h: h as u32,
        });
    }

    // 7. Build low-res ink/picture color layer (100 DPI for stamps/signatures, 150 DPI for logos)
    let layer_dpi = if pic_mask.is_some() { 150.0f32 } else { 100.0f32 };
    let fw = (out_dpi / layer_dpi).round().max(1.0) as usize;
    let cw = (w / fw).max(1);
    let ch = (h / fw).max(1);

    // Estimate per-channel paper white (90th pct of non-ink) & ink black (2nd pct of ink)
    let mut non_ink_ch: [Vec<f32>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    let mut ink_ch: [Vec<f32>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    let sample_step = ((w * h) / 65_536).max(1);
    for idx in (0..(w * h)).step_by(sample_step) {
        let p = idx * 3;
        if ink[idx] {
            ink_ch[0].push(raw[p] as f32);
            ink_ch[1].push(raw[p + 1] as f32);
            ink_ch[2].push(raw[p + 2] as f32);
        } else {
            non_ink_ch[0].push(raw[p] as f32);
            non_ink_ch[1].push(raw[p + 1] as f32);
            non_ink_ch[2].push(raw[p + 2] as f32);
        }
    }
    let white_c = [
        percentile_f32(&non_ink_ch[0], 90.0),
        percentile_f32(&non_ink_ch[1], 90.0),
        percentile_f32(&non_ink_ch[2], 90.0),
    ];
    let black_c = [
        if ink_ch[0].is_empty() { 0.0 } else { percentile_f32(&ink_ch[0], 2.0) },
        if ink_ch[1].is_empty() { 0.0 } else { percentile_f32(&ink_ch[1], 2.0) },
        if ink_ch[2].is_empty() { 0.0 } else { percentile_f32(&ink_ch[2], 2.0) },
    ];

    let mut col_img = RgbImage::new(cw as u32, ch as u32);
    for cy in 0..ch {
        let y0 = cy * h / ch;
        let y1 = ((cy + 1) * h / ch).max(y0 + 1).min(h);
        for cx in 0..cw {
            let x0 = cx * w / cw;
            let x1 = ((cx + 1) * w / cw).max(x0 + 1).min(w);

            let mut w_sum = 0.0f32;
            let mut c_sum = [0.0f32; 3];
            let mut p_cnt = 0.0f32;
            let mut p_sum = [0.0f32; 3];

            for y in y0..y1 {
                let row = y * w;
                for x in x0..x1 {
                    let idx = row + x;
                    let p = idx * 3;
                    if ink[idx] {
                        let wt = (255.0 - lum[idx]).powi(2);
                        w_sum += wt;
                        c_sum[0] += raw[p] as f32 * wt;
                        c_sum[1] += raw[p + 1] as f32 * wt;
                        c_sum[2] += raw[p + 2] as f32 * wt;
                    }
                    if pic_mask.as_ref().is_some_and(|pm| pm[idx]) {
                        p_cnt += 1.0;
                        p_sum[0] += raw[p] as f32;
                        p_sum[1] += raw[p + 1] as f32;
                        p_sum[2] += raw[p + 2] as f32;
                    }
                }
            }

            let px = if p_cnt > 0.0 {
                let mut out = [0u8; 3];
                for ch_i in 0..3 {
                    let v = (p_sum[ch_i] / p_cnt) * 255.0 / white_c[ch_i].max(1.0);
                    out[ch_i] = v.clamp(0.0, 255.0).round() as u8;
                }
                out
            } else if w_sum > 1e-6 {
                let mut out = [0.0f32; 3];
                for ch_i in 0..3 {
                    let v = c_sum[ch_i] / w_sum;
                    out[ch_i] = ((v - black_c[ch_i]) * 255.0 / (white_c[ch_i] - black_c[ch_i]).max(1.0))
                        .clamp(0.0, 255.0);
                }
                // Neutral black ink -> pure [0, 0, 0] for ultra-small JPEG!
                let chroma = out[0].max(out[1]).max(out[2]) - out[0].min(out[1]).min(out[2]);
                if chroma < 60.0 {
                    [0, 0, 0]
                } else {
                    [out[0].round() as u8, out[1].round() as u8, out[2].round() as u8]
                }
            } else {
                [0, 0, 0]
            };
            col_img.put_pixel(cx as u32, cy as u32, image::Rgb(px));
        }
    }

    let quality = if pic_mask.is_some() { 75 } else { 70 };
    let color_jpeg = encode_rgb_jpeg(&col_img, quality)?;

    // Legibility correlation check against reconstructed color-over-mask page
    let mut rec = vec![255.0f32; w * h];
    let col_raw = col_img.as_raw();
    for y in 0..h {
        let cy = (y * ch / h).min(ch - 1);
        for x in 0..w {
            let idx = y * w + x;
            if final_mask[idx] {
                let cx = (x * cw / w).min(cw - 1);
                let cp = (cy * cw + cx) * 3;
                rec[idx] = 0.299 * col_raw[cp] as f32
                    + 0.587 * col_raw[cp + 1] as f32
                    + 0.114 * col_raw[cp + 2] as f32;
            }
        }
    }
    let small_rec = downsample_box_f32(&rec, w, h, sw100, sh100);
    if pearson_corr_f32(&small_orig, &small_rec) < 0.80 {
        return None;
    }

    Some(MrcResult::ColorWithMask {
        color_jpeg,
        cw: cw as u32,
        ch: ch as u32,
        mask: encoded_mask,
        mw: w as u32,
        mh: h as u32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ged_distinguishes_text_from_smooth_photo() {
        // Smooth gradient (photo-like)
        let mut smooth = RgbImage::new(160, 160);
        for (x, y, p) in smooth.enumerate_pixels_mut() {
            let v = ((x + y) / 2).min(255) as u8;
            *p = image::Rgb([v, v, v]);
        }
        assert!(
            compute_ged_p95(&smooth) < 12.0,
            "smooth gradient should stay below GED threshold"
        );

        // Crisp black text-like stripes on white background
        let mut text = RgbImage::from_pixel(160, 160, image::Rgb([255, 255, 255]));
        for y in (20..140).step_by(12) {
            for x in 16..144 {
                if (x / 3) % 2 == 0 {
                    text.put_pixel(x, y, image::Rgb([15, 15, 15]));
                    text.put_pixel(x, y + 1, image::Rgb([15, 15, 15]));
                }
            }
        }
        assert!(
            compute_ged_p95(&text) >= 12.0,
            "crisp text strokes must trigger GED high-detail quality boost"
        );
    }

    #[test]
    fn test_mrc_preserves_blue_signature_and_rejects_full_photo() {
        // 1. Full-page mid-tone photo -> must bail out (return None)
        let mut photo = RgbImage::new(300, 400);
        for (x, y, p) in photo.enumerate_pixels_mut() {
            let v = (110 + ((x * 7 + y * 3) % 40)) as u8;
            *p = image::Rgb([v, v.saturating_sub(10), v.saturating_add(10)]);
        }
        assert!(
            try_mrc_convert(&photo, 200.0, true, ScanOptimizeMode::AutoMrc, 2, None).is_none(),
            "mid-tone photo must NOT be binarized by MRC scan mode"
        );

        // 2. Document scan with black text + bold blue signature -> must produce ColorWithMask
        let mut scan = RgbImage::from_pixel(600, 800, image::Rgb([246, 244, 240]));
        // Black text blocks
        for row in 0..8 {
            let y0 = 60 + row * 60;
            for x in 60..520 {
                if (x / 6) % 2 == 0 {
                    for dy in 0..10 {
                        scan.put_pixel(x, y0 + dy, image::Rgb([20, 20, 22]));
                    }
                }
            }
        }
        // Blue ink signature stamp in lower right (thick enough for 8-neighbor cores across >= 8 blocks)
        for y in 580..720 {
            for x in 260..520 {
                if ((x + y) % 14) < 7 {
                    scan.put_pixel(x, y, image::Rgb([18, 52, 195]));
                }
            }
        }
        let res = try_mrc_convert(&scan, 200.0, true, ScanOptimizeMode::AutoMrc, 2, None);
        assert!(
            matches!(res, Some(MrcResult::ColorWithMask { .. })),
            "scan with blue ink signature should produce ColorWithMask MRC output"
        );

        // 3. Same scan in BlackWhiteOnly mode -> must produce BitonalOnly
        let bw = try_mrc_convert(&scan, 200.0, true, ScanOptimizeMode::BlackWhiteOnly, 2, None);
        assert!(
            matches!(bw, Some(MrcResult::BitonalOnly { .. })),
            "BlackWhiteOnly mode should produce BitonalOnly output"
        );
    }
}
